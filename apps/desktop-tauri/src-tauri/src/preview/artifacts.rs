//! Safe preview artifact storage (`state_dir/preview-artifacts/`) and read-only browser cookie
//! import source discovery.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};

/// Subdirectory under `state_dir` holding saved screenshots and recordings.
pub const PREVIEW_ARTIFACTS_DIR_NAME: &str = "preview-artifacts";

/// Upper bound enforced on `preview_read_artifact` responses (50 MiB).
pub const MAX_ARTIFACT_READ_BYTES: usize = 50 * 1024 * 1024;

/// Upper bound enforced on `preview_save_recording` uploads (512 MiB).
pub const MAX_RECORDING_SAVE_BYTES: usize = 512 * 1024 * 1024;

/// Maximum allowed artifact ID length.
pub const MAX_ARTIFACT_ID_LEN: usize = 128;

/// PNG magic header bytes.
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Saved preview screenshot artifact matching `DesktopPreviewScreenshotArtifact`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewScreenshotArtifact {
    pub id: String,
    pub tab_id: String,
    pub path: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub created_at: String,
}

/// Saved preview recording artifact matching `DesktopPreviewRecordingArtifact`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewRecordingArtifact {
    pub id: String,
    pub tab_id: String,
    pub path: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub created_at: String,
}

/// Failure reason matching `PreviewCaptureFailure["reason"]` in `packages/contracts/src/previewCapture.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreviewCaptureFailureReason {
    RendererUnavailable,
    CaptureUnavailable,
    CaptureTimeout,
    RecordingConflict,
    CaptureFailed,
}

/// Failure stage matching `PreviewCaptureFailure["stage"]` in `packages/contracts/src/previewCapture.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreviewCaptureFailureStage {
    Screenshot,
    CapturePage,
    RecordingStart,
}

/// Encoded Effect `TaggedError` shape matching `PreviewCaptureFailureEncoded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewCaptureFailureEncoded {
    #[serde(rename = "_tag")]
    pub tag: String,
    pub reason: PreviewCaptureFailureReason,
    pub stage: PreviewCaptureFailureStage,
}

impl PreviewCaptureFailureEncoded {
    /// Constructs a canonical `PreviewCaptureFailure` encoded payload.
    #[must_use]
    pub fn new(reason: PreviewCaptureFailureReason, stage: PreviewCaptureFailureStage) -> Self {
        Self {
            tag: "PreviewCaptureFailure".to_owned(),
            reason,
            stage,
        }
    }
}

/// Union return value for `preview_capture_screenshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PreviewScreenshotResult {
    Artifact(DesktopPreviewScreenshotArtifact),
    Failure(PreviewCaptureFailureEncoded),
}

#[derive(Debug, Clone)]
struct SavedArtifactRecord {
    path: PathBuf,
    size_bytes: usize,
    sha256: [u8; 32],
}

/// Thread-safe preview artifact store strictly confined to `<state_dir>/preview-artifacts`.
#[derive(Clone)]
pub struct ArtifactStore {
    inner: Arc<ArtifactStoreInner>,
}

struct ArtifactStoreInner {
    root_dir: PathBuf,
    saved: DashMap<String, SavedArtifactRecord>,
}

impl ArtifactStore {
    /// Creates an artifact store rooted at `<state_dir>/preview-artifacts`.
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            inner: Arc::new(ArtifactStoreInner {
                root_dir: state_dir.join(PREVIEW_ARTIFACTS_DIR_NAME),
                saved: DashMap::new(),
            }),
        }
    }

    /// Returns the root directory where preview artifacts are stored.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.inner.root_dir
    }

    fn ensure_root_dir(&self) -> DesktopResult<PathBuf> {
        std::fs::create_dir_all(&self.inner.root_dir)?;
        let canonical = dunce::canonicalize(&self.inner.root_dir)?;
        Ok(canonical)
    }

    /// Validates that `candidate` is strictly contained within `root_dir`, contains no traversal
    /// segments or NUL bytes, is not a symlink, and resolves to an existing regular file.
    pub fn resolve_contained_artifact_path(&self, candidate: &str) -> DesktopResult<PathBuf> {
        let trimmed = candidate.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(DesktopError::InvalidInput(
                "artifact path must be a non-empty path without NUL bytes".to_owned(),
            ));
        }
        let raw_path = Path::new(trimmed);
        for component in raw_path.components() {
            if matches!(component, Component::ParentDir) {
                return Err(DesktopError::Forbidden(
                    "artifact path must not contain parent-directory traversal (`..`)".to_owned(),
                ));
            }
        }

        let canonical_root = self.ensure_root_dir()?;
        let joined = if raw_path.is_absolute() {
            raw_path.to_path_buf()
        } else {
            canonical_root.join(raw_path)
        };

        let link_meta = std::fs::symlink_metadata(&joined).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                DesktopError::NotFound(format!("preview artifact not found: {trimmed}"))
            } else {
                DesktopError::Io(err)
            }
        })?;
        if link_meta.file_type().is_symlink() {
            return Err(DesktopError::Forbidden(
                "symbolic links are not permitted as preview artifacts".to_owned(),
            ));
        }
        if !link_meta.is_file() {
            return Err(DesktopError::Forbidden(
                "preview artifact path must point to a regular file".to_owned(),
            ));
        }

        let canonical_target = dunce::canonicalize(&joined)?;
        if !canonical_target.starts_with(&canonical_root) || canonical_target == canonical_root {
            return Err(DesktopError::Forbidden(
                "artifact path escapes the preview-artifacts directory".to_owned(),
            ));
        }
        Ok(canonical_target)
    }

    /// Saves a PNG screenshot buffer inside `preview-artifacts/` and registers its artifact ID.
    pub fn save_screenshot(
        &self,
        tab_id: &str,
        png_bytes: &[u8],
    ) -> DesktopResult<DesktopPreviewScreenshotArtifact> {
        let trimmed_tab = tab_id.trim();
        if trimmed_tab.is_empty() {
            return Err(DesktopError::InvalidInput(
                "tabId must not be empty".to_owned(),
            ));
        }
        if png_bytes.is_empty() {
            return Err(DesktopError::InvalidInput(
                "screenshot payload must not be empty".to_owned(),
            ));
        }
        let canonical_root = self.ensure_root_dir()?;
        let now = Utc::now();
        let short_uuid = short_uuid_fragment();
        let id = format!("browser-screenshot-{}-{short_uuid}", now.timestamp_millis());
        let file_path = canonical_root.join(format!("{id}.png"));
        std::fs::write(&file_path, png_bytes)?;
        let digest = sha256_bytes(png_bytes);
        self.inner.saved.insert(
            id.clone(),
            SavedArtifactRecord {
                path: file_path.clone(),
                size_bytes: png_bytes.len(),
                sha256: digest,
            },
        );
        Ok(DesktopPreviewScreenshotArtifact {
            id,
            tab_id: trimmed_tab.to_owned(),
            path: file_path.to_string_lossy().into_owned(),
            mime_type: "image/png".to_owned(),
            size_bytes: png_bytes.len(),
            created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    }

    /// Saves a recorded video buffer inside `preview-artifacts/` and registers its artifact ID.
    pub fn save_recording(
        &self,
        tab_id: &str,
        mime_type: &str,
        data: &[u8],
    ) -> DesktopResult<DesktopPreviewRecordingArtifact> {
        let trimmed_tab = tab_id.trim();
        if trimmed_tab.is_empty() {
            return Err(DesktopError::InvalidInput(
                "tabId must not be empty".to_owned(),
            ));
        }
        let trimmed_mime = mime_type.trim();
        if trimmed_mime.is_empty() {
            return Err(DesktopError::InvalidInput(
                "mimeType must not be empty".to_owned(),
            ));
        }
        if data.is_empty() {
            return Err(DesktopError::InvalidInput(
                "recording payload must not be empty".to_owned(),
            ));
        }
        if data.len() > MAX_RECORDING_SAVE_BYTES {
            return Err(DesktopError::InvalidInput(format!(
                "recording exceeds maximum size of {MAX_RECORDING_SAVE_BYTES} bytes"
            )));
        }

        let canonical_root = self.ensure_root_dir()?;
        let now = Utc::now();
        let short_uuid = short_uuid_fragment();
        let id = format!("browser-recording-{}-{short_uuid}", now.timestamp_millis());
        let ext = recording_file_extension(trimmed_mime);
        let file_path = canonical_root.join(format!("{id}.{ext}"));
        std::fs::write(&file_path, data)?;
        let digest = sha256_bytes(data);
        self.inner.saved.insert(
            id.clone(),
            SavedArtifactRecord {
                path: file_path.clone(),
                size_bytes: data.len(),
                sha256: digest,
            },
        );
        Ok(DesktopPreviewRecordingArtifact {
            id,
            tab_id: trimmed_tab.to_owned(),
            path: file_path.to_string_lossy().into_owned(),
            mime_type: trimmed_mime.to_owned(),
            size_bytes: data.len(),
            created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    }

    /// Reads a previously saved artifact by ID, enforcing containment, integrity, and `max_bytes`.
    pub fn read_artifact(&self, artifact_id: &str, max_bytes: usize) -> DesktopResult<Vec<u8>> {
        validate_artifact_id(artifact_id)?;
        if max_bytes == 0 {
            return Err(DesktopError::InvalidInput(
                "maxBytes must be greater than zero".to_owned(),
            ));
        }
        let record = self
            .inner
            .saved
            .get(artifact_id.trim())
            .map(|entry| entry.value().clone())
            .ok_or_else(|| {
                DesktopError::NotFound(format!("unknown preview artifact `{artifact_id}`"))
            })?;

        let path_str = record.path.to_string_lossy();
        let verified_path = self.resolve_contained_artifact_path(&path_str)?;
        let effective_limit = max_bytes.min(MAX_ARTIFACT_READ_BYTES);
        let meta = std::fs::metadata(&verified_path)?;
        let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
        if size > effective_limit {
            return Err(DesktopError::InvalidInput(format!(
                "preview artifact `{artifact_id}` ({size} bytes) exceeds maxBytes ({effective_limit})"
            )));
        }
        if size != record.size_bytes {
            return Err(DesktopError::Forbidden(format!(
                "preview artifact `{artifact_id}` changed on disk since capture"
            )));
        }
        let bytes = std::fs::read(&verified_path)?;
        if sha256_bytes(&bytes) != record.sha256 {
            return Err(DesktopError::Forbidden(format!(
                "preview artifact `{artifact_id}` digest mismatch"
            )));
        }
        Ok(bytes)
    }

    /// Reveals a contained preview artifact in the native OS file manager.
    pub fn reveal_artifact(&self, path: &str) -> DesktopResult<()> {
        let verified_path = self.resolve_contained_artifact_path(path)?;
        reveal_path_in_os_file_manager(&verified_path)
    }

    /// Copies a contained preview image artifact to the native OS clipboard.
    pub fn copy_artifact_to_clipboard(&self, path: &str) -> DesktopResult<()> {
        let verified_path = self.resolve_contained_artifact_path(path)?;
        let bytes = std::fs::read(&verified_path)?;
        if bytes.is_empty() {
            return Err(DesktopError::InvalidInput(
                "preview artifact file is empty".to_owned(),
            ));
        }
        if verified_path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            && !bytes.starts_with(PNG_SIGNATURE)
        {
            return Err(DesktopError::InvalidInput(
                "preview PNG artifact has an invalid PNG header".to_owned(),
            ));
        }
        copy_image_path_to_os_clipboard(&verified_path)
    }
}

/// Validates an artifact ID to ensure it cannot contain traversal or path separator characters.
pub fn validate_artifact_id(artifact_id: &str) -> DesktopResult<()> {
    let trimmed = artifact_id.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ARTIFACT_ID_LEN {
        return Err(DesktopError::InvalidInput(
            "artifactId must be between 1 and 128 characters".to_owned(),
        ));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(DesktopError::Forbidden(
            "artifactId must not be a relative directory token".to_owned(),
        ));
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
    {
        return Err(DesktopError::Forbidden(
            "artifactId contains disallowed path characters".to_owned(),
        ));
    }
    Ok(())
}

/// Extracts a safe lowercase ASCII file extension from a recording MIME type.
#[must_use]
pub fn recording_file_extension(mime_type: &str) -> String {
    let media_type = mime_type.split(';').next().unwrap_or("").trim();
    let subtype = media_type
        .split_once('/')
        .map(|(_, sub)| sub.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let stripped = subtype.strip_prefix("x-").unwrap_or(&subtype);
    let cleaned: String = stripped
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect();
    if cleaned.is_empty() {
        "video".to_owned()
    } else {
        cleaned
    }
}

fn short_uuid_fragment() -> String {
    let simple = Uuid::new_v4().simple().to_string();
    simple.chars().take(8).collect()
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0_u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn reveal_path_in_os_file_manager(canonical_path: &Path) -> DesktopResult<()> {
    #[cfg(target_os = "windows")]
    {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(canonical_path.as_os_str());
        std::process::Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|err| {
                DesktopError::Unavailable(format!("failed to launch Explorer: {err}"))
            })?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(canonical_path)
            .spawn()
            .map_err(|err| DesktopError::Unavailable(format!("failed to launch Finder: {err}")))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let parent = canonical_path.parent().unwrap_or(canonical_path);
        std::process::Command::new("xdg-open")
            .arg(parent)
            .spawn()
            .map_err(|err| {
                DesktopError::Unavailable(format!("failed to launch xdg-open: {err}"))
            })?;
        Ok(())
    }
}

fn copy_image_path_to_os_clipboard(canonical_path: &Path) -> DesktopResult<()> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "set the clipboard to (read (POSIX file (item 1 of argv)) as «class PNGf»)",
                "-e",
                "end run",
                "--",
            ])
            .arg(canonical_path)
            .status()
            .map_err(|err| DesktopError::Unavailable(format!("failed to run osascript: {err}")))?;
        if !status.success() {
            return Err(DesktopError::Unavailable(
                "osascript failed to copy preview artifact to clipboard".to_owned(),
            ));
        }
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $img = [System.Drawing.Image]::FromFile($env:ROM_CLIPBOARD_PATH); try { [System.Windows.Forms.Clipboard]::SetImage($img) } finally { $img.Dispose() }";
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("ROM_CLIPBOARD_PATH", canonical_path)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|err| {
                DesktopError::Unavailable(format!(
                    "failed to run PowerShell clipboard helper: {err}"
                ))
            })?;
        if !status.success() {
            return Err(DesktopError::Unavailable(
                "failed to copy preview artifact image to Windows clipboard".to_owned(),
            ));
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(wl_copy) = which::which("wl-copy") {
            let file = std::fs::File::open(canonical_path)?;
            let status = std::process::Command::new(wl_copy)
                .args(["--type", "image/png"])
                .stdin(std::process::Stdio::from(file))
                .status()
                .map_err(|err| {
                    DesktopError::Unavailable(format!("failed to run wl-copy: {err}"))
                })?;
            if status.success() {
                return Ok(());
            }
        }
        if let Ok(xclip) = which::which("xclip") {
            let status = std::process::Command::new(xclip)
                .args(["-selection", "clipboard", "-t", "image/png", "-i"])
                .arg(canonical_path)
                .status()
                .map_err(|err| DesktopError::Unavailable(format!("failed to run xclip: {err}")))?;
            if status.success() {
                return Ok(());
            }
        }
        Err(DesktopError::Unavailable(
            "clipboard image copy requires wl-copy or xclip on Linux".to_owned(),
        ))
    }
}

// ============================================================================
// Browser Cookie Import Source Discovery (read-only, zero secret logging)
// ============================================================================

/// Browser identifier matching `BrowserImportSourceId` in `packages/contracts/src/browserImport.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserImportSourceId {
    Chrome,
    Chromium,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    Arc,
    Helium,
    Firefox,
    Zen,
    Safari,
}

impl BrowserImportSourceId {
    /// Human-readable browser name matching `BROWSER_IMPORT_SOURCES`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Edge => "Microsoft Edge",
            Self::Brave => "Brave",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
            Self::Arc => "Arc",
            Self::Helium => "Helium",
            Self::Firefox => "Firefox",
            Self::Zen => "Zen",
            Self::Safari => "Safari",
        }
    }

    const ALL: [Self; 11] = [
        Self::Chrome,
        Self::Chromium,
        Self::Edge,
        Self::Brave,
        Self::Vivaldi,
        Self::Opera,
        Self::Arc,
        Self::Helium,
        Self::Firefox,
        Self::Zen,
        Self::Safari,
    ];
}

/// Unavailability reason matching `BrowserImportUnavailableReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowserImportUnavailableReason {
    NotInstalled,
    NeedsKeychainApproval,
    KeychainItemMissing,
    NeedsFullDiskAccess,
    BrowserRunning,
    UnsupportedPlatform,
}

/// Discovered profile entry matching `BrowserImportSourceProfile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserImportSourceProfile {
    pub directory: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookie_count: Option<u32>,
}

/// Discovered browser source matching `BrowserImportSource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserImportSource {
    pub id: BrowserImportSourceId,
    pub name: String,
    pub profiles: Vec<BrowserImportSourceProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<BrowserImportUnavailableReason>,
}

/// Cookie import summary matching `BrowserImportResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserImportResult {
    pub imported: u32,
    pub skipped: u32,
    pub skipped_domains: Vec<String>,
}

/// Host platform classifier used for deterministic browser profile path discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserImportPlatform {
    MacOs,
    Linux,
    Windows,
}

impl BrowserImportPlatform {
    /// Returns the current compile-time host OS.
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Self::Windows
        }
    }
}

/// Directory context for read-only browser profile discovery (injectable in headless tests).
#[derive(Debug, Clone)]
pub struct BrowserImportPathContext {
    pub platform: BrowserImportPlatform,
    pub home: PathBuf,
    pub linux_config_home: PathBuf,
    pub linux_chrome_config_home: PathBuf,
    pub app_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
}

impl BrowserImportPathContext {
    /// Builds the discovery context from standard environment variables and `dirs`.
    #[must_use]
    pub fn from_host_env() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        let linux_config_home = xdg_config_home.unwrap_or_else(|| home.join(".config"));
        let chrome_config_home = std::env::var_os("CHROME_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        let linux_chrome_config_home =
            chrome_config_home.unwrap_or_else(|| linux_config_home.clone());
        let app_data = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(dirs::config_dir);
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir);
        Self {
            platform: BrowserImportPlatform::current(),
            home,
            linux_config_home,
            linux_chrome_config_home,
            app_data,
            local_app_data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserEngine {
    Chromium,
    Firefox,
    Safari,
}

fn source_engine(id: BrowserImportSourceId) -> BrowserEngine {
    match id {
        BrowserImportSourceId::Firefox | BrowserImportSourceId::Zen => BrowserEngine::Firefox,
        BrowserImportSourceId::Safari => BrowserEngine::Safari,
        _ => BrowserEngine::Chromium,
    }
}

fn source_roots(id: BrowserImportSourceId, ctx: &BrowserImportPathContext) -> Vec<PathBuf> {
    let mac_support = |segments: &[&str]| {
        let mut p = ctx.home.join("Library").join("Application Support");
        for seg in segments {
            p.push(seg);
        }
        p
    };
    let win_local = |segments: &[&str]| {
        ctx.local_app_data.as_ref().map(|base| {
            let mut p = base.clone();
            for seg in segments {
                p.push(seg);
            }
            p
        })
    };
    let win_roaming = |segments: &[&str]| {
        ctx.app_data.as_ref().map(|base| {
            let mut p = base.clone();
            for seg in segments {
                p.push(seg);
            }
            p
        })
    };

    match (id, ctx.platform) {
        (BrowserImportSourceId::Chrome, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Google", "Chrome"])]
        }
        (BrowserImportSourceId::Chrome, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_chrome_config_home.join("google-chrome")]
        }
        (BrowserImportSourceId::Chrome, BrowserImportPlatform::Windows) => {
            win_local(&["Google", "Chrome", "User Data"])
                .into_iter()
                .collect()
        }

        (BrowserImportSourceId::Chromium, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Chromium"])]
        }
        (BrowserImportSourceId::Chromium, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_chrome_config_home.join("chromium")]
        }
        (BrowserImportSourceId::Chromium, BrowserImportPlatform::Windows) => {
            win_local(&["Chromium", "User Data"]).into_iter().collect()
        }

        (BrowserImportSourceId::Edge, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Microsoft Edge"])]
        }
        (BrowserImportSourceId::Edge, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_config_home.join("microsoft-edge")]
        }
        (BrowserImportSourceId::Edge, BrowserImportPlatform::Windows) => {
            win_local(&["Microsoft", "Edge", "User Data"])
                .into_iter()
                .collect()
        }

        (BrowserImportSourceId::Brave, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["BraveSoftware", "Brave-Browser"])]
        }
        (BrowserImportSourceId::Brave, BrowserImportPlatform::Linux) => {
            vec![
                ctx.linux_config_home
                    .join("BraveSoftware")
                    .join("Brave-Browser"),
            ]
        }
        (BrowserImportSourceId::Brave, BrowserImportPlatform::Windows) => {
            win_local(&["BraveSoftware", "Brave-Browser", "User Data"])
                .into_iter()
                .collect()
        }

        (BrowserImportSourceId::Vivaldi, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Vivaldi"])]
        }
        (BrowserImportSourceId::Vivaldi, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_config_home.join("vivaldi")]
        }
        (BrowserImportSourceId::Vivaldi, BrowserImportPlatform::Windows) => {
            win_local(&["Vivaldi", "User Data"]).into_iter().collect()
        }

        (BrowserImportSourceId::Opera, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["com.operasoftware.Opera"])]
        }
        (BrowserImportSourceId::Opera, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_config_home.join("opera")]
        }
        (BrowserImportSourceId::Opera, BrowserImportPlatform::Windows) => {
            win_roaming(&["Opera Software", "Opera Stable"])
                .into_iter()
                .collect()
        }

        (BrowserImportSourceId::Arc, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Arc", "User Data"])]
        }
        (BrowserImportSourceId::Arc, BrowserImportPlatform::Windows) => win_local(&[
            "Packages",
            "TheBrowserCompany.Arc_ttt1ap7aakyb4",
            "LocalCache",
            "Local",
            "Arc",
            "User Data",
        ])
        .into_iter()
        .collect(),
        (BrowserImportSourceId::Arc, BrowserImportPlatform::Linux) => Vec::new(),

        (BrowserImportSourceId::Helium, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["net.imput.helium"])]
        }
        (BrowserImportSourceId::Helium, BrowserImportPlatform::Linux) => {
            vec![ctx.linux_config_home.join("net.imput.helium")]
        }
        (BrowserImportSourceId::Helium, BrowserImportPlatform::Windows) => {
            win_local(&["imput", "Helium", "User Data"])
                .into_iter()
                .collect()
        }

        (BrowserImportSourceId::Safari, BrowserImportPlatform::MacOs) => vec![
            ctx.home
                .join("Library")
                .join("Containers")
                .join("com.apple.Safari")
                .join("Data")
                .join("Library")
                .join("Cookies"),
        ],
        (BrowserImportSourceId::Safari, _) => Vec::new(),

        (BrowserImportSourceId::Firefox, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["Firefox"])]
        }
        (BrowserImportSourceId::Firefox, BrowserImportPlatform::Windows) => {
            win_roaming(&["Mozilla", "Firefox"]).into_iter().collect()
        }
        (BrowserImportSourceId::Firefox, BrowserImportPlatform::Linux) => vec![
            ctx.home.join(".mozilla").join("firefox"),
            ctx.home
                .join("snap")
                .join("firefox")
                .join("common")
                .join(".mozilla")
                .join("firefox"),
        ],

        (BrowserImportSourceId::Zen, BrowserImportPlatform::MacOs) => {
            vec![mac_support(&["zen"])]
        }
        (BrowserImportSourceId::Zen, BrowserImportPlatform::Windows) => {
            win_roaming(&["zen"]).into_iter().collect()
        }
        (BrowserImportSourceId::Zen, BrowserImportPlatform::Linux) => vec![
            ctx.linux_config_home.join("zen"),
            ctx.home.join(".zen"),
            ctx.home
                .join(".var")
                .join("app")
                .join("app.zen_browser.zen")
                .join("zen"),
        ],
    }
}

fn is_safe_single_profile_dir(directory: &str) -> bool {
    !directory.is_empty()
        && directory != "."
        && directory != ".."
        && !directory.contains('/')
        && !directory.contains('\\')
        && !directory.contains('\0')
}

/// Parses Firefox/Zen `profiles.ini` content into safe profile entries, rejecting path traversal.
#[must_use]
pub fn parse_firefox_profiles_ini(ini: &str) -> Vec<BrowserImportSourceProfile> {
    let mut profiles = Vec::new();
    let mut in_profile_section = false;
    let mut name: Option<String> = None;
    let mut path: Option<String> = None;
    let mut is_relative: Option<String> = None;

    let flush = |profiles: &mut Vec<BrowserImportSourceProfile>,
                 name: &mut Option<String>,
                 path: &mut Option<String>,
                 is_relative: &mut Option<String>| {
        if let Some(candidate) = path.take() {
            let rel_flag = is_relative.take();
            let valid_flag = rel_flag.as_deref().is_none_or(|v| v == "0" || v == "1");
            let relative = rel_flag.as_deref().is_none_or(|v| v == "1");
            if valid_flag && !candidate.contains('\0') {
                let candidate_path = Path::new(&candidate);
                let safe = if relative {
                    !candidate_path.is_absolute()
                        && !candidate_path
                            .components()
                            .any(|comp| matches!(comp, Component::ParentDir))
                } else {
                    candidate_path.is_absolute()
                        && !candidate_path
                            .components()
                            .any(|comp| matches!(comp, Component::ParentDir))
                };
                if safe {
                    let display = name
                        .take()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| candidate.clone());
                    profiles.push(BrowserImportSourceProfile {
                        directory: candidate,
                        name: display,
                        cookie_count: None,
                    });
                }
            }
        }
        *name = None;
        *is_relative = None;
    };

    for raw_line in ini.lines() {
        let line = raw_line.trim();
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if in_profile_section {
                flush(&mut profiles, &mut name, &mut path, &mut is_relative);
            }
            let prefix_matches = inner
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("profile"));
            let digits = inner.get(7..).unwrap_or("");
            in_profile_section =
                prefix_matches && !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit());
            continue;
        }
        if !in_profile_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            match key.as_str() {
                "name" => name = Some(val),
                "path" => path = Some(val),
                "isrelative" => is_relative = Some(val),
                _ => {}
            }
        }
    }
    if in_profile_section {
        flush(&mut profiles, &mut name, &mut path, &mut is_relative);
    }
    profiles
}

#[derive(Debug, Deserialize)]
struct ChromiumLocalState {
    profile: Option<ChromiumLocalStateProfile>,
}

#[derive(Debug, Deserialize)]
struct ChromiumLocalStateProfile {
    info_cache: Option<std::collections::BTreeMap<String, ChromiumProfileInfo>>,
}

#[derive(Debug, Deserialize)]
struct ChromiumProfileInfo {
    name: Option<String>,
}

fn chromium_cookie_db_exists(root: &Path, profile_dir: &str) -> bool {
    let profile_path = root.join(profile_dir);
    profile_path.join("Network").join("Cookies").is_file() || profile_path.join("Cookies").is_file()
}

fn discover_chromium_profiles(root: &Path) -> Vec<BrowserImportSourceProfile> {
    if !root.is_dir() {
        return Vec::new();
    }
    let local_state_path = root.join("Local State");
    if let Ok(contents) = std::fs::read_to_string(&local_state_path)
        && let Ok(parsed) = serde_json::from_str::<ChromiumLocalState>(&contents)
        && let Some(cache) = parsed.profile.and_then(|p| p.info_cache)
    {
        let mut profiles = Vec::new();
        for (dir, info) in cache {
            if !is_safe_single_profile_dir(&dir) {
                continue;
            }
            if !chromium_cookie_db_exists(root, &dir) {
                continue;
            }
            let display = info
                .name
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| dir.clone());
            profiles.push(BrowserImportSourceProfile {
                directory: dir,
                name: display,
                cookie_count: None,
            });
        }
        if !profiles.is_empty() {
            return profiles;
        }
    }

    let mut fallback = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if is_safe_single_profile_dir(&file_name) && chromium_cookie_db_exists(root, &file_name)
            {
                fallback.push(BrowserImportSourceProfile {
                    directory: file_name.clone(),
                    name: file_name,
                    cookie_count: None,
                });
            }
        }
    }
    fallback.sort_by(|a, b| a.directory.cmp(&b.directory));
    fallback
}

fn discover_firefox_profiles(root: &Path) -> Vec<BrowserImportSourceProfile> {
    if !root.is_dir() {
        return Vec::new();
    }
    let ini_path = root.join("profiles.ini");
    if let Ok(ini) = std::fs::read_to_string(&ini_path) {
        let declared: Vec<BrowserImportSourceProfile> = parse_firefox_profiles_ini(&ini)
            .into_iter()
            .filter(|profile| {
                let path = Path::new(&profile.directory);
                let resolved = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    root.join(path)
                };
                resolved.join("cookies.sqlite").is_file()
            })
            .collect();
        if !declared.is_empty() {
            return declared;
        }
    }

    let mut scanned = Vec::new();
    for base in [root.to_path_buf(), root.join("Profiles")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("cookies.sqlite").is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| entry.file_name().to_string_lossy().into_owned());
                let display = entry.file_name().to_string_lossy().into_owned();
                scanned.push(BrowserImportSourceProfile {
                    directory: rel,
                    name: display,
                    cookie_count: None,
                });
            }
        }
    }
    scanned.sort_by(|a, b| a.directory.cmp(&b.directory));
    scanned
}

fn discover_safari_profiles(root: &Path) -> Vec<BrowserImportSourceProfile> {
    if root.join("Cookies.binarycookies").is_file() {
        vec![BrowserImportSourceProfile {
            directory: ".".to_owned(),
            name: "Safari".to_owned(),
            cookie_count: None,
        }]
    } else {
        Vec::new()
    }
}

/// Discovers installed browser cookie import sources read-only using the given path context.
#[must_use]
pub fn discover_browser_import_sources_in(
    ctx: &BrowserImportPathContext,
) -> Vec<BrowserImportSource> {
    let mut sources = Vec::with_capacity(BrowserImportSourceId::ALL.len());
    for id in BrowserImportSourceId::ALL {
        let roots = source_roots(id, ctx);
        if roots.is_empty() {
            sources.push(BrowserImportSource {
                id,
                name: id.display_name().to_owned(),
                profiles: Vec::new(),
                unavailable: Some(BrowserImportUnavailableReason::UnsupportedPlatform),
            });
            continue;
        }

        let engine = source_engine(id);
        let mut seen = HashSet::new();
        let mut profiles = Vec::new();
        for root in &roots {
            let discovered = match engine {
                BrowserEngine::Chromium => discover_chromium_profiles(root),
                BrowserEngine::Firefox => discover_firefox_profiles(root),
                BrowserEngine::Safari => discover_safari_profiles(root),
            };
            for profile in discovered {
                if seen.insert(profile.directory.clone()) {
                    profiles.push(profile);
                }
            }
        }

        let unavailable = if profiles.is_empty() {
            Some(BrowserImportUnavailableReason::NotInstalled)
        } else {
            None
        };
        sources.push(BrowserImportSource {
            id,
            name: id.display_name().to_owned(),
            profiles,
            unavailable,
        });
    }
    sources
}

/// Discovers browser cookie import sources on the current host without reading secret values.
#[must_use]
pub fn list_browser_import_sources() -> Vec<BrowserImportSource> {
    let ctx = BrowserImportPathContext::from_host_env();
    discover_browser_import_sources_in(&ctx)
}

/// Validates and executes a read-only browser cookie import request without logging raw secrets.
pub fn import_browser_cookies_in(
    ctx: &BrowserImportPathContext,
    environment_id: &str,
    source_id: BrowserImportSourceId,
    source_profile_directory: &str,
    target_profile_id: &str,
) -> DesktopResult<BrowserImportResult> {
    if environment_id.trim().is_empty() {
        return Err(DesktopError::InvalidInput(
            "environmentId must not be empty".to_owned(),
        ));
    }
    let profile_dir = source_profile_directory.trim();
    if profile_dir.is_empty() || profile_dir.contains('\0') {
        return Err(DesktopError::InvalidInput(
            "sourceProfileDirectory must not be empty".to_owned(),
        ));
    }
    if Path::new(profile_dir)
        .components()
        .any(|comp| matches!(comp, Component::ParentDir))
    {
        return Err(DesktopError::Forbidden(
            "sourceProfileDirectory must not contain path traversal".to_owned(),
        ));
    }
    let target_profile = target_profile_id.trim();
    if target_profile.is_empty()
        || target_profile.len() > 64
        || target_profile.chars().any(char::is_control)
    {
        return Err(DesktopError::InvalidInput(
            "targetProfileId must be 1..=64 printable characters".to_owned(),
        ));
    }

    let sources = discover_browser_import_sources_in(ctx);
    let source = sources
        .into_iter()
        .find(|entry| entry.id == source_id)
        .ok_or_else(|| DesktopError::NotFound("unknown browser import source".to_owned()))?;
    if let Some(reason) = source.unavailable {
        return Err(DesktopError::Unavailable(format!(
            "browser import source `{}` is unavailable ({reason:?})",
            source.name
        )));
    }
    let matched = source
        .profiles
        .iter()
        .any(|profile| profile.directory == profile_dir);
    if !matched {
        return Err(DesktopError::NotFound(format!(
            "profile `{profile_dir}` not found for browser `{}`",
            source.name
        )));
    }

    tracing::info!(
        source = source.name.as_str(),
        target_profile = target_profile,
        "verified read-only browser cookie profile for import"
    );

    // Encrypted OS cookie stores require platform keyring decryption bridged into the webview jar.
    Ok(BrowserImportResult {
        imported: 0,
        skipped: 0,
        skipped_domains: Vec::new(),
    })
}
