//! Desktop OS keyring and connection catalog persistence (Track 4A).

use std::fmt;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use rom_runtime::error::RuntimeResult;
use rom_runtime::keyring::{FileBackedKeyringStore, OsKeyringStore, SecretStore, SecretValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

/// Filename of the connection catalog metadata envelope stored inside `state_dir`.
pub const CONNECTION_CATALOG_FILENAME: &str = "connection-catalog.json";

/// Secret key under which the sensitive connection catalog payload is stored in [`SecretStore`].
pub const CATALOG_SECRET_KEY: &str = "desktop-connection-catalog";

/// Maximum catalog payload size accepted over IPC (4 MiB).
pub const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;

const CATALOG_ENVELOPE_VERSION: u8 = 1;
const CATALOG_STORAGE_KIND: &str = "secret-store";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogEnvelope {
    version: u8,
    storage: String,
    secret_key: String,
    sha256: String,
    updated_at: String,
}

/// Secret store that prefers the OS credential vault and falls back to `0600` files in `state_dir`
/// when no keyring daemon is available (e.g., headless Linux sessions).
struct DesktopSecretStore {
    primary: OsKeyringStore,
    fallback: FileBackedKeyringStore,
}

impl fmt::Debug for DesktopSecretStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DesktopSecretStore")
            .field("fallback_dir", &self.fallback.directory())
            .finish_non_exhaustive()
    }
}

impl SecretStore for DesktopSecretStore {
    fn get(&self, name: &str) -> RuntimeResult<Option<SecretValue>> {
        match self.primary.get(name) {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) => self.fallback.get(name),
            Err(error) => {
                tracing::debug!(%error, key = name, "OS keyring read unavailable; falling back to file-backed secret store");
                self.fallback.get(name)
            }
        }
    }

    fn set(&self, name: &str, value: &SecretValue) -> RuntimeResult<()> {
        match self.primary.set(name, value) {
            Ok(()) => {
                let _ = self.fallback.delete(name);
                Ok(())
            }
            Err(error) => {
                tracing::debug!(%error, key = name, "OS keyring write unavailable; falling back to file-backed secret store");
                self.fallback.set(name, value)
            }
        }
    }

    fn delete(&self, name: &str) -> RuntimeResult<()> {
        let primary_err = self.primary.delete(name).err();
        let fallback_res = self.fallback.delete(name);
        if let Some(error) = primary_err {
            tracing::debug!(%error, key = name, "OS keyring delete unavailable; cleared fallback secret store");
        }
        fallback_res
    }

    fn list_keys(&self) -> RuntimeResult<Vec<String>> {
        let mut keys = self.primary.list_keys().unwrap_or_default();
        for fallback_key in self.fallback.list_keys()? {
            if !keys.contains(&fallback_key) {
                keys.push(fallback_key);
            }
        }
        keys.sort();
        Ok(keys)
    }
}

/// Persists the desktop connection catalog atomically (`tmp` + rename) inside `state_dir`,
/// delegating sensitive credential payloads to [`SecretStore`] so plaintext tokens never touch
/// `connection-catalog.json` or logs.
#[derive(Clone)]
pub struct DesktopCatalogStore {
    state_dir: PathBuf,
    catalog_path: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl fmt::Debug for DesktopCatalogStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DesktopCatalogStore")
            .field("state_dir", &self.state_dir)
            .field("catalog_path", &self.catalog_path)
            .finish_non_exhaustive()
    }
}

impl DesktopCatalogStore {
    /// Creates a store rooted at `state_dir` backed by an explicit [`SecretStore`].
    #[must_use]
    pub fn with_secret_store(state_dir: impl Into<PathBuf>, secrets: Arc<dyn SecretStore>) -> Self {
        let state_dir = state_dir.into();
        let catalog_path = state_dir.join(CONNECTION_CATALOG_FILENAME);
        Self {
            state_dir,
            catalog_path,
            secrets,
        }
    }

    /// Opens a store rooted at `state_dir` backed strictly by `0600` files in `<state_dir>/secrets`.
    pub fn open_file_backed(state_dir: impl Into<PathBuf>) -> DesktopResult<Self> {
        let state_dir = state_dir.into();
        let store = FileBackedKeyringStore::open(state_dir.join("secrets"))?;
        Ok(Self::with_secret_store(state_dir, Arc::new(store)))
    }

    /// Opens a desktop store preferring the OS credential vault with automatic file-backed fallback.
    pub fn open_desktop(state_dir: impl Into<PathBuf>) -> DesktopResult<Self> {
        let state_dir = state_dir.into();
        let fallback = FileBackedKeyringStore::open(state_dir.join("secrets"))?;
        let store = DesktopSecretStore {
            primary: OsKeyringStore::new(),
            fallback,
        };
        Ok(Self::with_secret_store(state_dir, Arc::new(store)))
    }

    /// Path to `connection-catalog.json` inside `state_dir`.
    #[must_use]
    pub fn catalog_path(&self) -> &Path {
        &self.catalog_path
    }

    /// Reads the saved connection catalog payload from the secret store, or `None` when absent.
    pub fn get(&self) -> DesktopResult<Option<String>> {
        let raw = match std::fs::read_to_string(&self.catalog_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(DesktopError::Io(error)),
        };

        let envelope: CatalogEnvelope = serde_json::from_str(&raw)?;
        if envelope.version != CATALOG_ENVELOPE_VERSION || envelope.storage != CATALOG_STORAGE_KIND
        {
            return Err(DesktopError::InvalidInput(format!(
                "unsupported connection catalog format (version={}, storage={})",
                envelope.version, envelope.storage
            )));
        }

        let Some(secret) = self.secrets.get(&envelope.secret_key)? else {
            tracing::warn!(
                secret_key = %envelope.secret_key,
                "connection catalog envelope exists but secret store entry is missing"
            );
            return Ok(None);
        };

        let actual_digest = sha256_hex(secret.expose().as_bytes());
        if actual_digest != envelope.sha256 {
            tracing::warn!(
                secret_key = %envelope.secret_key,
                "connection catalog digest mismatch; refusing corrupted payload"
            );
            return Ok(None);
        }

        Ok(Some(secret.into_inner()))
    }

    /// Stores `catalog` inside the secret store and atomically replaces `connection-catalog.json`.
    pub fn set(&self, catalog: &str) -> DesktopResult<bool> {
        if catalog.len() > MAX_CATALOG_BYTES {
            return Err(DesktopError::InvalidInput(format!(
                "connection catalog exceeds maximum size of {MAX_CATALOG_BYTES} bytes"
            )));
        }

        self.secrets
            .set(CATALOG_SECRET_KEY, &SecretValue::new(catalog))?;

        let envelope = CatalogEnvelope {
            version: CATALOG_ENVELOPE_VERSION,
            storage: CATALOG_STORAGE_KIND.to_owned(),
            secret_key: CATALOG_SECRET_KEY.to_owned(),
            sha256: sha256_hex(catalog.as_bytes()),
            updated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        };
        let mut encoded = serde_json::to_string_pretty(&envelope)?;
        encoded.push('\n');
        atomic_write_bytes(&self.catalog_path, encoded.as_bytes())?;
        Ok(true)
    }

    /// Removes the saved connection catalog from both disk and secret store.
    pub fn delete(&self) -> DesktopResult<()> {
        self.secrets.delete(CATALOG_SECRET_KEY)?;
        match std::fs::remove_file(&self.catalog_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(DesktopError::Io(error)),
        }
    }

    /// Reads an arbitrary named secret from the underlying secret store.
    pub fn get_secret(&self, name: &str) -> DesktopResult<Option<SecretValue>> {
        Ok(self.secrets.get(name)?)
    }

    /// Writes an arbitrary named secret into the underlying secret store.
    pub fn set_secret(&self, name: &str, value: &SecretValue) -> DesktopResult<()> {
        self.secrets.set(name, value)?;
        Ok(())
    }

    /// Deletes an arbitrary named secret from the underlying secret store.
    pub fn delete_secret(&self, name: &str) -> DesktopResult<()> {
        self.secrets.delete(name)?;
        Ok(())
    }
}

/// Atomically writes `bytes` to `path` via a unique sibling temporary file + `sync_all` + `rename`.
pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> DesktopResult<()> {
    let parent = path.parent().ok_or_else(|| {
        DesktopError::InvalidInput(format!(
            "cannot atomically write path without parent directory: {}",
            path.display()
        ))
    })?;
    std::fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));

    let write_result = (|| -> std::io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(error) = write_result.and_then(|()| std::fs::rename(&temp_path, path)) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(DesktopError::Io(error));
    }

    Ok(())
}

fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Loads the persisted connection catalog string, or `null` when none is saved yet.
#[tauri::command]
pub fn desktop_get_connection_catalog(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<Option<String>> {
    let store = DesktopCatalogStore::open_desktop(state.state_dir())?;
    store.get()
}

/// Persists the desktop connection catalog securely and records any associated SSH tunnel claim.
#[tauri::command]
pub fn desktop_set_connection_catalog(
    state: tauri::State<'_, DesktopState>,
    catalog: String,
    ssh_tunnel_claim: Option<String>,
) -> DesktopResult<bool> {
    let store = DesktopCatalogStore::open_desktop(state.state_dir())?;
    let saved = store.set(&catalog)?;
    if saved && let Some(claim) = ssh_tunnel_claim.filter(|value| !value.trim().is_empty()) {
        state.set_slot("ssh:last_catalog_claim", Value::String(claim));
    }
    Ok(saved)
}
