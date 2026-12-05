//! Romulus Tauri v2 desktop shell (`rom-desktop`) for Windows, macOS, and Linux.
//!
//! Embeds `rom-server` in-process, exposes least-privilege IPC commands matching
//! `TAURI_BRIDGE_COMMANDS` in `apps/web-astro/src/bridge/tauriDesktopBridge.ts`,
//! and keeps zero outbound telemetry.

pub mod cli_shim;
pub mod dialogs;
pub mod error;
pub mod events;
pub mod exposure;
pub mod keyring;
pub mod lifecycle;
pub mod menus;
pub mod preview;
pub mod server;
pub mod settings;
pub mod snapshot;
pub mod speech;
pub mod ssh;
pub mod state;
pub mod updater;
pub mod wsl;

pub use error::{DesktopError, DesktopResult};
pub use state::DesktopState;

/// Canonical GitHub repository for Romulus desktop releases and updater endpoints.
pub const ROMULUS_GITHUB_REPO: &str = "lucasram20/Romulus";

/// Builds and runs the Tauri v2 desktop application.
pub fn run() -> DesktopResult<()> {
    let state = DesktopState::new(DesktopState::default_state_dir(), cfg!(debug_assertions));

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .manage(state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build());

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}));
    }

    builder.run(tauri::generate_context!())?;
    Ok(())
}
