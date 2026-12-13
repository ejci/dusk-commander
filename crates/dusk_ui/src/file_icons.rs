//! A cache of macOS file icons for pane rows. Icons render on the I/O runtime; a row whose
//! icon isn't ready shows its fallback (or nothing) and every window redraws once it is.

use std::collections::HashMap;
use std::sync::Arc;

use dusk_core::icons::{self, IconKey};
use gpui::{App, Global, Image, ImageFormat};

/// Rendered once at 32 px: 16 pt rows on Retina displays, downscaled elsewhere.
const PX: u32 = 32;
/// Per-folder icons kept before they are dropped (type icons are few and always kept).
const MAX_PATHS: usize = 2000;

enum Slot {
    Loading,
    Ready(Arc<Image>),
    Missing,
}

#[derive(Default)]
pub struct FileIcons {
    slots: HashMap<IconKey, Slot>,
    paths: usize,
    refresh_scheduled: bool,
}

impl Global for FileIcons {}

/// The icon for `key` if it is ready, otherwise `fallback`'s; starts loading either if needed.
pub fn get(key: &IconKey, fallback: Option<&IconKey>, cx: &mut App) -> Option<Arc<Image>> {
    lookup(key, cx).or_else(|| fallback.and_then(|f| lookup(f, cx)))
}

fn lookup(key: &IconKey, cx: &mut App) -> Option<Arc<Image>> {
    let icons = cx.default_global::<FileIcons>();
    match icons.slots.get(key) {
        Some(Slot::Ready(image)) => return Some(image.clone()),
        Some(_) => return None,
        None => {}
    }
    if key.is_path() {
        if icons.paths >= MAX_PATHS {
            icons.slots.retain(|k, s| !k.is_path() || matches!(s, Slot::Loading));
            icons.paths = 0;
        }
        icons.paths += 1;
    }
    icons.slots.insert(key.clone(), Slot::Loading);
    let key = key.clone();
    cx.spawn(async move |cx| {
        let png = icons::render(key.clone(), PX).await;
        let _ = cx.update(|cx| {
            let slot = match png {
                Some(bytes) => Slot::Ready(Arc::new(Image::from_bytes(ImageFormat::Png, bytes))),
                None => Slot::Missing,
            };
            let icons = cx.default_global::<FileIcons>();
            icons.slots.insert(key, slot);
            if !icons.refresh_scheduled {
                icons.refresh_scheduled = true;
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                    let _ = cx.update(|cx| {
                        cx.default_global::<FileIcons>().refresh_scheduled = false;
                        cx.refresh_windows();
                    });
                })
                .detach();
            }
        });
    })
    .detach();
    None
}
