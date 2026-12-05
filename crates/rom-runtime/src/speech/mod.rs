//! Local speech post-processing, local model store, and platform capability detection.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{RuntimeError, RuntimeResult};

/// Default standalone English filler words stripped when [`SpeechPostProcessConfig::strip_filler_words`]
/// is enabled.
pub const DEFAULT_FILLER_WORDS: &[&str] = &[
    "um", "uh", "uhh", "umm", "uhm", "er", "erm", "ah", "hmm", "hm", "mmm",
];

const MODELS_INDEX_FILENAME: &str = "models.json";

fn default_true() -> bool {
    true
}

/// Whole-word case-insensitive replacement applied during speech transcript post-processing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomWordReplacement {
    /// Phrase or word to match (case-insensitive, whole-word boundaries).
    pub from: String,
    /// Preferred replacement spelling.
    pub to: String,
}

/// Configuration for deterministic local transcript cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechPostProcessConfig {
    /// Whether to remove standalone filler words (`um`, `uh`, `er`, `hmm`, etc.).
    #[serde(default = "default_true")]
    pub strip_filler_words: bool,
    /// Whole-word case-insensitive term replacements.
    #[serde(default)]
    pub custom_words: Vec<CustomWordReplacement>,
    /// Additional user-configured filler words to strip alongside [`DEFAULT_FILLER_WORDS`].
    #[serde(default)]
    pub extra_fillers: Vec<String>,
}

impl Default for SpeechPostProcessConfig {
    fn default() -> Self {
        Self {
            strip_filler_words: true,
            custom_words: Vec::new(),
            extra_fillers: Vec::new(),
        }
    }
}

/// Compiled transcript post-processor applying filler stripping, whole-word custom replacements,
/// and whitespace/punctuation normalization.
#[derive(Debug, Clone)]
pub struct SpeechPostProcessor {
    filler_regex: Option<Regex>,
    custom_regex: Option<Regex>,
    custom_lookup: HashMap<String, String>,
}

impl SpeechPostProcessor {
    /// Compiles a post-processor from `config`.
    #[must_use]
    pub fn new(config: SpeechPostProcessConfig) -> Self {
        let filler_regex = if config.strip_filler_words {
            compile_word_list_regex(
                DEFAULT_FILLER_WORDS
                    .iter()
                    .copied()
                    .chain(config.extra_fillers.iter().map(String::as_str)),
            )
        } else {
            None
        };

        let mut custom_lookup = HashMap::new();
        for entry in config.custom_words {
            let trimmed = entry.from.trim();
            if trimmed.is_empty() {
                continue;
            }
            custom_lookup.insert(trimmed.to_lowercase(), entry.to);
        }
        let custom_regex = compile_word_list_regex(custom_lookup.keys().map(String::as_str));

        Self {
            filler_regex,
            custom_regex,
            custom_lookup,
        }
    }

    /// Cleans a speech transcript according to the configured rules.
    #[must_use]
    pub fn process(&self, transcript: &str) -> String {
        if transcript.trim().is_empty() {
            return String::new();
        }

        let after_fillers = match self.filler_regex {
            Some(ref regex) => strip_fillers(transcript, regex),
            None => transcript.to_owned(),
        };

        let after_custom = match self.custom_regex {
            Some(ref regex) => apply_custom_words(&after_fillers, regex, &self.custom_lookup),
            None => after_fillers,
        };

        normalize_transcript_spacing(&after_custom)
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn compile_word_list_regex<'a>(words: impl IntoIterator<Item = &'a str>) -> Option<Regex> {
    let mut unique: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in words {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if seen.insert(lower.clone()) {
            unique.push(lower);
        }
    }
    if unique.is_empty() {
        return None;
    }
    // Sort longest first so multi-word terms and longer variants (`uhh`) win over shorter ones (`uh`).
    unique.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    let escaped: Vec<String> = unique.iter().map(|word| regex::escape(word)).collect();
    Regex::new(&format!("(?i)(?:{})", escaped.join("|"))).ok()
}

fn strip_fillers(text: &str, regex: &Regex) -> String {
    let mut out = String::with_capacity(text.len());
    let mut emit_cursor = 0;
    let mut search_pos = 0;

    while let Some(mat) = regex.find_at(text, search_pos) {
        let prev_is_word = text[..mat.start()]
            .chars()
            .next_back()
            .is_some_and(is_word_char);
        let next_is_word = text[mat.end()..].chars().next().is_some_and(is_word_char);

        if !prev_is_word && !next_is_word {
            out.push_str(&text[emit_cursor..mat.start()]);

            let trailing = &text[mat.end()..];
            let mut consume_end = mat.end();
            if trailing.starts_with(',') {
                consume_end += 1;
            } else if trailing.starts_with('.') && !trailing.starts_with("..") {
                let prev_non_ws = out.chars().rev().find(|ch| !ch.is_whitespace());
                let starts_clause =
                    prev_non_ws.is_none_or(|ch| matches!(ch, '.' | '!' | '?' | '\n'));
                if starts_clause {
                    consume_end += 1;
                }
            }

            emit_cursor = consume_end;
            search_pos = consume_end;
        } else {
            let step = text[mat.start()..].chars().next().map_or(1, char::len_utf8);
            search_pos = mat.start() + step;
        }
    }

    out.push_str(&text[emit_cursor..]);
    out
}

fn apply_custom_words(text: &str, regex: &Regex, lookup: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut emit_cursor = 0;
    let mut search_pos = 0;

    while let Some(mat) = regex.find_at(text, search_pos) {
        let prev_is_word = text[..mat.start()]
            .chars()
            .next_back()
            .is_some_and(is_word_char);
        let next_is_word = text[mat.end()..].chars().next().is_some_and(is_word_char);

        if !prev_is_word && !next_is_word {
            out.push_str(&text[emit_cursor..mat.start()]);
            let key = mat.as_str().to_lowercase();
            let replacement = lookup.get(&key).map_or(mat.as_str(), String::as_str);
            out.push_str(replacement);
            emit_cursor = mat.end();
            search_pos = mat.end();
        } else {
            let step = text[mat.start()..].chars().next().map_or(1, char::len_utf8);
            search_pos = mat.start() + step;
        }
    }

    out.push_str(&text[emit_cursor..]);
    out
}

fn normalize_transcript_spacing(input: &str) -> String {
    let lines: Vec<String> = input
        .split('\n')
        .map(|line| normalize_line(line.trim_end_matches('\r')))
        .collect();
    lines.join("\n").trim().to_owned()
}

fn normalize_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with([' ', '(', '[']) {
                out.push(' ');
            }
            continue;
        }

        if matches!(ch, ',' | '.' | '!' | '?' | ';' | ':' | ')' | ']') {
            while out.ends_with(' ') {
                out.pop();
            }
        }

        if matches!(ch, '.' | '!' | '?') {
            while out.ends_with(',') {
                out.pop();
                while out.ends_with(' ') {
                    out.pop();
                }
            }
        }

        if ch == ',' && (out.is_empty() || out.ends_with(',')) {
            continue;
        }

        out.push(ch);
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Metadata describing one locally managed speech model (zero remote phone-home URLs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechModelDescriptor {
    /// Stable model identifier (e.g. `"whisper-base-en"`).
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Local file name stored directly inside [`SpeechModelStore::models_dir`].
    pub filename: String,
    /// Expected file size in bytes (`0` if inferred at install time).
    pub size_bytes: u64,
    /// Expected lowercase SHA-256 hex digest (computed on install if empty).
    pub sha256: String,
    /// Supported BCP-47 language codes.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Whether this model supports streaming transcription.
    #[serde(default)]
    pub supports_streaming: bool,
}

/// Verification record for an installed local speech model file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledSpeechModel {
    /// Model metadata entry.
    pub descriptor: SpeechModelDescriptor,
    /// Resolved path to the local model file.
    pub path: PathBuf,
    /// Measured size of the local file in bytes.
    pub actual_size_bytes: u64,
    /// Whether the file's SHA-256 digest matches [`SpeechModelDescriptor::sha256`].
    pub sha256_verified: bool,
}

/// Manages local speech model files and metadata inside an explicit directory with zero outbound
/// network access.
#[derive(Debug, Clone)]
pub struct SpeechModelStore {
    models_dir: PathBuf,
}

impl SpeechModelStore {
    /// Creates a store rooted at `models_dir`.
    #[must_use]
    pub fn new(models_dir: impl Into<PathBuf>) -> Self {
        Self {
            models_dir: models_dir.into(),
        }
    }

    /// Returns the explicit root directory storing local model files and `models.json`.
    #[must_use]
    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// Resolves and validates the local filesystem path for `descriptor`.
    pub fn model_path(&self, descriptor: &SpeechModelDescriptor) -> RuntimeResult<PathBuf> {
        let filename = validate_model_filename(&descriptor.filename)?;
        Ok(self.models_dir.join(filename))
    }

    /// Registers or updates model metadata in `models.json` without writing model weight bytes.
    pub fn register_model(&self, descriptor: SpeechModelDescriptor) -> RuntimeResult<()> {
        validate_model_descriptor(&descriptor)?;
        let mut index = self.load_index()?;
        index.insert(descriptor.id.clone(), descriptor);
        self.save_index(&index)
    }

    /// Writes local model weight bytes atomically, validates size and SHA-256 digest, and records
    /// metadata in `models.json`.
    pub fn install_model_bytes(
        &self,
        mut descriptor: SpeechModelDescriptor,
        bytes: &[u8],
    ) -> RuntimeResult<InstalledSpeechModel> {
        validate_model_descriptor(&descriptor)?;
        let actual_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if descriptor.size_bytes > 0 && descriptor.size_bytes != actual_size {
            return Err(RuntimeError::InvalidInput(format!(
                "speech model '{}' size mismatch: expected {} bytes, got {} bytes",
                descriptor.id, descriptor.size_bytes, actual_size
            )));
        }

        let actual_sha256 = hex::encode(Sha256::digest(bytes));
        if !descriptor.sha256.is_empty() && !descriptor.sha256.eq_ignore_ascii_case(&actual_sha256)
        {
            return Err(RuntimeError::InvalidInput(format!(
                "speech model '{}' sha256 mismatch: expected {}, got {}",
                descriptor.id, descriptor.sha256, actual_sha256
            )));
        }

        if descriptor.size_bytes == 0 {
            descriptor.size_bytes = actual_size;
        }
        if descriptor.sha256.is_empty() {
            descriptor.sha256 = actual_sha256;
        } else {
            descriptor.sha256 = descriptor.sha256.to_lowercase();
        }

        let target_path = self.model_path(&descriptor)?;
        write_bytes_atomic(&self.models_dir, &descriptor.filename, bytes)?;

        let mut index = self.load_index()?;
        index.insert(descriptor.id.clone(), descriptor.clone());
        self.save_index(&index)?;

        Ok(InstalledSpeechModel {
            descriptor,
            path: target_path,
            actual_size_bytes: actual_size,
            sha256_verified: true,
        })
    }

    /// Lists all registered model descriptors sorted by id.
    pub fn list_models(&self) -> RuntimeResult<Vec<SpeechModelDescriptor>> {
        let index = self.load_index()?;
        Ok(index.into_values().collect())
    }

    /// Fetches metadata for one registered model by id.
    pub fn get_model(&self, model_id: &str) -> RuntimeResult<Option<SpeechModelDescriptor>> {
        let index = self.load_index()?;
        Ok(index.get(model_id).cloned())
    }

    /// Performs a fast presence and size check without hashing the file.
    pub fn is_installed(&self, model_id: &str) -> RuntimeResult<bool> {
        let Some(descriptor) = self.get_model(model_id)? else {
            return Ok(false);
        };
        let path = self.model_path(&descriptor)?;
        let Ok(metadata) = fs::metadata(&path) else {
            return Ok(false);
        };
        if !metadata.is_file() {
            return Ok(false);
        }
        Ok(descriptor.size_bytes == 0 || metadata.len() == descriptor.size_bytes)
    }

    /// Reads the installed model file from disk and verifies its size and SHA-256 digest.
    pub fn verify_installed(&self, model_id: &str) -> RuntimeResult<Option<InstalledSpeechModel>> {
        let Some(descriptor) = self.get_model(model_id)? else {
            return Ok(None);
        };
        let path = self.model_path(&descriptor)?;
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(&path)?;
        let actual_size_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let actual_sha256 = hex::encode(Sha256::digest(&bytes));
        let size_matches = descriptor.size_bytes == 0 || actual_size_bytes == descriptor.size_bytes;
        let sha256_verified = size_matches
            && !descriptor.sha256.is_empty()
            && descriptor.sha256.eq_ignore_ascii_case(&actual_sha256);

        Ok(Some(InstalledSpeechModel {
            descriptor,
            path,
            actual_size_bytes,
            sha256_verified,
        }))
    }

    /// Removes a model's local file (if present) and deletes its entry from `models.json`.
    pub fn remove_model(&self, model_id: &str) -> RuntimeResult<bool> {
        let mut index = self.load_index()?;
        let Some(descriptor) = index.remove(model_id) else {
            return Ok(false);
        };
        let path = self.model_path(&descriptor)?;
        if let Err(err) = fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(RuntimeError::Io(err));
        }
        self.save_index(&index)?;
        Ok(true)
    }

    fn load_index(&self) -> RuntimeResult<BTreeMap<String, SpeechModelDescriptor>> {
        let index_path = self.models_dir.join(MODELS_INDEX_FILENAME);
        if !index_path.exists() {
            return Ok(BTreeMap::new());
        }
        let bytes = fs::read(&index_path)?;
        if bytes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let list: Vec<SpeechModelDescriptor> = serde_json::from_slice(&bytes)?;
        Ok(list
            .into_iter()
            .map(|descriptor| (descriptor.id.clone(), descriptor))
            .collect())
    }

    fn save_index(&self, index: &BTreeMap<String, SpeechModelDescriptor>) -> RuntimeResult<()> {
        let list: Vec<&SpeechModelDescriptor> = index.values().collect();
        let bytes = serde_json::to_vec_pretty(&list)?;
        write_bytes_atomic(&self.models_dir, MODELS_INDEX_FILENAME, &bytes)
    }
}

fn validate_model_descriptor(descriptor: &SpeechModelDescriptor) -> RuntimeResult<()> {
    if descriptor.id.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "speech model id must not be empty".to_owned(),
        ));
    }
    if descriptor.name.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "speech model name must not be empty".to_owned(),
        ));
    }
    let _ = validate_model_filename(&descriptor.filename)?;
    Ok(())
}

fn validate_model_filename(filename: &str) -> RuntimeResult<&str> {
    let trimmed = filename.trim();
    if trimmed.is_empty() || trimmed != filename {
        return Err(RuntimeError::InvalidInput(
            "speech model filename must be non-empty without surrounding whitespace".to_owned(),
        ));
    }
    if filename.contains(['/', '\\', '\0']) {
        return Err(RuntimeError::InvalidInput(format!(
            "speech model filename '{filename}' must not contain path separators or NUL bytes"
        )));
    }
    if filename == MODELS_INDEX_FILENAME {
        return Err(RuntimeError::InvalidInput(format!(
            "speech model filename '{filename}' is reserved for the model index"
        )));
    }
    let mut components = Path::new(filename).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(filename),
        _ => Err(RuntimeError::InvalidInput(format!(
            "speech model filename '{filename}' must be a single file name"
        ))),
    }
}

fn write_bytes_atomic(dir: &Path, filename: &str, bytes: &[u8]) -> RuntimeResult<()> {
    fs::create_dir_all(dir)?;
    let target = dir.join(filename);
    let tmp = dir.join(format!("{filename}.{}.tmp", Uuid::new_v4()));
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(RuntimeError::Io(err));
    }
    Ok(())
}

/// Detected local speech transcription capabilities for the current host OS and architecture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechPlatformCapabilities {
    /// Host operating system (`std::env::consts::OS`).
    pub os: String,
    /// Host CPU architecture (`std::env::consts::ARCH`).
    pub arch: String,
    /// Whether this OS/architecture combination supports local speech engines.
    pub platform_supported: bool,
    /// Whether native Apple Speech (`native/apple-speech`) is supported on this OS (`macos` only).
    pub native_apple_speech: bool,
    /// Whether a local `whisper-cli` or `whisper` executable was discovered on `PATH`.
    pub whisper_cli_available: bool,
    /// Resolved local `whisper` executable path when present on `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisper_cli_path: Option<PathBuf>,
}

impl SpeechPlatformCapabilities {
    /// Probes compile-time host target flags and local `PATH` for offline speech capabilities.
    #[must_use]
    pub fn detect() -> Self {
        let os = std::env::consts::OS;
        let arch = std::env::consts::ARCH;
        let platform_supported = matches!(
            (os, arch),
            ("macos", "aarch64" | "x86_64")
                | ("windows", "x86_64")
                | ("linux", "x86_64" | "aarch64")
        );
        let native_apple_speech = cfg!(target_os = "macos");
        let whisper_cli_path = which::which("whisper-cli")
            .or_else(|_| which::which("whisper"))
            .ok();
        let whisper_cli_available = whisper_cli_path.is_some();

        Self {
            os: os.to_owned(),
            arch: arch.to_owned(),
            platform_supported,
            native_apple_speech,
            whisper_cli_available,
            whisper_cli_path,
        }
    }
}
