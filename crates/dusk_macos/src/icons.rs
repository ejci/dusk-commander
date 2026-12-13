//! File icons as macOS shows them in Finder, rendered to PNG at a given pixel size.
//!
//! Safe to call off the main thread: each call draws into its own bitmap context inside its
//! own autorelease pool. Callers cache the results; rendering one icon takes about a
//! millisecond.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
    NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_uniform_type_identifiers::UTType;

static ICON_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The icon of the item at `path`: special folders, app bundles, custom icons and all.
pub fn icon_for_path(path: &Path, px: u32) -> Option<Vec<u8>> {
    let s = std::str::from_utf8(path.as_os_str().as_bytes()).ok()?;
    let _guard = ICON_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    autoreleasepool(|_| {
        let image = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(s));
        png(&image, px)
    })
}

/// The icon for files with this extension (without the dot); the generic document icon for
/// an empty or unknown extension.
pub fn icon_for_extension(ext: &str, px: u32) -> Option<Vec<u8>> {
    let _guard = ICON_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    autoreleasepool(|_| {
        let ty = (!ext.is_empty())
            .then(|| UTType::typeWithFilenameExtension(&NSString::from_str(ext)))
            .flatten()
            .or_else(|| UTType::typeWithIdentifier(&NSString::from_str("public.data")))?;
        png(&NSWorkspace::sharedWorkspace().iconForContentType(&ty), px)
    })
}

/// The plain folder icon.
pub fn folder_icon(px: u32) -> Option<Vec<u8>> {
    let _guard = ICON_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    autoreleasepool(|_| {
        let ty = UTType::typeWithIdentifier(&NSString::from_str("public.folder"))?;
        png(&NSWorkspace::sharedWorkspace().iconForContentType(&ty), px)
    })
}

/// Draws `image` into a `px`×`px` RGBA bitmap (one point per pixel, so AppKit picks the
/// representation made for that size) and encodes it as PNG.
fn png(image: &NSImage, px: u32) -> Option<Vec<u8>> {
    let side = px as isize;
    // SAFETY: null planes make AppKit allocate the buffer; the sizes describe 8-bit RGBA.
    let rep: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            side,
            side,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let size = NSSize::new(px as f64, px as f64);
    rep.setSize(size);
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0., 0.), size),
        NSRect::ZERO,
        NSCompositingOperation::Copy,
        1.0,
    );
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: PNG with no properties.
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_icons_off_the_main_thread() {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    let pdf = icon_for_extension("pdf", 32).unwrap();
                    let none = icon_for_extension("", 32).unwrap();
                    let folder = folder_icon(32).unwrap();
                    let path = icon_for_path(Path::new("/Applications"), 32).unwrap();
                    (pdf, none, folder, path)
                })
            })
            .collect();
        for h in handles {
            let (pdf, none, folder, path) = h.join().unwrap();
            for png in [&pdf, &none, &folder, &path] {
                assert_eq!(&png[1..4], b"PNG");
            }
            assert_ne!(pdf, folder);
        }
    }
}
