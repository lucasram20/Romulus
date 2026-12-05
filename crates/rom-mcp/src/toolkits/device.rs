//! The `device` toolkit: inspect and drive a connected phone, tablet, or emulator.

use super::{OPERATE, READ, ToolSpec, Toolkit, boolean, object, open_object, string, string_enum};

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
