//! Tauri IPC command handlers for the SnapShot capture bridge (`TAURI_BRIDGE_COMMANDS.snapShot`).

use tauri::{AppHandle, Emitter, Manager, State};

use crate::error::DesktopError;
use crate::events::EVENT_SNAP_SHOT;
use crate::snapshot::{
    DesktopCaptureConfigApplied, DesktopCaptureConfigPreview, DesktopCaptureConfigRequest,
    DesktopPendingSnapShot, DesktopSnapShot, DesktopSnapShotAnimationDestination,
    DesktopSnapShotEvent, DesktopSnapShotSetupAction, DesktopSnapShotShortcutAvailability,
    DesktopSnapShotState, SnapShotShortcut, manager_for_state,
};
use crate::state::DesktopState;

/// Requests OS capture permissions (`desktop_request_snap_shot_permissions`).
#[tauri::command]
pub fn desktop_request_snap_shot_permissions(
    include_accessibility: bool,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    manager.request_permissions(include_accessibility)
}

/// Returns the current SnapShot capture state (`desktop_get_snap_shot_state`).
#[tauri::command]
pub async fn desktop_get_snap_shot_state(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DesktopSnapShotState, DesktopError> {
    let manager = manager_for_state(&state);
    let resource_dir = app.path().resource_dir().ok();
    tokio::task::spawn_blocking(move || manager.state(resource_dir.as_deref()))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot state task failed: {err}")))
}

/// Performs a platform SnapShot setup action (`desktop_setup_snap_shot`).
#[tauri::command]
pub async fn desktop_setup_snap_shot(
    action: DesktopSnapShotSetupAction,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    let resource_dir = app.path().resource_dir().ok();
    tokio::task::spawn_blocking(move || manager.setup(action, resource_dir.as_deref(), None))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot setup task failed: {err}")))??;

    if action == DesktopSnapShotSetupAction::RetryShortcut {
        let _ = app.emit(EVENT_SNAP_SHOT, DesktopSnapShotEvent::ShortcutChanged);
    }
    Ok(())
}

/// Generates a non-destructive capture shortcut config preview (`desktop_preview_snap_shot_config`).
#[tauri::command]
pub async fn desktop_preview_snap_shot_config(
    request: DesktopCaptureConfigRequest,
    state: State<'_, DesktopState>,
) -> Result<Option<DesktopCaptureConfigPreview>, DesktopError> {
    let manager = manager_for_state(&state);
    tokio::task::spawn_blocking(move || manager.preview_config(&request, None))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot preview task failed: {err}")))?
}

/// Applies a previously previewed capture shortcut config change (`desktop_apply_snap_shot_config`).
#[tauri::command]
pub async fn desktop_apply_snap_shot_config(
    preview_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DesktopCaptureConfigApplied, DesktopError> {
    let manager = manager_for_state(&state);
    let applied = tokio::task::spawn_blocking(move || manager.apply_config(&preview_id))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot apply task failed: {err}")))??;

    if applied.backup_path.is_some() {
        let _ = app.emit(EVENT_SNAP_SHOT, DesktopSnapShotEvent::ShortcutChanged);
    }
    Ok(applied)
}

/// Checks whether a candidate SnapShot shortcut is available (`desktop_check_snap_shot_shortcut`).
#[tauri::command]
pub fn desktop_check_snap_shot_shortcut(
    shortcut: SnapShotShortcut,
    state: State<'_, DesktopState>,
) -> Result<DesktopSnapShotShortcutAvailability, DesktopError> {
    let manager = manager_for_state(&state);
    Ok(manager.check_shortcut(&shortcut))
}

/// Suppresses or re-enables global SnapShot shortcut triggers (`desktop_set_snap_shot_shortcut_suppressed`).
#[tauri::command]
pub fn desktop_set_snap_shot_shortcut_suppressed(
    suppressed: bool,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    manager.set_shortcut_suppressed(suppressed);
    Ok(())
}

/// Lists all pending captured screenshots (`desktop_list_pending_snap_shots`).
#[tauri::command]
pub async fn desktop_list_pending_snap_shots(
    state: State<'_, DesktopState>,
) -> Result<Vec<DesktopPendingSnapShot>, DesktopError> {
    let manager = manager_for_state(&state);
    tokio::task::spawn_blocking(move || manager.list_pending())
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot list task failed: {err}")))?
}

/// Reads a single pending screenshot payload with base64 data URL and metadata (`desktop_read_snap_shot`).
#[tauri::command]
pub async fn desktop_read_snap_shot(
    id: String,
    state: State<'_, DesktopState>,
) -> Result<DesktopSnapShot, DesktopError> {
    let manager = manager_for_state(&state);
    tokio::task::spawn_blocking(move || manager.read(&id))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot read task failed: {err}")))?
}

/// Updates the landing animation destination for a pending screenshot
/// (`desktop_set_snap_shot_animation_destination`).
#[tauri::command]
pub fn desktop_set_snap_shot_animation_destination(
    destination: DesktopSnapShotAnimationDestination,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    manager.set_animation_destination(destination)
}

/// Dismisses any active landing animation for a pending screenshot
/// (`desktop_dismiss_snap_shot_animation`).
#[tauri::command]
pub fn desktop_dismiss_snap_shot_animation(
    id: String,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    manager.dismiss_animation(&id)
}

/// Acknowledges a pending screenshot and removes its persisted files (`desktop_acknowledge_snap_shot`).
#[tauri::command]
pub async fn desktop_acknowledge_snap_shot(
    id: String,
    state: State<'_, DesktopState>,
) -> Result<(), DesktopError> {
    let manager = manager_for_state(&state);
    tokio::task::spawn_blocking(move || manager.acknowledge(&id))
        .await
        .map_err(|err| DesktopError::Internal(format!("snapshot acknowledge task failed: {err}")))?
}
