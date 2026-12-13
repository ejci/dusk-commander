//! Themes (SPEC §2.10): semantic color tokens with built-in light and dark palettes. Files in
//! `themes/*.toml` override any subset of tokens on top of the built-in palette for their
//! appearance:
//!
//! ```toml
//! schema_version = 1
//! name = "Paper"
//! appearance = "light"     # or "dark"
//!
//! [colors]
//! accent = "#C2410C"
//! pane_bg = "#FFFDF7"
//! ```

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{Problem, SCHEMA_VERSION};

pub const BUILTIN_LIGHT: &str = "Dusk Light";
pub const BUILTIN_DARK: &str = "Dusk Dark";

/// Calls `$m!` with every token as `name: light, dark, "description";` (colors are `0xRRGGBBAA`).
/// `dusk_ui` uses it to build its GPUI theme from the same list.
#[macro_export]
macro_rules! with_theme_tokens {
    ($m:ident) => {
        $m! {
            window_bg: 0xECECECFF, 0x252526FF, "Window background behind the panes";
            titlebar_bg: 0xE8E8E8FF, 0x2B2B2CFF, "Title bar, footer and drawer";
            pane_bg: 0xFFFFFFFF, 0x1E1E1FFF, "File table background";
            chrome_bg: 0xF5F5F5FF, 0x2A2A2BFF, "Tab strip and sheet backgrounds";
            tab_active_bg: 0xFFFFFFFF, 0x1E1E1FFF, "Active tab";
            border: 0xD1D1D1FF, 0x3A3A3CFF, "Borders between areas";
            separator: 0x0000001A, 0xFFFFFF1A, "Thin separators inside a pane";
            text: 0x000000D9, 0xFFFFFFD9, "Primary text";
            text_secondary: 0x3C3C4399, 0xEBEBF599, "Secondary text (sizes, dates, hints)";
            text_tertiary: 0x3C3C434D, 0xEBEBF54D, "Placeholder and disabled text";
            accent: 0x007AFFFF, 0x0A84FFFF, "Cursor row, focus ring and primary buttons";
            on_accent: 0xFFFFFFFF, 0xFFFFFFFF, "Text on the accent color";
            cursor_inactive_bg: 0xDCDCDCFF, 0x46464AFF, "Cursor row in the inactive pane";
            marked_text: 0x0058D0FF, 0x64B5FFFF, "Selected (marked) rows";
            marked_bg: 0x007AFF1F, 0x0A84FF2E, "Background of selected rows";
            hover_bg: 0x0000000A, 0xFFFFFF0D, "Hovered controls";
            folder: 0x58A9F5FF, 0x4C9BE8FF, "Folder icons";
            file: 0xB8B8BDFF, 0x8E8E93FF, "File icons";
            warning_bg: 0xFFF8E6FF, 0x3A2E12FF, "Warning banner background";
            warning_border: 0xF5C451FF, 0x8A6A1FFF, "Warning banner border";
            warning_text: 0x7A4D00FF, 0xF5D58AFF, "Warning banner text";
            key_bg: 0x0000000F, 0xFFFFFF14, "Key caps in hints";
            danger: 0xD70015FF, 0xFF6961FF, "Destructive actions and errors";
            success: 0x248A3DFF, 0x30D158FF, "Completed tasks";
            overlay: 0x00000033, 0x00000066, "Dimming behind dialogs";
            shadow: 0x00000040, 0x00000080, "Dialog shadows";
            syntax_keyword: 0xAD3DA4FF, 0xFF7AB2FF, "Code: keywords";
            syntax_string: 0xC41A16FF, 0xFC6A5DFF, "Code: strings";
            syntax_number: 0x1C00CFFF, 0xD9C97CFF, "Code: numbers and constants";
            syntax_comment: 0x5D6C79FF, 0x7F8C98FF, "Code: comments";
            syntax_function: 0x326D74FF, 0x67B7A4FF, "Code: functions";
            syntax_type: 0x0B4F79FF, 0x5DD8FFFF, "Code: types";
            syntax_property: 0x3E6D74FF, 0xA167E6FF, "Code: properties and attributes";
            syntax_punctuation: 0x000000A6, 0xFFFFFFA6, "Code: punctuation and operators";
            terminal_selection: 0x0A64D840, 0x3A6FD866, "Terminal: selected text";
            ansi_black: 0x000000FF, 0x000000FF, "Terminal: black";
            ansi_red: 0xCD3131FF, 0xCD3131FF, "Terminal: red";
            ansi_green: 0x00A35FFF, 0x0DBC79FF, "Terminal: green";
            ansi_yellow: 0x949800FF, 0xE5E510FF, "Terminal: yellow";
            ansi_blue: 0x0451A5FF, 0x2472C8FF, "Terminal: blue";
            ansi_magenta: 0xBC05BCFF, 0xBC3FBCFF, "Terminal: magenta";
            ansi_cyan: 0x0598BCFF, 0x11A8CDFF, "Terminal: cyan";
            ansi_white: 0x555555FF, 0xE5E5E5FF, "Terminal: white";
            ansi_bright_black: 0x666666FF, 0x666666FF, "Terminal: bright black";
            ansi_bright_red: 0xCD3131FF, 0xF14C4CFF, "Terminal: bright red";
            ansi_bright_green: 0x14CE14FF, 0x23D18BFF, "Terminal: bright green";
            ansi_bright_yellow: 0xB5BA00FF, 0xF5F543FF, "Terminal: bright yellow";
            ansi_bright_blue: 0x0451A5FF, 0x3B8EEAFF, "Terminal: bright blue";
            ansi_bright_magenta: 0xBC05BCFF, 0xD670D6FF, "Terminal: bright magenta";
            ansi_bright_cyan: 0x0598BCFF, 0x29B8DBFF, "Terminal: bright cyan";
            ansi_bright_white: 0xA5A5A5FF, 0xFFFFFFFF, "Terminal: bright white";
        }
    };
}

macro_rules! palette {
    ($($name:ident: $light:literal, $dark:literal, $doc:literal;)*) => {
        /// Resolved colors, `0xRRGGBBAA`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $(#[doc = $doc] pub $name: u32,)*
        }

        /// `(token, description)` for every token.
        pub const TOKENS: &[(&str, &str)] = &[$((stringify!($name), $doc),)*];

        impl Palette {
            pub const fn light() -> Self {
                Self { $($name: $light,)* }
            }

            pub const fn dark() -> Self {
                Self { $($name: $dark,)* }
            }

            /// Sets one token; `false` if no token has that name.
            pub fn set(&mut self, token: &str, rgba: u32) -> bool {
                match token {
                    $(stringify!($name) => { self.$name = rgba; true })*
                    _ => false,
                }
            }
        }
    };
}

with_theme_tokens!(palette);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearance {
    Light,
    Dark,
}

/// A theme ready to use: built-in or loaded from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub appearance: ThemeAppearance,
    pub palette: Palette,
}

/// More built-in themes, written in the same format as user theme files.
const BUILTIN_FILES: &[(&str, &str)] = &[
    ("paper.toml", include_str!("../themes/paper.toml")),
    ("mint.toml", include_str!("../themes/mint.toml")),
    ("high-contrast-light.toml", include_str!("../themes/high-contrast-light.toml")),
    ("graphite.toml", include_str!("../themes/graphite.toml")),
    ("midnight.toml", include_str!("../themes/midnight.toml")),
    ("forest.toml", include_str!("../themes/forest.toml")),
    ("high-contrast-dark.toml", include_str!("../themes/high-contrast-dark.toml")),
];

pub fn builtin() -> Vec<Theme> {
    let mut out = vec![
        Theme { name: BUILTIN_LIGHT.into(), appearance: ThemeAppearance::Light, palette: Palette::light() },
        Theme { name: BUILTIN_DARK.into(), appearance: ThemeAppearance::Dark, palette: Palette::dark() },
    ];
    // The files are checked by a test; one that fails to parse is left out, never a panic.
    out.extend(
        BUILTIN_FILES.iter().filter_map(|(file, text)| parse(text, std::path::Path::new(file)).ok().map(|t| t.0)),
    );
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    schema_version: Option<i64>,
    name: String,
    appearance: ThemeAppearance,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

/// Parses a theme file. Unknown tokens and bad colors are warnings; the rest of the theme
/// still loads.
pub fn parse(text: &str, file: &std::path::Path) -> Result<(Theme, Vec<Problem>), Problem> {
    let parsed: ThemeFile = toml::from_str(text).map_err(|e| Problem::from_toml(file, text, &e))?;
    let mut problems = Vec::new();
    match parsed.schema_version {
        Some(SCHEMA_VERSION) => {}
        Some(v) if v > SCHEMA_VERSION => {
            return Err(Problem::error(
                file,
                format!("schema_version {v} is newer than this Dusk Commander understands"),
            ));
        }
        Some(v) => {
            problems.push(Problem::warning(file, format!("unknown schema_version {v}, read as {SCHEMA_VERSION}")))
        }
        None => problems.push(Problem::warning(file, format!("add `schema_version = {SCHEMA_VERSION}` at the top"))),
    }
    let mut palette = match parsed.appearance {
        ThemeAppearance::Light => Palette::light(),
        ThemeAppearance::Dark => Palette::dark(),
    };
    for (token, value) in &parsed.colors {
        match parse_color(value) {
            Some(rgba) => {
                if !palette.set(token, rgba) {
                    problems.push(Problem::warning(file, format!("unknown color token `{token}`")));
                }
            }
            None => problems.push(Problem::warning(
                file,
                format!("`{token}`: expected \"#RRGGBB\" or \"#RRGGBBAA\", got \"{value}\""),
            )),
        }
    }
    Ok((Theme { name: parsed.name, appearance: parsed.appearance, palette }, problems))
}

/// `#RRGGBB` or `#RRGGBBAA` to `0xRRGGBBAA`.
pub fn parse_color(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(|v| (v << 8) | 0xFF),
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#0A84FF"), Some(0x0A84FFFF));
        assert_eq!(parse_color("#0000001A"), Some(0x0000001A));
        assert_eq!(parse_color("0A84FF"), None);
        assert_eq!(parse_color("#0A84F"), None);
        assert_eq!(parse_color("#GGGGGG"), None);
    }

    #[test]
    fn a_theme_overrides_only_what_it_names() {
        let text = "schema_version = 1\nname = \"Paper\"\nappearance = \"light\"\n[colors]\naccent = \"#C2410C\"\nnope = \"#000000\"\ntext = \"red\"\n";
        let (theme, problems) = parse(text, std::path::Path::new("paper.toml")).unwrap();
        assert_eq!(theme.palette.accent, 0xC2410CFF);
        assert_eq!(theme.palette.pane_bg, Palette::light().pane_bg);
        assert_eq!(theme.palette.text, Palette::light().text);
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn builtin_themes_parse_cleanly() {
        for (file, text) in BUILTIN_FILES {
            let (_, problems) = parse(text, std::path::Path::new(file)).unwrap_or_else(|p| panic!("{file}: {p:?}"));
            assert!(problems.is_empty(), "{file}: {problems:?}");
        }
        let names: Vec<String> = builtin().into_iter().map(|t| t.name).collect();
        assert_eq!(names.len(), 2 + BUILTIN_FILES.len());
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }

    /// Text stays readable on each theme's background (WCAG AA, 4.5:1).
    #[test]
    fn builtin_text_has_enough_contrast() {
        fn luminance(rgba: u32) -> f64 {
            let ch = |shift: u32| {
                let c = ((rgba >> shift) & 0xFF) as f64 / 255.0;
                if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(24) + 0.7152 * ch(16) + 0.0722 * ch(8)
        }
        for t in builtin() {
            let (a, b) = (luminance(t.palette.text | 0xFF), luminance(t.palette.pane_bg));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "{}: text contrast {ratio:.1}", t.name);
            let (a, b) = (luminance(t.palette.on_accent), luminance(t.palette.accent));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 3.0, "{}: text on accent contrast {ratio:.1}", t.name);
        }
    }

    #[test]
    fn tokens_are_unique() {
        let mut names: Vec<_> = TOKENS.iter().map(|(n, _)| *n).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), TOKENS.len());
    }
}
