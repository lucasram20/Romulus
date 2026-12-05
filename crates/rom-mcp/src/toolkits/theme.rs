//! The `theme` toolkit: read and set the environment's theme.

use super::{READ, SETTINGS, ToolSpec, Toolkit, object, open_object, string};

/// Every `theme` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_theme_read",
            "Read the environment's current theme and the themes it can switch to.",
            Toolkit::Theme,
            READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "t3_theme_set",
            "Set the environment's theme by id.",
            Toolkit::Theme,
            SETTINGS,
            || open_object(&[("themeId", string())], &[]),
        ),
    ]
}
