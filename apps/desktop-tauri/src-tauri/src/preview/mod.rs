//! Multi-webview `DesktopPreviewBridge` implementation (Track 4C).
//!
//! Coordinates child preview webviews attached to the primary Tauri v2 window, enforces URL
//! scheme allowlists and remote loopback tunnel policies, manages safe artifact storage under
//! `<state_dir>/preview-artifacts/`, and exposes all 46 `preview_*` IPC commands.

pub mod artifacts;
pub mod commands;
pub mod tunnel;
pub mod webview;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{SecondsFormat, Utc};
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

pub use artifacts::{
    ArtifactStore, BrowserImportPathContext, BrowserImportPlatform, BrowserImportResult,
    BrowserImportSource, BrowserImportSourceId, BrowserImportSourceProfile,
    BrowserImportUnavailableReason, DesktopPreviewRecordingArtifact,
    DesktopPreviewScreenshotArtifact, PreviewCaptureFailureEncoded, PreviewCaptureFailureReason,
    PreviewCaptureFailureStage, PreviewScreenshotResult, discover_browser_import_sources_in,
    import_browser_cookies_in, list_browser_import_sources, parse_firefox_profiles_ini,
    recording_file_extension, validate_artifact_id,
};
pub use commands::*;
pub use tunnel::{
    DesktopPortForward, DesktopPreviewTunnelAccessRequest, LOOPBACK_PROXY_BYPASS_RULES,
    LoopbackProxyPolicy, OwnerCheckPlatform, PRIMARY_LOCAL_ENVIRONMENT_ID, ProxyMode,
    TunnelManager, check_live_connection_owner, is_connection_owned_by_current_user,
    is_loopback_host, parse_linux_proc_net_tcp_connection_uid, parse_linux_proc_net_tcp_uid,
    parse_macos_lsof_connection_uid, parse_macos_lsof_uid, parse_proc_self_status_uid,
    resolve_tunnel_route, rewrite_unspecified_url,
};
pub use webview::{
    DEFAULT_PREVIEW_ZOOM, DesktopPreviewColorScheme, MAIN_WINDOW_LABEL, PREVIEW_TITLE_MAX_LENGTH,
    PREVIEW_URL_MAX_LENGTH, PREVIEW_WEBVIEW_PREFERENCES, PREVIEW_ZOOM_LEVELS, PREVIEW_ZOOM_MAX,
    PREVIEW_ZOOM_MIN, PreviewHostBounds, clamp_preview_bounds, clamp_zoom_factor,
    is_allowed_navigation_url, is_allowed_open_link_url, partition_storage_dir,
    pip_window_label_for_tab, short_sha256_hex, step_zoom_in, step_zoom_out,
    truncate_preview_title, validate_navigation_url, webview_label_for_tab,
};

/// Built-in persistent profile ID matching `DEFAULT_BROWSER_PROFILE_ID`.
pub const DEFAULT_BROWSER_PROFILE_ID: &str = "default";

/// Built-in ephemeral profile ID matching `INCOGNITO_BROWSER_PROFILE_ID`.
pub const INCOGNITO_BROWSER_PROFILE_ID: &str = "incognito";

/// Maximum allowed preview tab ID length matching `PreviewTabId` in `packages/contracts/src/preview.ts`.
pub const MAX_PREVIEW_TAB_ID_LEN: usize = 128;

/// Maximum number of forwarded shortcuts matching `MAX_KEYBINDINGS_COUNT`.
pub const MAX_FORWARDED_SHORTCUTS: usize = 256;

/// Maximum length of a find-in-page query matching `DesktopPreviewFindInPageInputSchema`.
pub const MAX_FIND_IN_PAGE_TEXT_LEN: usize = 1_000;

/// All 46 `preview_*` IPC command names matching `TAURI_BRIDGE_COMMANDS.preview` verbatim.
pub const ALL_PREVIEW_COMMANDS: &[&str] = &[
    "preview_set_forwarded_shortcuts",
    "preview_create_tab",
    "preview_close_tab",
    "preview_register_webview",
    "preview_navigate",
    "preview_go_back",
    "preview_go_forward",
    "preview_refresh",
    "preview_stop_loading",
    "preview_zoom_in",
    "preview_zoom_out",
    "preview_reset_zoom",
    "preview_set_zoom_factor",
    "preview_hard_reload",
    "preview_set_color_scheme",
    "preview_set_audio_muted",
    "preview_find_in_page",
    "preview_stop_find_in_page",
    "preview_set_shown",
    "preview_set_capture_drawn",
    "preview_set_bounds",
    "preview_open_dev_tools",
    "preview_clear_cookies",
    "preview_clear_cache",
    "preview_get_config",
    "preview_resolve_tunnel_access",
    "preview_forward_port",
    "preview_stop_port_forward",
    "preview_list_port_forwards",
    "preview_shares_loopback",
    "preview_list_browser_import_sources",
    "preview_import_browser_cookies",
    "preview_set_annotation_theme",
    "preview_set_annotation_send_enabled",
    "preview_annotation_voice_update",
    "preview_pick_element",
    "preview_cancel_pick_element",
    "preview_capture_screenshot",
    "preview_reveal_artifact",
    "preview_copy_artifact_to_clipboard",
    "preview_read_artifact",
    "preview_picture_in_picture_open",
    "preview_picture_in_picture_close",
    "preview_start_screencast",
    "preview_stop_screencast",
    "preview_save_recording",
];

// ============================================================================
// Wire DTOs matching `packages/contracts/src/{ipc.ts,keybindings.ts,preview.ts}`
// ============================================================================

/// Keybinding chord matching `KeybindingShortcut` in `packages/contracts/src/keybindings.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingShortcut {
    pub key: String,
    pub meta_key: bool,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub mod_key: bool,
}

/// Forwarded shortcut entry matching `PreviewForwardedShortcut`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewForwardedShortcut {
    pub command: String,
    pub shortcut: KeybindingShortcut,
}

/// Navigation status matching `DesktopPreviewNavStatus` (discriminated on `"kind"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum DesktopPreviewNavStatus {
    #[default]
    Idle,
    Loading {
        url: String,
        title: String,
    },
    Success {
        url: String,
        title: String,
    },
    LoadFailed {
        url: String,
        title: String,
        code: i32,
        description: String,
    },
}

impl DesktopPreviewNavStatus {
    /// Returns the URL associated with this status, if any.
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Loading { url, .. }
            | Self::Success { url, .. }
            | Self::LoadFailed { url, .. } => Some(url.as_str()),
        }
    }

    /// Returns the title associated with this status, if any.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Loading { title, .. }
            | Self::Success { title, .. }
            | Self::LoadFailed { title, .. } => Some(title.as_str()),
        }
    }
}

/// Active tab control owner matching `DesktopPreviewTabState["controller"]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewController {
    Human,
    Agent,
    #[default]
    None,
}

/// Streamed viewer panel size matching `DesktopPreviewTabState["viewerSize"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewViewerSize {
    pub width: u32,
    pub height: u32,
}

/// Captured page favicon matching `DesktopPreviewFavicon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewFavicon {
    pub data_url: String,
    pub page_url: String,
    pub captured_at: i64,
}

/// Full tab state matching `DesktopPreviewTabState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewTabState {
    pub tab_id: String,
    pub web_contents_id: Option<i64>,
    pub nav_status: DesktopPreviewNavStatus,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub zoom_factor: f64,
    pub picture_in_picture: bool,
    pub color_scheme: DesktopPreviewColorScheme,
    pub audio_muted: bool,
    pub audible: bool,
    pub controller: DesktopPreviewController,
    pub capturing: bool,
    pub viewer_size: Option<DesktopPreviewViewerSize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favicon: Option<DesktopPreviewFavicon>,
    pub updated_at: String,
}

/// Server tab reference inside `DesktopPreviewTabDefaults`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewServerTabRef {
    pub thread_id: String,
    pub tab_id: String,
}

/// Optional creation defaults matching `DesktopPreviewTabDefaults`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewTabDefaults {
    #[serde(default)]
    pub zoom_factor: Option<f64>,
    #[serde(default)]
    pub color_scheme: Option<DesktopPreviewColorScheme>,
    #[serde(default)]
    pub server_tab: Option<DesktopPreviewServerTabRef>,
}

/// Webview session configuration matching `DesktopPreviewWebviewConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewWebviewConfig {
    pub partition: String,
    pub web_preferences: String,
    pub preload_url: Option<String>,
}

/// Annotation overlay theme matching `DesktopPreviewAnnotationTheme`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationTheme {
    pub color_scheme: String,
    pub radius: String,
    pub background: String,
    pub foreground: String,
    pub popover: String,
    pub popover_foreground: String,
    pub primary: String,
    pub primary_foreground: String,
    pub muted: String,
    pub muted_foreground: String,
    pub accent: String,
    pub accent_foreground: String,
    pub border: String,
    pub input: String,
    pub ring: String,
    pub font_sans: String,
    pub font_mono: String,
}

impl Default for DesktopPreviewAnnotationTheme {
    fn default() -> Self {
        Self {
            color_scheme: "light".to_owned(),
            radius: "0.625rem".to_owned(),
            background: "white".to_owned(),
            foreground: "oklch(0.269 0 0)".to_owned(),
            popover: "white".to_owned(),
            popover_foreground: "oklch(0.269 0 0)".to_owned(),
            primary: "oklch(0.488 0.217 264)".to_owned(),
            primary_foreground: "white".to_owned(),
            muted: "rgb(0 0 0 / 4%)".to_owned(),
            muted_foreground: "oklch(0.556 0 0)".to_owned(),
            accent: "rgb(0 0 0 / 4%)".to_owned(),
            accent_foreground: "oklch(0.269 0 0)".to_owned(),
            border: "rgb(0 0 0 / 8%)".to_owned(),
            input: "rgb(0 0 0 / 10%)".to_owned(),
            ring: "oklch(0.488 0.217 264)".to_owned(),
            font_sans: "system-ui, sans-serif".to_owned(),
            font_mono: "ui-monospace, monospace".to_owned(),
        }
    }
}

/// Annotation dictation configuration matching `DesktopPreviewAnnotationVoiceConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationVoiceConfig {
    pub session_id: String,
    pub shortcuts: Vec<KeybindingShortcut>,
}

/// Annotation dictation phase matching `DesktopPreviewAnnotationVoiceState["phase"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopPreviewAnnotationVoicePhase {
    Idle,
    Preparing,
    Recording,
    Transcribing,
    PostProcessing,
    Error,
}

/// Annotation dictation error action matching `DesktopPreviewAnnotationVoiceState["errorAction"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewAnnotationVoiceErrorAction {
    Retry,
    Settings,
}

/// Annotation dictation draft matching `DesktopPreviewAnnotationVoiceState["draft"]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationVoiceDraft {
    pub text: String,
    pub cursor: i64,
}

/// Annotation voice state published from the renderer matching `DesktopPreviewAnnotationVoiceState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationVoiceState {
    pub tab_id: String,
    pub session_id: String,
    pub available: bool,
    pub phase: DesktopPreviewAnnotationVoicePhase,
    pub status: Option<String>,
    pub error_action: Option<DesktopPreviewAnnotationVoiceErrorAction>,
    pub preview: Option<String>,
    pub level: f64,
    pub shortcut_label: Option<String>,
    pub freezes_editor: bool,
    pub blocks_submission: bool,
    pub draft: Option<DesktopPreviewAnnotationVoiceDraft>,
}

/// Action type matching `DesktopPreviewAnnotationVoiceEvent["action"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewAnnotationVoiceAction {
    Sync,
    Start,
    Stop,
    Cancel,
    Skip,
    Settings,
    Key,
    Focus,
    Blur,
}

/// Keyboard metadata matching `DesktopPreviewAnnotationVoiceEvent["keyboard"]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationVoiceKeyboard {
    #[serde(rename = "type")]
    pub event_type: String,
    pub key: String,
    pub code: String,
    pub meta_key: bool,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub repeat: bool,
}

/// Voice event matching `DesktopPreviewAnnotationVoiceEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewAnnotationVoiceEvent {
    pub session_id: String,
    pub text: String,
    pub cursor: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_end: Option<i64>,
    pub action: DesktopPreviewAnnotationVoiceAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<DesktopPreviewAnnotationVoiceKeyboard>,
}

/// Source frame matching `PickedElementStackFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedElementStackFrame {
    pub function_name: Option<String>,
    pub file_name: Option<String>,
    pub line_number: Option<i64>,
    pub column_number: Option<i64>,
}

/// Picked DOM element payload matching `PickedElementPayload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedElementPayload {
    pub page_url: String,
    pub page_title: Option<String>,
    pub tag_name: String,
    pub selector: Option<String>,
    pub html_preview: String,
    pub component_name: Option<String>,
    pub source: Option<PickedElementStackFrame>,
    pub stack: Vec<PickedElementStackFrame>,
    pub styles: String,
    pub picked_at: String,
}

/// Rectangle geometry matching `PreviewAnnotationRect`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Point geometry matching `PreviewAnnotationPoint`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationPoint {
    pub x: f64,
    pub y: f64,
}

/// Element annotation target matching `PreviewAnnotationElementTarget`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationElementTarget {
    pub id: String,
    pub element: PickedElementPayload,
    pub rect: PreviewAnnotationRect,
}

/// Region annotation target matching `PreviewAnnotationRegionTarget`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationRegionTarget {
    pub id: String,
    pub rect: PreviewAnnotationRect,
}

/// Freehand stroke target matching `PreviewAnnotationStrokeTarget`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationStrokeTarget {
    pub id: String,
    pub color: String,
    pub width: f64,
    pub points: Vec<PreviewAnnotationPoint>,
    pub bounds: PreviewAnnotationRect,
}

/// Inline style edit matching `PreviewAnnotationStyleChange`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationStyleChange {
    pub target_id: String,
    pub selector: Option<String>,
    pub property: String,
    pub previous_value: String,
    pub value: String,
}

/// Cropped annotation screenshot matching `PreviewAnnotationScreenshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationScreenshot {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub crop_rect: PreviewAnnotationRect,
}

/// Annotation submission payload matching `PreviewAnnotationPayload`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationPayload {
    pub id: String,
    pub page_url: String,
    pub page_title: Option<String>,
    pub comment: String,
    pub elements: Vec<PreviewAnnotationElementTarget>,
    pub regions: Vec<PreviewAnnotationRegionTarget>,
    pub strokes: Vec<PreviewAnnotationStrokeTarget>,
    pub style_changes: Vec<PreviewAnnotationStyleChange>,
    pub screenshot: Option<PreviewAnnotationScreenshot>,
    pub created_at: String,
}

/// Submission intent matching `PreviewAnnotationSubmission`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewAnnotationSubmission {
    Attach,
    Send,
}

/// Result returned by `preview_pick_element` matching `PreviewAnnotationSubmissionResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationSubmissionResult {
    pub annotation: PreviewAnnotationPayload,
    pub submission: PreviewAnnotationSubmission,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_failed: Option<bool>,
}

// ============================================================================
// Bridge Event Payloads (matching ALL 8 `preview:*` events in `tauriDesktopBridge.ts`)
// ============================================================================

/// Payload for `preview:state-change` (`{ tabId, state }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewTabStateEventPayload {
    pub tab_id: String,
    pub state: DesktopPreviewTabState,
}

/// Payload for `preview:annotation-voice-event` (`{ tabId, event }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnnotationVoiceEventPayload {
    pub tab_id: String,
    pub event: DesktopPreviewAnnotationVoiceEvent,
}

/// Payload for `preview:find-result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewFindResultEvent {
    pub tab_id: String,
    pub active_match_ordinal: u32,
    pub matches: u32,
}

/// Payload for `preview:open-link`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewOpenLinkEvent {
    pub tab_id: String,
    pub url: String,
    pub background: bool,
}

/// Pointer phase matching `DesktopPreviewPointerEvent["phase"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewPointerPhase {
    Move,
    Click,
}

/// Payload for `preview:pointer-event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewPointerEvent {
    pub tab_id: String,
    pub phase: DesktopPreviewPointerPhase,
    pub x: f64,
    pub y: f64,
    pub sequence: u64,
    pub created_at: String,
}

/// Recording pointer phase matching `DesktopPreviewRecordingInputSchema`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewRecordingPointerPhase {
    Move,
    Down,
    Up,
    Click,
}

/// Recording input union matching `DesktopPreviewRecordingInput`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DesktopPreviewRecordingInput {
    Pointer {
        phase: DesktopPreviewRecordingPointerPhase,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Key {
        label: Option<String>,
        held: bool,
        width: f64,
    },
    Clear,
}

/// Payload for `preview:recording-input`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreviewRecordingInputEvent {
    pub tab_id: String,
    pub input: DesktopPreviewRecordingInput,
}

// ============================================================================
// PreviewManager (thread-safe coordinator for tabs, tunnels, artifacts, annotations)
// ============================================================================

/// Routing and storage isolation metadata for a preview partition.
#[derive(Debug, Clone)]
pub struct TabRoutingConfig {
    pub environment_id: String,
    pub profile_id: String,
    pub partition: String,
    pub incognito: bool,
    pub proxy_policy: Option<LoopbackProxyPolicy>,
}

/// Cloned snapshot of a tab record for safe cross-thread inspection.
#[derive(Debug, Clone)]
pub struct PreviewTabSnapshot {
    pub state: DesktopPreviewTabState,
    pub webview_label: String,
    pub bounds: PreviewHostBounds,
    pub shown: bool,
    pub capture_drawn: bool,
    pub annotation_send_enabled: bool,
    pub picking_element: bool,
    pub screencast_active: bool,
    pub server_tab: Option<DesktopPreviewServerTabRef>,
}

#[derive(Debug, Clone)]
struct PreviewTabRecord {
    state: DesktopPreviewTabState,
    webview_label: String,
    bounds: PreviewHostBounds,
    shown: bool,
    capture_drawn: bool,
    annotation_send_enabled: bool,
    picking_element: bool,
    screencast_active: bool,
    server_tab: Option<DesktopPreviewServerTabRef>,
    history: Vec<String>,
    history_index: Option<usize>,
    partition: Option<String>,
    find_query: Option<String>,
}

impl PreviewTabRecord {
    fn to_snapshot(&self) -> PreviewTabSnapshot {
        PreviewTabSnapshot {
            state: self.state.clone(),
            webview_label: self.webview_label.clone(),
            bounds: self.bounds,
            shown: self.shown,
            capture_drawn: self.capture_drawn,
            annotation_send_enabled: self.annotation_send_enabled,
            picking_element: self.picking_element,
            screencast_active: self.screencast_active,
            server_tab: self.server_tab.clone(),
        }
    }
}

/// Thread-safe multi-webview preview manager registered with Tauri state.
#[derive(Clone)]
pub struct PreviewManager {
    inner: Arc<PreviewManagerInner>,
}

struct PreviewManagerInner {
    state_dir: PathBuf,
    tabs: DashMap<String, PreviewTabRecord>,
    forwarded_shortcuts: RwLock<Vec<PreviewForwardedShortcut>>,
    annotation_theme: RwLock<DesktopPreviewAnnotationTheme>,
    annotation_voice_states: DashMap<String, DesktopPreviewAnnotationVoiceState>,
    pending_picks: DashMap<String, oneshot::Sender<Option<PreviewAnnotationSubmissionResult>>>,
    partition_routing: DashMap<String, TabRoutingConfig>,
    active_partition: RwLock<Option<String>>,
    pointer_sequence: AtomicU64,
    tunnel: TunnelManager,
    artifacts: ArtifactStore,
}

impl PreviewManager {
    /// Creates a preview manager rooted at `state_dir`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        let dir = state_dir.into();
        let artifacts = ArtifactStore::new(&dir);
        Self {
            inner: Arc::new(PreviewManagerInner {
                state_dir: dir,
                tabs: DashMap::new(),
                forwarded_shortcuts: RwLock::new(Vec::new()),
                annotation_theme: RwLock::new(DesktopPreviewAnnotationTheme::default()),
                annotation_voice_states: DashMap::new(),
                pending_picks: DashMap::new(),
                partition_routing: DashMap::new(),
                active_partition: RwLock::new(None),
                pointer_sequence: AtomicU64::new(0),
                tunnel: TunnelManager::new(),
                artifacts,
            }),
        }
    }

    /// Returns the desktop state directory backing preview profiles and artifacts.
    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.inner.state_dir
    }

    /// Returns the loopback tunnel and port-forward manager.
    #[must_use]
    pub fn tunnel(&self) -> &TunnelManager {
        &self.inner.tunnel
    }

    /// Returns the preview artifact store.
    #[must_use]
    pub fn artifacts(&self) -> &ArtifactStore {
        &self.inner.artifacts
    }

    /// Replaces the set of renderer shortcuts forwarded while a preview webview has focus.
    pub fn set_forwarded_shortcuts(
        &self,
        shortcuts: Vec<PreviewForwardedShortcut>,
    ) -> DesktopResult<()> {
        if shortcuts.len() > MAX_FORWARDED_SHORTCUTS {
            return Err(DesktopError::InvalidInput(format!(
                "shortcuts exceeds maximum count of {MAX_FORWARDED_SHORTCUTS}"
            )));
        }
        *self.inner.forwarded_shortcuts.write() = shortcuts;
        Ok(())
    }

    /// Returns the currently configured forwarded shortcuts.
    #[must_use]
    pub fn forwarded_shortcuts(&self) -> Vec<PreviewForwardedShortcut> {
        self.inner.forwarded_shortcuts.read().clone()
    }

    /// Creates (or updates defaults on) a preview tab record.
    pub fn create_tab(
        &self,
        tab_id: &str,
        defaults: Option<DesktopPreviewTabDefaults>,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let defaults = defaults.unwrap_or_default();
        let zoom_factor = match defaults.zoom_factor {
            Some(z) => clamp_zoom_factor(z)?,
            None => DEFAULT_PREVIEW_ZOOM,
        };
        let color_scheme = defaults.color_scheme.unwrap_or_default();
        let now = now_iso();

        if let Some(mut existing) = self.inner.tabs.get_mut(id) {
            existing.state.zoom_factor = zoom_factor;
            existing.state.color_scheme = color_scheme;
            if defaults.server_tab.is_some() {
                existing.server_tab = defaults.server_tab;
            }
            existing.state.updated_at = now;
            return Ok(existing.state.clone());
        }

        let partition = self.inner.active_partition.read().clone();
        let state = DesktopPreviewTabState {
            tab_id: id.to_owned(),
            web_contents_id: None,
            nav_status: DesktopPreviewNavStatus::Idle,
            can_go_back: false,
            can_go_forward: false,
            zoom_factor,
            picture_in_picture: false,
            color_scheme,
            audio_muted: false,
            audible: false,
            controller: DesktopPreviewController::None,
            capturing: false,
            viewer_size: None,
            favicon: None,
            updated_at: now,
        };
        let record = PreviewTabRecord {
            state: state.clone(),
            webview_label: webview_label_for_tab(id),
            bounds: PreviewHostBounds::default(),
            shown: true,
            capture_drawn: false,
            annotation_send_enabled: false,
            picking_element: false,
            screencast_active: false,
            server_tab: defaults.server_tab,
            history: Vec::new(),
            history_index: None,
            partition,
            find_query: None,
        };
        self.inner.tabs.insert(id.to_owned(), record);
        Ok(state)
    }

    /// Closes a tab, cancelling active element picks and screencasts. Idempotent on missing tabs.
    pub fn close_tab(&self, tab_id: &str) -> DesktopResult<()> {
        let id = validate_tab_id(tab_id)?;
        if let Some((_, sender)) = self.inner.pending_picks.remove(id) {
            let _ = sender.send(None);
        }
        self.inner.annotation_voice_states.remove(id);
        self.inner.tabs.remove(id);
        Ok(())
    }

    /// Registers a renderer-side webview identifier on an existing tab.
    pub fn register_webview(
        &self,
        tab_id: &str,
        web_contents_id: i64,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        if web_contents_id <= 0 {
            return Err(DesktopError::InvalidInput(
                "webContentsId must be a positive integer".to_owned(),
            ));
        }
        let mut entry = self.require_tab_mut(id)?;
        entry.state.web_contents_id = Some(web_contents_id);
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Validates a top-level navigation URL and advances tab navigation history.
    pub fn navigate(
        &self,
        tab_id: &str,
        raw_url: &str,
    ) -> DesktopResult<(Url, DesktopPreviewTabState)> {
        let id = validate_tab_id(tab_id)?;
        let parsed = validate_navigation_url(raw_url)?;
        let url_str = parsed.to_string();

        let mut entry = self.require_tab_mut(id)?;
        let already_current = entry
            .history_index
            .and_then(|idx| entry.history.get(idx))
            .is_some_and(|current| current == &url_str);
        if !already_current {
            if let Some(idx) = entry.history_index {
                entry.history.truncate(idx + 1);
            }
            entry.history.push(url_str.clone());
            entry.history_index = Some(entry.history.len() - 1);
        }
        sync_history_flags(&mut entry);
        let prev_title = entry
            .state
            .nav_status
            .title()
            .unwrap_or_default()
            .to_owned();
        entry.state.nav_status = DesktopPreviewNavStatus::Loading {
            url: url_str,
            title: prev_title,
        };
        entry.state.updated_at = now_iso();
        Ok((parsed, entry.state.clone()))
    }

    /// Moves one step back in the tab's navigation history, returning the target URL if possible.
    pub fn go_back(&self, tab_id: &str) -> DesktopResult<Option<(Url, DesktopPreviewTabState)>> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        let Some(idx) = entry.history_index else {
            return Ok(None);
        };
        if idx == 0 {
            return Ok(None);
        }
        let next_idx = idx - 1;
        let Some(target) = entry.history.get(next_idx).cloned() else {
            return Ok(None);
        };
        let parsed = validate_navigation_url(&target)?;
        entry.history_index = Some(next_idx);
        sync_history_flags(&mut entry);
        entry.state.nav_status = DesktopPreviewNavStatus::Loading {
            url: target,
            title: String::new(),
        };
        entry.state.updated_at = now_iso();
        Ok(Some((parsed, entry.state.clone())))
    }

    /// Moves one step forward in the tab's navigation history, returning the target URL if possible.
    pub fn go_forward(&self, tab_id: &str) -> DesktopResult<Option<(Url, DesktopPreviewTabState)>> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        let Some(idx) = entry.history_index else {
            return Ok(None);
        };
        let next_idx = idx + 1;
        let Some(target) = entry.history.get(next_idx).cloned() else {
            return Ok(None);
        };
        let parsed = validate_navigation_url(&target)?;
        entry.history_index = Some(next_idx);
        sync_history_flags(&mut entry);
        entry.state.nav_status = DesktopPreviewNavStatus::Loading {
            url: target,
            title: String::new(),
        };
        entry.state.updated_at = now_iso();
        Ok(Some((parsed, entry.state.clone())))
    }

    /// Marks a tab as reloading its current URL.
    pub fn refresh(&self, tab_id: &str) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        if let Some(current_url) = entry.state.nav_status.url().map(str::to_owned) {
            let title = entry
                .state
                .nav_status
                .title()
                .unwrap_or_default()
                .to_owned();
            entry.state.nav_status = DesktopPreviewNavStatus::Loading {
                url: current_url,
                title,
            };
        }
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Marks an in-progress load as stopped (transitioning `Loading` to `Success`).
    pub fn stop_loading(&self, tab_id: &str) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        if let DesktopPreviewNavStatus::Loading { url, title } = &entry.state.nav_status {
            entry.state.nav_status = DesktopPreviewNavStatus::Success {
                url: url.clone(),
                title: title.clone(),
            };
        }
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Steps zoom in to the next discrete browser zoom level (clamped to `[0.25, 5.0]`).
    pub fn zoom_in(&self, tab_id: &str) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.zoom_factor = step_zoom_in(entry.state.zoom_factor);
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Steps zoom out to the previous discrete browser zoom level (clamped to `[0.25, 5.0]`).
    pub fn zoom_out(&self, tab_id: &str) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.zoom_factor = step_zoom_out(entry.state.zoom_factor);
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Resets tab zoom factor back to `1.0`.
    pub fn reset_zoom(&self, tab_id: &str) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.zoom_factor = DEFAULT_PREVIEW_ZOOM;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Sets an explicit zoom factor clamped to `[0.25, 5.0]`.
    pub fn set_zoom_factor(
        &self,
        tab_id: &str,
        zoom_factor: f64,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let clamped = clamp_zoom_factor(zoom_factor)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.zoom_factor = clamped;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Updates a tab's preferred color scheme (`system`, `light`, or `dark`).
    pub fn set_color_scheme(
        &self,
        tab_id: &str,
        color_scheme: DesktopPreviewColorScheme,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.color_scheme = color_scheme;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Updates a tab's audio mute flag.
    pub fn set_audio_muted(
        &self,
        tab_id: &str,
        audio_muted: bool,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.audio_muted = audio_muted;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Records the active find-in-page query for `tab_id` after input validation.
    pub fn set_find_in_page(&self, tab_id: &str, text: &str) -> DesktopResult<()> {
        let id = validate_tab_id(tab_id)?;
        if text.is_empty() || text.len() > MAX_FIND_IN_PAGE_TEXT_LEN {
            return Err(DesktopError::InvalidInput(format!(
                "findInPage text must be 1..={MAX_FIND_IN_PAGE_TEXT_LEN} bytes"
            )));
        }
        let mut entry = self.require_tab_mut(id)?;
        entry.find_query = Some(text.to_owned());
        Ok(())
    }

    /// Clears the active find-in-page query for `tab_id`.
    pub fn stop_find_in_page(&self, tab_id: &str) -> DesktopResult<()> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.find_query = None;
        Ok(())
    }

    /// Updates whether a tab's webview is on screen, returning its bounds and updated state.
    pub fn set_shown(
        &self,
        tab_id: &str,
        shown: bool,
    ) -> DesktopResult<(PreviewHostBounds, DesktopPreviewTabState)> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.shown = shown;
        entry.state.updated_at = now_iso();
        Ok((entry.bounds, entry.state.clone()))
    }

    /// Records whether the renderer has drawn full capture detail for `tab_id`.
    pub fn set_capture_drawn(
        &self,
        tab_id: &str,
        drawn: bool,
    ) -> DesktopResult<DesktopPreviewTabState> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.capture_drawn = drawn;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Clamps and stores logical host bounds for `tab_id`.
    pub fn set_bounds(
        &self,
        tab_id: &str,
        bounds: PreviewHostBounds,
    ) -> DesktopResult<(PreviewHostBounds, DesktopPreviewTabState)> {
        let id = validate_tab_id(tab_id)?;
        let clamped = clamp_preview_bounds(bounds, None, None);
        let mut entry = self.require_tab_mut(id)?;
        entry.bounds = clamped;
        entry.state.updated_at = now_iso();
        Ok((clamped, entry.state.clone()))
    }

    /// Updates tab navigation status when the native webview begins loading a page.
    #[must_use]
    pub fn on_page_load_started(&self, tab_id: &str, url: &str) -> Option<DesktopPreviewTabState> {
        let mut entry = self.inner.tabs.get_mut(tab_id)?;
        let title = entry
            .state
            .nav_status
            .title()
            .unwrap_or_default()
            .to_owned();
        entry.state.nav_status = DesktopPreviewNavStatus::Loading {
            url: url.to_owned(),
            title,
        };
        entry.state.updated_at = now_iso();
        Some(entry.state.clone())
    }

    /// Updates tab navigation status when the native webview finishes loading a page.
    #[must_use]
    pub fn on_page_load_finished(&self, tab_id: &str, url: &str) -> Option<DesktopPreviewTabState> {
        let mut entry = self.inner.tabs.get_mut(tab_id)?;
        let title = entry
            .state
            .nav_status
            .title()
            .unwrap_or_default()
            .to_owned();
        entry.state.nav_status = DesktopPreviewNavStatus::Success {
            url: url.to_owned(),
            title,
        };
        entry.state.updated_at = now_iso();
        Some(entry.state.clone())
    }

    /// Updates tab document title when the native webview reports a title change.
    #[must_use]
    pub fn on_title_changed(&self, tab_id: &str, title: &str) -> Option<DesktopPreviewTabState> {
        let mut entry = self.inner.tabs.get_mut(tab_id)?;
        let safe_title = truncate_preview_title(title);
        match &mut entry.state.nav_status {
            DesktopPreviewNavStatus::Loading { title: current, .. }
            | DesktopPreviewNavStatus::Success { title: current, .. }
            | DesktopPreviewNavStatus::LoadFailed { title: current, .. } => {
                *current = safe_title;
            }
            DesktopPreviewNavStatus::Idle => {}
        }
        entry.state.updated_at = now_iso();
        Some(entry.state.clone())
    }

    /// Returns a cloned snapshot of a tab record.
    pub fn get_tab_snapshot(&self, tab_id: &str) -> DesktopResult<PreviewTabSnapshot> {
        let id = validate_tab_id(tab_id)?;
        self.inner
            .tabs
            .get(id)
            .map(|entry| entry.value().to_snapshot())
            .ok_or_else(|| DesktopError::NotFound(format!("unknown preview tab `{id}`")))
    }

    /// Returns the current `DesktopPreviewTabState` for `tab_id`, if it exists.
    #[must_use]
    pub fn get_tab_state(&self, tab_id: &str) -> Option<DesktopPreviewTabState> {
        self.inner
            .tabs
            .get(tab_id.trim())
            .map(|entry| entry.value().state.clone())
    }

    /// Returns all currently active tab IDs.
    #[must_use]
    pub fn list_tab_ids(&self) -> Vec<String> {
        self.inner
            .tabs
            .iter()
            .map(|entry| entry.key().clone())
            .collect()
    }

    /// Derives and configures a preview partition (including loopback tunnel policy when requested).
    pub fn get_preview_config(
        &self,
        environment_id: &str,
        profile_id: Option<&str>,
        tunnel_loopback: Option<bool>,
    ) -> DesktopResult<DesktopPreviewWebviewConfig> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        let resolved_profile = validate_profile_id(profile_id)?;
        let (partition, incognito) = derive_partition_key(env_id, &resolved_profile);
        let tunnel_enabled = tunnel_loopback.unwrap_or(false);
        let proxy_policy = self
            .inner
            .tunnel
            .configure_environment_route(env_id, tunnel_enabled)?;

        let routing = TabRoutingConfig {
            environment_id: env_id.to_owned(),
            profile_id: resolved_profile,
            partition: partition.clone(),
            incognito,
            proxy_policy,
        };
        self.inner
            .partition_routing
            .insert(partition.clone(), routing);
        *self.inner.active_partition.write() = Some(partition.clone());

        Ok(DesktopPreviewWebviewConfig {
            partition,
            web_preferences: PREVIEW_WEBVIEW_PREFERENCES.to_owned(),
            preload_url: None,
        })
    }

    /// Returns the routing and storage configuration associated with a tab, when configured.
    #[must_use]
    pub fn routing_for_tab(&self, tab_id: &str) -> Option<TabRoutingConfig> {
        let partition = self
            .inner
            .tabs
            .get(tab_id.trim())
            .and_then(|entry| entry.value().partition.clone())
            .or_else(|| self.inner.active_partition.read().clone())?;
        self.inner
            .partition_routing
            .get(&partition)
            .map(|entry| entry.value().clone())
    }

    /// Clears persisted browsing data directories for `environment_id` (and optional `profile_id`),
    /// returning live tab IDs whose attached webviews should also clear in-memory data.
    pub fn clear_partition_data(
        &self,
        environment_id: &str,
        profile_id: Option<&str>,
    ) -> DesktopResult<Vec<String>> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(DesktopError::InvalidInput(
                "environmentId must not be empty".to_owned(),
            ));
        }
        let target_partitions: Vec<String> = match profile_id {
            Some(pid) => {
                let resolved = validate_profile_id(Some(pid))?;
                let (partition, _) = derive_partition_key(env_id, &resolved);
                vec![partition]
            }
            None => {
                let mut parts: Vec<String> = self
                    .inner
                    .partition_routing
                    .iter()
                    .filter(|entry| entry.value().environment_id == env_id)
                    .map(|entry| entry.key().clone())
                    .collect();
                let (default_part, _) = derive_partition_key(env_id, DEFAULT_BROWSER_PROFILE_ID);
                if !parts.contains(&default_part) {
                    parts.push(default_part);
                }
                parts
            }
        };

        for partition in &target_partitions {
            let dir = partition_storage_dir(&self.inner.state_dir, partition);
            if dir.exists() {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }

        let affected_tabs = self
            .inner
            .tabs
            .iter()
            .filter(|entry| {
                entry
                    .value()
                    .partition
                    .as_ref()
                    .is_none_or(|part| target_partitions.contains(part))
            })
            .map(|entry| entry.key().clone())
            .collect();
        Ok(affected_tabs)
    }

    /// Updates the global annotation overlay theme.
    pub fn set_annotation_theme(&self, theme: DesktopPreviewAnnotationTheme) {
        *self.inner.annotation_theme.write() = theme;
    }

    /// Returns the active annotation overlay theme.
    #[must_use]
    pub fn annotation_theme(&self) -> DesktopPreviewAnnotationTheme {
        self.inner.annotation_theme.read().clone()
    }

    /// Sets whether the annotation editor on `tab_id` permits direct submission.
    pub fn set_annotation_send_enabled(&self, tab_id: &str, enabled: bool) -> DesktopResult<()> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.annotation_send_enabled = enabled;
        Ok(())
    }

    /// Updates the annotation dictation state snapshot for its target tab.
    pub fn update_annotation_voice(
        &self,
        state: DesktopPreviewAnnotationVoiceState,
    ) -> DesktopResult<()> {
        let id = validate_tab_id(&state.tab_id)?.to_owned();
        let _ = self.require_tab_mut(&id)?;
        self.inner.annotation_voice_states.insert(id, state);
        Ok(())
    }

    /// Returns the last annotation dictation state published for `tab_id`, if any.
    #[must_use]
    pub fn annotation_voice_state(
        &self,
        tab_id: &str,
    ) -> Option<DesktopPreviewAnnotationVoiceState> {
        self.inner
            .annotation_voice_states
            .get(tab_id.trim())
            .map(|entry| entry.value().clone())
    }

    /// Arms an element-picker session on `tab_id`, returning the oneshot receiver for completion.
    pub fn begin_pick_element(
        &self,
        tab_id: &str,
    ) -> DesktopResult<oneshot::Receiver<Option<PreviewAnnotationSubmissionResult>>> {
        let id = validate_tab_id(tab_id)?;
        {
            let mut entry = self.require_tab_mut(id)?;
            entry.picking_element = true;
            entry.state.updated_at = now_iso();
        }
        let (tx, rx) = oneshot::channel();
        if let Some(previous) = self.inner.pending_picks.insert(id.to_owned(), tx) {
            let _ = previous.send(None);
        }
        Ok(rx)
    }

    /// Completes an active element-picker session with a submission result or cancellation (`None`).
    pub fn complete_pick_element(
        &self,
        tab_id: &str,
        result: Option<PreviewAnnotationSubmissionResult>,
    ) -> DesktopResult<()> {
        let id = validate_tab_id(tab_id)?;
        if let Some(mut entry) = self.inner.tabs.get_mut(id) {
            entry.picking_element = false;
            entry.state.updated_at = now_iso();
        }
        if let Some((_, sender)) = self.inner.pending_picks.remove(id) {
            let _ = sender.send(result);
        }
        Ok(())
    }

    /// Cancels any active element-picker session on `tab_id`.
    pub fn cancel_pick_element(&self, tab_id: &str) -> DesktopResult<()> {
        self.complete_pick_element(tab_id, None)
    }

    /// Updates Picture-in-Picture state for `tab_id` and returns its URL, title, and updated state.
    pub fn set_picture_in_picture(
        &self,
        tab_id: &str,
        active: bool,
    ) -> DesktopResult<(Option<Url>, String, DesktopPreviewTabState)> {
        let id = validate_tab_id(tab_id)?;
        let mut entry = self.require_tab_mut(id)?;
        entry.state.picture_in_picture = active;
        entry.state.updated_at = now_iso();
        let url = entry
            .state
            .nav_status
            .url()
            .and_then(|raw| Url::parse(raw).ok());
        let title = entry
            .state
            .nav_status
            .title()
            .unwrap_or_default()
            .to_owned();
        Ok((url, title, entry.state.clone()))
    }

    /// Arms a recording screencast on `tab_id`, rejecting conflicts if another tab is already armed.
    pub fn start_screencast(
        &self,
        tab_id: &str,
    ) -> Result<DesktopPreviewTabState, PreviewCaptureFailureEncoded> {
        let Ok(id) = validate_tab_id(tab_id) else {
            return Err(PreviewCaptureFailureEncoded::new(
                PreviewCaptureFailureReason::RendererUnavailable,
                PreviewCaptureFailureStage::RecordingStart,
            ));
        };
        if !self.inner.tabs.contains_key(id) {
            return Err(PreviewCaptureFailureEncoded::new(
                PreviewCaptureFailureReason::RendererUnavailable,
                PreviewCaptureFailureStage::RecordingStart,
            ));
        }
        let conflict = self
            .inner
            .tabs
            .iter()
            .any(|entry| entry.key() != id && entry.value().screencast_active);
        if conflict {
            return Err(PreviewCaptureFailureEncoded::new(
                PreviewCaptureFailureReason::RecordingConflict,
                PreviewCaptureFailureStage::RecordingStart,
            ));
        }
        let Some(mut entry) = self.inner.tabs.get_mut(id) else {
            return Err(PreviewCaptureFailureEncoded::new(
                PreviewCaptureFailureReason::RendererUnavailable,
                PreviewCaptureFailureStage::RecordingStart,
            ));
        };
        entry.screencast_active = true;
        entry.state.capturing = true;
        entry.state.updated_at = now_iso();
        Ok(entry.state.clone())
    }

    /// Stops an active recording screencast on `tab_id`.
    pub fn stop_screencast(&self, tab_id: &str) -> DesktopResult<Option<DesktopPreviewTabState>> {
        let id = validate_tab_id(tab_id)?;
        let Some(mut entry) = self.inner.tabs.get_mut(id) else {
            return Ok(None);
        };
        entry.screencast_active = false;
        entry.state.capturing = false;
        entry.state.updated_at = now_iso();
        Ok(Some(entry.state.clone()))
    }

    /// Allocates the next monotonic pointer event sequence number for agent pointer overlays.
    #[must_use]
    pub fn next_pointer_sequence(&self) -> u64 {
        self.inner.pointer_sequence.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn require_tab_mut(
        &self,
        tab_id: &str,
    ) -> DesktopResult<dashmap::mapref::one::RefMut<'_, String, PreviewTabRecord>> {
        self.inner
            .tabs
            .get_mut(tab_id)
            .ok_or_else(|| DesktopError::NotFound(format!("unknown preview tab `{tab_id}`")))
    }
}

/// Retrieves the managed `PreviewManager` from `app`, lazily registering one rooted at
/// `DesktopState::state_dir()` if not explicitly managed during app setup.
#[must_use]
pub fn ensure_preview_manager(app: &AppHandle) -> PreviewManager {
    if let Some(existing) = app.try_state::<PreviewManager>() {
        return existing.inner().clone();
    }
    let state_dir = app
        .try_state::<DesktopState>()
        .map(|state| state.state_dir().clone())
        .unwrap_or_else(DesktopState::default_state_dir);
    let manager = PreviewManager::new(state_dir);
    if app.manage(manager.clone()) {
        manager
    } else if let Some(existing) = app.try_state::<PreviewManager>() {
        existing.inner().clone()
    } else {
        manager
    }
}

fn validate_tab_id(tab_id: &str) -> DesktopResult<&str> {
    let trimmed = tab_id.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PREVIEW_TAB_ID_LEN {
        return Err(DesktopError::InvalidInput(format!(
            "tabId must be between 1 and {MAX_PREVIEW_TAB_ID_LEN} characters"
        )));
    }
    Ok(trimmed)
}

fn validate_profile_id(profile_id: Option<&str>) -> DesktopResult<String> {
    let Some(raw) = profile_id else {
        return Ok(DEFAULT_BROWSER_PROFILE_ID.to_owned());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return Err(DesktopError::InvalidInput(
            "profileId must be 1..=64 printable characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Derives a deterministic partition key and incognito flag matching `resolvePartitionScope`.
#[must_use]
pub fn derive_partition_key(environment_id: &str, profile_id: &str) -> (String, bool) {
    if profile_id == DEFAULT_BROWSER_PROFILE_ID {
        let digest = short_sha256_hex(environment_id.as_bytes(), 12);
        return (format!("persist:preview-{digest}"), false);
    }
    let scope = serde_json::to_string(&(environment_id, profile_id))
        .unwrap_or_else(|_| format!("{environment_id}:{profile_id}"));
    let digest = short_sha256_hex(scope.as_bytes(), 12);
    if profile_id == INCOGNITO_BROWSER_PROFILE_ID {
        (format!("preview-incognito-{digest}"), true)
    } else {
        (format!("persist:preview-profile-{digest}"), false)
    }
}

fn sync_history_flags(record: &mut PreviewTabRecord) {
    let Some(idx) = record.history_index else {
        record.state.can_go_back = false;
        record.state.can_go_forward = false;
        return;
    };
    record.state.can_go_back = idx > 0;
    record.state.can_go_forward = idx + 1 < record.history.len();
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
