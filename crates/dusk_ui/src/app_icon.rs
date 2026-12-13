//! The app icon chosen in Settings → General: thumbnails for the picker, and the Dock icon,
//! switched with the appearance (SPEC §2.10).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use dusk_config::{AppIcon, Choice, IconStyle};
use gpui::{App, Image, ImageFormat};

use crate::config::AppConfig;
use crate::theme::Theme;

macro_rules! svgs {
    ($($icon:ident => $file:literal,)*) => {
        fn svg(icon: AppIcon, dark: bool) -> &'static [u8] {
            match (icon, dark) {
                $(
                    (AppIcon::$icon, false) => include_bytes!(concat!("../../../assets/icons/app-icon-", $file, "-light.svg")),
                    (AppIcon::$icon, true) => include_bytes!(concat!("../../../assets/icons/app-icon-", $file, "-dark.svg")),
                )*
            }
        }
    };
}

svgs! {
    Columns => "columns",
    ColumnsPills => "columns-pills",
    ColumnsHairline => "columns-hairline",
    ObsidianColumns => "obsidian-columns",
    ObsidianPills => "obsidian-pills",
    ObsidianHairline => "obsidian-hairline",
    DuskSplit => "dusk-split",
    DayNight => "day-night",
    HorizonSun => "horizon-sun",
    SunsetBands => "sunset-bands",
    SplitD => "split-d",
}

/// The dark version for this style and appearance.
pub fn wants_dark(style: IconStyle, appearance_dark: bool) -> bool {
    match style {
        IconStyle::Auto => appearance_dark,
        IconStyle::Light => false,
        IconStyle::Dark => true,
    }
}

type Thumbs = HashMap<(AppIcon, bool), Arc<Image>>;
static THUMBS: LazyLock<Mutex<Thumbs>> = LazyLock::new(Default::default);
static PREPARING: AtomicBool = AtomicBool::new(false);

/// Picker thumbnails are rendered at this size (52 pt at 2x, with room to spare).
const THUMB_PX: u32 = 128;

/// The icon as an image for the Settings picker, once [`prepare_thumbnails`] has rendered it.
/// Rendered with resvg, like the Dock icon, as PNG: GPUI's own SVG images come out with
/// shifted colors, so the picker would not show the icon you get.
pub fn thumbnail(icon: AppIcon, dark: bool) -> Option<Arc<Image>> {
    THUMBS.lock().unwrap_or_else(|e| e.into_inner()).get(&(icon, dark)).cloned()
}

/// Renders every icon's picker thumbnail (light and dark) on the I/O runtime, once, and
/// redraws `cx`'s view when they're ready.
pub fn prepare_thumbnails<T: 'static>(cx: &mut gpui::Context<T>) {
    if PREPARING.swap(true, Ordering::Relaxed) {
        return;
    }
    let job = dusk_core::IoRuntime::spawn_blocking(|| {
        let mut out = Vec::new();
        for (icon, _, _) in AppIcon::OPTIONS {
            for dark in [false, true] {
                if let Some(png) = dusk_core::launch::render_app_icon(svg(*icon, dark), THUMB_PX) {
                    out.push(((*icon, dark), png));
                }
            }
        }
        out
    });
    cx.spawn(async move |this, cx| {
        let Ok(rendered) = job.await else { return };
        {
            let mut cache = THUMBS.lock().unwrap_or_else(|e| e.into_inner());
            for (key, png) in rendered {
                cache.insert(key, Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
        }
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// The Dock icon last asked for, so unchanged settings don't render it again.
static SHOWN: Mutex<Option<(AppIcon, bool)>> = Mutex::new(None);

/// Shows the configured icon in the Dock (rendered on the I/O runtime, set on the main thread).
/// A development build's DEV badge (the same as on its bundle icon), drawn over `svg`.
fn with_dev_badge(svg: &[u8]) -> Vec<u8> {
    const BADGE: &[u8] = include_bytes!("../../../assets/dev-badge.svg.part");
    let Some(end) = svg.windows(6).rposition(|w| w == b"</svg>") else { return svg.to_vec() };
    [&svg[..end], BADGE, &svg[end..]].concat()
}

pub fn apply(cx: &mut App) {
    let general = &AppConfig::config(cx).general;
    let want = (general.app_icon, wants_dark(general.app_icon_style, Theme::get(cx).dark));
    {
        let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if *shown == Some(want) {
            return;
        }
        *shown = Some(want);
    }
    let bytes = svg(want.0, want.1);
    let dev = dusk_config::is_dev_build();
    let job = dusk_core::IoRuntime::spawn_blocking(move || {
        let svg = if dev { with_dev_badge(bytes) } else { bytes.to_vec() };
        dusk_core::launch::render_app_icon(&svg, 512)
    });
    cx.spawn(async move |_| {
        if let Ok(Some(png)) = job.await
            && !dusk_core::launch::set_dock_icon(&png)
        {
            tracing::warn!("couldn't set the Dock icon");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_renders_with_the_dev_badge() {
        for (icon, _, _) in AppIcon::OPTIONS {
            for dark in [false, true] {
                let plain = dusk_core::launch::render_app_icon(svg(*icon, dark), 64).unwrap();
                let badged = dusk_core::launch::render_app_icon(&with_dev_badge(svg(*icon, dark)), 64)
                    .unwrap_or_else(|| panic!("{icon:?} with the badge renders"));
                assert_ne!(plain, badged, "{icon:?}: the badge shows");
            }
        }
    }
}
