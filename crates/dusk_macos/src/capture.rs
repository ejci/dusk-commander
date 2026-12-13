//! A picture of one of this app's own windows, for the UI snapshot tests (`cargo xtask
//! ui-snapshots`). Capturing your own windows needs no Screen Recording permission.

use std::ffi::{CString, c_void};
use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSView;
use objc2_foundation::{NSString, NSURL};

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

type CreateImage = unsafe extern "C" fn(CGRect, u32, u32, u32) -> *mut c_void;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageDestinationCreateWithURL(
        url: *const c_void,
        kind: *const c_void,
        count: usize,
        options: *const c_void,
    ) -> *mut c_void;
    fn CGImageDestinationAddImage(dest: *mut c_void, image: *mut c_void, properties: *const c_void);
    fn CGImageDestinationFinalize(dest: *mut c_void) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: *mut c_void) -> usize;
    fn CGImageGetHeight(image: *mut c_void) -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
}

const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
/// kCGWindowListOptionIncludingWindow
const INCLUDING_WINDOW: u32 = 1 << 3;
/// kCGWindowImageBoundsIgnoreFraming | kCGWindowImageShouldBeOpaque |
/// kCGWindowImageNominalResolution: the content only, at 1x, so pictures match across displays.
const IMAGE_OPTIONS: u32 = (1 << 0) | (1 << 1) | (1 << 4);
/// kCGWindowImageBoundsIgnoreFraming alone: the display's full resolution, with the window's
/// rounded corners left transparent. For pictures in the docs.
const SHOWCASE_OPTIONS: u32 = 1 << 0;

/// Saves the window that holds `ns_view` (an `NSView*`) as a PNG at `path`. Returns its size
/// in pixels. Main thread only.
///
/// # Safety
/// `ns_view` must point to a live `NSView` of this process.
/// `showcase` captures at the display's resolution with transparent corners (docs pictures);
/// otherwise at 1x and opaque, for comparing pictures.
pub unsafe fn capture_window_png(ns_view: *mut c_void, path: &Path, showcase: bool) -> Result<(usize, usize), String> {
    autoreleasepool(|_| {
        // SAFETY: the caller passes a live NSView.
        let view: &NSView = unsafe { &*(ns_view as *const NSView) };
        let window = view.window().ok_or("the view is not in a window")?;
        let number = u32::try_from(window.windowNumber()).map_err(|_| "no window number")?;
        // Looked up at run time: Apple deprecated it in favour of ScreenCaptureKit, which
        // asks for Screen Recording permission even for an app's own windows.
        let name = CString::new("CGWindowListCreateImage").unwrap();
        // SAFETY: dlsym with a NUL-terminated name.
        let symbol = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
        if symbol.is_null() {
            return Err("CGWindowListCreateImage is not available on this macOS".into());
        }
        // SAFETY: the symbol has this C signature.
        let create: CreateImage = unsafe { std::mem::transmute(symbol) };
        let null = CGRect { x: f64::INFINITY, y: f64::INFINITY, w: 0., h: 0. };
        // SAFETY: plain C call; the result is owned (Create rule) and released below.
        let image =
            unsafe { create(null, INCLUDING_WINDOW, number, if showcase { SHOWCASE_OPTIONS } else { IMAGE_OPTIONS }) };
        if image.is_null() {
            return Err("the window could not be captured".into());
        }
        // SAFETY: `image` is a valid CGImage.
        let size = unsafe { (CGImageGetWidth(image), CGImageGetHeight(image)) };
        let result = write_png(image, path);
        // SAFETY: we own `image`.
        unsafe { CFRelease(image.cast_const()) };
        result.map(|()| size)
    })
}

/// Keeps the window holding `ns_view` above other apps' windows without activating the app,
/// so it keeps drawing (GPUI stops drawing a covered window) and the keyboard stays with the
/// app in use. For UI snapshot runs only. Main thread only.
///
/// # Safety
/// `ns_view` must point to a live `NSView` of this process.
pub unsafe fn float_window(ns_view: *mut c_void) {
    // SAFETY: the caller passes a live NSView.
    let view: &NSView = unsafe { &*(ns_view as *const NSView) };
    if let Some(window) = view.window() {
        // NSFloatingWindowLevel
        window.setLevel(3);
        window.orderFrontRegardless();
    }
}

fn write_png(image: *mut c_void, path: &Path) -> Result<(), String> {
    let text = path.to_str().ok_or("path is not UTF-8")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    let kind = NSString::from_str("public.png");
    // NSURL and NSString are toll-free bridged with CFURL and CFString.
    let url_ptr = &*url as *const NSURL as *const c_void;
    let kind_ptr = &*kind as *const NSString as *const c_void;
    // SAFETY: valid CF objects; the destination is released below.
    unsafe {
        let dest = CGImageDestinationCreateWithURL(url_ptr, kind_ptr, 1, std::ptr::null());
        if dest.is_null() {
            return Err(format!("cannot write {text}"));
        }
        CGImageDestinationAddImage(dest, image, std::ptr::null());
        let ok = CGImageDestinationFinalize(dest);
        CFRelease(dest.cast_const());
        if ok { Ok(()) } else { Err(format!("cannot write {text}")) }
    }
}
