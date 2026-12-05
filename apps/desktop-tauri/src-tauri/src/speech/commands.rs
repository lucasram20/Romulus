//! Tauri IPC command handlers for Apple Speech and audio service recovery
//! (`TAURI_BRIDGE_COMMANDS.appleSpeech` and `TAURI_BRIDGE_COMMANDS.audio`).

use tauri::{AppHandle, Manager, State};

use crate::error::DesktopError;
use crate::speech::{DesktopAppleSpeechResult, manager_for_state};
use crate::state::DesktopState;

/// Lists supported BCP-47 locales for on-device Apple Speech
/// (`desktop_apple_speech_supported_locales`).
#[tauri::command]
pub async fn desktop_apple_speech_supported_locales(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<Vec<String>, DesktopError> {
    let manager = manager_for_state(&state);
    let resource_dir = app.path().resource_dir().ok();
    Ok(manager.supported_locales(resource_dir.as_deref()).await)
}

/// Prepares the on-device Apple Speech model asset for `locale` (`desktop_apple_speech_prepare`).
#[tauri::command]
pub async fn desktop_apple_speech_prepare(
    locale: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DesktopAppleSpeechResult, DesktopError> {
    let manager = manager_for_state(&state);
    let resource_dir = app.path().resource_dir().ok();
    Ok(manager.prepare(&locale, resource_dir.as_deref()).await)
}

/// Transcribes 16 kHz mono Float32 PCM audio via Apple Speech (`desktop_apple_speech_transcribe`).
#[tauri::command]
pub async fn desktop_apple_speech_transcribe(
    locale: String,
    pcm: Vec<u8>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DesktopAppleSpeechResult, DesktopError> {
    let manager = manager_for_state(&state);
    let resource_dir = app.path().resource_dir().ok();
    Ok(manager
        .transcribe(&locale, &pcm, resource_dir.as_deref())
        .await)
}

/// Resets active tracked speech/audio handles cleanly (`desktop_restart_audio_service`).
#[tauri::command]
pub fn desktop_restart_audio_service(state: State<'_, DesktopState>) -> Result<bool, DesktopError> {
    let manager = manager_for_state(&state);
    Ok(manager.restart_audio_service())
}
