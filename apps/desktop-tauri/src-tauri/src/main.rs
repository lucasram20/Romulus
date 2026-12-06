//! Desktop executable entrypoint for Romulus (Tauri v2).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::OpenOptions;
use std::io::Write as _;

fn append_startup_log(message: &str) {
    let log_dir = rom_desktop::DesktopState::default_state_dir();
    let _ = std::fs::create_dir_all(&log_dir);
    let log_path = log_dir.join("desktop-startup.log");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let timestamp = chrono::Utc::now().to_rfc3339();
        let _ = writeln!(file, "[{timestamp}] {message}");
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        append_startup_log(&format!("panic: {info}"));
    }));

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if let Err(error) = rom_desktop::run() {
        append_startup_log(&format!("startup error: {error}"));
        tracing::error!(error = %error, "romulus desktop exited with error");
        std::process::exit(1);
    }
}
