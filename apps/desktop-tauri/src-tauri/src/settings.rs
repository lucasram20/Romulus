//! Desktop client settings persistence and system permission queries (Track 4A).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;

use crate::error::{DesktopError, DesktopResult};
use crate::keyring::atomic_write_bytes;
use crate::state::DesktopState;

/// Filename for persisted desktop client UI preferences inside `state_dir`.
pub const CLIENT_SETTINGS_FILENAME: &str = "client-settings.json";

/// Maximum accepted client settings JSON payload size (1 MiB).
pub const MAX_CLIENT_SETTINGS_BYTES: usize = 1024 * 1024;

/// macOS / OS system settings pane matching `SystemSettingsPaneSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemSettingsPane {
    #[serde(rename = "full-disk-access")]
    FullDiskAccess,
}

impl SystemSettingsPane {
    /// Deep-link URI to open this pane inside macOS System Settings.
    #[must_use]
    pub const fn macos_settings_url(self) -> &'static str {
        match self {
            Self::FullDiskAccess => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
            }
        }
    }
}

/// Atomic persistence store for `client-settings.json` inside a desktop `state_dir`.
#[derive(Debug, Clone)]
pub struct ClientSettingsStore {
    path: PathBuf,
}

impl ClientSettingsStore {
    /// Creates a store targeting `<state_dir>/client-settings.json`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            path: state_dir.into().join(CLIENT_SETTINGS_FILENAME),
        }
    }

    /// Full path to `client-settings.json`.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the saved client settings JSON object, or `None` when no file exists yet.
    pub fn load(&self) -> DesktopResult<Option<Value>> {
        let raw = match std::fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(DesktopError::Io(error)),
        };

        let parsed: Value = serde_json::from_str(&raw)?;
        let unwrapped = match parsed {
            Value::Object(mut map) => {
                // Support legacy Milestone 1 wrapper `{ "settings": { ... } }` transparently.
                if map.len() == 1
                    && map.get("settings").is_some_and(Value::is_object)
                    && let Some(inner) = map.remove("settings")
                {
                    inner
                } else {
                    Value::Object(map)
                }
            }
            _ => {
                return Err(DesktopError::InvalidInput(
                    "client-settings.json must contain a JSON object".to_owned(),
                ));
            }
        };
        Ok(Some(unwrapped))
    }

    /// Atomically persists `settings` (`tmp` + `sync_all` + `rename`) into `client-settings.json`.
    pub fn save(&self, settings: &Value) -> DesktopResult<()> {
        if !settings.is_object() {
            return Err(DesktopError::InvalidInput(
                "client settings must be a JSON object".to_owned(),
            ));
        }

        let mut encoded = serde_json::to_string_pretty(settings)?;
        if encoded.len() > MAX_CLIENT_SETTINGS_BYTES {
            return Err(DesktopError::InvalidInput(format!(
                "client settings exceed maximum size of {MAX_CLIENT_SETTINGS_BYTES} bytes"
            )));
        }
        encoded.push('\n');
        atomic_write_bytes(&self.path, encoded.as_bytes())
    }
}

/// Evaluates whether the host OS currently grants the requested system permission pane.
#[must_use]
pub fn check_host_system_permission(pane: SystemSettingsPane) -> bool {
    #[cfg(target_os = "macos")]
    {
        match pane {
            SystemSettingsPane::FullDiskAccess => check_macos_full_disk_access(),
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = pane;
        false
    }
}

#[cfg(target_os = "macos")]
fn check_macos_full_disk_access() -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let candidates = [
        home.join("Library").join("Safari").join("Bookmarks.plist"),
        home.join("Library")
            .join("Safari")
            .join("Cookies")
            .join("Cookies.binarycookies"),
    ];
    candidates
        .iter()
        .any(|path| std::fs::File::open(path).is_ok())
}

/// Loads persisted desktop client UI settings, or `null` when none have been saved yet.
#[tauri::command]
pub fn desktop_get_client_settings(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<Option<Value>> {
    ClientSettingsStore::new(state.state_dir()).load()
}

/// Persists desktop client UI settings atomically inside `state_dir`.
#[tauri::command]
pub fn desktop_set_client_settings(
    state: tauri::State<'_, DesktopState>,
    settings: Value,
) -> DesktopResult<()> {
    ClientSettingsStore::new(state.state_dir()).save(&settings)
}

/// Opens the requested OS system settings pane (macOS System Settings; returns `false` elsewhere).
#[tauri::command]
pub fn desktop_open_system_settings(
    app: AppHandle,
    pane: SystemSettingsPane,
) -> DesktopResult<bool> {
    #[cfg(target_os = "macos")]
    {
        use tauri_plugin_opener::OpenerExt as _;
        match app
            .opener()
            .open_url(pane.macos_settings_url(), None::<&str>)
        {
            Ok(()) => Ok(true),
            Err(error) => {
                tracing::warn!(%error, ?pane, "failed to open macOS System Settings pane");
                Ok(false)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (&app, pane);
        Ok(false)
    }
}

/// Checks whether the requested OS system permission is currently granted.
#[tauri::command]
pub fn desktop_check_system_permission(pane: SystemSettingsPane) -> DesktopResult<bool> {
    Ok(check_host_system_permission(pane))
}
