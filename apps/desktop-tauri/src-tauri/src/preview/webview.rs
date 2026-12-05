//! Tauri v2 child webview helper (`WebviewBuilder` + `Window::add_child`), bounds clamping,
//! zoom stepping, JS injection helpers, and strict top-level URL scheme allowlisting.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Position, Rect, Size, Webview,
    WebviewUrl, WebviewWindowBuilder,
};
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::preview::tunnel::is_loopback_host;
use crate::preview::{DesktopPreviewOpenLinkEvent, PreviewManager, PreviewTabStateEventPayload};

/// Label of the primary host window defined in `tauri.conf.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Security-hardened web preferences string reported by `preview_get_config`.
pub const PREVIEW_WEBVIEW_PREFERENCES: &str =
    "contextIsolation=true,sandbox=true,nodeIntegration=false";

/// Maximum accepted preview URL length matching `PREVIEW_URL_MAX_LENGTH` in contracts.
pub const PREVIEW_URL_MAX_LENGTH: usize = 2_048;

/// Maximum retained preview page title length matching `PREVIEW_TITLE_MAX_LENGTH` in contracts.
pub const PREVIEW_TITLE_MAX_LENGTH: usize = 512;

/// Minimum allowed preview zoom factor (`PREVIEW_ZOOM_LEVELS[0]`).
pub const PREVIEW_ZOOM_MIN: f64 = 0.25;

/// Maximum allowed preview zoom factor (`PREVIEW_ZOOM_LEVELS[last]`).
pub const PREVIEW_ZOOM_MAX: f64 = 5.0;

/// Default preview zoom factor.
pub const DEFAULT_PREVIEW_ZOOM: f64 = 1.0;

/// Discrete browser zoom steps matching `PREVIEW_ZOOM_LEVELS` in `packages/contracts/src/preview.ts`.
pub const PREVIEW_ZOOM_LEVELS: &[f64] = &[
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// Schemes explicitly rejected even when followed by a numeric token (e.g. `javascript:1234`).
const DISALLOWED_SCHEMES: &[&str] = &[
    "about",
    "asset",
    "blob",
    "chrome",
    "chrome-extension",
    "data",
    "edge",
    "file",
    "filesystem",
    "ftp",
    "javascript",
    "mailto",
    "moz-extension",
    "romulus",
    "tauri",
    "tel",
    "vbscript",
    "view-source",
    "ws",
    "wss",
];

/// Color scheme override matching `DesktopPreviewColorScheme` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPreviewColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

impl DesktopPreviewColorScheme {
    /// Returns the CSS `color-scheme` keyword representation.
    #[must_use]
    pub const fn as_css_value(self) -> &'static str {
        match self {
            Self::System => "light dark",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// Logical host rectangle reported by `DesktopBrowserHost` via `preview_set_bounds`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewHostBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub visible: bool,
}

/// Returns whether a parsed URL is permitted for top-level preview webview navigation.
///
/// Only `http:`, `https:`, and `about:blank` are allowed; `file:`, `javascript:`, `data:`,
/// `tauri:`, `asset:`, and all other schemes are rejected.
#[must_use]
pub fn is_allowed_navigation_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") || url.as_str() == "about:blank"
}

/// Returns whether a parsed URL is permitted to be surfaced via `preview:open-link`.
#[must_use]
pub fn is_allowed_open_link_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Validates and normalizes a top-level navigation URL for a preview webview.
///
/// Allows `http://`, `https://`, `about:blank`, and schemeless hosts (defaulting loopback hosts
/// to `http://` and non-loopback hosts to `https://`). Explicitly rejects unsafe schemes such as
/// `file:`, `javascript:`, `data:`, `vbscript:`, `blob:`, `tauri:`, and `asset:`.
pub fn validate_navigation_url(raw: &str) -> DesktopResult<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "preview URL must not be empty".to_owned(),
        ));
    }
    if trimmed.len() > PREVIEW_URL_MAX_LENGTH {
        return Err(DesktopError::InvalidInput(format!(
            "preview URL exceeds maximum length of {PREVIEW_URL_MAX_LENGTH} characters"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(DesktopError::InvalidInput(
            "preview URL must not contain control characters".to_owned(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Url::parse("about:blank")
            .map_err(|err| DesktopError::InvalidInput(format!("invalid blank URL: {err}")));
    }

    if let Some((scheme, _)) = trimmed.split_once("://") {
        let lower_scheme = scheme.to_ascii_lowercase();
        if lower_scheme != "http" && lower_scheme != "https" {
            return Err(DesktopError::Forbidden(format!(
                "blocked disallowed preview URL scheme `{lower_scheme}`"
            )));
        }
        let parsed = Url::parse(trimmed)
            .map_err(|err| DesktopError::InvalidInput(format!("invalid preview URL: {err}")))?;
        if !is_allowed_navigation_url(&parsed) || parsed.host_str().is_none() {
            return Err(DesktopError::Forbidden(format!(
                "blocked disallowed preview URL scheme `{}`",
                parsed.scheme()
            )));
        }
        return Ok(parsed);
    }

    let authority_segment = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
    if !authority_segment.starts_with('[')
        && let Some((before_colon, after_colon)) = authority_segment.split_once(':')
    {
        let lower_prefix = before_colon.to_ascii_lowercase();
        let is_disallowed_scheme = DISALLOWED_SCHEMES.contains(&lower_prefix.as_str());
        let is_valid_port = !after_colon.is_empty()
            && after_colon.chars().all(|ch| ch.is_ascii_digit())
            && after_colon.parse::<u16>().is_ok_and(|port| port > 0);
        if is_disallowed_scheme || !is_valid_port {
            return Err(DesktopError::Forbidden(format!(
                "blocked disallowed preview URL scheme `{lower_prefix}`"
            )));
        }
    }

    let host_candidate = if let Some(rest) = authority_segment.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority_segment
            .split(':')
            .next()
            .unwrap_or(authority_segment)
    };
    let default_scheme = if is_loopback_host(host_candidate) {
        "http"
    } else {
        "https"
    };
    let candidate = format!("{default_scheme}://{trimmed}");
    let parsed = Url::parse(&candidate)
        .map_err(|err| DesktopError::InvalidInput(format!("invalid preview URL: {err}")))?;
    if !is_allowed_navigation_url(&parsed) || parsed.host_str().is_none() {
        return Err(DesktopError::Forbidden(format!(
            "blocked disallowed preview URL scheme `{}`",
            parsed.scheme()
        )));
    }
    Ok(parsed)
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Clamps logical preview bounds to non-negative coordinates (and optional viewport dimensions),
/// collapsing empty rects to `visible = false` to mirror `clampPreviewBounds` in `DesktopBrowserHost.tsx`.
#[must_use]
pub fn clamp_preview_bounds(
    bounds: PreviewHostBounds,
    viewport_width: Option<f64>,
    viewport_height: Option<f64>,
) -> PreviewHostBounds {
    let left = finite_or_zero(bounds.x).floor();
    let top = finite_or_zero(bounds.y).floor();
    let right = left + finite_or_zero(bounds.width).ceil();
    let bottom = top + finite_or_zero(bounds.height).ceil();

    let (x, width) = match viewport_width {
        Some(vw) => {
            let max_w = finite_or_zero(vw).floor().max(0.0);
            let x = left.clamp(0.0, max_w);
            let clamped_right = right.clamp(0.0, max_w);
            (x, (clamped_right - x).max(0.0))
        }
        None => {
            let x = left.max(0.0);
            let clamped_right = right.max(0.0);
            (x, (clamped_right - x).max(0.0))
        }
    };

    let (y, height) = match viewport_height {
        Some(vh) => {
            let max_h = finite_or_zero(vh).floor().max(0.0);
            let y = top.clamp(0.0, max_h);
            let clamped_bottom = bottom.clamp(0.0, max_h);
            (y, (clamped_bottom - y).max(0.0))
        }
        None => {
            let y = top.max(0.0);
            let clamped_bottom = bottom.max(0.0);
            (y, (clamped_bottom - y).max(0.0))
        }
    };

    PreviewHostBounds {
        x,
        y,
        width,
        height,
        visible: bounds.visible && width > 0.0 && height > 0.0,
    }
}

/// Validates and clamps a preview zoom factor to `[PREVIEW_ZOOM_MIN, PREVIEW_ZOOM_MAX]`.
pub fn clamp_zoom_factor(factor: f64) -> DesktopResult<f64> {
    if !factor.is_finite() || factor <= 0.0 {
        return Err(DesktopError::InvalidInput(
            "zoomFactor must be a finite positive number".to_owned(),
        ));
    }
    Ok(factor.clamp(PREVIEW_ZOOM_MIN, PREVIEW_ZOOM_MAX))
}

/// Returns the next discrete zoom step strictly greater than `current`, capped at `PREVIEW_ZOOM_MAX`.
#[must_use]
pub fn step_zoom_in(current: f64) -> f64 {
    let base = if current.is_finite() && current > 0.0 {
        current
    } else {
        DEFAULT_PREVIEW_ZOOM
    };
    for &level in PREVIEW_ZOOM_LEVELS {
        if level > base + 1e-6 {
            return level;
        }
    }
    PREVIEW_ZOOM_MAX
}

/// Returns the previous discrete zoom step strictly smaller than `current`, floored at `PREVIEW_ZOOM_MIN`.
#[must_use]
pub fn step_zoom_out(current: f64) -> f64 {
    let base = if current.is_finite() && current > 0.0 {
        current
    } else {
        DEFAULT_PREVIEW_ZOOM
    };
    for &level in PREVIEW_ZOOM_LEVELS.iter().rev() {
        if level < base - 1e-6 {
            return level;
        }
    }
    PREVIEW_ZOOM_MIN
}

/// Truncates a preview page title to `PREVIEW_TITLE_MAX_LENGTH` Unicode scalar values.
#[must_use]
pub fn truncate_preview_title(title: &str) -> String {
    title.chars().take(PREVIEW_TITLE_MAX_LENGTH).collect()
}

/// Derives a collision-resistant ASCII Tauri webview label for a preview tab ID.
#[must_use]
pub fn webview_label_for_tab(tab_id: &str) -> String {
    format!("preview-{}", short_sha256_hex(tab_id.as_bytes(), 8))
}

/// Derives a collision-resistant ASCII Tauri window label for a tab's Picture-in-Picture window.
#[must_use]
pub fn pip_window_label_for_tab(tab_id: &str) -> String {
    format!("preview-pip-{}", short_sha256_hex(tab_id.as_bytes(), 8))
}

/// Derives a deterministic persistent profile data directory inside `state_dir/preview-profiles/`.
#[must_use]
pub fn partition_storage_dir(state_dir: &Path, partition: &str) -> PathBuf {
    state_dir
        .join("preview-profiles")
        .join(short_sha256_hex(partition.as_bytes(), 12))
}

/// Hex-encodes the first `byte_len` bytes of the SHA-256 digest of `input`.
#[must_use]
pub fn short_sha256_hex(input: &[u8], byte_len: usize) -> String {
    let digest = Sha256::digest(input);
    let take = byte_len.min(digest.len());
    let mut out = String::with_capacity(take * 2);
    for &byte in &digest[..take] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Builds safe JS to apply color-scheme preference inside a child webview document.
#[must_use]
pub fn build_color_scheme_script(color_scheme: DesktopPreviewColorScheme) -> String {
    let css_value = color_scheme.as_css_value();
    let encoded = serde_json::to_string(css_value).unwrap_or_else(|_| "\"light dark\"".to_owned());
    format!(
        "(() => {{ try {{ if (document.documentElement) {{ document.documentElement.style.colorScheme = {encoded}; }} }} catch (_) {{}} }})();"
    )
}

/// Builds safe JS to mute or unmute active HTMLMediaElements inside a child webview.
#[must_use]
pub fn build_audio_muted_script(muted: bool) -> String {
    let flag = if muted { "true" } else { "false" };
    format!(
        "(() => {{ try {{ document.querySelectorAll('audio,video').forEach((el) => {{ el.muted = {flag}; }}); }} catch (_) {{}} }})();"
    )
}

/// Builds safe JS to perform find-in-page using `window.find` inside a child webview.
#[must_use]
pub fn build_find_in_page_script(text: &str, forward: bool, new_session: bool) -> String {
    let encoded = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned());
    let backwards = if forward { "false" } else { "true" };
    let clear = if new_session {
        "try { window.getSelection()?.removeAllRanges(); } catch (_) {}"
    } else {
        ""
    };
    format!(
        "(() => {{ try {{ {clear} window.find({encoded}, false, {backwards}, true, false, false, false); }} catch (_) {{}} }})();"
    )
}

/// Builds safe JS to clear the active find-in-page selection highlight.
#[must_use]
pub fn build_stop_find_in_page_script() -> String {
    "(() => { try { window.getSelection()?.removeAllRanges(); } catch (_) {} })();".to_owned()
}

/// Builds safe JS to trigger a cache-bypassing reload inside a child webview.
#[must_use]
pub fn build_hard_reload_script() -> String {
    "(() => { try { window.location.reload(); } catch (_) {} })();".to_owned()
}

/// Builds safe JS to halt an in-progress document load inside a child webview.
#[must_use]
pub fn build_stop_loading_script() -> String {
    "(() => { try { window.stop(); } catch (_) {} })();".to_owned()
}

/// Builds safe JS to activate a non-destructive element-picker highlight overlay.
#[must_use]
pub fn build_element_picker_script(tab_id: &str) -> String {
    let encoded_tab = serde_json::to_string(tab_id).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "(() => {{ try {{ window.__romPreviewPickerTab = {encoded_tab}; document.documentElement.dataset.romPreviewPicking = 'true'; }} catch (_) {{}} }})();"
    )
}

/// Builds safe JS to cancel and clean up the element-picker highlight overlay.
#[must_use]
pub fn build_cancel_element_picker_script() -> String {
    "(() => { try { delete window.__romPreviewPickerTab; delete document.documentElement.dataset.romPreviewPicking; } catch (_) {} })();".to_owned()
}

/// Returns an existing child webview for `tab_id`, or creates and attaches one to `"main"` if the
/// main window exists. Returns `Ok(None)` cleanly when running without a live desktop window.
pub fn ensure_child_webview(
    app: &AppHandle,
    manager: &PreviewManager,
    tab_id: &str,
    initial_url: Url,
) -> DesktopResult<Option<Webview>> {
    if !is_allowed_navigation_url(&initial_url) {
        return Err(DesktopError::Forbidden(format!(
            "blocked disallowed preview URL scheme `{}`",
            initial_url.scheme()
        )));
    }

    let label = webview_label_for_tab(tab_id);
    if let Some(existing) = app.get_webview(&label) {
        return Ok(Some(existing));
    }

    let Some(main_window) = app.get_window(MAIN_WINDOW_LABEL) else {
        return Ok(None);
    };

    let tab_snapshot = manager.get_tab_snapshot(tab_id)?;
    let bounds = tab_snapshot.bounds;
    let initial_width = bounds.width.max(1.0);
    let initial_height = bounds.height.max(1.0);

    let app_for_new_window = app.clone();
    let tab_id_for_new_window = tab_id.to_owned();

    let app_for_page_load = app.clone();
    let manager_for_page_load = manager.clone();
    let tab_id_for_page_load = tab_id.to_owned();

    let app_for_title = app.clone();
    let manager_for_title = manager.clone();
    let tab_id_for_title = tab_id.to_owned();

    let mut builder =
        WebviewBuilder::<tauri::Wry>::new(label.as_str(), WebviewUrl::External(initial_url))
            .focused(false)
            .on_navigation(is_allowed_navigation_url)
            .on_new_window(move |url, _features| {
                if is_allowed_open_link_url(&url) {
                    let payload = DesktopPreviewOpenLinkEvent {
                        tab_id: tab_id_for_new_window.clone(),
                        url: url.to_string(),
                        background: false,
                    };
                    let _ = app_for_new_window.emit(events::EVENT_PREVIEW_OPEN_LINK, payload);
                }
                NewWindowResponse::Deny
            })
            .on_page_load(move |_webview, payload| {
                let url_str = payload.url().to_string();
                let updated =
                    match payload.event() {
                        PageLoadEvent::Started => manager_for_page_load
                            .on_page_load_started(&tab_id_for_page_load, &url_str),
                        PageLoadEvent::Finished => manager_for_page_load
                            .on_page_load_finished(&tab_id_for_page_load, &url_str),
                    };
                if let Some(state) = updated {
                    let _ = app_for_page_load.emit(
                        events::EVENT_PREVIEW_STATE_CHANGE,
                        PreviewTabStateEventPayload {
                            tab_id: tab_id_for_page_load.clone(),
                            state,
                        },
                    );
                }
            })
            .on_document_title_changed(move |_webview, title| {
                if let Some(state) = manager_for_title.on_title_changed(&tab_id_for_title, &title) {
                    let _ = app_for_title.emit(
                        events::EVENT_PREVIEW_STATE_CHANGE,
                        PreviewTabStateEventPayload {
                            tab_id: tab_id_for_title.clone(),
                            state,
                        },
                    );
                }
            });

    if let Some(routing) = manager.routing_for_tab(tab_id) {
        if routing.incognito {
            builder = builder.incognito(true);
        } else {
            let data_dir = partition_storage_dir(manager.state_dir(), &routing.partition);
            let _ = std::fs::create_dir_all(&data_dir);
            builder = builder.data_directory(data_dir);
        }
        if let Some(policy) = routing.proxy_policy
            && let Ok(proxy_url) = Url::parse(&policy.proxy_url)
        {
            builder = builder.proxy_url(proxy_url);
        }
    }

    let webview = main_window.add_child(
        builder,
        LogicalPosition::new(bounds.x, bounds.y),
        LogicalSize::new(initial_width, initial_height),
    )?;

    let _ = webview.set_zoom(tab_snapshot.state.zoom_factor);
    let _ = webview.eval(build_color_scheme_script(tab_snapshot.state.color_scheme));
    if tab_snapshot.state.audio_muted {
        let _ = webview.eval(build_audio_muted_script(true));
    }
    if !bounds.visible || !tab_snapshot.shown {
        let _ = webview.hide();
    }

    Ok(Some(webview))
}

/// Applies logical bounds and visibility to an attached child webview, if present.
pub fn apply_bounds(app: &AppHandle, tab_id: &str, bounds: PreviewHostBounds) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    if bounds.visible && bounds.width > 0.0 && bounds.height > 0.0 {
        webview.set_bounds(Rect {
            position: Position::Logical(LogicalPosition::new(bounds.x, bounds.y)),
            size: Size::Logical(LogicalSize::new(bounds.width, bounds.height)),
        })?;
        webview.show()?;
    } else {
        webview.hide()?;
    }
    Ok(())
}

/// Shows or hides an attached child webview according to `shown` and its current bounds.
pub fn apply_visibility(
    app: &AppHandle,
    tab_id: &str,
    shown: bool,
    bounds: PreviewHostBounds,
) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    if shown && bounds.visible && bounds.width > 0.0 && bounds.height > 0.0 {
        webview.show()?;
    } else {
        webview.hide()?;
    }
    Ok(())
}

/// Navigates an existing child webview (or lazily attaches one to `"main"`).
pub fn navigate_webview(
    app: &AppHandle,
    manager: &PreviewManager,
    tab_id: &str,
    url: Url,
) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.navigate(url)?;
    } else {
        let _ = ensure_child_webview(app, manager, tab_id, url)?;
    }
    Ok(())
}

/// Reloads an attached child webview, if present.
pub fn reload_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.reload()?;
    }
    Ok(())
}

/// Performs a hard reload (clearing cached subresources when possible) on an attached child webview.
pub fn hard_reload_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        let _ = webview.eval(build_hard_reload_script());
        webview.reload()?;
    }
    Ok(())
}

/// Stops an in-flight load on an attached child webview, if present.
pub fn stop_loading_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_stop_loading_script())?;
    }
    Ok(())
}

/// Updates zoom scale on an attached child webview, if present.
pub fn set_zoom_webview(app: &AppHandle, tab_id: &str, factor: f64) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.set_zoom(factor)?;
    }
    Ok(())
}

/// Applies color-scheme CSS override to an attached child webview, if present.
pub fn set_color_scheme_webview(
    app: &AppHandle,
    tab_id: &str,
    color_scheme: DesktopPreviewColorScheme,
) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_color_scheme_script(color_scheme))?;
    }
    Ok(())
}

/// Applies audio mute state to active media elements inside an attached child webview.
pub fn set_audio_muted_webview(app: &AppHandle, tab_id: &str, muted: bool) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_audio_muted_script(muted))?;
    }
    Ok(())
}

/// Evaluates find-in-page inside an attached child webview.
pub fn find_in_page_webview(
    app: &AppHandle,
    tab_id: &str,
    text: &str,
    forward: bool,
    new_session: bool,
) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_find_in_page_script(text, forward, new_session))?;
    }
    Ok(())
}

/// Clears find-in-page highlight inside an attached child webview.
pub fn stop_find_in_page_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_stop_find_in_page_script())?;
    }
    Ok(())
}

/// Injects element-picker mode into an attached child webview. Returns `true` if a live webview
/// accepted the script, or `false` when running headlessly without an attached webview.
pub fn start_element_picker_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<bool> {
    let label = webview_label_for_tab(tab_id);
    let Some(webview) = app.get_webview(&label) else {
        return Ok(false);
    };
    webview.eval(build_element_picker_script(tab_id))?;
    Ok(true)
}

/// Cancels element-picker mode inside an attached child webview, if present.
pub fn cancel_element_picker_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.eval(build_cancel_element_picker_script())?;
    }
    Ok(())
}

/// Opens developer tools for an attached child webview in debug builds.
pub fn open_devtools_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    #[cfg(debug_assertions)]
    {
        webview.open_devtools();
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = webview;
        tracing::debug!(
            tab_id = %tab_id,
            "preview_open_dev_tools is only enabled in debug builds"
        );
    }
    Ok(())
}

/// Closes and detaches the child webview for `tab_id`, if present.
pub fn close_child_webview(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let label = webview_label_for_tab(tab_id);
    if let Some(webview) = app.get_webview(&label) {
        webview.close()?;
    }
    Ok(())
}

/// Clears all browsing data for every currently attached preview child webview matching `tab_ids`.
pub fn clear_browsing_data_for_tabs(app: &AppHandle, tab_ids: &[String]) {
    for tab_id in tab_ids {
        let label = webview_label_for_tab(tab_id);
        if let Some(webview) = app.get_webview(&label) {
            let _ = webview.clear_all_browsing_data();
        }
    }
}

/// Opens (or focuses) a floating always-on-top Picture-in-Picture window for `tab_id`.
pub fn open_pip_window(
    app: &AppHandle,
    tab_id: &str,
    url: Option<Url>,
    title: &str,
) -> DesktopResult<()> {
    let pip_label = pip_window_label_for_tab(tab_id);
    if let Some(existing) = app.get_webview_window(&pip_label) {
        existing.show()?;
        existing.set_focus()?;
        return Ok(());
    }
    let target_url = match url {
        Some(u) if is_allowed_navigation_url(&u) => u,
        _ => Url::parse("about:blank")
            .map_err(|err| DesktopError::Internal(format!("failed to parse blank URL: {err}")))?,
    };
    let window_title = if title.trim().is_empty() {
        "Browser preview".to_owned()
    } else {
        format!("Preview · {}", truncate_preview_title(title.trim()))
    };
    let _window =
        WebviewWindowBuilder::new(app, pip_label.as_str(), WebviewUrl::External(target_url))
            .title(window_title)
            .inner_size(480.0, 320.0)
            .min_inner_size(240.0, 160.0)
            .always_on_top(true)
            .resizable(true)
            .skip_taskbar(true)
            .on_navigation(is_allowed_navigation_url)
            .build()?;
    Ok(())
}

/// Closes a tab's Picture-in-Picture window, if open.
pub fn close_pip_window(app: &AppHandle, tab_id: &str) -> DesktopResult<()> {
    let pip_label = pip_window_label_for_tab(tab_id);
    if let Some(existing) = app.get_webview_window(&pip_label) {
        existing.close()?;
    }
    Ok(())
}
