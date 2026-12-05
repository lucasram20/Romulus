//! Safe local attachment storage with server-assigned extensions, bounded size, and atomic writes.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{RuntimeError, RuntimeResult};

/// Default maximum upload size for stored attachments (50 MiB).
pub const DEFAULT_MAX_ATTACHMENT_BYTES: usize = 50 * 1024 * 1024;

/// Maps an optional client-supplied filename to a server-controlled safe extension.
///
/// Client MIME types are intentionally ignored; unknown, executable, hidden, or `.part`
/// extensions fall back to `.bin`.
pub fn safe_attachment_extension(original_name: Option<&str>) -> &'static str {
    let Some(name) = original_name else {
        return ".bin";
    };
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let Some(ext) = Path::new(leaf).extension().and_then(|ext| ext.to_str()) else {
        return ".bin";
    };
    match ext.to_ascii_lowercase().as_str() {
        "png" => ".png",
        "jpg" | "jpeg" => ".jpg",
        "gif" => ".gif",
        "webp" => ".webp",
        "avif" => ".avif",
        "bmp" => ".bmp",
        "ico" => ".ico",
        "tif" | "tiff" => ".tiff",
        "heic" => ".heic",
        "heif" => ".heif",
        "svg" => ".svg",
        "pdf" => ".pdf",
        "txt" => ".txt",
        "md" | "markdown" => ".md",
        "json" => ".json",
        "csv" => ".csv",
        "tsv" => ".tsv",
        "log" => ".log",
        "xml" => ".xml",
        "html" | "htm" => ".html",
        "yaml" | "yml" => ".yaml",
        "toml" => ".toml",
        "docx" => ".docx",
        "xlsx" => ".xlsx",
        "pptx" => ".pptx",
        "odt" => ".odt",
        "ods" => ".ods",
        "odp" => ".odp",
        "rtf" => ".rtf",
        "epub" => ".epub",
        "ipynb" => ".ipynb",
        "mp4" => ".mp4",
        "webm" => ".webm",
        "m4v" => ".m4v",
        "mp3" => ".mp3",
        "wav" => ".wav",
        "ogg" => ".ogg",
        "m4a" => ".m4a",
        "flac" => ".flac",
        "opus" => ".opus",
        "zip" => ".zip",
        "tar" => ".tar",
        "gz" | "tgz" => ".gz",
        _ => ".bin",
    }
}

/// Metadata describing an attachment persisted by [`AttachmentStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAttachment {
    /// Server-generated opaque attachment identifier (no extension or path separators).
    pub id: String,
    /// Stored filename (`<id><extension>`) relative to the attachments directory.
    pub file_name: String,
    /// Server-assigned safe file extension (including leading `.`).
    pub extension: String,
    /// Canonical filesystem path inside `attachments_dir`.
    pub path: PathBuf,
    /// Exact number of bytes stored on disk.
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 digest of the stored bytes.
    pub sha256: String,
}

/// Manages immutable attachment uploads inside an explicit directory with bounded sizes and
/// atomic temp-file + rename writes.
#[derive(Debug, Clone)]
pub struct AttachmentStore {
    attachments_dir: PathBuf,
    max_bytes: usize,
}

impl AttachmentStore {
    /// Creates an attachment store rooted at `attachments_dir` enforcing `max_bytes`.
    pub fn new(attachments_dir: impl Into<PathBuf>, max_bytes: usize) -> RuntimeResult<Self> {
        if max_bytes == 0 {
            return Err(RuntimeError::InvalidInput(
                "attachment max_bytes must be greater than zero".into(),
            ));
        }
        Ok(Self {
            attachments_dir: attachments_dir.into(),
            max_bytes,
        })
    }

    /// Creates an attachment store using [`DEFAULT_MAX_ATTACHMENT_BYTES`].
    pub fn with_default_limit(attachments_dir: impl Into<PathBuf>) -> Self {
        Self {
            attachments_dir: attachments_dir.into(),
            max_bytes: DEFAULT_MAX_ATTACHMENT_BYTES,
        }
    }

    /// Returns the configured attachments directory.
    pub fn attachments_dir(&self) -> &Path {
        &self.attachments_dir
    }

    /// Returns the maximum allowed attachment size in bytes.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Persists `bytes` atomically under `attachments_dir` using a server-generated identifier
    /// and a server-assigned safe extension (never trusting client MIME types).
    pub fn store(
        &self,
        original_name: Option<&str>,
        bytes: &[u8],
    ) -> RuntimeResult<StoredAttachment> {
        if bytes.len() > self.max_bytes {
            return Err(RuntimeError::InvalidInput(format!(
                "attachment payload ({} bytes) exceeds maximum allowed size ({} bytes)",
                bytes.len(),
                self.max_bytes
            )));
        }

        std::fs::create_dir_all(&self.attachments_dir)?;
        let canonical_root = dunce::canonicalize(&self.attachments_dir)?;

        let extension = safe_attachment_extension(original_name);
        let id = format!("att-{}", Uuid::new_v4());
        let file_name = format!("{id}{extension}");
        let final_path = canonical_root.join(&file_name);
        let temp_name = format!(".{file_name}.{}.part", Uuid::new_v4());
        let temp_path = canonical_root.join(&temp_name);

        if !final_path.starts_with(&canonical_root) || !temp_path.starts_with(&canonical_root) {
            return Err(RuntimeError::Forbidden(
                "computed attachment path escapes attachments_dir".into(),
            ));
        }

        let write_result: RuntimeResult<()> = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp_path, &final_path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }

        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let sha256 = hex::encode(hasher.finalize());
        let size_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);

        Ok(StoredAttachment {
            id,
            file_name,
            extension: extension.to_string(),
            path: final_path,
            size_bytes,
            sha256,
        })
    }

    /// Resolves a stored attachment filename strictly inside `attachments_dir`, rejecting any
    /// traversal, separators, hidden/temp files, or symlink escapes.
    pub fn resolve_file(&self, file_name: &str) -> RuntimeResult<PathBuf> {
        validate_single_attachment_file_name(file_name)?;

        let canonical_root = dunce::canonicalize(&self.attachments_dir).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound(format!("attachment not found: {file_name}"))
            } else {
                RuntimeError::Io(err)
            }
        })?;

        let candidate = canonical_root.join(file_name);
        let canonical_target = dunce::canonicalize(&candidate).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound(format!("attachment not found: {file_name}"))
            } else {
                RuntimeError::Io(err)
            }
        })?;

        let Ok(rel) = canonical_target.strip_prefix(&canonical_root) else {
            return Err(RuntimeError::Forbidden(
                "attachment resolves outside attachments_dir".into(),
            ));
        };

        let mut components = rel.components();
        let (Some(Component::Normal(part)), None) = (components.next(), components.next()) else {
            return Err(RuntimeError::Forbidden(
                "attachment path must resolve to a direct non-hidden file".into(),
            ));
        };
        if part.to_string_lossy().starts_with('.') {
            return Err(RuntimeError::Forbidden(
                "attachment path must resolve to a direct non-hidden file".into(),
            ));
        }

        if !std::fs::metadata(&canonical_target)?.is_file() {
            return Err(RuntimeError::Forbidden(
                "attachment path does not reference a regular file".into(),
            ));
        }

        Ok(canonical_target)
    }

    /// Reads the raw bytes of a stored attachment after path containment validation.
    pub fn read(&self, file_name: &str) -> RuntimeResult<Vec<u8>> {
        let path = self.resolve_file(file_name)?;
        Ok(std::fs::read(path)?)
    }

    /// Deletes a stored attachment after path containment validation.
    pub fn delete(&self, file_name: &str) -> RuntimeResult<()> {
        let path = self.resolve_file(file_name)?;
        std::fs::remove_file(path)?;
        Ok(())
    }
}

fn validate_single_attachment_file_name(file_name: &str) -> RuntimeResult<()> {
    if file_name.is_empty() || file_name.contains('\0') {
        return Err(RuntimeError::InvalidInput(
            "attachment filename must be non-empty and free of NUL bytes".into(),
        ));
    }
    if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
        return Err(RuntimeError::Forbidden(
            "path separators and traversal sequences are not allowed in attachment names".into(),
        ));
    }
    if file_name.starts_with('.') {
        return Err(RuntimeError::Forbidden(
            "hidden or partial attachment files cannot be accessed".into(),
        ));
    }
    let bytes = file_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(RuntimeError::Forbidden(
            "drive-qualified attachment names are not allowed".into(),
        ));
    }
    let mut components = Path::new(file_name).components();
    if matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) {
        Ok(())
    } else {
        Err(RuntimeError::Forbidden(
            "attachment name must be a single path component".into(),
        ))
    }
}
