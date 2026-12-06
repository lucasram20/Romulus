//! Native Apple Speech bridge, deterministic transcript post-processing, and audio service
//! recovery controls (Track 4D).

pub mod commands;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::Utc;
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

pub use commands::*;
pub use rom_runtime::speech::{
    CustomWordReplacement, SpeechModelStore, SpeechPlatformCapabilities, SpeechPostProcessConfig,
    SpeechPostProcessor,
};

/// Native macOS 26 Apple Speech helper binary name (`native/apple-speech`).
pub const APPLE_SPEECH_HELPER_NAME: &str = "t3-apple-speech";

/// Sample rate expected for Float32 mono PCM audio passed into Apple Speech (16 kHz).
pub const SPEECH_SAMPLE_RATE: u32 = 16_000;

/// Maximum PCM buffer accepted for one transcription request (5 minutes at 16 kHz Float32).
pub const SPEECH_MAX_PCM_BYTES: usize = 16_000 * 4 * 5 * 60;

/// Maximum length of a BCP-47 locale identifier accepted over IPC.
pub const MAX_LOCALE_LEN: usize = 64;

const AVAILABLE_TIMEOUT: Duration = Duration::from_secs(10);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Error code union matching `DesktopAppleSpeechResultSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppleSpeechErrorCode {
    Unavailable,
    UnsupportedLocale,
    Failed,
}

/// Wire-compatible result returned by `desktop_apple_speech_prepare` and
/// `desktop_apple_speech_transcribe`.
///
/// Serializes as `{ "ok": true, "value": "..." }` on success and
/// `{ "ok": false, "code": "unavailable" | "unsupported-locale" | "failed" }` on failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopAppleSpeechResult {
    Ok { value: String },
    Err { code: AppleSpeechErrorCode },
}

impl DesktopAppleSpeechResult {
    /// Constructs a successful result carrying a resolved locale or transcript string.
    #[must_use]
    pub fn ok(value: impl Into<String>) -> Self {
        Self::Ok {
            value: value.into(),
        }
    }

    /// Constructs an `unavailable` failure result.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self::Err {
            code: AppleSpeechErrorCode::Unavailable,
        }
    }

    /// Constructs an `unsupported-locale` failure result.
    #[must_use]
    pub const fn unsupported_locale() -> Self {
        Self::Err {
            code: AppleSpeechErrorCode::UnsupportedLocale,
        }
    }

    /// Constructs a `failed` failure result.
    #[must_use]
    pub const fn failed() -> Self {
        Self::Err {
            code: AppleSpeechErrorCode::Failed,
        }
    }

    /// Returns `true` when this result succeeded.
    #[must_use]
    pub const fn is_ok(&self) -> bool {
        matches!(self, Self::Ok { .. })
    }

    /// Returns the success string when `ok == true`.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Ok { value } => Some(value.as_str()),
            Self::Err { .. } => None,
        }
    }

    /// Returns the error code when `ok == false`.
    #[must_use]
    pub const fn error_code(&self) -> Option<AppleSpeechErrorCode> {
        match self {
            Self::Ok { .. } => None,
            Self::Err { code } => Some(*code),
        }
    }
}

#[derive(Serialize)]
struct AppleSpeechOkWire<'a> {
    ok: bool,
    value: &'a str,
}

#[derive(Serialize)]
struct AppleSpeechErrWire {
    ok: bool,
    code: AppleSpeechErrorCode,
}

impl Serialize for DesktopAppleSpeechResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Ok { value } => AppleSpeechOkWire { ok: true, value }.serialize(serializer),
            Self::Err { code } => AppleSpeechErrWire {
                ok: false,
                code: *code,
            }
            .serialize(serializer),
        }
    }
}

#[derive(Deserialize)]
struct AppleSpeechResultWire {
    ok: bool,
    value: Option<String>,
    code: Option<AppleSpeechErrorCode>,
}

impl<'de> Deserialize<'de> for DesktopAppleSpeechResult {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = AppleSpeechResultWire::deserialize(deserializer)?;
        if wire.ok {
            let value = wire
                .value
                .ok_or_else(|| serde::de::Error::missing_field("value"))?;
            Ok(Self::Ok { value })
        } else {
            let code = wire
                .code
                .ok_or_else(|| serde::de::Error::missing_field("code"))?;
            Ok(Self::Err { code })
        }
    }
}

/// Snapshot of the audio service restart tracker maintained by [`AppleSpeechManager`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioServiceState {
    pub restart_count: u64,
    pub generation: u64,
    pub active_handles: usize,
    pub last_restarted_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelperJsonOutput {
    value: String,
}

/// Encodes 16 kHz mono little-endian Float32 PCM bytes into a 16-bit signed PCM WAV container
/// compatible with Apple's `AVAudioFile`.
pub fn encode_speech_wav(pcm_bytes: &[u8]) -> DesktopResult<Vec<u8>> {
    if pcm_bytes.is_empty()
        || pcm_bytes.len() > SPEECH_MAX_PCM_BYTES
        || !pcm_bytes.len().is_multiple_of(4)
    {
        return Err(DesktopError::InvalidInput(
            "PCM payload must be non-empty, 4-byte aligned Float32 audio up to 5 minutes."
                .to_owned(),
        ));
    }

    let sample_count = pcm_bytes.len() / 4;
    let data_bytes = u32::try_from(sample_count.saturating_mul(2)).map_err(|_| {
        DesktopError::InvalidInput("PCM payload exceeds WAV container capacity.".to_owned())
    })?;
    let riff_size = 36_u32.checked_add(data_bytes).ok_or_else(|| {
        DesktopError::InvalidInput("PCM payload overflows WAV header.".to_owned())
    })?;

    let mut wav = Vec::with_capacity(44 + sample_count * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SPEECH_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SPEECH_SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for chunk in pcm_bytes.as_chunks::<4>().0 {
        let sample = f32::from_le_bytes(*chunk);
        let clamped = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let scaled = (clamped * f32::from(i16::MAX)).round() as i16;
        wav.extend_from_slice(&scaled.to_le_bytes());
    }

    Ok(wav)
}

fn validate_locale(locale: &str) -> Option<String> {
    let trimmed = locale.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_LOCALE_LEN || trimmed.starts_with('-') {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Manages native Apple Speech helper discovery/invocation, deterministic transcript
/// post-processing (`rom_runtime::speech::SpeechPostProcessor`), local speech model storage,
/// and tracked audio service resets.
pub struct AppleSpeechManager {
    state_dir: PathBuf,
    platform_os: String,
    helper_override: Option<PathBuf>,
    cached_locales: RwLock<Option<Vec<String>>>,
    post_processor: RwLock<SpeechPostProcessor>,
    next_handle_id: AtomicU64,
    active_handles: Mutex<HashMap<u64, oneshot::Sender<()>>>,
    restarting: AtomicBool,
    restart_count: AtomicU64,
    generation: AtomicU64,
    last_restarted_at: RwLock<Option<String>>,
}

impl AppleSpeechManager {
    /// Creates a speech manager rooted at `state_dir` for the current host operating system.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self::with_platform(state_dir, std::env::consts::OS, None)
    }

    /// Creates a speech manager with explicit OS and optional helper binary path overrides
    /// (never mutating live user state or probing unrelated paths during tests).
    #[must_use]
    pub fn with_platform(
        state_dir: impl Into<PathBuf>,
        platform_os: impl Into<String>,
        helper_override: Option<PathBuf>,
    ) -> Self {
        Self {
            state_dir: state_dir.into(),
            platform_os: platform_os.into().to_ascii_lowercase(),
            helper_override,
            cached_locales: RwLock::new(None),
            post_processor: RwLock::new(SpeechPostProcessor::new(
                SpeechPostProcessConfig::default(),
            )),
            next_handle_id: AtomicU64::new(1),
            active_handles: Mutex::new(HashMap::new()),
            restarting: AtomicBool::new(false),
            restart_count: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            last_restarted_at: RwLock::new(None),
        }
    }

    /// Returns whether this manager targets macOS (`Apple Speech` is macOS-only).
    #[must_use]
    pub fn is_macos(&self) -> bool {
        self.platform_os == "macos"
    }

    /// Detects offline speech platform capabilities via `rom-runtime`.
    #[must_use]
    pub fn platform_capabilities(&self) -> SpeechPlatformCapabilities {
        SpeechPlatformCapabilities::detect()
    }

    /// Returns a local [`SpeechModelStore`] rooted under `<state_dir>/speech/models`.
    #[must_use]
    pub fn model_store(&self) -> SpeechModelStore {
        SpeechModelStore::new(self.state_dir.join("speech").join("models"))
    }

    /// Replaces the deterministic transcript post-processor configuration.
    pub fn set_post_process_config(&self, config: SpeechPostProcessConfig) {
        *self.post_processor.write() = SpeechPostProcessor::new(config);
    }

    /// Cleans a transcript using the configured [`SpeechPostProcessor`].
    #[must_use]
    pub fn post_process_transcript(&self, transcript: &str) -> String {
        self.post_processor.read().process(transcript)
    }

    /// Seeds cached locales (useful for testing cache invalidation on audio service restarts).
    pub fn set_cached_locales(&self, locales: Vec<String>) {
        *self.cached_locales.write() = Some(locales);
    }

    /// Returns the currently cached locale list, if populated.
    #[must_use]
    pub fn cached_locales(&self) -> Option<Vec<String>> {
        self.cached_locales.read().clone()
    }

    /// Resolves the optional `t3-apple-speech` helper executable path on macOS without panicking.
    #[must_use]
    pub fn resolve_helper_path(&self, resource_dir: Option<&Path>) -> Option<PathBuf> {
        if !self.is_macos() {
            return None;
        }
        if let Some(ref explicit) = self.helper_override {
            return explicit.is_file().then(|| explicit.clone());
        }
        if let Some(res_dir) = resource_dir {
            let bundled = res_dir.join("apple-speech").join(APPLE_SPEECH_HELPER_NAME);
            if bundled.is_file() {
                return Some(bundled);
            }
        }
        if let Some(env_path) = std::env::var_os("ROM_APPLE_SPEECH_HELPER") {
            let candidate = PathBuf::from(env_path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        which::which(APPLE_SPEECH_HELPER_NAME).ok()
    }

    /// Registers an active speech helper cancellation handle tracked solely by this manager.
    #[must_use]
    pub fn register_active_handle(&self) -> (u64, oneshot::Receiver<()>) {
        let id = self.next_handle_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.active_handles.lock().insert(id, tx);
        (id, rx)
    }

    /// Unregisters a previously registered active helper handle once it finishes.
    pub fn unregister_active_handle(&self, id: u64) {
        self.active_handles.lock().remove(&id);
    }

    /// Returns the current audio service restart tracker state.
    #[must_use]
    pub fn audio_service_state(&self) -> AudioServiceState {
        AudioServiceState {
            restart_count: self.restart_count.load(Ordering::SeqCst),
            generation: self.generation.load(Ordering::SeqCst),
            active_handles: self.active_handles.lock().len(),
            last_restarted_at: self.last_restarted_at.read().clone(),
        }
    }

    /// Cleanly cancels all speech helper handles spawned by this manager, clears cached locale
    /// probes, and advances the audio service generation without ever killing processes by pattern.
    pub fn restart_audio_service(&self) -> bool {
        if self
            .restarting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }

        let drained: Vec<oneshot::Sender<()>> = {
            let mut handles = self.active_handles.lock();
            handles.drain().map(|(_, tx)| tx).collect()
        };
        for tx in drained {
            let _ = tx.send(());
        }

        *self.cached_locales.write() = None;
        self.restart_count.fetch_add(1, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.last_restarted_at.write() = Some(Utc::now().to_rfc3339());
        self.restarting.store(false, Ordering::SeqCst);
        true
    }

    async fn run_helper(
        &self,
        helper: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> DesktopAppleSpeechResult {
        let mut command = Command::new(helper);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                tracing::warn!(error = %err, path = %helper.display(), "failed to spawn Apple Speech helper");
                return DesktopAppleSpeechResult::failed();
            }
        };

        let Some(mut stdout_pipe) = child.stdout.take() else {
            let _ = child.kill().await;
            return DesktopAppleSpeechResult::failed();
        };
        let Some(mut stderr_pipe) = child.stderr.take() else {
            let _ = child.kill().await;
            return DesktopAppleSpeechResult::failed();
        };

        let stdout_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stdout_pipe.read_to_end(&mut buf).await;
            buf
        });
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf).await;
            buf
        });

        let (handle_id, cancel_rx) = self.register_active_handle();

        let status_opt = tokio::select! {
            res = child.wait() => Some(res),
            () = tokio::time::sleep(timeout) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                None
            }
            _ = cancel_rx => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                None
            }
        };

        self.unregister_active_handle(handle_id);

        let Some(status_res) = status_opt else {
            stdout_task.abort();
            stderr_task.abort();
            return DesktopAppleSpeechResult::failed();
        };

        let stdout_bytes = stdout_task.await.unwrap_or_default();
        let stderr_bytes = stderr_task.await.unwrap_or_default();

        let Ok(status) = status_res else {
            return DesktopAppleSpeechResult::failed();
        };

        match status.code() {
            Some(0) => match serde_json::from_slice::<HelperJsonOutput>(&stdout_bytes) {
                Ok(parsed) => DesktopAppleSpeechResult::ok(parsed.value),
                Err(err) => {
                    tracing::warn!(error = %err, "Apple Speech helper returned malformed JSON");
                    DesktopAppleSpeechResult::failed()
                }
            },
            Some(2) => DesktopAppleSpeechResult::unsupported_locale(),
            Some(3) => DesktopAppleSpeechResult::unavailable(),
            other => {
                let stderr_text = String::from_utf8_lossy(&stderr_bytes);
                tracing::warn!(
                    exit_code = ?other,
                    stderr = %stderr_text.trim(),
                    "Apple Speech helper exited with error"
                );
                DesktopAppleSpeechResult::failed()
            }
        }
    }

    /// Queries the supported BCP-47 locales for on-device Apple Speech.
    ///
    /// Gracefully returns an empty `Vec` on Windows, Linux, or macOS without the native helper.
    pub async fn supported_locales(&self, resource_dir: Option<&Path>) -> Vec<String> {
        if !self.is_macos() {
            return Vec::new();
        }
        let cached = self.cached_locales.read().clone();
        if let Some(cached) = cached {
            return cached;
        }
        let Some(helper) = self.resolve_helper_path(resource_dir) else {
            *self.cached_locales.write() = Some(Vec::new());
            return Vec::new();
        };

        let result = self
            .run_helper(&helper, &["available"], AVAILABLE_TIMEOUT)
            .await;
        match result {
            DesktopAppleSpeechResult::Ok { value } => {
                let locales: Vec<String> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                *self.cached_locales.write() = Some(locales.clone());
                locales
            }
            DesktopAppleSpeechResult::Err {
                code: AppleSpeechErrorCode::Unavailable,
            } => {
                *self.cached_locales.write() = Some(Vec::new());
                Vec::new()
            }
            DesktopAppleSpeechResult::Err { .. } => Vec::new(),
        }
    }

    /// Prepares the on-device Apple Speech asset for `locale`.
    ///
    /// Gracefully returns `DesktopAppleSpeechResult::unavailable()` on non-macOS hosts or when the
    /// helper binary is absent.
    pub async fn prepare(
        &self,
        locale: &str,
        resource_dir: Option<&Path>,
    ) -> DesktopAppleSpeechResult {
        let Some(valid_locale) = validate_locale(locale) else {
            return DesktopAppleSpeechResult::unsupported_locale();
        };
        if !self.is_macos() {
            return DesktopAppleSpeechResult::unavailable();
        }
        let Some(helper) = self.resolve_helper_path(resource_dir) else {
            return DesktopAppleSpeechResult::unavailable();
        };
        self.run_helper(&helper, &["prepare", &valid_locale], PREPARE_TIMEOUT)
            .await
    }

    /// Transcribes 16 kHz mono Float32 PCM audio via Apple Speech and applies deterministic
    /// transcript cleanup through [`SpeechPostProcessor`].
    pub async fn transcribe(
        &self,
        locale: &str,
        pcm: &[u8],
        resource_dir: Option<&Path>,
    ) -> DesktopAppleSpeechResult {
        let Some(valid_locale) = validate_locale(locale) else {
            return DesktopAppleSpeechResult::unsupported_locale();
        };
        let Ok(wav_bytes) = encode_speech_wav(pcm) else {
            return DesktopAppleSpeechResult::failed();
        };
        if !self.is_macos() {
            return DesktopAppleSpeechResult::unavailable();
        }
        let Some(helper) = self.resolve_helper_path(resource_dir) else {
            return DesktopAppleSpeechResult::unavailable();
        };

        let tmp_dir = self.state_dir.join("speech").join("tmp");
        if fs::create_dir_all(&tmp_dir).is_err() {
            return DesktopAppleSpeechResult::failed();
        }
        let wav_path = tmp_dir.join(format!("recording-{}.wav", Uuid::new_v4()));
        if fs::write(&wav_path, &wav_bytes).is_err() {
            return DesktopAppleSpeechResult::failed();
        }

        let wav_path_str = wav_path.to_string_lossy().into_owned();
        let raw_result = self
            .run_helper(
                &helper,
                &["transcribe", &valid_locale, &wav_path_str],
                TRANSCRIBE_TIMEOUT,
            )
            .await;
        let _ = fs::remove_file(&wav_path);

        match raw_result {
            DesktopAppleSpeechResult::Ok { value } => {
                let cleaned = self.post_process_transcript(&value);
                DesktopAppleSpeechResult::ok(cleaned)
            }
            err => err,
        }
    }
}

static SPEECH_MANAGERS: OnceLock<DashMap<PathBuf, Arc<AppleSpeechManager>>> = OnceLock::new();

/// Resolves or initializes the [`AppleSpeechManager`] scoped to `state.state_dir()`.
#[must_use]
pub fn manager_for_state(state: &DesktopState) -> Arc<AppleSpeechManager> {
    let registry = SPEECH_MANAGERS.get_or_init(DashMap::new);
    let dir = state.state_dir().clone();
    registry
        .entry(dir.clone())
        .or_insert_with(|| Arc::new(AppleSpeechManager::new(dir)))
        .value()
        .clone()
}
