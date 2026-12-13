//! Outbound drag-and-drop: dragging files from a Dusk Commander pane into Finder or another app
//! (SPEC §4.3, M1 risk spike). GPUI only handles drags inside its own window, so this starts
//! an AppKit dragging session on GPUI's `NSView` with the current mouse-dragged event.

use std::ffi::c_void;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEventType, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DuskFileDragSource"]
    struct FileDragSource;

    unsafe impl NSObjectProtocol for FileDragSource {}

    unsafe impl NSDraggingSource for FileDragSource {
        /// Copy only: a drag out of Dusk Commander never moves or deletes the user's files, even when
        /// dropped on the Trash.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _session: &NSDraggingSession, _context: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

impl FileDragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    static DRAG_SOURCE: std::cell::OnceCell<Retained<FileDragSource>> = const { std::cell::OnceCell::new() };
}

const ICON: f64 = 32.0;

/// Starts dragging `paths` out of the window. Call from a mouse-dragged handler on the main
/// thread; returns `false` if no drag could be started.
///
/// # Safety
/// `ns_view` must be the live `NSView` of the window that received the current mouse event.
pub unsafe fn start_file_drag(ns_view: *mut c_void, paths: &[PathBuf]) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    if ns_view.is_null() || paths.is_empty() {
        return false;
    }
    let view: &NSView = unsafe { &*(ns_view as *const NSView) };
    let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else { return false };
    if !matches!(event.r#type(), NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown) {
        return false;
    }
    let at = view.convertPoint_fromView(event.locationInWindow(), None);
    let workspace = NSWorkspace::sharedWorkspace();

    let mut items = Vec::with_capacity(paths.len());
    for (i, path) in paths.iter().enumerate() {
        let Ok(s) = std::str::from_utf8(path.as_os_str().as_bytes()) else { continue };
        let ns_path = NSString::from_str(s);
        let url = NSURL::fileURLWithPath(&ns_path);
        let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), ProtocolObject::from_ref(&*url));
        let icon = workspace.iconForFile(&ns_path);
        let offset = (i.min(4) as f64) * 4.0;
        let frame =
            NSRect::new(NSPoint::new(at.x - ICON / 2.0 + offset, at.y - ICON / 2.0 - offset), NSSize::new(ICON, ICON));
        let contents: &AnyObject = &icon;
        unsafe { item.setDraggingFrame_contents(frame, Some(contents)) };
        items.push(item);
    }
    if items.is_empty() {
        return false;
    }
    let items = NSArray::from_retained_slice(&items);
    DRAG_SOURCE.with(|cell| {
        let source = cell.get_or_init(|| FileDragSource::new(mtm));
        view.beginDraggingSessionWithItems_event_source(&items, &event, ProtocolObject::from_ref(&**source));
    });
    true
}
