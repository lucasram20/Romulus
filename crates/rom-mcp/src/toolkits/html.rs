//! The `html` toolkit: check HTML before rendering it, then render it as an image.
//!
//! `html_preview` reads a file the caller names under its project, so it needs `filesystem:read`.
//! `html_render` only rasterizes markup and needs nothing beyond the orchestration read scope.

use super::{FILES_READ, READ, ToolSpec, Toolkit, integer, object, string};

/// Every `html` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "html_preview",
            "Check HTML before `html_render`: answers with a PNG, content height, and console output. Pass `path`, or inline `html`.",
            Toolkit::Html,
            FILES_READ,
            || {
                object(
                    &[
                        ("path", string()),
                        ("html", string()),
                        ("title", string()),
                        ("width", integer()),
                        ("height", integer()),
                    ],
                    &[],
                )
            },
        ),
        ToolSpec::new(
            "html_render",
            "Render HTML to a PNG the caller can embed, at the given width and height. Pass `path`, or inline `html`.",
            Toolkit::Html,
            READ,
            || {
                object(
                    &[
                        ("path", string()),
                        ("html", string()),
                        ("title", string()),
                        ("width", integer()),
                        ("height", integer()),
                    ],
                    &[],
                )
            },
        ),
    ]
}
