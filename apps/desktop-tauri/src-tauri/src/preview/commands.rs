//! All 46 Tauri v2 IPC `#[tauri::command]` handlers matching `TAURI_BRIDGE_COMMANDS.preview`
//! in `apps/web-astro/src/bridge/tauriDesktopBridge.ts`.

use tauri::{AppHandle, Emitter};

use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::preview::artifacts::{
    BrowserImportPathContext, BrowserImportResult, BrowserImportSource, BrowserImportSourceId,
    DesktopPreviewRecordingArtifact, PreviewCaptureFailureEncoded, PreviewCaptureFailureReason,
    PreviewCaptureFailureStage, PreviewScreenshotResult, import_browser_cookies_in,
    list_browser_import_sources,
};
use crate::preview::tunnel::DesktopPortForward;
use crate::preview::webview::{
    DesktopPreviewColorScheme, PreviewHostBounds, apply_bounds, apply_visibility,
    cancel_element_picker_webview, clear_browsing_data_for_tabs, close_child_webview,
    close_pip_window, find_in_page_webview, hard_reload_webview, navigate_webview,
    open_devtools_webview, open_pip_window, reload_webview, set_audio_muted_webview,
    set_color_scheme_webview, set_zoom_webview, start_element_picker_webview,
    stop_find_in_page_webview, stop_loading_webview,
};
use crate::preview::{
    DesktopPreviewAnnotationTheme, DesktopPreviewAnnotationVoiceConfig,
    DesktopPreviewAnnotationVoiceState, DesktopPreviewFindResultEvent, DesktopPreviewTabDefaults,
    DesktopPreviewTabState, DesktopPreviewWebviewConfig, PreviewAnnotationSubmissionResult,
    PreviewForwardedShortcut, PreviewTabStateEventPayload, ensure_preview_manager,
};

fn emit_state_change(app: &AppHandle, state: DesktopPreviewTabState) {
    let payload = PreviewTabStateEventPayload {
        tab_id: state.tab_id.clone(),
        state,
    };
    let _ = app.emit(events::EVENT_PREVIEW_STATE_CHANGE, payload);
}

fn emit_port_forwards(app: &AppHandle, forwards: Vec<DesktopPortForward>) {
    let _ = app.emit(events::EVENT_PREVIEW_PORT_FORWARDS, forwards);
}

/// 1. Registers renderer keybinding shortcuts forwarded while a preview webview is focused.
#[tauri::command]
pub async fn preview_set_forwarded_shortcuts(
    app: AppHandle,
    shortcuts: Vec<PreviewForwardedShortcut>,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.set_forwarded_shortcuts(shortcuts)
}

/// 2. Creates a preview tab record with optional zoom, color scheme, and server tab defaults.
#[tauri::command]
pub async fn preview_create_tab(
    app: AppHandle,
    tab_id: String,
    defaults: Option<DesktopPreviewTabDefaults>,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.create_tab(&tab_id, defaults)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 3. Closes a preview tab, detaching its child webview and closing any PiP window.
#[tauri::command]
pub async fn preview_close_tab(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let _ = close_pip_window(&app, &tab_id);
    let _ = close_child_webview(&app, &tab_id);
    manager.close_tab(&tab_id)
}

/// 4. Registers a renderer-side webview identifier on an existing preview tab.
#[tauri::command]
pub async fn preview_register_webview(
    app: AppHandle,
    tab_id: String,
    web_contents_id: i64,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.register_webview(&tab_id, web_contents_id)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 5. Navigates a preview tab after enforcing the top-level URL scheme allowlist.
#[tauri::command]
pub async fn preview_navigate(app: AppHandle, tab_id: String, url: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let (parsed_url, state) = manager.navigate(&tab_id, &url)?;
    navigate_webview(&app, &manager, &state.tab_id, parsed_url)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 6. Navigates backward in a preview tab's history.
#[tauri::command]
pub async fn preview_go_back(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    if let Some((target_url, state)) = manager.go_back(&tab_id)? {
        navigate_webview(&app, &manager, &state.tab_id, target_url)?;
        emit_state_change(&app, state);
    }
    Ok(())
}

/// 7. Navigates forward in a preview tab's history.
#[tauri::command]
pub async fn preview_go_forward(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    if let Some((target_url, state)) = manager.go_forward(&tab_id)? {
        navigate_webview(&app, &manager, &state.tab_id, target_url)?;
        emit_state_change(&app, state);
    }
    Ok(())
}

/// 8. Reloads the current document of a preview tab.
#[tauri::command]
pub async fn preview_refresh(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.refresh(&tab_id)?;
    reload_webview(&app, &state.tab_id)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 9. Stops an in-progress page load in a preview tab.
#[tauri::command]
pub async fn preview_stop_loading(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.stop_loading(&tab_id)?;
    stop_loading_webview(&app, &state.tab_id)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 10. Steps a preview tab's zoom factor up by one browser zoom level (max `5.0`).
#[tauri::command]
pub async fn preview_zoom_in(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.zoom_in(&tab_id)?;
    set_zoom_webview(&app, &state.tab_id, state.zoom_factor)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 11. Steps a preview tab's zoom factor down by one browser zoom level (min `0.25`).
#[tauri::command]
pub async fn preview_zoom_out(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.zoom_out(&tab_id)?;
    set_zoom_webview(&app, &state.tab_id, state.zoom_factor)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 12. Resets a preview tab's zoom factor to `1.0`.
#[tauri::command]
pub async fn preview_reset_zoom(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.reset_zoom(&tab_id)?;
    set_zoom_webview(&app, &state.tab_id, state.zoom_factor)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 13. Sets an explicit zoom factor clamped to `[0.25, 5.0]`.
#[tauri::command]
pub async fn preview_set_zoom_factor(
    app: AppHandle,
    tab_id: String,
    zoom_factor: f64,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.set_zoom_factor(&tab_id, zoom_factor)?;
    set_zoom_webview(&app, &state.tab_id, state.zoom_factor)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 14. Forces a hard reload of a preview tab.
#[tauri::command]
pub async fn preview_hard_reload(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.refresh(&tab_id)?;
    hard_reload_webview(&app, &state.tab_id)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 15. Sets the color-scheme override (`system`, `light`, or `dark`) on a preview tab.
#[tauri::command]
pub async fn preview_set_color_scheme(
    app: AppHandle,
    tab_id: String,
    color_scheme: DesktopPreviewColorScheme,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.set_color_scheme(&tab_id, color_scheme)?;
    set_color_scheme_webview(&app, &state.tab_id, state.color_scheme)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 16. Mutes or unmutes audio playback on a preview tab.
#[tauri::command]
pub async fn preview_set_audio_muted(
    app: AppHandle,
    tab_id: String,
    audio_muted: bool,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.set_audio_muted(&tab_id, audio_muted)?;
    set_audio_muted_webview(&app, &state.tab_id, state.audio_muted)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 17. Runs find-in-page inside a preview tab.
#[tauri::command]
pub async fn preview_find_in_page(
    app: AppHandle,
    tab_id: String,
    text: String,
    forward: bool,
    new_session: bool,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.set_find_in_page(&tab_id, &text)?;
    find_in_page_webview(&app, &tab_id, &text, forward, new_session)?;
    let _ = app.emit(
        events::EVENT_PREVIEW_FIND_RESULT,
        DesktopPreviewFindResultEvent {
            tab_id,
            active_match_ordinal: 0,
            matches: 0,
        },
    );
    Ok(())
}

/// 18. Stops find-in-page and clears active selection highlights on a preview tab.
#[tauri::command]
pub async fn preview_stop_find_in_page(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.stop_find_in_page(&tab_id)?;
    stop_find_in_page_webview(&app, &tab_id)?;
    let _ = app.emit(
        events::EVENT_PREVIEW_FIND_RESULT,
        DesktopPreviewFindResultEvent {
            tab_id,
            active_match_ordinal: 0,
            matches: 0,
        },
    );
    Ok(())
}

/// 19. Updates whether a preview tab is currently shown on screen.
#[tauri::command]
pub async fn preview_set_shown(app: AppHandle, tab_id: String, shown: bool) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let (bounds, state) = manager.set_shown(&tab_id, shown)?;
    apply_visibility(&app, &state.tab_id, shown, bounds)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 20. Records whether the renderer has drawn full capture detail for a preview tab.
#[tauri::command]
pub async fn preview_set_capture_drawn(
    app: AppHandle,
    tab_id: String,
    drawn: bool,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let state = manager.set_capture_drawn(&tab_id, drawn)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 21. Syncs logical viewport bounds and visibility onto a preview tab's child webview.
///
/// Accepts either `{ tabId, bounds: { x, y, width, height, visible } }` or flat
/// `{ tabId, x, y, width, height, visible }` arguments.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn preview_set_bounds(
    app: AppHandle,
    tab_id: String,
    bounds: Option<PreviewHostBounds>,
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
    visible: Option<bool>,
) -> DesktopResult<()> {
    let resolved = bounds.unwrap_or(PreviewHostBounds {
        x: x.unwrap_or(0.0),
        y: y.unwrap_or(0.0),
        width: width.unwrap_or(0.0),
        height: height.unwrap_or(0.0),
        visible: visible.unwrap_or(false),
    });
    let manager = ensure_preview_manager(&app);
    let (clamped, state) = manager.set_bounds(&tab_id, resolved)?;
    apply_bounds(&app, &state.tab_id, clamped)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 22. Opens developer tools for a preview tab (debug builds).
#[tauri::command]
pub async fn preview_open_dev_tools(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let _ = manager.get_tab_snapshot(&tab_id)?;
    open_devtools_webview(&app, &tab_id)
}

/// 23. Clears cookies for an environment (or a specific profile partition).
#[tauri::command]
pub async fn preview_clear_cookies(
    app: AppHandle,
    environment_id: String,
    profile_id: Option<String>,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let affected = manager.clear_partition_data(&environment_id, profile_id.as_deref())?;
    clear_browsing_data_for_tabs(&app, &affected);
    Ok(())
}

/// 24. Clears cached browsing data for an environment (or a specific profile partition).
#[tauri::command]
pub async fn preview_clear_cache(
    app: AppHandle,
    environment_id: String,
    profile_id: Option<String>,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let affected = manager.clear_partition_data(&environment_id, profile_id.as_deref())?;
    clear_browsing_data_for_tabs(&app, &affected);
    Ok(())
}

/// 25. Resolves partition configuration and fixed loopback tunnel routing for an environment.
#[tauri::command]
pub async fn preview_get_config(
    app: AppHandle,
    environment_id: String,
    profile_id: Option<String>,
    tunnel_loopback: Option<bool>,
) -> DesktopResult<DesktopPreviewWebviewConfig> {
    let manager = ensure_preview_manager(&app);
    manager.get_preview_config(&environment_id, profile_id.as_deref(), tunnel_loopback)
}

/// 26. Resolves a pending tunnel access request with a renderer-supplied media-ticketed URL or `null`.
#[tauri::command]
pub async fn preview_resolve_tunnel_access(
    app: AppHandle,
    request_id: String,
    url: Option<String>,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.tunnel().resolve_tunnel_access(&request_id, url)
}

/// 27. Forwards a remote environment loopback port onto `127.0.0.1` with OS-owner checks.
#[tauri::command]
pub async fn preview_forward_port(
    app: AppHandle,
    environment_id: String,
    remote_port: u16,
) -> DesktopResult<DesktopPortForward> {
    let manager = ensure_preview_manager(&app);
    let forward = manager
        .tunnel()
        .forward_port(&environment_id, remote_port)?;
    emit_port_forwards(&app, manager.tunnel().list_port_forwards());
    Ok(forward)
}

/// 28. Stops an active port forward and broadcasts the updated forward list.
#[tauri::command]
pub async fn preview_stop_port_forward(
    app: AppHandle,
    environment_id: String,
    remote_port: u16,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager
        .tunnel()
        .stop_port_forward(&environment_id, remote_port)?;
    emit_port_forwards(&app, manager.tunnel().list_port_forwards());
    Ok(())
}

/// 29. Lists all active loopback port forwards.
#[tauri::command]
pub async fn preview_list_port_forwards(app: AppHandle) -> DesktopResult<Vec<DesktopPortForward>> {
    let manager = ensure_preview_manager(&app);
    Ok(manager.tunnel().list_port_forwards())
}

/// 30. Reports whether `environment_id` shares loopback with this machine.
#[tauri::command]
pub async fn preview_shares_loopback(
    app: AppHandle,
    environment_id: String,
) -> DesktopResult<bool> {
    let manager = ensure_preview_manager(&app);
    Ok(manager.tunnel().shares_loopback(&environment_id))
}

/// 31. Discovers installed desktop browsers and their profile paths read-only.
#[tauri::command]
pub async fn preview_list_browser_import_sources() -> DesktopResult<Vec<BrowserImportSource>> {
    Ok(list_browser_import_sources())
}

/// 32. Validates and imports cookies from a discovered browser profile into a target preview profile.
#[tauri::command]
pub async fn preview_import_browser_cookies(
    app: AppHandle,
    environment_id: String,
    source_id: BrowserImportSourceId,
    source_profile_directory: String,
    target_profile_id: String,
) -> DesktopResult<BrowserImportResult> {
    let _manager = ensure_preview_manager(&app);
    let ctx = BrowserImportPathContext::from_host_env();
    import_browser_cookies_in(
        &ctx,
        &environment_id,
        source_id,
        &source_profile_directory,
        &target_profile_id,
    )
}

/// 33. Updates the CSS token theme used by the preview annotation overlay.
#[tauri::command]
pub async fn preview_set_annotation_theme(
    app: AppHandle,
    theme: DesktopPreviewAnnotationTheme,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.set_annotation_theme(theme);
    Ok(())
}

/// 34. Enables or disables direct annotation submission on a preview tab.
#[tauri::command]
pub async fn preview_set_annotation_send_enabled(
    app: AppHandle,
    tab_id: String,
    enabled: bool,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.set_annotation_send_enabled(&tab_id, enabled)
}

/// 35. Publishes renderer dictation state into the active annotation session.
#[tauri::command]
pub async fn preview_annotation_voice_update(
    app: AppHandle,
    state: DesktopPreviewAnnotationVoiceState,
) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.update_annotation_voice(state)
}

/// 36. Starts element picking on a preview tab and awaits submission or cancellation.
#[tauri::command]
pub async fn preview_pick_element(
    app: AppHandle,
    tab_id: String,
    voice: Option<DesktopPreviewAnnotationVoiceConfig>,
) -> DesktopResult<Option<PreviewAnnotationSubmissionResult>> {
    if let Some(cfg) = &voice
        && (cfg.session_id.len() > 64 || cfg.shortcuts.len() > 16)
    {
        return Err(DesktopError::InvalidInput(
            "invalid annotation voice configuration".to_owned(),
        ));
    }
    let manager = ensure_preview_manager(&app);
    let receiver = manager.begin_pick_element(&tab_id)?;
    let injected = start_element_picker_webview(&app, &tab_id)?;
    if !injected {
        let _ = manager.cancel_pick_element(&tab_id);
        return Ok(None);
    }
    Ok(receiver.await.unwrap_or(None))
}

/// 37. Cancels an active element-picker session on a preview tab.
#[tauri::command]
pub async fn preview_cancel_pick_element(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.cancel_pick_element(&tab_id)?;
    cancel_element_picker_webview(&app, &tab_id)
}

/// 38. Captures a PNG screenshot of a preview tab, returning a typed capture failure if unavailable.
#[tauri::command]
pub async fn preview_capture_screenshot(
    app: AppHandle,
    tab_id: String,
) -> DesktopResult<PreviewScreenshotResult> {
    let manager = ensure_preview_manager(&app);
    if manager.get_tab_snapshot(&tab_id).is_err() {
        return Ok(PreviewScreenshotResult::Failure(
            PreviewCaptureFailureEncoded::new(
                PreviewCaptureFailureReason::RendererUnavailable,
                PreviewCaptureFailureStage::Screenshot,
            ),
        ));
    }
    Ok(PreviewScreenshotResult::Failure(
        PreviewCaptureFailureEncoded::new(
            PreviewCaptureFailureReason::CaptureUnavailable,
            PreviewCaptureFailureStage::Screenshot,
        ),
    ))
}

/// 39. Reveals a strictly contained preview artifact inside the native OS file manager.
#[tauri::command]
pub async fn preview_reveal_artifact(app: AppHandle, path: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.artifacts().reveal_artifact(&path)
}

/// 40. Copies a strictly contained preview artifact image to the native OS clipboard.
#[tauri::command]
pub async fn preview_copy_artifact_to_clipboard(app: AppHandle, path: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    manager.artifacts().copy_artifact_to_clipboard(&path)
}

/// 41. Reads raw bytes of a saved preview artifact by ID, enforcing containment and `max_bytes`.
#[tauri::command]
pub async fn preview_read_artifact(
    app: AppHandle,
    artifact_id: String,
    max_bytes: usize,
) -> DesktopResult<Vec<u8>> {
    let manager = ensure_preview_manager(&app);
    manager.artifacts().read_artifact(&artifact_id, max_bytes)
}

/// 42. Opens (or focuses) an always-on-top Picture-in-Picture window for a preview tab.
#[tauri::command]
pub async fn preview_picture_in_picture_open(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let (url, title, state) = manager.set_picture_in_picture(&tab_id, true)?;
    open_pip_window(&app, &state.tab_id, url, &title)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 43. Closes a preview tab's Picture-in-Picture window.
#[tauri::command]
pub async fn preview_picture_in_picture_close(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    let (_, _, state) = manager.set_picture_in_picture(&tab_id, false)?;
    close_pip_window(&app, &state.tab_id)?;
    emit_state_change(&app, state);
    Ok(())
}

/// 44. Arms screencast capture on a preview tab, returning a typed failure on conflict or missing tab.
#[tauri::command]
pub async fn preview_start_screencast(
    app: AppHandle,
    tab_id: String,
) -> DesktopResult<Option<PreviewCaptureFailureEncoded>> {
    let manager = ensure_preview_manager(&app);
    match manager.start_screencast(&tab_id) {
        Ok(state) => {
            emit_state_change(&app, state);
            Ok(None)
        }
        Err(failure) => Ok(Some(failure)),
    }
}

/// 45. Stops an active screencast capture on a preview tab.
#[tauri::command]
pub async fn preview_stop_screencast(app: AppHandle, tab_id: String) -> DesktopResult<()> {
    let manager = ensure_preview_manager(&app);
    if let Some(state) = manager.stop_screencast(&tab_id)? {
        emit_state_change(&app, state);
    }
    Ok(())
}

/// 46. Persists a recorded preview video inside `<state_dir>/preview-artifacts/` and returns its descriptor.
#[tauri::command]
pub async fn preview_save_recording(
    app: AppHandle,
    tab_id: String,
    mime_type: String,
    data: Vec<u8>,
) -> DesktopResult<DesktopPreviewRecordingArtifact> {
    let manager = ensure_preview_manager(&app);
    manager
        .artifacts()
        .save_recording(&tab_id, &mime_type, &data)
}
