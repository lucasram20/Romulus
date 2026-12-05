//! Canonical Tauri event names matching `TAURI_BRIDGE_EVENTS` in
//! `apps/web-astro/src/bridge/tauriDesktopBridge.ts`.

pub const EVENT_APP_ACTIVATION_REQUEST: &str = "desktop:app-activation-request";
pub const EVENT_MENU_ACTION: &str = "desktop:menu-action";
pub const EVENT_NOTIFICATION_BADGE_CLEAR: &str = "desktop:notification-badge-clear";
pub const EVENT_QUIT_SHORTCUT: &str = "desktop:quit-shortcut";
pub const EVENT_SNAP_SHOT: &str = "desktop:snap-shot-event";
pub const EVENT_SSH_PASSWORD_PROMPT: &str = "desktop:ssh-password-prompt";
pub const EVENT_SSH_PASSWORD_PROMPT_SETTLED: &str = "desktop:ssh-password-prompt-settled";
pub const EVENT_TRACKPAD_SCROLL_BEGIN: &str = "desktop:trackpad-scroll-begin";
pub const EVENT_TRACKPAD_SCROLL_END: &str = "desktop:trackpad-scroll-end";
pub const EVENT_UPDATE_STATE: &str = "desktop:update-state";
pub const EVENT_WEB_LINKS_OPEN: &str = "desktop:web-links-open";
pub const EVENT_WINDOW_FULLSCREEN_STATE_CHANGE: &str = "desktop:window-fullscreen-state-change";

pub const EVENT_PREVIEW_ANNOTATION_VOICE: &str = "preview:annotation-voice-event";
pub const EVENT_PREVIEW_FIND_RESULT: &str = "preview:find-result";
pub const EVENT_PREVIEW_OPEN_LINK: &str = "preview:open-link";
pub const EVENT_PREVIEW_POINTER: &str = "preview:pointer-event";
pub const EVENT_PREVIEW_PORT_FORWARDS: &str = "preview:port-forwards";
pub const EVENT_PREVIEW_RECORDING_INPUT: &str = "preview:recording-input";
pub const EVENT_PREVIEW_STATE_CHANGE: &str = "preview:state-change";
pub const EVENT_PREVIEW_TUNNEL_ACCESS_REQUEST: &str = "preview:tunnel-access-request";

/// Every event name emitted to the Astro/React WebView, kept in sync with `tauriDesktopBridge.ts`.
pub const ALL_BRIDGE_EVENTS: &[&str] = &[
    EVENT_APP_ACTIVATION_REQUEST,
    EVENT_MENU_ACTION,
    EVENT_NOTIFICATION_BADGE_CLEAR,
    EVENT_QUIT_SHORTCUT,
    EVENT_SNAP_SHOT,
    EVENT_SSH_PASSWORD_PROMPT,
    EVENT_SSH_PASSWORD_PROMPT_SETTLED,
    EVENT_TRACKPAD_SCROLL_BEGIN,
    EVENT_TRACKPAD_SCROLL_END,
    EVENT_UPDATE_STATE,
    EVENT_WEB_LINKS_OPEN,
    EVENT_WINDOW_FULLSCREEN_STATE_CHANGE,
    EVENT_PREVIEW_ANNOTATION_VOICE,
    EVENT_PREVIEW_FIND_RESULT,
    EVENT_PREVIEW_OPEN_LINK,
    EVENT_PREVIEW_POINTER,
    EVENT_PREVIEW_PORT_FORWARDS,
    EVENT_PREVIEW_RECORDING_INPUT,
    EVENT_PREVIEW_STATE_CHANGE,
    EVENT_PREVIEW_TUNNEL_ACCESS_REQUEST,
];
