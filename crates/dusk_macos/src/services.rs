//! The Services menu and the Share picker (SPEC M8). Main thread only.
//!
//! Services: AppKit asks the first responder (GPUI's view) whether it can send the selection
//! (`validRequestorForSendType:returnType:`) and then for the data
//! (`writeSelectionToPasteboard:types:`). GPUI's view doesn't answer, so two methods are added
//! to its class, serving file URLs of the pane selection Dusk Commander last reported. GPUI also hands
//! AppKit the Services menu *item* where it wants the submenu; [`install`] fixes that.

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{MainThreadMarker, NSArray, NSInteger, NSPoint, NSRect, NSSize, NSString, NSURL};

use crate::file_url;

/// The pane selection as file paths (what Services and Share act on).
static SELECTION: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

const FILE_TYPES: [&str; 2] = ["public.file-url", "NSFilenamesPboardType"];

thread_local! {
    static INSTALLED: OnceCell<()> = const { OnceCell::new() };
    /// The open Share picker, kept alive while it shows.
    static PICKER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

/// The items Services act on (the active pane's selection, or its cursor item).
pub fn set_selection(paths: Vec<PathBuf>) {
    if let Ok(mut s) = SELECTION.lock() {
        *s = paths;
    }
}

fn selection() -> Vec<PathBuf> {
    SELECTION.lock().map(|s| s.clone()).unwrap_or_default()
}

extern "C-unwind" fn valid_requestor(
    this: &AnyObject,
    _: Sel,
    send: *mut AnyObject,
    ret: *mut AnyObject,
) -> *mut AnyObject {
    // Only "send files, take nothing back": Dusk Commander has no text selection to replace.
    if !ret.is_null() || send.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: AppKit passes an NSString (NSPasteboardType).
    let send = unsafe { &*(send as *const NSString) }.to_string();
    if FILE_TYPES.contains(&send.as_str()) && !selection().is_empty() {
        this as *const AnyObject as *mut AnyObject
    } else {
        std::ptr::null_mut()
    }
}

extern "C-unwind" fn write_selection(_: &AnyObject, _: Sel, pboard: *mut AnyObject, _types: *mut AnyObject) -> Bool {
    let urls: Vec<Retained<NSURL>> = selection().iter().filter_map(|p| file_url(p)).collect();
    if urls.is_empty() || pboard.is_null() {
        return Bool::NO;
    }
    let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
        urls.into_iter().map(ProtocolObject::from_retained).collect();
    // SAFETY: AppKit passes an NSPasteboard.
    let pb = unsafe { &*(pboard as *const NSPasteboard) };
    pb.clearContents();
    Bool::new(pb.writeObjects(&NSArray::from_retained_slice(&objects)))
}

/// Points the app's Services menu at the real submenu, registers file URLs as what Dusk Commander
/// sends, and teaches GPUI's view to answer. Once; call after the menu bar is set.
pub fn install() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    INSTALLED.with(|i| {
        i.get_or_init(|| {
            let app = NSApplication::sharedApplication(mtm);
            // SAFETY: standard NSApplication / NSMenu / NSMenuItem messages.
            unsafe {
                let main: Option<Retained<AnyObject>> = msg_send![&*app, mainMenu];
                if let Some(main) = main {
                    let n: NSInteger = msg_send![&*main, numberOfItems];
                    for i in 0..n {
                        let item: Retained<AnyObject> = msg_send![&*main, itemAtIndex: i];
                        let sub: Option<Retained<AnyObject>> = msg_send![&*item, submenu];
                        let Some(sub) = sub else { continue };
                        let m: NSInteger = msg_send![&*sub, numberOfItems];
                        for j in 0..m {
                            let it: Retained<AnyObject> = msg_send![&*sub, itemAtIndex: j];
                            let title: Retained<NSString> = msg_send![&*it, title];
                            let services: Option<Retained<AnyObject>> = msg_send![&*it, submenu];
                            if title.to_string() == "Services"
                                && let Some(services) = services
                            {
                                let _: () = msg_send![&*app, setServicesMenu: &*services];
                            }
                        }
                    }
                }
                let send: Vec<Retained<NSString>> = FILE_TYPES.iter().map(|t| NSString::from_str(t)).collect();
                let send = NSArray::from_retained_slice(&send);
                let none = NSArray::<NSString>::new();
                let _: () = msg_send![&*app, registerServicesMenuSendTypes: &*send, returnTypes: &*none];

                if let Some(class) = AnyClass::get(c"GPUIView") {
                    let cls = class as *const AnyClass as *mut AnyClass;
                    #[cfg(target_arch = "aarch64")]
                    let bool_types = c"B@:@@";
                    #[cfg(not(target_arch = "aarch64"))]
                    let bool_types = c"c@:@@";
                    objc2::ffi::class_addMethod(
                        cls,
                        sel!(validRequestorForSendType:returnType:),
                        std::mem::transmute::<
                            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> *mut AnyObject,
                            objc2::runtime::Imp,
                        >(valid_requestor),
                        c"@@:@@".as_ptr(),
                    );
                    objc2::ffi::class_addMethod(
                        cls,
                        sel!(writeSelectionToPasteboard:types:),
                        std::mem::transmute::<
                            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool,
                            objc2::runtime::Imp,
                        >(write_selection),
                        bool_types.as_ptr(),
                    );
                }
            }
        });
    });
}

/// Shows the system Share picker for `paths`, pointing at `at` (top-left window coordinates,
/// in points) in the key window. Returns false when there's nothing to share or no window.
pub fn share(paths: &[PathBuf], at: (f64, f64)) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let urls: Vec<Retained<NSURL>> = paths.iter().filter_map(|p: &PathBuf| file_url(Path::new(p))).collect();
    if urls.is_empty() {
        return false;
    }
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = app.keyWindow() else { return false };
    let Some(view) = window.contentView() else { return false };
    let Some(class) = AnyClass::get(c"NSSharingServicePicker") else { return false };
    let items = NSArray::from_retained_slice(&urls);
    let bounds = view.bounds();
    let y = if view.isFlipped() { at.1 } else { bounds.size.height - at.1 };
    let rect = NSRect::new(NSPoint::new(at.0, y), NSSize::new(1.0, 1.0));
    // SAFETY: NSSharingServicePicker's designated initializer and show method.
    unsafe {
        let picker: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
        let picker: Retained<AnyObject> = msg_send![picker, initWithItems: &*items];
        // NSRectEdgeMinY: below the point on screen.
        let _: () = msg_send![&*picker, showRelativeToRect: rect, ofView: &*view, preferredEdge: 1usize];
        PICKER.with(|p| *p.borrow_mut() = Some(picker));
    }
    true
}
