//! Platform and compositor detection, shortcut parsing, and config patching for SnapShots.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::snapshot::{
    CaptureConfigOperation, DesktopCaptureConfigApplied, DesktopCaptureConfigPreview,
    DesktopCaptureConfigRequest, DesktopCaptureExtensionState, DesktopCaptureExtensionStatus,
    DesktopCaptureHelperState, DesktopCaptureHelperStatus, DesktopSnapShotMode,
    DesktopSnapShotShortcutAvailability, LinuxCaptureBackend, LinuxDesktopKind, SnapShotKeyChord,
    SnapShotModifier, SnapShotShortcut,
};

/// Canonical Romulus desktop application identifier used in compositor bindings.
pub const DEFAULT_APP_ID: &str = "com.lucasram20.romulus";

/// Default capture shortcut chord used when generating compositor bindings.
pub const DEFAULT_CAPTURE_SHORTCUT: &str = "Ctrl+Shift+2";

/// Bundled native helper binary for Hyprland Wayland window capture.
pub const HYPRLAND_CAPTURE_EXECUTABLE: &str = "t3-hyprland-snap-shot";

/// Bundled native helper binary for KDE Plasma Wayland window capture.
pub const KDE_CAPTURE_EXECUTABLE: &str = "t3-kde-snap-shot";

/// GNOME Shell extension UUID shipped under `apps/desktop-tauri/gnome-extension`.
pub const GNOME_EXTENSION_UUID: &str = "snap-shot@t3.codes";

/// Global shortcut action name registered with Hyprland (`<appId>:capture-window`).
pub const HYPRLAND_CAPTURE_ACTION: &str = "capture-window";

const MAX_CONFIG_FILE_BYTES: usize = 1024 * 1024;
const MAX_SHORTCUT_LENGTH: usize = 80;
const KDE_FRIENDLY_NAME: &str = "Romulus SnapShots";
const KDE_ACTION_KEY: &str = "capture-window";
const KDE_ACTION_LABEL: &str = "Take SnapShot";
const WAYLAND_MODIFIER_PAIR_UNAVAILABLE_MESSAGE: &str = "Modifier-pair shortcuts aren't available in this Wayland session. Choose another shortcut or use Take snapshot from the command palette.";

/// Detected desktop compositor or native OS capture backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureBackendKind {
    MacOs,
    Windows,
    LinuxHyprland,
    LinuxKde,
    LinuxGnome,
    LinuxNiri,
    Unsupported,
}

impl CaptureBackendKind {
    /// Maps the backend to the wire-level [`DesktopSnapShotMode`].
    #[must_use]
    pub const fn mode(self) -> DesktopSnapShotMode {
        match self {
            Self::MacOs | Self::Windows => DesktopSnapShotMode::Direct,
            Self::LinuxHyprland | Self::LinuxKde | Self::LinuxGnome | Self::LinuxNiri => {
                DesktopSnapShotMode::Portal
            }
            Self::Unsupported => DesktopSnapShotMode::Unavailable,
        }
    }

    /// Returns the Linux desktop family when running under a supported Linux Wayland session.
    #[must_use]
    pub const fn linux_desktop(self) -> Option<LinuxDesktopKind> {
        match self {
            Self::LinuxHyprland => Some(LinuxDesktopKind::Hyprland),
            Self::LinuxKde => Some(LinuxDesktopKind::Kde),
            Self::LinuxGnome => Some(LinuxDesktopKind::Gnome),
            Self::LinuxNiri => Some(LinuxDesktopKind::Niri),
            Self::MacOs | Self::Windows | Self::Unsupported => None,
        }
    }

    /// Returns the wire-level [`LinuxCaptureBackend`] when applicable.
    #[must_use]
    pub const fn linux_backend(self) -> Option<LinuxCaptureBackend> {
        match self {
            Self::LinuxHyprland => Some(LinuxCaptureBackend::Hyprland),
            Self::LinuxKde => Some(LinuxCaptureBackend::Kde),
            Self::LinuxGnome => Some(LinuxCaptureBackend::GnomeExtension),
            Self::LinuxNiri => Some(LinuxCaptureBackend::Niri),
            Self::MacOs | Self::Windows | Self::Unsupported => None,
        }
    }

    /// Returns the bundled native helper executable name, when this backend uses one.
    #[must_use]
    pub const fn helper_executable(self) -> Option<&'static str> {
        match self {
            Self::LinuxHyprland => Some(HYPRLAND_CAPTURE_EXECUTABLE),
            Self::LinuxKde => Some(KDE_CAPTURE_EXECUTABLE),
            Self::MacOs
            | Self::Windows
            | Self::LinuxGnome
            | Self::LinuxNiri
            | Self::Unsupported => None,
        }
    }
}

/// Pure platform and Wayland compositor detector for SnapShot capture backends.
///
/// Distinguishes `MacOs`, `Windows`, `LinuxHyprland`, `LinuxKde`, `LinuxGnome`, `LinuxNiri`,
/// and `Unsupported` (including X11 or headless Linux sessions without Wayland).
#[must_use]
pub fn detect_capture_backend(
    os: &str,
    xdg_current_desktop: Option<&str>,
    wayland_display: Option<&str>,
    hyprland_sig: Option<&str>,
) -> CaptureBackendKind {
    let normalized_os = os.trim().to_ascii_lowercase();
    match normalized_os.as_str() {
        "macos" | "darwin" => return CaptureBackendKind::MacOs,
        "windows" | "win32" => return CaptureBackendKind::Windows,
        "linux" => {}
        _ => return CaptureBackendKind::Unsupported,
    }

    let has_hyprland_sig = hyprland_sig.is_some_and(|sig| !sig.trim().is_empty());
    let has_wayland = wayland_display.is_some_and(|disp| !disp.trim().is_empty());
    let desktops: Vec<String> = xdg_current_desktop
        .unwrap_or_default()
        .split(':')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect();

    if has_hyprland_sig || (has_wayland && desktops.iter().any(|entry| entry == "hyprland")) {
        return CaptureBackendKind::LinuxHyprland;
    }

    if !has_wayland {
        return CaptureBackendKind::Unsupported;
    }

    if desktops
        .iter()
        .any(|entry| matches!(entry.as_str(), "kde" | "plasma" | "kde-plasma"))
    {
        return CaptureBackendKind::LinuxKde;
    }

    if desktops
        .iter()
        .any(|entry| entry == "gnome" || entry.starts_with("gnome-"))
    {
        return CaptureBackendKind::LinuxGnome;
    }

    if desktops.iter().any(|entry| entry == "niri") {
        return CaptureBackendKind::LinuxNiri;
    }

    CaptureBackendKind::Unsupported
}

/// Detects the capture backend for the current live host process environment.
#[must_use]
pub fn detect_current_capture_backend() -> CaptureBackendKind {
    let xdg_current_desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let hyprland_sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
    detect_capture_backend(
        std::env::consts::OS,
        xdg_current_desktop.as_deref(),
        wayland_display.as_deref(),
        hyprland_sig.as_deref(),
    )
}

/// Normalized shortcut representation for Linux compositor config files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositorShortcut {
    /// Human-readable canonical shortcut label (e.g. `Ctrl+Shift+2`).
    pub label: String,
    /// Hyprland space-separated modifier list (e.g. `CTRL SHIFT`).
    pub hyprland_modifiers: String,
    /// KDE `kglobalshortcutsrc` shortcut spelling (e.g. `Ctrl+Shift+2`, `Meta+Shift+2`).
    pub kde_binding: String,
    /// Uppercase key symbol (e.g. `2`, `Y`, `F12`).
    pub key: String,
}

/// Parses a human-readable shortcut string (e.g. `"Ctrl+Shift+2"`) into a [`SnapShotKeyChord`].
pub fn parse_shortcut_combo(input: &str) -> DesktopResult<SnapShotKeyChord> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "Shortcut cannot be empty.".to_owned(),
        ));
    }
    if trimmed.len() > MAX_SHORTCUT_LENGTH {
        return Err(DesktopError::InvalidInput(
            "Shortcut exceeds maximum length of 80 characters.".to_owned(),
        ));
    }
    if trimmed.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '"' | '\'' | ';' | ',' | '\\' | '{' | '}' | '#' | '`' | '$'
            )
    }) {
        return Err(DesktopError::InvalidInput(
            "Shortcut contains unsupported characters.".to_owned(),
        ));
    }

    let mut meta_key = false;
    let mut ctrl_key = false;
    let mut shift_key = false;
    let mut alt_key = false;
    let mut mod_key = false;
    let mut key: Option<String> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            return Err(DesktopError::InvalidInput(
                "Shortcut contains an empty key token.".to_owned(),
            ));
        }
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => {
                if ctrl_key {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut repeats the Ctrl modifier.".to_owned(),
                    ));
                }
                ctrl_key = true;
            }
            "alt" | "option" => {
                if alt_key {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut repeats the Alt modifier.".to_owned(),
                    ));
                }
                alt_key = true;
            }
            "shift" => {
                if shift_key {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut repeats the Shift modifier.".to_owned(),
                    ));
                }
                shift_key = true;
            }
            "meta" | "super" | "cmd" | "command" | "logo" | "win" => {
                if meta_key {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut repeats the Super/Meta modifier.".to_owned(),
                    ));
                }
                meta_key = true;
            }
            "mod" | "commandorcontrol" | "cmdorctrl" => {
                if mod_key {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut repeats the Mod modifier.".to_owned(),
                    ));
                }
                mod_key = true;
            }
            _ => {
                if key.is_some() {
                    return Err(DesktopError::InvalidInput(
                        "Shortcut must specify exactly one non-modifier key.".to_owned(),
                    ));
                }
                if !is_valid_shortcut_key(&lower) {
                    return Err(DesktopError::InvalidInput(format!(
                        "Unsupported shortcut key '{part}'."
                    )));
                }
                key = Some(if lower == "space" {
                    " ".to_owned()
                } else {
                    lower
                });
            }
        }
    }

    let Some(resolved_key) = key else {
        return Err(DesktopError::InvalidInput(
            "Shortcut requires a key in addition to modifiers.".to_owned(),
        ));
    };

    if !(meta_key || ctrl_key || shift_key || alt_key || mod_key) {
        return Err(DesktopError::InvalidInput(
            "Snapshot shortcut requires at least one modifier.".to_owned(),
        ));
    }

    Ok(SnapShotKeyChord {
        key: resolved_key,
        meta_key,
        ctrl_key,
        shift_key,
        alt_key,
        mod_key,
    })
}

fn is_valid_shortcut_key(lower: &str) -> bool {
    if is_compositor_key(lower) {
        return true;
    }
    matches!(
        lower,
        "space"
            | "tab"
            | "enter"
            | "return"
            | "escape"
            | "esc"
            | "backspace"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
            | "arrowup"
            | "arrowdown"
            | "arrowleft"
            | "arrowright"
    )
}

fn is_compositor_key(lower: &str) -> bool {
    if lower.len() == 1 {
        return lower
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric());
    }
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(num) = rest.parse::<u8>()
    {
        return (1..=24).contains(&num) && rest == num.to_string();
    }
    false
}

/// Parses and validates a shortcut suitable for Linux compositor config files (`hyprland.conf`,
/// `kglobalshortcutsrc`, `config.kdl`).
pub fn parse_compositor_shortcut(input: &str) -> DesktopResult<CompositorShortcut> {
    let chord = parse_shortcut_combo(input)?;
    if chord.mod_key
        || !is_compositor_key(&chord.key)
        || !(chord.ctrl_key || chord.alt_key || chord.meta_key)
    {
        return Err(DesktopError::InvalidInput(
            "Choose a letter, number, or function key with Ctrl, Alt, or Super.".to_owned(),
        ));
    }

    let mut label_parts: Vec<&str> = Vec::with_capacity(5);
    let mut hypr_mods: Vec<&str> = Vec::with_capacity(4);
    let mut kde_parts: Vec<&str> = Vec::with_capacity(5);

    if chord.ctrl_key {
        label_parts.push("Ctrl");
        hypr_mods.push("CTRL");
        kde_parts.push("Ctrl");
    }
    if chord.alt_key {
        label_parts.push("Alt");
        hypr_mods.push("ALT");
        kde_parts.push("Alt");
    }
    if chord.shift_key {
        label_parts.push("Shift");
        hypr_mods.push("SHIFT");
        kde_parts.push("Shift");
    }
    if chord.meta_key {
        label_parts.push("Super");
        hypr_mods.push("SUPER");
        kde_parts.push("Meta");
    }

    let key_upper = chord.key.to_ascii_uppercase();
    label_parts.push(&key_upper);
    kde_parts.push(&key_upper);

    Ok(CompositorShortcut {
        label: label_parts.join("+"),
        hyprland_modifiers: hypr_mods.join(" "),
        kde_binding: kde_parts.join("+"),
        key: key_upper,
    })
}

/// Checks for well-known system or application conflicts for a single-modifier key chord.
#[must_use]
pub fn snap_shot_shortcut_system_conflict(shortcut: &SnapShotKeyChord) -> Option<String> {
    let modifier_count = [
        shortcut.mod_key,
        shortcut.meta_key,
        shortcut.ctrl_key,
        shortcut.alt_key,
        shortcut.shift_key,
    ]
    .into_iter()
    .filter(|flag| *flag)
    .count();

    if modifier_count != 1 {
        return None;
    }
    if shortcut.shift_key {
        return Some(
            "Shift combinations are used for typing and text selection. Add another modifier."
                .to_owned(),
        );
    }

    let key = shortcut.key.to_ascii_lowercase();
    if shortcut.mod_key {
        let action = match key.as_str() {
            "a" => Some("Select All"),
            "c" => Some("Copy"),
            "f" => Some("Find"),
            "n" => Some("New"),
            "o" => Some("Open"),
            "p" => Some("Print"),
            "q" => Some("Quit"),
            "s" => Some("Save"),
            "t" => Some("New Tab"),
            "v" => Some("Paste"),
            "w" => Some("Close Window"),
            "x" => Some("Cut"),
            "z" => Some("Undo"),
            _ => None,
        };
        if let Some(action) = action {
            return Some(format!("This shortcut is {action} in most apps."));
        }
    }

    if shortcut.ctrl_key && matches!(key.as_str(), "c" | "d" | "z") {
        return Some("This shortcut controls running commands in terminals.".to_owned());
    }
    if shortcut.alt_key && key == "tab" {
        return Some("The system uses Alt+Tab to switch apps.".to_owned());
    }
    if shortcut.meta_key && matches!(key.as_str(), "l" | " " | "space") {
        return Some("The system already uses this shortcut.".to_owned());
    }
    None
}

/// Parses and validates a modifier + key shortcut string for availability.
#[must_use]
pub fn check_shortcut_availability(shortcut: &str) -> DesktopSnapShotShortcutAvailability {
    let chord = match parse_shortcut_combo(shortcut) {
        Ok(chord) => chord,
        Err(err) => {
            return DesktopSnapShotShortcutAvailability {
                available: false,
                message: Some(err.to_string()),
            };
        }
    };

    if let Some(conflict) = snap_shot_shortcut_system_conflict(&chord) {
        return DesktopSnapShotShortcutAvailability {
            available: false,
            message: Some(conflict),
        };
    }

    DesktopSnapShotShortcutAvailability {
        available: true,
        message: None,
    }
}

fn modifier_pair_label(modifier: SnapShotModifier, apple: bool) -> String {
    let name = match (modifier, apple) {
        (SnapShotModifier::Shift, _) => "Shift",
        (SnapShotModifier::Meta, true) => "Command",
        (SnapShotModifier::Meta, false) => "Super",
        (SnapShotModifier::Control, true) => "Control",
        (SnapShotModifier::Control, false) => "Ctrl",
        (SnapShotModifier::Alt, true) => "Option",
        (SnapShotModifier::Alt, false) => "Alt",
    };
    format!("{name} + {name}")
}

fn observed_pair_message(modifier: SnapShotModifier, backend: CaptureBackendKind) -> String {
    let apple = backend == CaptureBackendKind::MacOs;
    let label = modifier_pair_label(modifier, apple);
    let base = format!("{label} is observed and cannot be reserved exclusively.");
    if modifier == SnapShotModifier::Meta && !apple {
        return format!("{base} This key can also open the system's own menu.");
    }
    if modifier == SnapShotModifier::Alt && backend == CaptureBackendKind::Windows {
        return format!("{base} This key can also activate app menu bars.");
    }
    base
}

/// Checks wire-level [`SnapShotShortcut`] availability against a detected [`CaptureBackendKind`].
#[must_use]
pub fn check_snap_shot_shortcut_for_backend(
    shortcut: &SnapShotShortcut,
    backend: CaptureBackendKind,
) -> DesktopSnapShotShortcutAvailability {
    let mode = backend.mode();
    if mode == DesktopSnapShotMode::Unavailable {
        return DesktopSnapShotShortcutAvailability {
            available: false,
            message: Some("SnapShots are not supported on this platform.".to_owned()),
        };
    }
    if backend == CaptureBackendKind::LinuxNiri {
        return DesktopSnapShotShortcutAvailability {
            available: false,
            message: Some(
                "Configure the capture shortcut in your Niri config, not in Romulus.".to_owned(),
            ),
        };
    }
    if backend == CaptureBackendKind::LinuxHyprland {
        return DesktopSnapShotShortcutAvailability {
            available: false,
            message: Some(
                "Change the capture binding in your Hyprland config, then save it.".to_owned(),
            ),
        };
    }

    match shortcut {
        SnapShotShortcut::BothShiftKeys => {
            if mode == DesktopSnapShotMode::Portal {
                return DesktopSnapShotShortcutAvailability {
                    available: false,
                    message: Some(WAYLAND_MODIFIER_PAIR_UNAVAILABLE_MESSAGE.to_owned()),
                };
            }
            DesktopSnapShotShortcutAvailability {
                available: true,
                message: Some(observed_pair_message(SnapShotModifier::Shift, backend)),
            }
        }
        SnapShotShortcut::ModifierPair { modifier } => {
            if mode == DesktopSnapShotMode::Portal {
                return DesktopSnapShotShortcutAvailability {
                    available: false,
                    message: Some(WAYLAND_MODIFIER_PAIR_UNAVAILABLE_MESSAGE.to_owned()),
                };
            }
            DesktopSnapShotShortcutAvailability {
                available: true,
                message: Some(observed_pair_message(*modifier, backend)),
            }
        }
        SnapShotShortcut::KeyChord(chord) => {
            if chord.key.is_empty()
                || !(chord.meta_key
                    || chord.ctrl_key
                    || chord.shift_key
                    || chord.alt_key
                    || chord.mod_key)
            {
                return DesktopSnapShotShortcutAvailability {
                    available: false,
                    message: Some("Snapshot shortcut requires a modifier and a key.".to_owned()),
                };
            }
            let normalized_key = chord.key.to_ascii_lowercase();
            let valid_key = normalized_key == " " || is_valid_shortcut_key(&normalized_key);
            if !valid_key {
                return DesktopSnapShotShortcutAvailability {
                    available: false,
                    message: Some(
                        "This key isn't supported as a capture shortcut. Choose another key."
                            .to_owned(),
                    ),
                };
            }
            if let Some(conflict) = snap_shot_shortcut_system_conflict(chord) {
                return DesktopSnapShotShortcutAvailability {
                    available: false,
                    message: Some(conflict),
                };
            }
            if mode == DesktopSnapShotMode::Portal {
                return DesktopSnapShotShortcutAvailability {
                    available: true,
                    message: Some(
                        "Your desktop will confirm this shortcut when you save it.".to_owned(),
                    ),
                };
            }
            DesktopSnapShotShortcutAvailability {
                available: true,
                message: None,
            }
        }
    }
}

fn validate_app_id(app_id: &str) -> DesktopResult<&str> {
    if app_id.is_empty()
        || !app_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(DesktopError::InvalidInput(
            "Invalid capture application ID.".to_owned(),
        ));
    }
    Ok(app_id)
}

fn detect_newline(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

struct ParsedHyprlandBind {
    line_index: usize,
    normalized_label: Option<String>,
    is_our_action: bool,
}

fn parse_hyprland_bind_line(
    line_index: usize,
    line: &str,
    action: &str,
) -> Option<ParsedHyprlandBind> {
    let without_comment = line.split('#').next().unwrap_or(line).trim();
    if without_comment.is_empty() {
        return None;
    }
    let (lhs, rhs) = without_comment.split_once('=')?;
    let lhs = lhs.trim();
    let suffix = lhs.strip_prefix("bind")?;
    if !suffix.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return None;
    }

    let mut parts = rhs.splitn(4, ',');
    let mods_raw = parts.next()?.trim();
    let key_raw = parts.next()?.trim();
    let dispatcher = parts.next()?.trim();
    let arg = parts.next()?.trim();

    let mut combo_tokens: Vec<&str> = mods_raw.split_whitespace().collect();
    if !key_raw.is_empty() {
        combo_tokens.push(key_raw);
    }
    let combo = combo_tokens.join("+");
    let normalized_label = parse_compositor_shortcut(&combo).ok().map(|s| s.label);
    let is_our_action = dispatcher == "global" && arg == action;

    Some(ParsedHyprlandBind {
        line_index,
        normalized_label,
        is_our_action,
    })
}

/// Generates the canonical Hyprland `bind = ...` line for `app_id` and `shortcut`.
pub fn format_hyprland_binding(app_id: &str, shortcut: &str) -> DesktopResult<String> {
    let app_id = validate_app_id(app_id)?;
    let parsed = parse_compositor_shortcut(shortcut)?;
    Ok(format!(
        "bind = {}, {}, global, {app_id}:{HYPRLAND_CAPTURE_ACTION}",
        parsed.hyprland_modifiers, parsed.key
    ))
}

fn patch_hyprland_conf(
    source: &str,
    app_id: &str,
    operation: CaptureConfigOperation,
    requested_shortcut: Option<&str>,
) -> DesktopResult<(String, String)> {
    let app_id = validate_app_id(app_id)?;
    let action = format!("{app_id}:{HYPRLAND_CAPTURE_ACTION}");
    let newline = detect_newline(source);
    let ends_with_newline = source.ends_with('\n');
    let raw_lines: Vec<&str> = if source.is_empty() {
        Vec::new()
    } else {
        source.lines().collect()
    };

    let parsed_binds: Vec<ParsedHyprlandBind> = raw_lines
        .iter()
        .enumerate()
        .filter_map(|(idx, line)| parse_hyprland_bind_line(idx, line, &action))
        .collect();

    let our_binds: Vec<&ParsedHyprlandBind> = parsed_binds
        .iter()
        .filter(|bind| bind.is_our_action)
        .collect();

    let effective_shortcut = match requested_shortcut {
        Some(req) => parse_compositor_shortcut(req)?,
        None => {
            if let Some(existing_label) = our_binds
                .first()
                .and_then(|bind| bind.normalized_label.as_deref())
            {
                parse_compositor_shortcut(existing_label)?
            } else {
                parse_compositor_shortcut(DEFAULT_CAPTURE_SHORTCUT)?
            }
        }
    };

    let expected_line = format!(
        "bind = {}, {}, global, {action}",
        effective_shortcut.hyprland_modifiers, effective_shortcut.key
    );

    if operation == CaptureConfigOperation::Install
        && our_binds.len() == 1
        && our_binds
            .first()
            .and_then(|bind| bind.normalized_label.as_deref())
            == Some(effective_shortcut.label.as_str())
    {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    if operation == CaptureConfigOperation::Remove && our_binds.is_empty() {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    if operation == CaptureConfigOperation::Install {
        let conflict = parsed_binds.iter().any(|bind| {
            !bind.is_our_action
                && bind.normalized_label.as_deref() == Some(effective_shortcut.label.as_str())
        });
        if conflict {
            return Err(DesktopError::InvalidInput(format!(
                "{} is already used in this config. Choose another shortcut.",
                effective_shortcut.label
            )));
        }
    }

    let remove_indices: Vec<usize> = our_binds.iter().map(|bind| bind.line_index).collect();
    let mut out_lines: Vec<String> = raw_lines
        .iter()
        .enumerate()
        .filter(|(idx, _)| !remove_indices.contains(idx))
        .map(|(_, line)| (*line).to_owned())
        .collect();

    if operation == CaptureConfigOperation::Install {
        out_lines.push(expected_line);
    }

    let mut after = out_lines.join(newline);
    if !after.is_empty() && (ends_with_newline || operation == CaptureConfigOperation::Install) {
        after.push_str(newline);
    }

    Ok((after, effective_shortcut.label))
}

fn kde_section_name(app_id: &str) -> String {
    if app_id.ends_with(".desktop") {
        app_id.to_owned()
    } else {
        format!("{app_id}.desktop")
    }
}

fn parse_ini_section_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    trimmed.strip_prefix('[')?.strip_suffix(']')
}

fn patch_kde_shortcuts_rc(
    source: &str,
    app_id: &str,
    operation: CaptureConfigOperation,
    requested_shortcut: Option<&str>,
) -> DesktopResult<(String, String)> {
    let app_id = validate_app_id(app_id)?;
    let target_section = kde_section_name(app_id);
    let newline = detect_newline(source);
    let ends_with_newline = source.ends_with('\n');
    let lines: Vec<&str> = if source.is_empty() {
        Vec::new()
    } else {
        source.lines().collect()
    };

    let mut section_header_idx: Option<usize> = None;
    let mut section_end_idx: usize = lines.len();
    let mut our_action_indices: Vec<usize> = Vec::new();
    let mut our_existing_shortcut: Option<String> = None;
    let mut has_friendly_name = false;
    let mut other_shortcuts: Vec<String> = Vec::new();

    let mut current_section: Option<&str> = None;
    for (idx, line) in lines.iter().enumerate() {
        if let Some(sec) = parse_ini_section_header(line) {
            if current_section == Some(target_section.as_str()) && section_end_idx == lines.len() {
                section_end_idx = idx;
            }
            if sec == target_section && section_header_idx.is_none() {
                section_header_idx = Some(idx);
            }
            current_section = Some(sec);
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }

        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            if current_section == Some(target_section.as_str()) {
                if key == "_k_friendly_name" {
                    has_friendly_name = true;
                } else if key == KDE_ACTION_KEY {
                    our_action_indices.push(idx);
                    if our_existing_shortcut.is_none() {
                        let active = value.split(',').next().unwrap_or_default().trim();
                        if !active.is_empty() && !active.eq_ignore_ascii_case("none") {
                            our_existing_shortcut = Some(active.to_owned());
                        }
                    }
                }
            } else if key != "_k_friendly_name" {
                let active = value.split(',').next().unwrap_or_default().trim();
                if !active.is_empty()
                    && !active.eq_ignore_ascii_case("none")
                    && let Ok(parsed) = parse_compositor_shortcut(active)
                {
                    other_shortcuts.push(parsed.label);
                }
            }
        }
    }

    let effective_shortcut = match requested_shortcut {
        Some(req) => parse_compositor_shortcut(req)?,
        None => {
            if let Some(existing) = our_existing_shortcut.as_deref() {
                parse_compositor_shortcut(existing)?
            } else {
                parse_compositor_shortcut(DEFAULT_CAPTURE_SHORTCUT)?
            }
        }
    };

    let expected_entry = format!(
        "{KDE_ACTION_KEY}={},{},{KDE_ACTION_LABEL}",
        effective_shortcut.kde_binding, effective_shortcut.kde_binding
    );
    let friendly_line = format!("_k_friendly_name={KDE_FRIENDLY_NAME}");

    if operation == CaptureConfigOperation::Install
        && our_action_indices.len() == 1
        && our_action_indices
            .first()
            .and_then(|idx| lines.get(*idx))
            .is_some_and(|line| line.trim() == expected_entry)
    {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    if operation == CaptureConfigOperation::Remove && section_header_idx.is_none() {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    if operation == CaptureConfigOperation::Install
        && other_shortcuts.contains(&effective_shortcut.label)
    {
        return Err(DesktopError::InvalidInput(format!(
            "{} is already used in this config. Choose another shortcut.",
            effective_shortcut.label
        )));
    }

    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len() + 4);

    match (operation, section_header_idx) {
        (CaptureConfigOperation::Install, Some(sec_start)) => {
            let first_action = our_action_indices.first().copied();
            let mut insert_at = section_end_idx;
            while insert_at > sec_start + 1
                && lines
                    .get(insert_at - 1)
                    .is_some_and(|line| line.trim().is_empty())
            {
                insert_at -= 1;
            }

            for (idx, line) in lines.iter().enumerate() {
                if Some(idx) == first_action {
                    out_lines.push(expected_entry.clone());
                    continue;
                }
                if our_action_indices.contains(&idx) {
                    continue;
                }
                if idx == insert_at && first_action.is_none() {
                    if !has_friendly_name {
                        out_lines.push(friendly_line.clone());
                    }
                    out_lines.push(expected_entry.clone());
                }
                out_lines.push((*line).to_owned());
            }

            if insert_at == lines.len() && first_action.is_none() {
                if !has_friendly_name {
                    out_lines.push(friendly_line);
                }
                out_lines.push(expected_entry);
            }
        }
        (CaptureConfigOperation::Install, None) => {
            out_lines.extend(lines.iter().map(|line| (*line).to_owned()));
            if !out_lines.is_empty() && out_lines.last().is_some_and(|line| !line.trim().is_empty())
            {
                out_lines.push(String::new());
            }
            out_lines.push(format!("[{target_section}]"));
            out_lines.push(friendly_line);
            out_lines.push(expected_entry);
        }
        (CaptureConfigOperation::Remove, Some(sec_start)) => {
            let has_other_keys = lines
                .get(sec_start + 1..section_end_idx)
                .unwrap_or(&[])
                .iter()
                .enumerate()
                .any(|(offset, line)| {
                    let abs_idx = sec_start + 1 + offset;
                    let trimmed = line.trim();
                    !trimmed.is_empty()
                        && !our_action_indices.contains(&abs_idx)
                        && trimmed != friendly_line
                });

            if has_other_keys {
                for (idx, line) in lines.iter().enumerate() {
                    if !our_action_indices.contains(&idx) {
                        out_lines.push((*line).to_owned());
                    }
                }
            } else {
                let mut drop_start = sec_start;
                if drop_start > 0
                    && lines
                        .get(drop_start - 1)
                        .is_some_and(|line| line.trim().is_empty())
                    && section_end_idx == lines.len()
                {
                    drop_start -= 1;
                }
                for (idx, line) in lines.iter().enumerate() {
                    if idx < drop_start || idx >= section_end_idx {
                        out_lines.push((*line).to_owned());
                    }
                }
            }
        }
        (CaptureConfigOperation::Remove, None) => {
            out_lines.extend(lines.iter().map(|line| (*line).to_owned()));
        }
    }

    let mut after = out_lines.join(newline);
    if !after.is_empty() && (ends_with_newline || operation == CaptureConfigOperation::Install) {
        after.push_str(newline);
    }

    Ok((after, effective_shortcut.label))
}

fn patch_niri_kdl(
    source: &str,
    app_id: &str,
    operation: CaptureConfigOperation,
    requested_shortcut: Option<&str>,
) -> DesktopResult<(String, String)> {
    let app_id = validate_app_id(app_id)?;
    let effective_shortcut =
        parse_compositor_shortcut(requested_shortcut.unwrap_or(DEFAULT_CAPTURE_SHORTCUT))?;
    let dest_marker = format!("\"{app_id}.SnapShot\"");
    let binding_line = format!(
        "    {} repeat=false {{ spawn \"gdbus\" \"call\" \"--session\" \"--dest\" \"{app_id}.SnapShot\" \"--object-path\" \"/com/t3tools/SnapShot\" \"--method\" \"com.t3tools.SnapShot.Capture\"; }}",
        effective_shortcut.label
    );
    let newline = detect_newline(source);
    let lines: Vec<&str> = if source.is_empty() {
        Vec::new()
    } else {
        source.lines().collect()
    };

    let existing_indices: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(&dest_marker) && line.contains("com.t3tools.SnapShot"))
        .map(|(idx, _)| idx)
        .collect();

    if operation == CaptureConfigOperation::Install
        && existing_indices.len() == 1
        && existing_indices
            .first()
            .and_then(|idx| lines.get(*idx))
            .is_some_and(|line| line.trim() == binding_line.trim())
    {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    if operation == CaptureConfigOperation::Remove && existing_indices.is_empty() {
        return Ok((source.to_owned(), effective_shortcut.label));
    }

    let mut filtered: Vec<String> = lines
        .iter()
        .enumerate()
        .filter(|(idx, _)| !existing_indices.contains(idx))
        .map(|(_, line)| (*line).to_owned())
        .collect();

    if operation == CaptureConfigOperation::Install {
        if let Some(binds_idx) = filtered
            .iter()
            .position(|line| line.trim_start().starts_with("binds") && line.contains('{'))
            && let Some(close_offset) = filtered
                .get(binds_idx..)
                .unwrap_or(&[])
                .iter()
                .position(|line| line.trim() == "}")
        {
            filtered.insert(binds_idx + close_offset, binding_line);
        } else {
            if !filtered.is_empty() && filtered.last().is_some_and(|line| !line.trim().is_empty()) {
                filtered.push(String::new());
            }
            filtered.push("binds {".to_owned());
            filtered.push(binding_line);
            filtered.push("}".to_owned());
        }
    }

    let mut after = filtered.join(newline);
    if !after.is_empty() {
        after.push_str(newline);
    }
    Ok((after, effective_shortcut.label))
}

fn read_text_config_file(path: &Path) -> DesktopResult<(PathBuf, String)> {
    let metadata = fs::metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            DesktopError::NotFound(format!(
                "Capture config file does not exist: {}",
                path.display()
            ))
        } else {
            DesktopError::Io(err)
        }
    })?;
    if !metadata.is_file() {
        return Err(DesktopError::InvalidInput(format!(
            "Capture config path is not a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_CONFIG_FILE_BYTES as u64 {
        return Err(DesktopError::InvalidInput(
            "Choose a config file smaller than 1 MB.".to_owned(),
        ));
    }

    let resolved = dunce::canonicalize(path)?;
    let bytes = fs::read(&resolved)?;
    if bytes.len() > MAX_CONFIG_FILE_BYTES {
        return Err(DesktopError::InvalidInput(
            "Choose a config file smaller than 1 MB.".to_owned(),
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| DesktopError::InvalidInput("Choose a UTF-8 text config file.".to_owned()))?;
    if text.contains('\0') {
        return Err(DesktopError::InvalidInput(
            "Choose a text config file without NUL bytes.".to_owned(),
        ));
    }
    Ok((resolved, text))
}

/// Computes a non-destructive config patch preview against an explicit `config_path`.
///
/// Supports Hyprland (`hyprland.conf`), KDE (`kglobalshortcutsrc`), and Niri (`config.kdl`).
pub fn preview_capture_config(
    backend: CaptureBackendKind,
    config_path: &Path,
    app_id: &str,
    request: &DesktopCaptureConfigRequest,
) -> DesktopResult<DesktopCaptureConfigPreview> {
    if !matches!(
        backend,
        CaptureBackendKind::LinuxHyprland
            | CaptureBackendKind::LinuxKde
            | CaptureBackendKind::LinuxNiri
    ) {
        return Err(DesktopError::Unavailable(
            "Config patching requires a Hyprland, KDE Plasma, or Niri Wayland session.".to_owned(),
        ));
    }

    let (resolved_path, before) = read_text_config_file(config_path)?;
    let (after, shortcut) = match backend {
        CaptureBackendKind::LinuxHyprland => patch_hyprland_conf(
            &before,
            app_id,
            request.operation,
            request.shortcut.as_deref(),
        )?,
        CaptureBackendKind::LinuxKde => patch_kde_shortcuts_rc(
            &before,
            app_id,
            request.operation,
            request.shortcut.as_deref(),
        )?,
        CaptureBackendKind::LinuxNiri => patch_niri_kdl(
            &before,
            app_id,
            request.operation,
            request.shortcut.as_deref(),
        )?,
        CaptureBackendKind::MacOs
        | CaptureBackendKind::Windows
        | CaptureBackendKind::LinuxGnome
        | CaptureBackendKind::Unsupported => {
            return Err(DesktopError::Unavailable(
                "Config patching is unsupported for this backend.".to_owned(),
            ));
        }
    };

    Ok(DesktopCaptureConfigPreview {
        id: Uuid::new_v4().to_string(),
        path: config_path.to_string_lossy().into_owned(),
        resolved_path: resolved_path.to_string_lossy().into_owned(),
        before,
        after,
        shortcut,
        operation: request.operation,
    })
}

/// Applies a previously generated [`DesktopCaptureConfigPreview`] with drift detection and backup.
///
/// Returns `backup_path: None` when the edit is an idempotent no-op (`before == after`).
pub fn apply_capture_config(
    preview: &DesktopCaptureConfigPreview,
) -> DesktopResult<DesktopCaptureConfigApplied> {
    let target_path = PathBuf::from(&preview.resolved_path);
    let (_, current_text) = read_text_config_file(&target_path)?;
    if current_text != preview.before {
        return Err(DesktopError::InvalidInput(
            "Your config changed since this preview. Review changes again before saving."
                .to_owned(),
        ));
    }

    if preview.before == preview.after {
        return Ok(DesktopCaptureConfigApplied {
            backup_path: None,
            warning: None,
        });
    }

    let parent = target_path.parent().ok_or_else(|| {
        DesktopError::InvalidInput("Config file path has no parent directory.".to_owned())
    })?;
    let file_name = target_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DesktopError::InvalidInput("Invalid config file name.".to_owned()))?;

    let backup_path = parent.join(format!("{file_name}.rom-capture-backup-{}", Uuid::new_v4()));
    let temp_path = parent.join(format!(".{file_name}.rom-capture-{}.tmp", Uuid::new_v4()));

    fs::write(&backup_path, preview.before.as_bytes())?;
    if let Err(err) = fs::write(&temp_path, preview.after.as_bytes()) {
        let _ = fs::remove_file(&temp_path);
        return Err(DesktopError::Io(err));
    }
    if let Err(err) = fs::rename(&temp_path, &target_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(DesktopError::Io(err));
    }

    Ok(DesktopCaptureConfigApplied {
        backup_path: Some(backup_path.to_string_lossy().into_owned()),
        warning: None,
    })
}

/// Resolves the default compositor config path for `backend` under `config_home`.
#[must_use]
pub fn default_capture_config_path(
    backend: CaptureBackendKind,
    config_home: &Path,
) -> Option<PathBuf> {
    match backend {
        CaptureBackendKind::LinuxHyprland => {
            let hypr_dir = config_home.join("hypr");
            let bindings = hypr_dir.join("bindings.conf");
            if bindings.is_file() {
                Some(bindings)
            } else {
                Some(hypr_dir.join("hyprland.conf"))
            }
        }
        CaptureBackendKind::LinuxKde => Some(config_home.join("kglobalshortcutsrc")),
        CaptureBackendKind::LinuxNiri => Some(config_home.join("niri").join("config.kdl")),
        CaptureBackendKind::MacOs
        | CaptureBackendKind::Windows
        | CaptureBackendKind::LinuxGnome
        | CaptureBackendKind::Unsupported => None,
    }
}

#[derive(Debug, Deserialize)]
struct GnomeExtensionMetadata {
    uuid: String,
    version: u64,
}

#[derive(Debug, Deserialize)]
struct GnomeExtensionBundleManifest {
    uuid: String,
    files: Vec<String>,
}

fn read_gnome_metadata(dir: &Path) -> DesktopResult<GnomeExtensionMetadata> {
    let raw = fs::read_to_string(dir.join("metadata.json"))?;
    let meta: GnomeExtensionMetadata = serde_json::from_str(&raw)?;
    if meta.uuid != GNOME_EXTENSION_UUID {
        return Err(DesktopError::InvalidInput(format!(
            "Unexpected GNOME extension UUID '{}'; expected '{GNOME_EXTENSION_UUID}'.",
            meta.uuid
        )));
    }
    Ok(meta)
}

/// Inspects whether the GNOME Shell capture extension is installed in `data_home`.
#[must_use]
pub fn inspect_gnome_extension(
    bundle_dir: Option<&Path>,
    data_home: &Path,
) -> DesktopCaptureExtensionState {
    let target_dir = data_home
        .join("gnome-shell")
        .join("extensions")
        .join(GNOME_EXTENSION_UUID);

    let installed = match fs::symlink_metadata(&target_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return DesktopCaptureExtensionState {
                    status: DesktopCaptureExtensionStatus::Error,
                    message: "The extension installation is not a regular directory. Manage it in GNOME Extensions instead.".to_owned(),
                };
            }
            read_gnome_metadata(&target_dir).ok()
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return DesktopCaptureExtensionState {
                status: DesktopCaptureExtensionStatus::Error,
                message: format!("Could not check GNOME extension setup: {err}"),
            };
        }
    };

    let Some(installed_meta) = installed else {
        return DesktopCaptureExtensionState {
            status: DesktopCaptureExtensionStatus::NotInstalled,
            message: "Install the bundled extension to capture the active window without a picker. No download or administrator password is needed.".to_owned(),
        };
    };

    if let Some(bundle) = bundle_dir
        && let Ok(bundled_meta) = read_gnome_metadata(bundle)
        && installed_meta.version < bundled_meta.version
    {
        return DesktopCaptureExtensionState {
            status: DesktopCaptureExtensionStatus::UpdateRequired,
            message: "A newer extension is bundled with this app. Install it, then sign out and back in to load the update.".to_owned(),
        };
    }

    DesktopCaptureExtensionState {
        status: DesktopCaptureExtensionStatus::Enabled,
        message: "The Romulus extension is installed in your GNOME extensions directory."
            .to_owned(),
    }
}

/// Installs the bundled GNOME Shell extension from `bundle_dir` into `data_home`.
pub fn install_gnome_extension_bundle(
    bundle_dir: &Path,
    data_home: &Path,
) -> DesktopResult<PathBuf> {
    let bundled_meta = read_gnome_metadata(bundle_dir)?;
    let files: Vec<String> = {
        let manifest_path = bundle_dir.join("bundle.json");
        if manifest_path.is_file() {
            let manifest: GnomeExtensionBundleManifest =
                serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
            if manifest.uuid != GNOME_EXTENSION_UUID {
                return Err(DesktopError::InvalidInput(
                    "Mismatched GNOME extension bundle manifest UUID.".to_owned(),
                ));
            }
            manifest.files
        } else {
            vec!["metadata.json".to_owned(), "extension.js".to_owned()]
        }
    };

    let parent = data_home.join("gnome-shell").join("extensions");
    let target = parent.join(GNOME_EXTENSION_UUID);
    fs::create_dir_all(&parent)?;

    if let Ok(existing) = fs::symlink_metadata(&target) {
        if existing.file_type().is_symlink() || !existing.is_dir() {
            return Err(DesktopError::InvalidInput(
                "The extension installation is not a regular directory.".to_owned(),
            ));
        }
        if let Ok(installed_meta) = read_gnome_metadata(&target)
            && installed_meta.version > bundled_meta.version
        {
            return Err(DesktopError::InvalidInput(
                "A newer extension is installed. Update Romulus instead of replacing it."
                    .to_owned(),
            ));
        }
    }

    let staging = parent.join(format!(".rom-capture-install-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)?;
    let copy_result: DesktopResult<()> = (|| {
        for name in &files {
            if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
                return Err(DesktopError::InvalidInput(format!(
                    "Invalid GNOME extension bundle file name '{name}'."
                )));
            }
            let src = bundle_dir.join(name);
            let dst = staging.join(name);
            fs::copy(&src, &dst)?;
        }
        Ok(())
    })();

    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }

    if target.exists() {
        fs::remove_dir_all(&target)?;
    }
    if let Err(err) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        return Err(DesktopError::Io(err));
    }

    Ok(target)
}

/// Inspects whether a bundled native Linux capture helper (`hyprland-snap-shot` / `kde-snap-shot`)
/// is installed in `data_home`.
#[must_use]
pub fn inspect_linux_helper(
    backend: CaptureBackendKind,
    data_home: &Path,
) -> Option<DesktopCaptureHelperState> {
    let (subdir, executable, label) = match backend {
        CaptureBackendKind::LinuxHyprland => (
            "hyprland-capture",
            HYPRLAND_CAPTURE_EXECUTABLE,
            "Hyprland capture",
        ),
        CaptureBackendKind::LinuxKde => ("kde-capture", KDE_CAPTURE_EXECUTABLE, "KDE capture"),
        CaptureBackendKind::MacOs
        | CaptureBackendKind::Windows
        | CaptureBackendKind::LinuxGnome
        | CaptureBackendKind::LinuxNiri
        | CaptureBackendKind::Unsupported => return None,
    };

    let installed_path = data_home.join("t3code").join(subdir).join(executable);
    let found_on_path = which::which(executable).is_ok();
    if installed_path.is_file() || found_on_path {
        Some(DesktopCaptureHelperState {
            status: DesktopCaptureHelperStatus::Ready,
            message: format!("{label} helper is ready."),
            feedback_available: Some(false),
        })
    } else {
        Some(DesktopCaptureHelperState {
            status: DesktopCaptureHelperStatus::NotInstalled,
            message: "Install the bundled helper to capture the window you're using.".to_owned(),
            feedback_available: None,
        })
    }
}
