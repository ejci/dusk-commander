//! The GPUI theme: the semantic color tokens of `dusk_config::theme`, resolved for the current
//! appearance (`general.appearance`, or macOS when it is `system`) and chosen theme.

use dusk_config::{Appearance, Palette};
use gpui::{App, Global, Hsla, WindowAppearance};

use crate::config::AppConfig;

macro_rules! theme_struct {
    ($($name:ident: $light:literal, $dark:literal, $doc:literal;)*) => {
        #[derive(Clone, Copy, Debug)]
        pub struct Theme {
            $(#[doc = $doc] pub $name: Hsla,)*
            pub dark: bool,
        }

        impl Theme {
            pub fn from_palette(p: &Palette, dark: bool) -> Self {
                Self { $($name: color(p.$name),)* dark }
            }
        }
    };
}

dusk_config::with_theme_tokens!(theme_struct);

fn color(rgba: u32) -> Hsla {
    gpui::rgba(rgba).into()
}

impl Global for Theme {}

impl Theme {
    pub fn get(cx: &App) -> Self {
        *cx.global::<Theme>()
    }

    /// Recomputes the theme from the configuration and the system appearance.
    pub fn refresh(cx: &mut App) {
        let config = AppConfig::get(cx);
        let dark = match config.loaded.config.general.appearance {
            Appearance::Light => false,
            Appearance::Dark => true,
            Appearance::System => {
                matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
            }
        };
        let theme = config.loaded.theme(dark);
        let new = Self::from_palette(&theme.palette, dark);
        cx.set_global(new);
    }

    pub fn syntax(&self, h: dusk_core::highlight::Highlight) -> Hsla {
        use dusk_core::highlight::Highlight as H;
        match h {
            H::Keyword => self.syntax_keyword,
            H::String => self.syntax_string,
            H::Number => self.syntax_number,
            H::Comment => self.syntax_comment,
            H::Function => self.syntax_function,
            H::Type => self.syntax_type,
            H::Property => self.syntax_property,
            H::Punctuation => self.syntax_punctuation,
        }
    }
}

pub const UI_FONT: &str = ".SystemUIFont";
pub const MONO_FONT: &str = "Menlo";

/// One line of text, cut with "…" when it doesn't fit. Use this instead of
/// `whitespace_nowrap().text_ellipsis()`: gpui 0.2 measures no-wrap text once and keeps that
/// size, so in a column that shrinks the ellipsis never appears and the text is clipped
/// mid-letter. A one-line clamp measures again at the real width.
pub trait Ellipsis: gpui::Styled + Sized {
    fn ellipsis(self) -> Self {
        self.whitespace_normal().line_clamp(1).text_ellipsis()
    }
}

impl<T: gpui::Styled> Ellipsis for T {}
