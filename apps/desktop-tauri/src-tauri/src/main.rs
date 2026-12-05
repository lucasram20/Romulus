//! Desktop executable entrypoint for Romulus (Tauri v2).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if let Err(error) = rom_desktop::run() {
        tracing::error!(error = %error, "romulus desktop exited with error");
        std::process::exit(1);
    }
}
