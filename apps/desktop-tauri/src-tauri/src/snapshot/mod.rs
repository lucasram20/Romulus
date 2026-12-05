//! Native SnapShot capture bridge across Hyprland, KDE, GNOME, macOS, and Windows (Track 4D).

pub mod backends;
pub mod commands;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use base64::Engine as _;
use chrono::Utc;
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

pub use backends::{
    CaptureBackendKind, CompositorShortcut, DEFAULT_APP_ID, DEFAULT_CAPTURE_SHORTCUT,
    GNOME_EXTENSION_UUID, HYPRLAND_CAPTURE_ACTION, HYPRLAND_CAPTURE_EXECUTABLE,
    KDE_CAPTURE_EXECUTABLE, apply_capture_config, check_shortcut_availability,
    check_snap_shot_shortcut_for_backend, default_capture_config_path, detect_capture_backend,
    detect_current_capture_backend, format_hyprland_binding, inspect_gnome_extension,
    inspect_linux_helper, install_gnome_extension_bundle, parse_compositor_shortcut,
    parse_shortcut_combo, preview_capture_config, snap_shot_shortcut_system_conflict,
};
pub use commands::*;

const SNAPSHOT_DIR_NAME: &str = "snapshots";
const MAX_SNAPSHOT_ID_LEN: usize = 64;
const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const DEFAULT_MIME_TYPE: &str = "image/png";

/// Wire-compatible SnapShot capture mode (`packages/contracts/src/ipc.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopSnapShotMode {
    Direct,
    Portal,
    Unavailable,
}

/// Wire-compatible Linux desktop environment identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinuxDesktopKind {
    Gnome,
    Kde,
    Niri,
    Hyprland,
}

/// Wire-compatible Linux capture backend identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinuxCaptureBackend {
    ScreenshotPortal,
    GnomeExtension,
    Niri,
    Kde,
    Hyprland,
    Picker,
}

/// GNOME Shell extension status values matching `DesktopCaptureExtensionState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopCaptureExtensionStatus {
    NotInstalled,
    Disabled,
    Enabled,
    RestartRequired,
    UpdateRequired,
    ExtensionsDisabled,
    Unsupported,
    Error,
}

/// Wire-compatible GNOME extension state payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCaptureExtensionState {
    pub status: DesktopCaptureExtensionStatus,
    pub message: String,
}

/// Native helper status values matching `DesktopCaptureHelperState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopCaptureHelperStatus {
    NotInstalled,
    UpdateRequired,
    Ready,
    Error,
}

/// Wire-compatible KDE/Hyprland native helper state payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCaptureHelperState {
    pub status: DesktopCaptureHelperStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_available: Option<bool>,
}

/// Wire-compatible setup actions matching `DesktopSnapShotSetupAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopSnapShotSetupAction {
    InstallExtension,
    EnableExtension,
    DisableExtension,
    InstallKdeHelper,
    RemoveKdeHelper,
    InstallHyprlandHelper,
    RemoveHyprlandHelper,
    TestMacCapture,
    AllowScreenRecording,
    AllowAccessibility,
    RetryShortcut,
}

/// Config patching operation kind (`install` or `remove`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureConfigOperation {
    Install,
    Remove,
}

/// Wire-compatible config preview request matching `DesktopCaptureConfigRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCaptureConfigRequest {
    pub operation: CaptureConfigOperation,
    #[serde(default)]
    pub choose_file: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
}

/// Wire-compatible config patch preview matching `DesktopCaptureConfigPreview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCaptureConfigPreview {
    pub id: String,
    pub path: String,
    pub resolved_path: String,
    pub before: String,
    pub after: String,
    pub shortcut: String,
    pub operation: CaptureConfigOperation,
}

/// Wire-compatible result after applying a config patch matching `DesktopCaptureConfigApplied`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCaptureConfigApplied {
    pub backup_path: Option<String>,
    pub warning: Option<String>,
}

/// Modifier name for modifier-pair SnapShot shortcuts (`packages/contracts/src/settings.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapShotModifier {
    Shift,
    Meta,
    Control,
    Alt,
}

/// Modifier + key chord matching `KeybindingShortcut` / `SnapShotKeyChord`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapShotKeyChord {
    pub key: String,
    #[serde(default)]
    pub meta_key: bool,
    #[serde(default)]
    pub ctrl_key: bool,
    #[serde(default)]
    pub shift_key: bool,
    #[serde(default)]
    pub alt_key: bool,
    #[serde(default)]
    pub mod_key: bool,
}

/// Wire-compatible union matching `SnapShotShortcut` in `packages/contracts/src/settings.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SnapShotShortcut {
    #[default]
    BothShiftKeys,
    ModifierPair {
        modifier: SnapShotModifier,
    },
    KeyChord(SnapShotKeyChord),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ModifierPairWire {
    BothShiftKeys,
    ModifierPair { modifier: SnapShotModifier },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SnapShotShortcutWire {
    ModifierPair(ModifierPairWire),
    KeyChord(SnapShotKeyChord),
}

impl Serialize for SnapShotShortcut {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let wire = match self {
            Self::BothShiftKeys => {
                SnapShotShortcutWire::ModifierPair(ModifierPairWire::BothShiftKeys)
            }
            Self::ModifierPair { modifier } => {
                SnapShotShortcutWire::ModifierPair(ModifierPairWire::ModifierPair {
                    modifier: *modifier,
                })
            }
            Self::KeyChord(chord) => SnapShotShortcutWire::KeyChord(chord.clone()),
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SnapShotShortcut {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = SnapShotShortcutWire::deserialize(deserializer)?;
        Ok(match wire {
            SnapShotShortcutWire::ModifierPair(ModifierPairWire::BothShiftKeys) => {
                Self::BothShiftKeys
            }
            SnapShotShortcutWire::ModifierPair(ModifierPairWire::ModifierPair { modifier }) => {
                Self::ModifierPair { modifier }
            }
            SnapShotShortcutWire::KeyChord(chord) => Self::KeyChord(chord),
        })
    }
}

/// macOS Screen Recording and Accessibility permission flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSnapShotPermissions {
    pub screen_recording: bool,
    pub accessibility: bool,
}

/// Full SnapShot runtime state matching `DesktopSnapShotState` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSnapShotState {
    pub mode: DesktopSnapShotMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_desktop: Option<LinuxDesktopKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_backend: Option<LinuxCaptureBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_feedback_available: Option<bool>,
    pub shortcut: SnapShotShortcut,
    pub shortcut_registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_pending: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_can_retry: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_label: Option<String>,
    pub shortcut_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_binding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_config_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_action_registered: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gnome_extension: Option<DesktopCaptureExtensionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kde_helper: Option<DesktopCaptureHelperState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyprland_helper: Option<DesktopCaptureHelperState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_permissions: Option<MacSnapShotPermissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_verified: Option<bool>,
    pub message: Option<String>,
}

/// Wire-compatible shortcut availability response matching `DesktopSnapShotShortcutAvailability`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSnapShotShortcutAvailability {
    pub available: bool,
    pub message: Option<String>,
}

/// Wire-compatible SnapShot event emitted over `desktop:snap-shot-event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum DesktopSnapShotEvent {
    Requested {
        id: String,
    },
    Started {
        id: String,
    },
    Ready {
        id: String,
    },
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    ShortcutChanged,
}

/// Window metadata captured alongside a screenshot (`packages/contracts/src/chatAttachment.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapShotSource {
    pub kind: String,
    pub captured_at: String,
    pub app_name: String,
    pub window_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessible_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_icon_data_url: Option<String>,
}

impl SnapShotSource {
    /// Creates a minimal valid [`SnapShotSource`] timestamped at the current UTC instant.
    #[must_use]
    pub fn new(app_name: impl Into<String>, window_title: impl Into<String>) -> Self {
        let app_name = app_name.into();
        let trimmed_app = app_name.trim();
        let resolved_app = if trimmed_app.is_empty() {
            "Window".to_owned()
        } else {
            trimmed_app.to_owned()
        };
        Self {
            kind: "snap-shot".to_owned(),
            captured_at: Utc::now().to_rfc3339(),
            app_name: resolved_app,
            window_title: window_title.into().trim().to_owned(),
            accessible_text: None,
            accessibility: None,
            app_identifier: None,
            app_icon_data_url: None,
        }
    }
}

/// Pending captured screenshot descriptor matching `DesktopPendingSnapShot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPendingSnapShot {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub source: SnapShotSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// Full captured screenshot payload matching `DesktopSnapShot`, including base64 data URL and
/// parsed PNG dimensions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSnapShot {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub source: SnapShotSource,
    pub data_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl DesktopSnapShot {
    /// Returns the raw base64 payload stripped of its `data:<mime>;base64,` prefix.
    #[must_use]
    pub fn base64_payload(&self) -> &str {
        self.data_url
            .split_once(";base64,")
            .map_or(self.data_url.as_str(), |(_, data)| data)
    }
}

/// Viewport rectangle for the SnapShot landing animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapShotViewportFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Optional display metadata for the SnapShot animation overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapShotAnimationDetails {
    pub app_name: String,
    pub window_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_icon_data_url: Option<String>,
}

/// Wire-compatible landing animation target matching `DesktopSnapShotAnimationDestination`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSnapShotAnimationDestination {
    pub id: String,
    pub viewport_frame: SnapShotViewportFrame,
    pub background_color: String,
    pub border_color: String,
    pub border_width: f64,
    pub corner_radius: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<SnapShotAnimationDetails>,
}

/// Strictly validates a SnapShot identifier, rejecting path traversal (`..`, `/`, `\`), NUL bytes,
/// dots, whitespace, and oversized strings.
pub fn validate_snap_shot_id(id: &str) -> DesktopResult<&str> {
    if id.is_empty() || id.len() > MAX_SNAPSHOT_ID_LEN {
        return Err(DesktopError::InvalidInput(
            "SnapShot ID must be between 1 and 64 characters.".to_owned(),
        ));
    }
    if id.contains("..") || id.contains(['/', '\\', '\0', '.']) {
        return Err(DesktopError::InvalidInput(format!(
            "Invalid SnapShot ID '{id}': path separators and traversal segments are forbidden."
        )));
    }
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(DesktopError::InvalidInput(format!(
            "Invalid SnapShot ID '{id}': only ASCII letters, digits, '-' and '_' are allowed."
        )));
    }
    Ok(id)
}

/// Extracts `(width, height)` from a PNG IHDR chunk without decoding pixels.
#[must_use]
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 {
        return None;
    }
    if bytes.get(..8) != Some(PNG_SIGNATURE.as_slice()) {
        return None;
    }
    if bytes.get(12..16) != Some(b"IHDR".as_slice()) {
        return None;
    }
    let width_bytes: [u8; 4] = bytes.get(16..20)?.try_into().ok()?;
    let height_bytes: [u8; 4] = bytes.get(20..24)?.try_into().ok()?;
    let width = u32::from_be_bytes(width_bytes);
    let height = u32::from_be_bytes(height_bytes);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Manages pending captured screenshots, animation destinations, shortcut suppression, and
/// compositor config previews rooted under an explicit `state_dir`.
pub struct SnapShotManager {
    state_dir: PathBuf,
    backend: CaptureBackendKind,
    app_id: String,
    shortcut: RwLock<SnapShotShortcut>,
    shortcut_suppressed: AtomicBool,
    shortcut_registered: AtomicBool,
    shortcut_verified: AtomicBool,
    mac_permissions: RwLock<MacSnapShotPermissions>,
    last_message: RwLock<Option<String>>,
    animations: DashMap<String, DesktopSnapShotAnimationDestination>,
    pending_previews: DashMap<String, DesktopCaptureConfigPreview>,
}

impl SnapShotManager {
    /// Creates a manager rooted at `state_dir`, detecting the current host capture backend.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self::with_backend(state_dir, detect_current_capture_backend())
    }

    /// Creates a manager rooted at `state_dir` pinned to an explicit `backend` (ideal for tests).
    #[must_use]
    pub fn with_backend(state_dir: impl Into<PathBuf>, backend: CaptureBackendKind) -> Self {
        Self {
            state_dir: state_dir.into(),
            backend,
            app_id: DEFAULT_APP_ID.to_owned(),
            shortcut: RwLock::new(SnapShotShortcut::BothShiftKeys),
            shortcut_suppressed: AtomicBool::new(false),
            shortcut_registered: AtomicBool::new(false),
            shortcut_verified: AtomicBool::new(false),
            mac_permissions: RwLock::new(MacSnapShotPermissions {
                screen_recording: false,
                accessibility: false,
            }),
            last_message: RwLock::new(None),
            animations: DashMap::new(),
            pending_previews: DashMap::new(),
        }
    }

    /// Directory where pending screenshot PNGs and metadata JSON files are persisted
    /// (`<state_dir>/snapshots`).
    #[must_use]
    pub fn snapshots_dir(&self) -> PathBuf {
        self.state_dir.join(SNAPSHOT_DIR_NAME)
    }

    /// Detected or configured capture backend for this manager.
    #[must_use]
    pub const fn backend(&self) -> CaptureBackendKind {
        self.backend
    }

    /// Updates whether the global SnapShot capture shortcut is temporarily suppressed.
    pub fn set_shortcut_suppressed(&self, suppressed: bool) {
        self.shortcut_suppressed.store(suppressed, Ordering::SeqCst);
    }

    /// Returns whether the global SnapShot capture shortcut is currently suppressed.
    #[must_use]
    pub fn is_shortcut_suppressed(&self) -> bool {
        self.shortcut_suppressed.load(Ordering::SeqCst)
    }

    /// Persists a newly captured screenshot into `<state_dir>/snapshots/` atomically.
    pub fn add_pending(
        &self,
        id: Option<&str>,
        png_bytes: &[u8],
        source: SnapShotSource,
    ) -> DesktopResult<DesktopPendingSnapShot> {
        let resolved_id = match id {
            Some(explicit) => validate_snap_shot_id(explicit)?.to_owned(),
            None => Uuid::new_v4().to_string(),
        };

        if png_bytes.is_empty() || png_bytes.len() > MAX_PNG_BYTES {
            return Err(DesktopError::InvalidInput(
                "Captured snapshot image must be non-empty and under 32 MiB.".to_owned(),
            ));
        }

        let dir = self.snapshots_dir();
        fs::create_dir_all(&dir)?;

        let dimensions = parse_png_dimensions(png_bytes);
        let safe_timestamp = source.captured_at.replace(':', "-");
        let pending = DesktopPendingSnapShot {
            id: resolved_id.clone(),
            name: format!("window-{safe_timestamp}.png"),
            mime_type: DEFAULT_MIME_TYPE.to_owned(),
            size_bytes: u64::try_from(png_bytes.len()).unwrap_or(u64::MAX),
            source,
            width: dimensions.map(|(w, _)| w),
            height: dimensions.map(|(_, h)| h),
        };

        let image_path = dir.join(format!("{resolved_id}.png"));
        let image_tmp = dir.join(format!("{resolved_id}.{}.tmp.png", Uuid::new_v4()));
        let meta_path = dir.join(format!("{resolved_id}.json"));
        let meta_tmp = dir.join(format!("{resolved_id}.{}.json.tmp", Uuid::new_v4()));

        fs::write(&image_tmp, png_bytes)?;
        if let Err(err) = fs::rename(&image_tmp, &image_path) {
            let _ = fs::remove_file(&image_tmp);
            return Err(DesktopError::Io(err));
        }

        let meta_json = serde_json::to_vec(&pending)?;
        if let Err(err) = fs::write(&meta_tmp, &meta_json) {
            let _ = fs::remove_file(&meta_tmp);
            let _ = fs::remove_file(&image_path);
            return Err(DesktopError::Io(err));
        }
        if let Err(err) = fs::rename(&meta_tmp, &meta_path) {
            let _ = fs::remove_file(&meta_tmp);
            let _ = fs::remove_file(&image_path);
            return Err(DesktopError::Io(err));
        }

        Ok(pending)
    }

    /// Lists all pending captured screenshots sorted chronologically by `source.captured_at`.
    pub fn list_pending(&self) -> DesktopResult<Vec<DesktopPendingSnapShot>> {
        let dir = self.snapshots_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(DesktopError::Io(err)),
        };

        let mut pending = Vec::new();
        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !name_str.ends_with(".json") || name_str.ends_with(".json.tmp") {
                continue;
            }
            let Some(id_stem) = name_str.strip_suffix(".json") else {
                continue;
            };
            if validate_snap_shot_id(id_stem).is_err() {
                continue;
            }
            if !dir.join(format!("{id_stem}.png")).is_file() {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Ok(item) = serde_json::from_str::<DesktopPendingSnapShot>(&raw)
                && item.id == id_stem
            {
                pending.push(item);
            }
        }

        pending.sort_by(|left, right| {
            left.source
                .captured_at
                .cmp(&right.source.captured_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(pending)
    }

    /// Reads one pending snapshot by validated ID, returning its base64 data URL, MIME type,
    /// dimensions, and source metadata.
    pub fn read(&self, id: &str) -> DesktopResult<DesktopSnapShot> {
        let valid_id = validate_snap_shot_id(id)?;
        let dir = self.snapshots_dir();
        let meta_path = dir.join(format!("{valid_id}.json"));
        let image_path = dir.join(format!("{valid_id}.png"));

        let raw_meta = fs::read_to_string(&meta_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                DesktopError::NotFound(format!("SnapShot '{valid_id}' was not found."))
            } else {
                DesktopError::Io(err)
            }
        })?;
        let metadata: DesktopPendingSnapShot = serde_json::from_str(&raw_meta)?;

        let png_bytes = fs::read(&image_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                DesktopError::NotFound(format!("SnapShot image '{valid_id}' was not found."))
            } else {
                DesktopError::Io(err)
            }
        })?;

        let dimensions = parse_png_dimensions(&png_bytes);
        let width = dimensions.map(|(w, _)| w).or(metadata.width);
        let height = dimensions.map(|(_, h)| h).or(metadata.height);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let data_url = format!("data:{};base64,{encoded}", metadata.mime_type);

        Ok(DesktopSnapShot {
            id: metadata.id,
            name: metadata.name,
            mime_type: metadata.mime_type,
            size_bytes: u64::try_from(png_bytes.len()).unwrap_or(metadata.size_bytes),
            source: metadata.source,
            data_url,
            width,
            height,
        })
    }

    /// Records the landing animation destination for a pending snapshot.
    pub fn set_animation_destination(
        &self,
        destination: DesktopSnapShotAnimationDestination,
    ) -> DesktopResult<()> {
        let valid_id = validate_snap_shot_id(&destination.id)?.to_owned();
        if !destination.viewport_frame.x.is_finite()
            || !destination.viewport_frame.y.is_finite()
            || !destination.viewport_frame.width.is_finite()
            || !destination.viewport_frame.height.is_finite()
            || destination.viewport_frame.width <= 0.0
            || destination.viewport_frame.height <= 0.0
            || !destination.border_width.is_finite()
            || destination.border_width < 0.0
            || !destination.corner_radius.is_finite()
            || destination.corner_radius < 0.0
        {
            return Ok(());
        }
        self.animations.insert(valid_id, destination);
        Ok(())
    }

    /// Returns the currently recorded animation destination for `id`, if any.
    #[must_use]
    pub fn animation_destination(&self, id: &str) -> Option<DesktopSnapShotAnimationDestination> {
        self.animations.get(id).map(|entry| entry.value().clone())
    }

    /// Dismisses any active landing animation tracking for `id`.
    pub fn dismiss_animation(&self, id: &str) -> DesktopResult<()> {
        let valid_id = validate_snap_shot_id(id)?;
        self.animations.remove(valid_id);
        Ok(())
    }

    /// Acknowledges a pending snapshot, dismissing its animation state and deleting its files.
    pub fn acknowledge(&self, id: &str) -> DesktopResult<()> {
        let valid_id = validate_snap_shot_id(id)?;
        self.animations.remove(valid_id);

        let dir = self.snapshots_dir();
        for file_name in [
            format!("{valid_id}.png"),
            format!("{valid_id}.json"),
            format!("{valid_id}.tmp.png"),
            format!("{valid_id}.json.tmp"),
        ] {
            let path = dir.join(file_name);
            if let Err(err) = fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(DesktopError::Io(err));
            }
        }

        Ok(())
    }

    /// Handles a request for OS capture permissions (screen recording and optional accessibility).
    pub fn request_permissions(&self, include_accessibility: bool) -> DesktopResult<()> {
        if self.backend != CaptureBackendKind::MacOs {
            return Ok(());
        }
        let perms = *self.mac_permissions.read();
        let message = if !perms.screen_recording && include_accessibility && !perms.accessibility {
            Some(
                "Allow Accessibility and Screen Recording in System Settings, then restart Romulus."
                    .to_owned(),
            )
        } else if !perms.screen_recording {
            Some("Allow Screen Recording in System Settings, then restart Romulus.".to_owned())
        } else if include_accessibility && !perms.accessibility {
            Some("Allow Accessibility in System Settings, then restart Romulus.".to_owned())
        } else {
            None
        };
        tracing::debug!(
            screen_recording = perms.screen_recording,
            accessibility = perms.accessibility,
            include_accessibility,
            "macOS SnapShot permissions requested"
        );
        *self.last_message.write() = message;
        Ok(())
    }

    /// Checks availability of `shortcut` for this manager's capture backend.
    #[must_use]
    pub fn check_shortcut(
        &self,
        shortcut: &SnapShotShortcut,
    ) -> DesktopSnapShotShortcutAvailability {
        check_snap_shot_shortcut_for_backend(shortcut, self.backend)
    }

    /// Computes the current [`DesktopSnapShotState`] for the frontend settings and coordinator UI.
    #[must_use]
    pub fn state(&self, resource_dir: Option<&Path>) -> DesktopSnapShotState {
        let mode = self.backend.mode();
        let shortcut = self.shortcut.read().clone();
        let shortcut_registered = self.shortcut_registered.load(Ordering::SeqCst);
        let shortcut_verified = Some(self.shortcut_verified.load(Ordering::SeqCst));
        let data_home = dirs::data_local_dir().unwrap_or_else(|| self.state_dir.clone());
        let config_home = dirs::config_dir().unwrap_or_else(|| self.state_dir.clone());

        let shortcut_config_path = default_capture_config_path(self.backend, &config_home)
            .map(|path| path.to_string_lossy().into_owned());
        let shortcut_binding = match self.backend {
            CaptureBackendKind::LinuxHyprland => {
                format_hyprland_binding(&self.app_id, DEFAULT_CAPTURE_SHORTCUT).ok()
            }
            CaptureBackendKind::LinuxNiri => Some(format!(
                "Ctrl+Shift+2 repeat=false {{ spawn \"gdbus\" \"call\" \"--session\" \"--dest\" \"{}.SnapShot\" \"--object-path\" \"/com/t3tools/SnapShot\" \"--method\" \"com.t3tools.SnapShot.Capture\"; }}",
                self.app_id
            )),
            CaptureBackendKind::MacOs
            | CaptureBackendKind::Windows
            | CaptureBackendKind::LinuxKde
            | CaptureBackendKind::LinuxGnome
            | CaptureBackendKind::Unsupported => None,
        };

        let gnome_extension = if self.backend == CaptureBackendKind::LinuxGnome {
            let bundle_dir = resource_dir.map(|dir| dir.join("gnome-extension"));
            Some(inspect_gnome_extension(bundle_dir.as_deref(), &data_home))
        } else {
            None
        };
        let kde_helper = if self.backend == CaptureBackendKind::LinuxKde {
            inspect_linux_helper(self.backend, &data_home)
        } else {
            None
        };
        let hyprland_helper = if self.backend == CaptureBackendKind::LinuxHyprland {
            inspect_linux_helper(self.backend, &data_home)
        } else {
            None
        };
        let mac_permissions = if self.backend == CaptureBackendKind::MacOs {
            Some(*self.mac_permissions.read())
        } else {
            None
        };

        let default_message = if mode == DesktopSnapShotMode::Unavailable {
            if std::env::consts::OS == "linux" {
                Some(
                    "SnapShots require a Wayland session. X11 capture is not supported.".to_owned(),
                )
            } else {
                Some("SnapShots are not supported on this platform.".to_owned())
            }
        } else {
            None
        };
        let message = self.last_message.read().clone().or(default_message);

        DesktopSnapShotState {
            mode,
            windows: (self.backend == CaptureBackendKind::Windows).then_some(true),
            linux_desktop: self.backend.linux_desktop(),
            linux_backend: self.backend.linux_backend(),
            linux_feedback_available: (mode == DesktopSnapShotMode::Portal).then_some(false),
            shortcut,
            shortcut_registered,
            shortcut_pending: None,
            shortcut_can_retry: None,
            shortcut_label: None,
            shortcut_message: None,
            shortcut_binding,
            shortcut_config_path,
            shortcut_action_registered: None,
            gnome_extension,
            kde_helper,
            hyprland_helper,
            mac_permissions,
            shortcut_verified,
            message,
        }
    }

    /// Executes a SnapShot platform setup action (`install-extension`, `install-kde-helper`, etc.).
    pub fn setup(
        &self,
        action: DesktopSnapShotSetupAction,
        resource_dir: Option<&Path>,
        data_home_override: Option<&Path>,
    ) -> DesktopResult<()> {
        let data_home = data_home_override
            .map(Path::to_path_buf)
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| self.state_dir.clone());

        match action {
            DesktopSnapShotSetupAction::InstallExtension => {
                if self.backend != CaptureBackendKind::LinuxGnome {
                    return Err(DesktopError::Unavailable(
                        "Extension setup requires a GNOME Wayland session.".to_owned(),
                    ));
                }
                let bundle_dir = resource_dir
                    .map(|dir| dir.join("gnome-extension"))
                    .filter(|dir| dir.is_dir())
                    .ok_or_else(|| {
                        DesktopError::Unavailable(
                            "The bundled GNOME extension directory is missing from this build."
                                .to_owned(),
                        )
                    })?;
                let _ = install_gnome_extension_bundle(&bundle_dir, &data_home)?;
                Ok(())
            }
            DesktopSnapShotSetupAction::EnableExtension
            | DesktopSnapShotSetupAction::DisableExtension => {
                if self.backend != CaptureBackendKind::LinuxGnome {
                    return Err(DesktopError::Unavailable(
                        "Extension setup requires a GNOME Wayland session.".to_owned(),
                    ));
                }
                Ok(())
            }
            DesktopSnapShotSetupAction::InstallKdeHelper
            | DesktopSnapShotSetupAction::RemoveKdeHelper => {
                if self.backend != CaptureBackendKind::LinuxKde {
                    return Err(DesktopError::Unavailable(
                        "Helper setup requires a KDE Plasma Wayland session.".to_owned(),
                    ));
                }
                Ok(())
            }
            DesktopSnapShotSetupAction::InstallHyprlandHelper
            | DesktopSnapShotSetupAction::RemoveHyprlandHelper => {
                if self.backend != CaptureBackendKind::LinuxHyprland {
                    return Err(DesktopError::Unavailable(
                        "Helper setup requires a Hyprland Wayland session.".to_owned(),
                    ));
                }
                Ok(())
            }
            DesktopSnapShotSetupAction::TestMacCapture
            | DesktopSnapShotSetupAction::AllowScreenRecording
            | DesktopSnapShotSetupAction::AllowAccessibility => {
                if self.backend != CaptureBackendKind::MacOs {
                    return Err(DesktopError::Unavailable(
                        "This setup action requires macOS.".to_owned(),
                    ));
                }
                self.request_permissions(action == DesktopSnapShotSetupAction::AllowAccessibility)
            }
            DesktopSnapShotSetupAction::RetryShortcut => {
                self.shortcut_verified.store(false, Ordering::SeqCst);
                Ok(())
            }
        }
    }

    /// Generates and caches a config patch preview so only an exact preview can later be applied.
    pub fn preview_config(
        &self,
        request: &DesktopCaptureConfigRequest,
        config_path_override: Option<&Path>,
    ) -> DesktopResult<Option<DesktopCaptureConfigPreview>> {
        let config_path = match config_path_override {
            Some(path) => path.to_path_buf(),
            None => {
                let config_home = dirs::config_dir().ok_or_else(|| {
                    DesktopError::Unavailable("Could not resolve user config directory.".to_owned())
                })?;
                default_capture_config_path(self.backend, &config_home).ok_or_else(|| {
                    DesktopError::Unavailable(
                        "Config setup requires a Hyprland, KDE Plasma, or Niri Wayland session."
                            .to_owned(),
                    )
                })?
            }
        };

        let preview = preview_capture_config(self.backend, &config_path, &self.app_id, request)?;
        self.pending_previews
            .insert(preview.id.clone(), preview.clone());
        Ok(Some(preview))
    }

    /// Applies and consumes a previously cached config preview by `preview_id`.
    pub fn apply_config(&self, preview_id: &str) -> DesktopResult<DesktopCaptureConfigApplied> {
        let valid_id = validate_snap_shot_id(preview_id)?;
        let Some((_, preview)) = self.pending_previews.remove(valid_id) else {
            return Err(DesktopError::NotFound(
                "This preview expired. Review changes again before saving.".to_owned(),
            ));
        };
        let applied = apply_capture_config(&preview)?;
        if applied.backup_path.is_some() {
            self.shortcut_verified.store(false, Ordering::SeqCst);
        }
        Ok(applied)
    }
}

static SNAPSHOT_MANAGERS: OnceLock<DashMap<PathBuf, Arc<SnapShotManager>>> = OnceLock::new();

/// Resolves or initializes the [`SnapShotManager`] scoped to `state.state_dir()`.
#[must_use]
pub fn manager_for_state(state: &DesktopState) -> Arc<SnapShotManager> {
    let registry = SNAPSHOT_MANAGERS.get_or_init(DashMap::new);
    let dir = state.state_dir().clone();
    registry
        .entry(dir.clone())
        .or_insert_with(|| Arc::new(SnapShotManager::new(dir)))
        .value()
        .clone()
}
