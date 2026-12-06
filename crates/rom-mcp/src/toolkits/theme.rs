//! The `theme` toolkit: read and set the environment's theme.

use super::{READ, SETTINGS, ToolSpec, Toolkit, object, open_object, string};

/// One theme preset every Romulus build ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinTheme {
    /// Stable id stored in `defaultTheme`.
    pub id: &'static str,
    /// Name the theme picker shows.
    pub name: &'static str,
}

/// Theme a new environment starts with: the original Romulus appearance.
pub const DEFAULT_THEME_ID: &str = "rom-default";

/// Appearance keywords; they choose light or dark, not a theme preset.
pub const APPEARANCE_IDS: [&str; 3] = ["system", "light", "dark"];

/// Built-in Romulus theme presets, in picker order.
pub const BUILTIN_THEMES: [BuiltinTheme; 7] = [
    BuiltinTheme {
        id: DEFAULT_THEME_ID,
        name: "Romulus",
    },
    BuiltinTheme {
        id: "rom-prism",
        name: "Prism",
    },
    BuiltinTheme {
        id: "rom-midnight",
        name: "Midnight",
    },
    BuiltinTheme {
        id: "rom-warm-carbon",
        name: "Warm Carbon",
    },
    BuiltinTheme {
        id: "rom-slate-emerald",
        name: "Slate Emerald",
    },
    BuiltinTheme {
        id: "rom-frost",
        name: "Frost",
    },
    BuiltinTheme {
        id: "rom-parchment",
        name: "Parchment",
    },
];

/// True for a built-in Romulus preset id.
pub fn is_builtin_theme(id: &str) -> bool {
    BUILTIN_THEMES.iter().any(|theme| theme.id == id)
}

/// True for a well-formed theme id: lowercase letters, digits, and dashes, at most 48 long.
///
/// This is the `EnvironmentThemeId` rule from `packages/contracts`, minus its exclusion of the
/// appearance keywords, which callers check separately.
pub fn is_valid_theme_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    id.len() <= 48
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

/// Every `theme` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_theme_read",
            "Read the environment's active theme, the built-in Romulus presets (`rom-default`, `rom-prism`, ...), and the environment's own themes.",
            Toolkit::Theme,
            READ,
            || object(&[], &[]),
        ),
        ToolSpec::new(
            "t3_theme_set",
            "Set the environment's theme by `themeId`: a built-in Romulus preset, an environment theme, or an appearance (`system`, `light`, `dark`).",
            Toolkit::Theme,
            SETTINGS,
            || open_object(&[("themeId", string())], &[]),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_presets_keep_rom_default_first_and_ids_well_formed() {
        assert_eq!(BUILTIN_THEMES[0].id, "rom-default");
        assert!(is_builtin_theme("rom-prism"));
        assert!(!is_builtin_theme("prism"));
        for theme in BUILTIN_THEMES {
            assert!(is_valid_theme_id(theme.id), "{}", theme.id);
            assert!(theme.id.starts_with("rom-"), "{}", theme.id);
        }
        assert!(is_valid_theme_id("grove"));
        assert!(!is_valid_theme_id(""));
        assert!(!is_valid_theme_id("-leading-dash"));
        assert!(!is_valid_theme_id("Upper"));
        assert!(!is_valid_theme_id(&"a".repeat(49)));
    }
}
