//! Windows WSL2 distro discovery, preference persistence, and Tauri IPC commands.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

/// Preferences file written atomically under `<state_dir>/desktop-wsl.json`.
pub const WSL_PREFERENCES_FILE: &str = "desktop-wsl.json";

#[cfg(target_os = "windows")]
const WSL_LIST_TIMEOUT_SECS: u64 = 8;

/// Detailed WSL distribution entry parsed from `wsl.exe -l -v`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslDistroInfo {
    /// Distribution name (for example `"Ubuntu-24.04"`).
    pub name: String,
    /// True when marked with `*` as the default WSL distribution.
    pub is_default: bool,
    /// Reported WSL state (for example `"Running"` or `"Stopped"`).
    pub state: String,
    /// WSL architecture version (`1` or `2`).
    pub version: u8,
}

/// Wire contract representation matching `DesktopWslDistroSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopWslDistro {
    /// Distribution name.
    pub name: String,
    /// Whether this distribution is the current WSL default.
    pub is_default: bool,
    /// WSL version (`1` or `2`).
    pub version: u8,
}

impl From<&WslDistroInfo> for DesktopWslDistro {
    fn from(info: &WslDistroInfo) -> Self {
        Self {
            name: info.name.clone(),
            is_default: info.is_default,
            version: info.version,
        }
    }
}

/// Wire contract state matching `DesktopWslStateSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopWslState {
    /// Whether the WSL backend is enabled.
    pub enabled: bool,
    /// Selected distribution name, or `None` to track the current default WSL distribution.
    pub distro: Option<String>,
    /// Whether WSL is available on this host with the local environment enabled.
    pub available: bool,
    /// Whether the desktop app should run exclusively against WSL without a Windows host server.
    pub wsl_only: bool,
    /// Discovered WSL distributions.
    pub distros: Vec<DesktopWslDistro>,
    /// Latest preflight error when running in hybrid mode; always `None` when `wsl_only` is true.
    pub preflight_error: Option<String>,
}

/// Persisted WSL backend preferences stored in `desktop-wsl.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedWslPreferences {
    /// Whether the WSL backend is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Configured distro name (`None` means track WSL's default distro).
    #[serde(default)]
    pub distro: Option<String>,
    /// Whether WSL-only mode is enabled.
    #[serde(default)]
    pub wsl_only: bool,
}

/// Validates a WSL distribution name against path-traversal and control characters.
#[must_use]
pub fn is_valid_wsl_distro_name(value: &str) -> bool {
    if value.is_empty() || value == "." || value == ".." || value.len() > 256 {
        return false;
    }
    let Some(first) = value.chars().next() else {
        return false;
    };
    let Some(last) = value.chars().last() else {
        return false;
    };
    let is_edge = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
    if !is_edge(first) || !is_edge(last) {
        return false;
    }
    value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | ' '))
}

/// Decodes `wsl.exe -l -v` raw stdout bytes (either UTF-16LE with/without BOM or UTF-8)
/// and extracts every valid WSL distribution entry.
#[must_use]
pub fn parse_wsl_list_output(raw: &[u8]) -> Vec<WslDistroInfo> {
    if raw.is_empty() {
        return Vec::new();
    }

    let text = decode_wsl_bytes(raw);
    let mut distros = Vec::new();

    for raw_line in text.lines() {
        let trimmed_end = raw_line.trim_end_matches(['\r', '\n', ' ', '\t', '\0']);
        let trimmed = trimmed_end.trim_start_matches([' ', '\t', '\0']);
        if trimmed.is_empty() {
            continue;
        }

        let (is_default, remainder) = match trimmed.strip_prefix('*') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, trimmed),
        };

        let Some((name, state, version)) = parse_wsl_row(remainder) else {
            continue;
        };

        distros.push(WslDistroInfo {
            name,
            is_default,
            state,
            version,
        });
    }

    distros
}

fn decode_wsl_bytes(raw: &[u8]) -> String {
    let has_utf16le_bom = raw.len() >= 2 && raw[0] == 0xff && raw[1] == 0xfe;
    let has_utf8_bom = raw.len() >= 3 && raw[0] == 0xef && raw[1] == 0xbb && raw[2] == 0xbf;

    let likely_utf16le = if has_utf16le_bom {
        true
    } else if has_utf8_bom {
        false
    } else {
        let sample_len = raw.len().min(128);
        let sample = &raw[..sample_len];
        let mut odd_nulls = 0usize;
        let mut even_nulls = 0usize;
        for (index, &byte) in sample.iter().enumerate() {
            if byte == 0 {
                if index % 2 == 1 {
                    odd_nulls += 1;
                } else {
                    even_nulls += 1;
                }
            }
        }
        (odd_nulls >= 4 && even_nulls == 0) || (sample_len >= 8 && odd_nulls > sample_len / 4)
    };

    if likely_utf16le {
        let payload = if has_utf16le_bom { &raw[2..] } else { raw };
        let units: Vec<u16> = payload
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let decoded = String::from_utf16_lossy(&units);
        decoded
            .strip_prefix('\u{feff}')
            .unwrap_or(&decoded)
            .replace('\0', "")
    } else {
        let payload = if has_utf8_bom { &raw[3..] } else { raw };
        let decoded = String::from_utf8_lossy(payload);
        decoded
            .strip_prefix('\u{feff}')
            .unwrap_or(&decoded)
            .replace('\0', "")
    }
}

fn parse_wsl_row(line: &str) -> Option<(String, String, u8)> {
    let columns = split_multi_space_columns(line);
    if columns.len() >= 3 {
        let name = columns[0].trim();
        let state = columns[1].trim();
        let version = columns[2].trim().parse::<u8>().ok()?;
        if is_valid_wsl_distro_name(name) && !state.is_empty() && matches!(version, 1 | 2) {
            return Some((name.to_owned(), state.to_owned(), version));
        }
    }

    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() >= 3 {
        let version = tokens.last()?.parse::<u8>().ok()?;
        let state = *tokens.get(tokens.len().checked_sub(2)?)?;
        let name = tokens[..tokens.len() - 2].join(" ");
        if is_valid_wsl_distro_name(&name) && !state.is_empty() && matches!(version, 1 | 2) {
            return Some((name, state.to_owned(), version));
        }
    }

    None
}

fn split_multi_space_columns(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut columns = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        let is_tab = bytes[index] == b'\t';
        let is_multi_space =
            bytes[index] == b' ' && index + 1 < bytes.len() && bytes[index + 1] == b' ';
        if is_tab || is_multi_space {
            let segment = line[start..index].trim();
            if !segment.is_empty() {
                columns.push(segment);
            }
            while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
                index += 1;
            }
            start = index;
        } else {
            index += 1;
        }
    }

    if start < line.len() {
        let tail = line[start..].trim();
        if !tail.is_empty() {
            columns.push(tail);
        }
    }

    columns
}

/// Stateful WSL backend manager rooted at a single `state_dir`.
pub struct WslManager {
    prefs_path: PathBuf,
    prefs: RwLock<PersistedWslPreferences>,
    preflight_error: RwLock<Option<String>>,
}

impl WslManager {
    /// Creates a new manager reading any persisted `desktop-wsl.json` from `state_dir`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        let prefs_path = state_dir.into().join(WSL_PREFERENCES_FILE);
        let prefs = load_preferences(&prefs_path);
        Self {
            prefs_path,
            prefs: RwLock::new(prefs),
            preflight_error: RwLock::new(None),
        }
    }

    /// Returns the currently persisted preferences.
    #[must_use]
    pub fn preferences(&self) -> PersistedWslPreferences {
        self.prefs.read().clone()
    }

    /// Records or clears the latest preflight diagnostic error.
    pub fn set_preflight_error(&self, error: Option<String>) {
        *self.preflight_error.write() = error;
    }

    /// Updates `enabled` (when disabling, also clears `wsl_only` to fall back to the host cleanly)
    /// and atomically persists `desktop-wsl.json`.
    pub fn set_backend_enabled(&self, enabled: bool) -> DesktopResult<PersistedWslPreferences> {
        let next = {
            let mut guard = self.prefs.write();
            guard.enabled = enabled;
            if !enabled {
                guard.wsl_only = false;
            }
            guard.clone()
        };
        persist_preferences_atomic(&self.prefs_path, &next)?;
        Ok(next)
    }

    /// Updates the configured WSL distro (`None` or empty string tracks the default distro)
    /// and atomically persists `desktop-wsl.json`.
    pub fn set_distro(&self, distro: Option<String>) -> DesktopResult<PersistedWslPreferences> {
        let normalized = match distro {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else if !is_valid_wsl_distro_name(trimmed) {
                    return Err(DesktopError::InvalidInput(format!(
                        "invalid WSL distribution name `{trimmed}`"
                    )));
                } else {
                    Some(trimmed.to_owned())
                }
            }
        };

        let next = {
            let mut guard = self.prefs.write();
            guard.distro = normalized;
            guard.clone()
        };
        persist_preferences_atomic(&self.prefs_path, &next)?;
        Ok(next)
    }

    /// Updates `wsl_only` mode and atomically persists `desktop-wsl.json`.
    pub fn set_wsl_only(&self, enabled: bool) -> DesktopResult<PersistedWslPreferences> {
        let next = {
            let mut guard = self.prefs.write();
            guard.wsl_only = enabled;
            guard.clone()
        };
        persist_preferences_atomic(&self.prefs_path, &next)?;
        Ok(next)
    }

    /// Assembles a contract [`DesktopWslState`] from persisted preferences and discovered distros.
    #[must_use]
    pub fn build_state(&self, available: bool, distros: &[WslDistroInfo]) -> DesktopWslState {
        let prefs = self.prefs.read().clone();
        let preflight_error = if prefs.wsl_only {
            None
        } else {
            self.preflight_error.read().clone()
        };

        DesktopWslState {
            enabled: prefs.enabled,
            distro: prefs.distro,
            available,
            wsl_only: prefs.wsl_only,
            distros: distros.iter().map(DesktopWslDistro::from).collect(),
            preflight_error,
        }
    }

    /// Probes the host for WSL2 availability and installed distros, then returns [`DesktopWslState`].
    pub async fn read_state(&self, local_environment_enabled: bool) -> DesktopWslState {
        if !local_environment_enabled {
            return self.build_state(false, &[]);
        }
        let (available, distros) = probe_live_wsl_distros().await;
        self.build_state(available, &distros)
    }
}

fn manager_for(state: &DesktopState) -> Arc<WslManager> {
    static MANAGERS: OnceLock<DashMap<PathBuf, Arc<WslManager>>> = OnceLock::new();
    let registry = MANAGERS.get_or_init(DashMap::new);
    registry
        .entry(state.state_dir().clone())
        .or_insert_with(|| Arc::new(WslManager::new(state.state_dir().clone())))
        .value()
        .clone()
}

fn load_preferences(path: &Path) -> PersistedWslPreferences {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return PersistedWslPreferences::default();
    };
    let mut parsed: PersistedWslPreferences = match serde_json::from_str(&raw) {
        Ok(prefs) => prefs,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "ignoring unreadable desktop-wsl.json");
            return PersistedWslPreferences::default();
        }
    };
    if let Some(distro) = parsed.distro.as_deref()
        && !is_valid_wsl_distro_name(distro)
    {
        parsed.distro = None;
    }
    parsed
}

fn persist_preferences_atomic(path: &Path, prefs: &PersistedWslPreferences) -> DesktopResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(prefs)?;
    let tmp_name = format!("{WSL_PREFERENCES_FILE}.{}.tmp", Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, payload)?;
    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(DesktopError::Io(error));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
async fn probe_live_wsl_distros() -> (bool, Vec<WslDistroInfo>) {
    use std::os::windows::process::CommandExt;
    use std::time::Duration;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Ok(wsl_path) = which::which("wsl.exe") else {
        return (false, Vec::new());
    };

    let mut command = tokio::process::Command::new(wsl_path);
    command
        .args(["-l", "-v"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);

    let output =
        match tokio::time::timeout(Duration::from_secs(WSL_LIST_TIMEOUT_SECS), command.output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                tracing::debug!(error = %error, "wsl.exe -l -v failed to start");
                return (false, Vec::new());
            }
            Err(_) => {
                tracing::debug!("wsl.exe -l -v timed out");
                return (false, Vec::new());
            }
        };

    if !output.status.success() {
        return (false, Vec::new());
    }

    let distros = parse_wsl_list_output(&output.stdout);
    (true, distros)
}

#[cfg(not(target_os = "windows"))]
async fn probe_live_wsl_distros() -> (bool, Vec<WslDistroInfo>) {
    (false, Vec::new())
}

/// Returns current WSL availability, discovered distributions, and persisted preferences.
#[tauri::command]
pub async fn desktop_get_wsl_state(
    state: State<'_, DesktopState>,
) -> DesktopResult<DesktopWslState> {
    let manager = manager_for(&state);
    Ok(manager.read_state(state.local_environment_enabled()).await)
}

/// Enables or disables the WSL backend and persists the preference atomically.
#[tauri::command]
pub async fn desktop_set_wsl_backend_enabled(
    state: State<'_, DesktopState>,
    enabled: bool,
) -> DesktopResult<DesktopWslState> {
    let manager = manager_for(&state);
    manager.set_backend_enabled(enabled)?;
    Ok(manager.read_state(state.local_environment_enabled()).await)
}

/// Selects a specific WSL distribution (or `null` to track the default distribution).
#[tauri::command]
pub async fn desktop_set_wsl_distro(
    state: State<'_, DesktopState>,
    distro: Option<String>,
) -> DesktopResult<DesktopWslState> {
    let manager = manager_for(&state);
    manager.set_distro(distro)?;
    Ok(manager.read_state(state.local_environment_enabled()).await)
}

/// Toggles WSL-only mode and persists the preference atomically.
#[tauri::command]
pub async fn desktop_set_wsl_only(
    state: State<'_, DesktopState>,
    enabled: bool,
) -> DesktopResult<DesktopWslState> {
    let manager = manager_for(&state);
    manager.set_wsl_only(enabled)?;
    Ok(manager.read_state(state.local_environment_enabled()).await)
}
