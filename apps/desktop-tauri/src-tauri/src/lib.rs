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
pub mod windows_frame;
pub mod wsl;

use tauri::Manager;

pub use error::{DesktopError, DesktopResult};
pub use state::DesktopState;

/// Canonical GitHub repository for Romulus desktop releases and updater endpoints.
pub const ROMULUS_GITHUB_REPO: &str = "lucasram20/Romulus";

/// Complete manifest of every Tauri IPC command registered on the main desktop shell,
/// matching `TAURI_BRIDGE_COMMANDS` in `apps/web-astro/src/bridge/tauriDesktopBridge.ts`.
pub const ALL_REGISTERED_COMMANDS: &[&str] = &[
    // server.rs (6)
    "desktop_get_local_environment_bootstraps",
    "desktop_get_local_environment_enabled",
    "desktop_set_local_environment_enabled",
    "desktop_get_host_environment_id",
    "desktop_get_local_environment_bearer_token",
    "desktop_get_database_migration_progress",
    // lifecycle.rs (11)
    "desktop_app_activation_set_ready",
    "desktop_app_activation_complete",
    "desktop_web_links_set_ready",
    "desktop_reveal_window",
    "desktop_set_theme",
    "desktop_get_window_fullscreen_state",
    "desktop_get_window_zoom_factor",
    "desktop_receive_provider_auth_callback",
    "desktop_cancel_provider_auth_callback",
    "desktop_probe_remote_editors",
    "desktop_open_external",
    // windows_frame.rs (1)
    "desktop_start_window_drag",
    // menus.rs (3)
    "desktop_show_context_menu",
    "desktop_paste_as_text",
    "desktop_set_notification_badge",
    // dialogs.rs (6)
    "desktop_pick_folder",
    "desktop_pick_project_favicon",
    "desktop_pick_theme_files",
    "desktop_to_local_backend_path",
    "desktop_start_file_drag",
    "desktop_read_media",
    // keyring.rs (2)
    "desktop_get_connection_catalog",
    "desktop_set_connection_catalog",
    // cli_shim.rs (4)
    "desktop_cli_command_get_state",
    "desktop_cli_command_install",
    "desktop_cli_command_uninstall",
    "desktop_cli_command_add_to_path",
    // settings.rs (4)
    "desktop_get_client_settings",
    "desktop_set_client_settings",
    "desktop_open_system_settings",
    "desktop_check_system_permission",
    // wsl.rs (4)
    "desktop_get_wsl_state",
    "desktop_set_wsl_backend_enabled",
    "desktop_set_wsl_distro",
    "desktop_set_wsl_only",
    // ssh.rs (9)
    "desktop_discover_ssh_hosts",
    "desktop_resolve_ssh_host",
    "desktop_ensure_ssh_environment",
    "desktop_release_ssh_tunnel_claim",
    "desktop_disconnect_ssh_environment",
    "desktop_fetch_ssh_environment_descriptor",
    "desktop_bootstrap_ssh_bearer_session",
    "desktop_fetch_ssh_session_state",
    "desktop_resolve_ssh_password_prompt",
    // exposure.rs (4)
    "desktop_get_server_exposure_state",
    "desktop_set_server_exposure_mode",
    "desktop_set_tailscale_serve_enabled",
    "desktop_get_advertised_endpoints",
    // updater.rs (5)
    "desktop_get_update_state",
    "desktop_set_update_channel",
    "desktop_check_for_update",
    "desktop_download_update",
    "desktop_install_update",
    // preview/commands.rs (46)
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
    // snapshot/commands.rs (12)
    "desktop_request_snap_shot_permissions",
    "desktop_get_snap_shot_state",
    "desktop_setup_snap_shot",
    "desktop_preview_snap_shot_config",
    "desktop_apply_snap_shot_config",
    "desktop_check_snap_shot_shortcut",
    "desktop_set_snap_shot_shortcut_suppressed",
    "desktop_list_pending_snap_shots",
    "desktop_read_snap_shot",
    "desktop_set_snap_shot_animation_destination",
    "desktop_dismiss_snap_shot_animation",
    "desktop_acknowledge_snap_shot",
    // speech/commands.rs (4)
    "desktop_apple_speech_supported_locales",
    "desktop_apple_speech_prepare",
    "desktop_apple_speech_transcribe",
    "desktop_restart_audio_service",
];

/// Builds and runs the Tauri v2 desktop application with all 121 IPC commands wired.
pub fn run() -> DesktopResult<()> {
    let state = DesktopState::new(DesktopState::default_state_dir(), cfg!(debug_assertions));

    let mut builder = tauri::Builder::default();

    // Tauri v2 requires `single-instance` to be registered first so a secondary launch hands off
    // to the running instance before any other plugins initialize.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }

    // Exclude `VISIBLE` and `DECORATIONS` from persisted window state so a previously hidden or
    // decorated window can never leave Romulus invisible or restore a native Win32 frame.
    let window_state_flags = tauri_plugin_window_state::StateFlags::SIZE
        | tauri_plugin_window_state::StateFlags::POSITION
        | tauri_plugin_window_state::StateFlags::MAXIMIZED
        | tauri_plugin_window_state::StateFlags::FULLSCREEN;

    builder = builder
        .manage(state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(window_state_flags)
                .build(),
        )
        .setup(|app| {
            let desktop_state = app.state::<DesktopState>().inner().clone();
            let server_manager = server::ensure_managed_server(app.handle(), &desktop_state);
            let _ = lifecycle::ensure_managed_lifecycle(app.handle());
            let _ = preview::ensure_preview_manager(app.handle());
            menus::install_menu_event_listener(app.handle());
            // Match Electron 0.1.15: install the native application menu bar on macOS only so
            // Windows and Linux render the integrated borderless titlebar without a classic menu bar.
            #[cfg(target_os = "macos")]
            if let Ok(menu) = menus::build_app_menu(app.handle()) {
                let _ = app.set_menu(menu);
            }
            if desktop_state.local_environment_enabled() {
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = server_manager.start().await {
                        tracing::error!(error = %error, "failed to warm up embedded rom-server");
                    }
                });
            }
            updater::start_background_update_poller(app.handle().clone(), desktop_state);
            if let Some(window) = app.get_webview_window("main") {
                // Keep the native window dark and install the Win32 borderless-appearance frame
                // hook (`WS_OVERLAPPEDWINDOW` + `WM_NCCALCSIZE` + DWM) before reveal so Windows
                // keeps native multi-monitor dragging, Aero Snap, rounded corners, and resize
                // edges while hiding the classic titlebar with zero white flashes.
                let _ = window.set_background_color(Some(tauri::window::Color(7, 9, 15, 255)));
                #[cfg(target_os = "windows")]
                {
                    let _ = window.set_shadow(true);
                    let _ = window.set_theme(Some(tauri::Theme::Dark));
                    windows_frame::install_borderless_native_frame(&window);
                }
                // The frontend reveals the window via `desktop_reveal_window` after painting
                // its first themed frame; keep a guaranteed fallback reveal timer so startup
                // can never stall invisible.
                let fallback_window = window.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    if !fallback_window.is_visible().unwrap_or(true) {
                        if fallback_window.is_minimized().unwrap_or(false) {
                            let _ = fallback_window.unminimize();
                        }
                        windows_frame::refresh_frame(&fallback_window);
                        let _ = fallback_window.show();
                        let _ = fallback_window.set_focus();
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // server.rs (6)
            server::desktop_get_local_environment_bootstraps,
            server::desktop_get_local_environment_enabled,
            server::desktop_set_local_environment_enabled,
            server::desktop_get_host_environment_id,
            server::desktop_get_local_environment_bearer_token,
            server::desktop_get_database_migration_progress,
            // lifecycle.rs (11)
            lifecycle::desktop_app_activation_set_ready,
            lifecycle::desktop_app_activation_complete,
            lifecycle::desktop_web_links_set_ready,
            lifecycle::desktop_reveal_window,
            lifecycle::desktop_set_theme,
            lifecycle::desktop_get_window_fullscreen_state,
            lifecycle::desktop_get_window_zoom_factor,
            lifecycle::desktop_receive_provider_auth_callback,
            lifecycle::desktop_cancel_provider_auth_callback,
            lifecycle::desktop_probe_remote_editors,
            lifecycle::desktop_open_external,
            // windows_frame.rs (1)
            windows_frame::desktop_start_window_drag,
            // menus.rs (3)
            menus::desktop_show_context_menu,
            menus::desktop_paste_as_text,
            menus::desktop_set_notification_badge,
            // dialogs.rs (6)
            dialogs::desktop_pick_folder,
            dialogs::desktop_pick_project_favicon,
            dialogs::desktop_pick_theme_files,
            dialogs::desktop_to_local_backend_path,
            dialogs::desktop_start_file_drag,
            dialogs::desktop_read_media,
            // keyring.rs (2)
            keyring::desktop_get_connection_catalog,
            keyring::desktop_set_connection_catalog,
            // cli_shim.rs (4)
            cli_shim::desktop_cli_command_get_state,
            cli_shim::desktop_cli_command_install,
            cli_shim::desktop_cli_command_uninstall,
            cli_shim::desktop_cli_command_add_to_path,
            // settings.rs (4)
            settings::desktop_get_client_settings,
            settings::desktop_set_client_settings,
            settings::desktop_open_system_settings,
            settings::desktop_check_system_permission,
            // wsl.rs (4)
            wsl::desktop_get_wsl_state,
            wsl::desktop_set_wsl_backend_enabled,
            wsl::desktop_set_wsl_distro,
            wsl::desktop_set_wsl_only,
            // ssh.rs (9)
            ssh::desktop_discover_ssh_hosts,
            ssh::desktop_resolve_ssh_host,
            ssh::desktop_ensure_ssh_environment,
            ssh::desktop_release_ssh_tunnel_claim,
            ssh::desktop_disconnect_ssh_environment,
            ssh::desktop_fetch_ssh_environment_descriptor,
            ssh::desktop_bootstrap_ssh_bearer_session,
            ssh::desktop_fetch_ssh_session_state,
            ssh::desktop_resolve_ssh_password_prompt,
            // exposure.rs (4)
            exposure::desktop_get_server_exposure_state,
            exposure::desktop_set_server_exposure_mode,
            exposure::desktop_set_tailscale_serve_enabled,
            exposure::desktop_get_advertised_endpoints,
            // updater.rs (5)
            updater::desktop_get_update_state,
            updater::desktop_set_update_channel,
            updater::desktop_check_for_update,
            updater::desktop_download_update,
            updater::desktop_install_update,
            // preview/commands.rs (46)
            preview::commands::preview_set_forwarded_shortcuts,
            preview::commands::preview_create_tab,
            preview::commands::preview_close_tab,
            preview::commands::preview_register_webview,
            preview::commands::preview_navigate,
            preview::commands::preview_go_back,
            preview::commands::preview_go_forward,
            preview::commands::preview_refresh,
            preview::commands::preview_stop_loading,
            preview::commands::preview_zoom_in,
            preview::commands::preview_zoom_out,
            preview::commands::preview_reset_zoom,
            preview::commands::preview_set_zoom_factor,
            preview::commands::preview_hard_reload,
            preview::commands::preview_set_color_scheme,
            preview::commands::preview_set_audio_muted,
            preview::commands::preview_find_in_page,
            preview::commands::preview_stop_find_in_page,
            preview::commands::preview_set_shown,
            preview::commands::preview_set_capture_drawn,
            preview::commands::preview_set_bounds,
            preview::commands::preview_open_dev_tools,
            preview::commands::preview_clear_cookies,
            preview::commands::preview_clear_cache,
            preview::commands::preview_get_config,
            preview::commands::preview_resolve_tunnel_access,
            preview::commands::preview_forward_port,
            preview::commands::preview_stop_port_forward,
            preview::commands::preview_list_port_forwards,
            preview::commands::preview_shares_loopback,
            preview::commands::preview_list_browser_import_sources,
            preview::commands::preview_import_browser_cookies,
            preview::commands::preview_set_annotation_theme,
            preview::commands::preview_set_annotation_send_enabled,
            preview::commands::preview_annotation_voice_update,
            preview::commands::preview_pick_element,
            preview::commands::preview_cancel_pick_element,
            preview::commands::preview_capture_screenshot,
            preview::commands::preview_reveal_artifact,
            preview::commands::preview_copy_artifact_to_clipboard,
            preview::commands::preview_read_artifact,
            preview::commands::preview_picture_in_picture_open,
            preview::commands::preview_picture_in_picture_close,
            preview::commands::preview_start_screencast,
            preview::commands::preview_stop_screencast,
            preview::commands::preview_save_recording,
            // snapshot/commands.rs (12)
            snapshot::commands::desktop_request_snap_shot_permissions,
            snapshot::commands::desktop_get_snap_shot_state,
            snapshot::commands::desktop_setup_snap_shot,
            snapshot::commands::desktop_preview_snap_shot_config,
            snapshot::commands::desktop_apply_snap_shot_config,
            snapshot::commands::desktop_check_snap_shot_shortcut,
            snapshot::commands::desktop_set_snap_shot_shortcut_suppressed,
            snapshot::commands::desktop_list_pending_snap_shots,
            snapshot::commands::desktop_read_snap_shot,
            snapshot::commands::desktop_set_snap_shot_animation_destination,
            snapshot::commands::desktop_dismiss_snap_shot_animation,
            snapshot::commands::desktop_acknowledge_snap_shot,
            // speech/commands.rs (4)
            speech::commands::desktop_apple_speech_supported_locales,
            speech::commands::desktop_apple_speech_prepare,
            speech::commands::desktop_apple_speech_transcribe,
            speech::commands::desktop_restart_audio_service,
        ]);

    let app = builder.build(tauri::generate_context!())?;
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event
            && let Some(manager) = app_handle.try_state::<server::EmbeddedServerManager>()
        {
            let manager = manager.inner().clone();
            let _ = tauri::async_runtime::block_on(manager.stop());
        }
    });
    Ok(())
}
