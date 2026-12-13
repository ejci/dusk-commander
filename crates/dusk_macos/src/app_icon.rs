//! The Dock icon chosen in Settings → General (the bundle's own icon stays what Finder and the
//! Dock show while the app isn't running: changing it would break the code signature).

use objc2::AnyThread;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::NSData;

/// Renders an SVG to PNG at `px` × `px`. CPU work: call off the main thread.
pub fn render_png(svg: &[u8], px: u32) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let scale = px as f32 / size.width().max(size.height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

/// Shows `png` as the running app's Dock icon. Main thread only; `false` elsewhere.
pub fn set_dock_icon(png: &[u8]) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let data = NSData::with_bytes(png);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else { return false };
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.setApplicationIconImage(Some(&image)) };
    true
}

/// The standard About panel, with the app's name, version and copyright line (so it shows them
/// even when running outside the app bundle). Main thread only.
pub fn show_about_panel(name: &str, version: &str, copyright: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let keys = [
        objc2_foundation::NSString::from_str("ApplicationName"),
        objc2_foundation::NSString::from_str("ApplicationVersion"),
        objc2_foundation::NSString::from_str("Version"),
        objc2_foundation::NSString::from_str("Copyright"),
    ];
    let values: Vec<objc2::rc::Retained<objc2::runtime::AnyObject>> = [name, version, "", copyright]
        .iter()
        .map(|v| {
            objc2::rc::Retained::into_super(objc2::rc::Retained::into_super(objc2_foundation::NSString::from_str(v)))
        })
        .collect();
    let key_refs: Vec<&objc2_foundation::NSString> = keys.iter().map(|k| &**k).collect();
    let value_refs: Vec<&objc2::runtime::AnyObject> = values.iter().map(|v| &**v).collect();
    let options = objc2_foundation::NSDictionary::from_slices(&key_refs, &value_refs);
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.orderFrontStandardAboutPanelWithOptions(&options) };
    app.activate();
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_the_bundled_icons() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons");
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_none_or(|x| x != "svg") {
                continue; // Finder's .DS_Store
            }
            let svg = std::fs::read(e.path()).unwrap();
            let png = super::render_png(&svg, 64).unwrap_or_else(|| panic!("{:?} renders", e.path()));
            assert!(png.starts_with(b"\x89PNG"));
            n += 1;
        }
        assert!(n >= 16);
    }
}
