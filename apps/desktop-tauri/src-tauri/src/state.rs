//! Shared Tauri managed state container uniting all desktop subsystems cleanly.

use std::path::PathBuf;
use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;
use serde_json::Value;

/// Shared managed state registered with Tauri's `.manage(...)`.
///
/// Each Phase 4 track stores its typed manager inside its own module or attaches state directly
/// via `.manage(...)` while sharing `state_dir`, `is_dev`, and cross-subsystem JSON slots here.
#[derive(Clone)]
pub struct DesktopState {
    inner: Arc<DesktopStateInner>,
}

struct DesktopStateInner {
    state_dir: PathBuf,
    is_dev: bool,
    local_environment_enabled: RwLock<bool>,
    window_zoom_factor: RwLock<f64>,
    window_theme: RwLock<String>,
    notification_badge: RwLock<Option<String>>,
    /// Extensible cross-subsystem slots keyed by subsystem name.
    slots: DashMap<String, Value>,
}

impl DesktopState {
    /// Creates a desktop state rooted at an explicit `state_dir` (never implicitly mutating live userdata).
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>, is_dev: bool) -> Self {
        Self {
            inner: Arc::new(DesktopStateInner {
                state_dir: state_dir.into(),
                is_dev,
                local_environment_enabled: RwLock::new(true),
                window_zoom_factor: RwLock::new(1.0),
                window_theme: RwLock::new("system".to_owned()),
                notification_badge: RwLock::new(None),
                slots: DashMap::new(),
            }),
        }
    }

    /// Resolves the default desktop state directory (`$ROM_HOME/userdata` or `~/.rom/userdata`).
    #[must_use]
    pub fn default_state_dir() -> PathBuf {
        if let Ok(home) = std::env::var("ROM_HOME").or_else(|_| std::env::var("T3CODE_HOME"))
            && !home.trim().is_empty()
        {
            return PathBuf::from(home).join("userdata");
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".rom")
            .join("userdata")
    }

    /// Active desktop state directory.
    #[must_use]
    pub fn state_dir(&self) -> &PathBuf {
        &self.inner.state_dir
    }

    /// Whether the desktop shell is running in development mode.
    #[must_use]
    pub fn is_dev(&self) -> bool {
        self.inner.is_dev
    }

    /// Returns whether the embedded local environment is enabled.
    #[must_use]
    pub fn local_environment_enabled(&self) -> bool {
        *self.inner.local_environment_enabled.read()
    }

    /// Updates whether the embedded local environment is enabled.
    pub fn set_local_environment_enabled(&self, enabled: bool) {
        *self.inner.local_environment_enabled.write() = enabled;
    }

    /// Returns the last known main window zoom factor.
    #[must_use]
    pub fn window_zoom_factor(&self) -> f64 {
        *self.inner.window_zoom_factor.read()
    }

    /// Updates the main window zoom factor.
    pub fn set_window_zoom_factor(&self, factor: f64) {
        *self.inner.window_zoom_factor.write() = factor;
    }

    /// Returns the active desktop window theme (`light`, `dark`, or `system`).
    #[must_use]
    pub fn window_theme(&self) -> String {
        self.inner.window_theme.read().clone()
    }

    /// Updates the active desktop window theme.
    pub fn set_window_theme(&self, theme: impl Into<String>) {
        *self.inner.window_theme.write() = theme.into();
    }

    /// Returns the active notification badge text, when set.
    #[must_use]
    pub fn notification_badge(&self) -> Option<String> {
        self.inner.notification_badge.read().clone()
    }

    /// Updates the notification badge text.
    pub fn set_notification_badge(&self, badge: Option<String>) {
        *self.inner.notification_badge.write() = badge;
    }

    /// Reads an extensible JSON state slot.
    #[must_use]
    pub fn get_slot(&self, key: &str) -> Option<Value> {
        self.inner.slots.get(key).map(|entry| entry.value().clone())
    }

    /// Writes an extensible JSON state slot.
    pub fn set_slot(&self, key: impl Into<String>, value: Value) {
        self.inner.slots.insert(key.into(), value);
    }
}
