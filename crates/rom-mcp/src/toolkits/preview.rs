//! The `preview` toolkit: drive the embedded preview browser the user shares.
//!
//! Every tool here needs `preview:operate`, because a preview tab runs whatever page the user
//! opened, including pages that talk back to a dev server.

use super::{
    PREVIEW, ToolSpec, Toolkit, boolean, integer, object, open_object, string, string_enum,
};

/// Every `preview` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "preview_status",
            "Report tab state: owner, dialog, URL, title, loading, and viewport. `tabs` lists the thread's tabs and `profiles` its logins.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("tabs", boolean()),
                        ("profiles", boolean()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "preview_open",
            "Open a tab on a URL, or on a dev-server port of this environment, and answer with its `tabId`.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("url", string()),
                        ("target", open_object(&[], &[])),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "preview_snapshot",
            "Read the page's accessibility tree, elements, and diagnostics, with an optional screenshot size. Target one element with a locator from `accessibilityTree`.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("locator", string()),
                        ("includeScreenshot", boolean()),
                        ("save", boolean()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "preview_navigate",
            "Navigate the chosen tab. Pass `url` for a site, or `target` for a dev-server port.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("url", string()),
                        ("target", open_object(&[], &[])),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "preview_act",
            "Act on the chosen tab: click, type, hover, select, drag, upload, press, or scroll. `x` and `y` go together; `timeoutMs` defaults to 15000.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[("tabId", string()), ("action", open_object(&[], &[]))],
                    &["action"],
                )
            },
        ),
        ToolSpec::new(
            "preview_click",
            "Click the element a locator names in the chosen tab.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("locator", string()),
                        ("button", string_enum(&["left", "right", "middle"])),
                        ("clickCount", integer()),
                    ],
                    &["locator"],
                )
            },
        ),
        ToolSpec::new(
            "preview_type",
            "Type literal text into the element a locator names. `clear` replaces its current value.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("locator", string()),
                        ("text", string()),
                        ("clear", boolean()),
                    ],
                    &["locator", "text"],
                )
            },
        ),
        ToolSpec::new(
            "preview_wait_for",
            "Wait until a locator appears or the page settles, up to `timeoutMs`.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("locator", string()),
                        ("timeoutMs", integer()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "preview_evaluate",
            "Evaluate one expression in the page and answer with its JSON value. Use it for reads the snapshot caps.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[("tabId", string()), ("expression", string())],
                    &["expression"],
                )
            },
        ),
        ToolSpec::new(
            "preview_resize",
            "Set the chosen tab's viewport size.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("width", integer()),
                        ("height", integer()),
                    ],
                    &["width", "height"],
                )
            },
        ),
        ToolSpec::new(
            "preview_dialog",
            "Answer the dialog the page opened: accept or dismiss it, optionally with prompt text.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("accept", boolean()),
                        ("promptText", string()),
                    ],
                    &["accept"],
                )
            },
        ),
        ToolSpec::new(
            "preview_set_appearance",
            "Switch the chosen tab between light, dark, and system appearance.",
            Toolkit::Preview,
            PREVIEW,
            || {
                open_object(
                    &[
                        ("tabId", string()),
                        ("scheme", string_enum(&["light", "dark", "system"])),
                    ],
                    &["scheme"],
                )
            },
        ),
        ToolSpec::new(
            "preview_recording_start",
            "Start recording the chosen tab's frames so a later step can inspect what changed.",
            Toolkit::Preview,
            PREVIEW,
            || open_object(&[("tabId", string())], &[]),
        ),
        ToolSpec::new(
            "preview_recording_stop",
            "Stop recording the chosen tab and answer with the recorded frames.",
            Toolkit::Preview,
            PREVIEW,
            || open_object(&[("tabId", string())], &[]),
        ),
        ToolSpec::new(
            "preview_screenshot",
            "Capture the chosen tab. With `save`, answer with the PNG path to embed.",
            Toolkit::Preview,
            PREVIEW,
            || open_object(&[("tabId", string()), ("save", boolean())], &[]),
        ),
        ToolSpec::new(
            "preview_close",
            "Close one preview tab the caller owns.",
            Toolkit::Preview,
            PREVIEW,
            || open_object(&[("tabId", string())], &[]),
        ),
        ToolSpec::new(
            "t3_preview_list",
            "List this thread's preview tabs with their URL, title, and owner.",
            Toolkit::Preview,
            PREVIEW,
            || object(&[], &[]),
        ),
    ]
}
