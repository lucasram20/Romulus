//! Native application menus, context menus, paste-as-text, and notification badge (Track 4A).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use tauri::menu::{
    CheckMenuItemBuilder, Menu, MenuBuilder, MenuEvent, MenuItemBuilder, PredefinedMenuItem,
    Submenu, SubmenuBuilder,
};
use tauri::{AppHandle, Emitter as _, LogicalPosition, Manager as _, Position, Runtime};
use tauri_plugin_clipboard_manager::ClipboardExt as _;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::state::DesktopState;

/// Prefix marking dynamic context-menu item IDs routed through [`handle_menu_event`].
const CONTEXT_MENU_ID_PREFIX: &str = "__ctx__:";

/// Maximum allowed length for a Windows/overlay PNG data URL badge image.
const MAX_BADGE_IMAGE_LEN: usize = 16_384;

/// Maximum zoom factor applied via native menu zoom controls.
const MAX_ZOOM_FACTOR: f64 = 3.0;

/// Minimum zoom factor applied via native menu zoom controls.
const MIN_ZOOM_FACTOR: f64 = 0.5;

/// Context menu item descriptor matching `ContextMenuItem` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMenuItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub destructive: Option<bool>,
    #[serde(default)]
    pub disabled: Option<bool>,
    #[serde(default)]
    pub header: Option<bool>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub icon_image: Option<String>,
    #[serde(default)]
    pub separator_before: Option<bool>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub children: Option<Vec<ContextMenuItem>>,
}

/// Optional logical pixel coordinates for displaying a popup context menu.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMenuPosition {
    pub x: f64,
    pub y: f64,
}

/// Trigger source matching `ContextMenuSource` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextMenuSource {
    Mouse,
    Keyboard,
}

/// Tracks in-flight context menu requests and ensures the `on_menu_event` hook is registered once.
#[derive(Clone, Default)]
pub struct MenuBroker {
    inner: Arc<MenuBrokerInner>,
}

#[derive(Default)]
struct MenuBrokerInner {
    listener_installed: AtomicBool,
    pending_context_menus: DashMap<String, oneshot::Sender<String>>,
}

impl MenuBroker {
    /// Creates an empty menu broker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a waiter for context menu `request_token`.
    #[must_use]
    pub fn register_context_menu(&self, request_token: String) -> oneshot::Receiver<String> {
        let (tx, rx) = oneshot::channel();
        self.inner.pending_context_menus.insert(request_token, tx);
        rx
    }

    /// Removes a pending context menu registration (on timeout, dismiss, or drop).
    pub fn cancel_context_menu(&self, request_token: &str) {
        self.inner.pending_context_menus.remove(request_token);
    }

    /// Resolves a context menu item click when `raw_id` carries the `__ctx__:<token>:<item_id>` prefix.
    /// Returns `true` if the event belonged to a context menu (even if already expired).
    pub fn try_resolve_context_menu(&self, raw_id: &str) -> bool {
        let Some(rest) = raw_id.strip_prefix(CONTEXT_MENU_ID_PREFIX) else {
            return false;
        };
        let Some((token, item_id)) = rest.split_once(':') else {
            return true;
        };
        if let Some((_, sender)) = self.inner.pending_context_menus.remove(token) {
            let _ = sender.send(item_id.to_owned());
        }
        true
    }
}

/// Returns the managed [`MenuBroker`], creating one on demand.
pub fn ensure_menu_broker<R: Runtime>(app: &AppHandle<R>) -> MenuBroker {
    if let Some(existing) = app.try_state::<MenuBroker>() {
        return existing.inner().clone();
    }
    let created = MenuBroker::new();
    let _ = app.manage(created.clone());
    app.try_state::<MenuBroker>()
        .map_or(created, |managed| managed.inner().clone())
}

/// Registers the global desktop menu event handler on `app` at most once.
pub fn install_menu_event_listener<R: Runtime>(app: &AppHandle<R>) {
    let broker = ensure_menu_broker(app);
    if broker
        .inner
        .listener_installed
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    app.on_menu_event(|app_handle, event| {
        handle_menu_event(app_handle, &event);
    });
}

/// Dispatches a native menu event to pending context menu waiters or emits `desktop:menu-action`.
pub fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, event: &MenuEvent) {
    let action_id = event.id().as_ref();
    let broker = ensure_menu_broker(app);
    if broker.try_resolve_context_menu(action_id) {
        return;
    }

    match action_id {
        "window-minimize" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.minimize();
            }
            return;
        }
        "toggle-fullscreen" => {
            if let Some(window) = app.get_webview_window("main") {
                let next = !window.is_fullscreen().unwrap_or(false);
                if window.set_fullscreen(next).is_ok() {
                    let _ = app.emit(events::EVENT_WINDOW_FULLSCREEN_STATE_CHANGE, next);
                }
            }
            return;
        }
        "zoom-in" | "zoom-out" | "zoom-reset" => {
            apply_window_zoom(app, action_id);
        }
        _ => {}
    }

    let _ = app.emit(events::EVENT_MENU_ACTION, action_id);
}

fn apply_window_zoom<R: Runtime>(app: &AppHandle<R>, action: &str) {
    let next_factor = if let Some(desktop_state) = app.try_state::<DesktopState>() {
        let current = desktop_state.window_zoom_factor();
        let updated = match action {
            "zoom-in" => (current + 0.1).min(MAX_ZOOM_FACTOR),
            "zoom-out" => (current - 0.1).max(MIN_ZOOM_FACTOR),
            _ => 1.0,
        };
        desktop_state.set_window_zoom_factor(updated);
        updated
    } else {
        1.0
    };

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_zoom(next_factor);
    }
}

/// Builds the cross-platform Romulus application menu bar (File, Edit, View, Window, Help)
/// and installs the menu event dispatcher emitting [`events::EVENT_MENU_ACTION`].
pub fn build_app_menu<R: Runtime>(app: &AppHandle<R>) -> DesktopResult<Menu<R>> {
    install_menu_event_listener(app);

    let settings_item = MenuItemBuilder::with_id("open-settings", "Settings...")
        .accelerator("CmdOrCtrl+,")
        .build(app)?;
    let check_updates_item =
        MenuItemBuilder::with_id("check-for-updates", "Check for Updates...").build(app)?;
    let quit_label = if cfg!(target_os = "windows") {
        "Exit"
    } else {
        "Quit Romulus"
    };
    let quit_item = PredefinedMenuItem::quit(app, Some(quit_label))?;

    let file_submenu = SubmenuBuilder::new(app, "File")
        .item(&settings_item)
        .separator()
        .item(&quit_item)
        .build()?;

    let paste_as_text_item = MenuItemBuilder::with_id("paste-as-text", "Paste as Text")
        .accelerator("CmdOrCtrl+Shift+V")
        .build(app)?;
    let edit_submenu = SubmenuBuilder::new(app, "Edit")
        .item(&PredefinedMenuItem::undo(app, Some("Undo"))?)
        .item(&PredefinedMenuItem::redo(app, Some("Redo"))?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, Some("Cut"))?)
        .item(&PredefinedMenuItem::copy(app, Some("Copy"))?)
        .item(&PredefinedMenuItem::paste(app, Some("Paste"))?)
        .item(&paste_as_text_item)
        .separator()
        .item(&PredefinedMenuItem::select_all(app, Some("Select All"))?)
        .build()?;

    let reload_item = MenuItemBuilder::with_id("reload", "Reload")
        .accelerator("CmdOrCtrl+R")
        .build(app)?;
    let force_reload_item = MenuItemBuilder::with_id("force-reload", "Force Reload")
        .accelerator("CmdOrCtrl+Shift+R")
        .build(app)?;
    let devtools_accel = if cfg!(target_os = "macos") {
        "Alt+Cmd+I"
    } else {
        "Ctrl+Shift+I"
    };
    let devtools_item = MenuItemBuilder::with_id("toggle-dev-tools", "Toggle Developer Tools")
        .accelerator(devtools_accel)
        .build(app)?;
    let zoom_reset_item = MenuItemBuilder::with_id("zoom-reset", "Actual Size")
        .accelerator("CmdOrCtrl+0")
        .build(app)?;
    let zoom_in_item = MenuItemBuilder::with_id("zoom-in", "Zoom In")
        .accelerator("CmdOrCtrl+=")
        .build(app)?;
    let zoom_out_item = MenuItemBuilder::with_id("zoom-out", "Zoom Out")
        .accelerator("CmdOrCtrl+-")
        .build(app)?;
    let fullscreen_item =
        MenuItemBuilder::with_id("toggle-fullscreen", "Toggle Full Screen").build(app)?;

    let view_submenu = SubmenuBuilder::new(app, "View")
        .item(&reload_item)
        .item(&force_reload_item)
        .item(&devtools_item)
        .separator()
        .item(&zoom_reset_item)
        .item(&zoom_in_item)
        .item(&zoom_out_item)
        .separator()
        .item(&fullscreen_item)
        .build()?;

    let minimize_item = MenuItemBuilder::with_id("window-minimize", "Minimize").build(app)?;
    let window_submenu = SubmenuBuilder::new(app, "Window")
        .item(&minimize_item)
        .build()?;

    let help_submenu = SubmenuBuilder::new(app, "Help")
        .item(&check_updates_item)
        .build()?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &file_submenu,
            &edit_submenu,
            &view_submenu,
            &window_submenu,
            &help_submenu,
        ])
        .build()?;

    Ok(menu)
}

fn format_menu_label(item: &ContextMenuItem) -> String {
    match item
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(detail) => format!("{} — {detail}", item.label),
        None => item.label.clone(),
    }
}

fn build_context_submenu<R: Runtime>(
    app: &AppHandle<R>,
    request_token: &str,
    label: &str,
    enabled: bool,
    children: &[ContextMenuItem],
) -> DesktopResult<Submenu<R>> {
    let mut builder = SubmenuBuilder::new(app, label).enabled(enabled);
    for child in children {
        if child.separator_before.unwrap_or(false) {
            builder = builder.separator();
        }
        let child_label = format_menu_label(child);
        let child_enabled = !child.disabled.unwrap_or(false) && !child.header.unwrap_or(false);
        if let Some(nested) = child.children.as_deref()
            && !nested.is_empty()
        {
            let submenu =
                build_context_submenu(app, request_token, &child_label, child_enabled, nested)?;
            builder = builder.item(&submenu);
        } else if let Some(checked) = child.checked {
            let encoded_id = format!("{CONTEXT_MENU_ID_PREFIX}{request_token}:{}", child.id);
            let check_item = CheckMenuItemBuilder::with_id(encoded_id, child_label)
                .checked(checked)
                .enabled(child_enabled)
                .build(app)?;
            builder = builder.item(&check_item);
        } else {
            let encoded_id = format!("{CONTEXT_MENU_ID_PREFIX}{request_token}:{}", child.id);
            let menu_item = MenuItemBuilder::with_id(encoded_id, child_label)
                .enabled(child_enabled)
                .build(app)?;
            builder = builder.item(&menu_item);
        }
    }
    Ok(builder.build()?)
}

fn build_context_menu<R: Runtime>(
    app: &AppHandle<R>,
    request_token: &str,
    items: &[ContextMenuItem],
) -> DesktopResult<Menu<R>> {
    let mut builder = MenuBuilder::new(app);
    for item in items {
        if item.separator_before.unwrap_or(false) {
            builder = builder.separator();
        }
        let label = format_menu_label(item);
        let enabled = !item.disabled.unwrap_or(false) && !item.header.unwrap_or(false);
        if let Some(children) = item.children.as_deref()
            && !children.is_empty()
        {
            let submenu = build_context_submenu(app, request_token, &label, enabled, children)?;
            builder = builder.item(&submenu);
        } else if let Some(checked) = item.checked {
            let encoded_id = format!("{CONTEXT_MENU_ID_PREFIX}{request_token}:{}", item.id);
            let check_item = CheckMenuItemBuilder::with_id(encoded_id, label)
                .checked(checked)
                .enabled(enabled)
                .build(app)?;
            builder = builder.item(&check_item);
        } else {
            let encoded_id = format!("{CONTEXT_MENU_ID_PREFIX}{request_token}:{}", item.id);
            let menu_item = MenuItemBuilder::with_id(encoded_id, label)
                .enabled(enabled)
                .build(app)?;
            builder = builder.item(&menu_item);
        }
    }
    Ok(builder.build()?)
}

/// Validates an optional notification badge PNG data URL.
pub fn validate_notification_badge_image(image: Option<&str>) -> DesktopResult<()> {
    let Some(data_url) = image else {
        return Ok(());
    };
    if data_url.len() > MAX_BADGE_IMAGE_LEN {
        return Err(DesktopError::InvalidInput(
            "notification badge image exceeds maximum allowed size".to_owned(),
        ));
    }
    let Some(encoded) = data_url.strip_prefix("data:image/png;base64,") else {
        return Err(DesktopError::InvalidInput(
            "notification badge image must be a base64 PNG data URL".to_owned(),
        ));
    };
    if encoded.is_empty()
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(DesktopError::InvalidInput(
            "notification badge image carries invalid base64 payload".to_owned(),
        ));
    }
    Ok(())
}

/// Displays a native popup context menu on the main window and returns the chosen item ID, or `null`.
#[tauri::command]
pub async fn desktop_show_context_menu(
    app: AppHandle,
    items: Vec<ContextMenuItem>,
    position: Option<ContextMenuPosition>,
    source: Option<ContextMenuSource>,
) -> DesktopResult<Option<String>> {
    if items.is_empty() {
        return Ok(None);
    }
    let Some(window) = app.get_webview_window("main") else {
        return Ok(None);
    };

    tracing::debug!(
        ?source,
        item_count = items.len(),
        "showing native context menu"
    );
    install_menu_event_listener(&app);
    let broker = ensure_menu_broker(&app);
    let request_token = Uuid::new_v4().simple().to_string();
    let rx = broker.register_context_menu(request_token.clone());
    let menu = build_context_menu(&app, &request_token, &items)?;

    let popup_result = match position {
        Some(pos) if pos.x.is_finite() && pos.y.is_finite() => {
            window.popup_menu_at(&menu, Position::Logical(LogicalPosition::new(pos.x, pos.y)))
        }
        _ => window.popup_menu(&menu),
    };
    if let Err(error) = popup_result {
        broker.cancel_context_menu(&request_token);
        return Err(DesktopError::Tauri(error));
    }

    // Windows and macOS popups block until dismissed; Linux GTK popups return asynchronously.
    let wait_window = if cfg!(any(target_os = "windows", target_os = "macos")) {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(60)
    };
    let selected = match tokio::time::timeout(wait_window, rx).await {
        Ok(Ok(item_id)) => Some(item_id),
        _ => None,
    };
    broker.cancel_context_menu(&request_token);
    Ok(selected)
}

/// Reads plain text from the OS clipboard via `tauri_plugin_clipboard_manager`, strips rich formatting,
/// and inserts it into the focused element of the main WebView.
#[tauri::command]
pub fn desktop_paste_as_text(app: AppHandle) -> DesktopResult<()> {
    let text = match app.clipboard().read_text() {
        Ok(text) if !text.is_empty() => text,
        Ok(_) => return Ok(()),
        Err(error) => {
            tracing::debug!(%error, "clipboard contained no plain text during paste-as-text");
            return Ok(());
        }
    };

    let _ = app.clipboard().write_text(text.as_str());

    if let Some(window) = app.get_webview_window("main") {
        let encoded = serde_json::to_string(&text)?;
        let script = format!(
            "(function(t){{var el=document.activeElement;if(!el)return;if(typeof document.execCommand==='function'&&document.execCommand('insertText',false,t))return;if('value' in el&&typeof el.selectionStart==='number'&&typeof el.selectionEnd==='number'){{var s=el.selectionStart,e=el.selectionEnd;el.value=el.value.slice(0,s)+t+el.value.slice(e);el.selectionStart=el.selectionEnd=s+t.length;el.dispatchEvent(new Event('input',{{bubbles:true}}));}}}})({encoded});"
        );
        let _ = window.eval(&script);
    }

    Ok(())
}

/// Updates the application notification badge state and clears/updates the OS window badge.
#[tauri::command]
pub fn desktop_set_notification_badge(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    count: i64,
    image: Option<String>,
) -> DesktopResult<()> {
    if count < 0 || count > i64::from(i32::MAX) {
        return Err(DesktopError::InvalidInput(
            "notification badge count must be between 0 and 2147483647".to_owned(),
        ));
    }
    validate_notification_badge_image(image.as_deref())?;

    if count == 0 {
        state.set_notification_badge(None);
        let _ = app.emit(events::EVENT_NOTIFICATION_BADGE_CLEAR, ());
    } else {
        state.set_notification_badge(Some(count.to_string()));
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_count((count > 0).then_some(count));
        #[cfg(target_os = "macos")]
        {
            let _ = window.set_badge_label((count > 0).then(|| count.to_string()));
        }
    }

    Ok(())
}
