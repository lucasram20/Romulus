//! The `device` toolkit: inspect and drive a connected phone, tablet, or emulator.

use crate::error::McpError;

use super::{OPERATE, READ, ToolSpec, Toolkit, boolean, object, open_object, string, string_enum};

/// Error message surfaced when agent device access is disabled for the active environment.
pub const DEVICE_ACCESS_DENIED_REASON: &str = "Agent device access is turned off for this environment. Ask the user to turn on the Device hub and Agent device access in Settings > Integrations > Devices in the Romulus desktop or web app (the mobile app does not have this setting); it applies when the agent session next starts, such as in a new thread.";

/// Builds a tool-level access-denied error explaining where to enable agent device access.
pub fn device_access_denied_error(tool: &str) -> McpError {
    McpError::backend(tool, DEVICE_ACCESS_DENIED_REASON)
}

/// Every `device` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "device_status",
            "Report the connected devices: platform, model, OS version, and whether a mirror is running.",
            Toolkit::Device,
            READ,
            || open_object(&[("deviceId", string())], &[]),
        ),
        ToolSpec::new(
            "device_screenshot",
            "Capture a connected device's screen. With `save`, answer with the image path.",
            Toolkit::Device,
            READ,
            || {
                open_object(
                    &[
                        ("deviceId", string()),
                        ("format", string_enum(&["png", "jpeg"])),
                        ("save", boolean()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "device_action",
            "Drive a connected device: tap, swipe, type, or press a key.",
            Toolkit::Device,
            OPERATE,
            || {
                open_object(
                    &[("deviceId", string()), ("action", open_object(&[], &[]))],
                    &["action"],
                )
            },
        ),
        ToolSpec::new(
            "device_list",
            "List every device the runtime can reach, including offline ones.",
            Toolkit::Device,
            READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "device_open",
            "Start a device mirror for a thread.",
            Toolkit::Device,
            OPERATE,
            || {
                open_object(
                    &[("deviceId", string()), ("projectId", string())],
                    &["deviceId"],
                )
            },
        ),
        ToolSpec::new(
            "device_close",
            "Stop a device mirror.",
            Toolkit::Device,
            OPERATE,
            || object(&[("deviceId", string())], &["deviceId"]),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_access_denied_error_points_to_romulus_desktop_or_web_settings() {
        let error = device_access_denied_error("device_screenshot");
        let rendered = error.to_string();
        assert!(rendered.contains("Settings > Integrations > Devices"));
        assert!(rendered.contains("Romulus desktop or web app"));
        assert!(rendered.contains("mobile app does not have this setting"));
    }
}
