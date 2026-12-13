//! Quick Look (`Cmd+Y`, SPEC §5 M8): the system `QLPreviewPanel`, fed with the files Dusk Commander
//! chose. The panel looks for a controller along the key window's responder chain; Dusk Commander's
//! GPUI view can't take part, so the application object answers instead (three methods added
//! to its class at first use), handing the panel a data source over the current items.
//!
//! The panel is ordered front without becoming key, so the pane keeps the keyboard and the
//! preview follows its cursor. Main thread only.

use std::cell::OnceCell;
use std::path::PathBuf;
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, ProtocolObject, Sel};
use objc2::{MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSInteger, NSObjectProtocol, NSString, NSURL};
use objc2_quick_look_ui::{QLPreviewItem, QLPreviewPanel, QLPreviewPanelDataSource};

/// The files on show, as UTF-8 paths.
static ITEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DuskQuickLookSource"]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl QLPreviewPanelDataSource for Source {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _panel: Option<&QLPreviewPanel>) -> NSInteger {
            ITEMS.lock().map(|i| i.len() as NSInteger).unwrap_or(0)
        }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn item(
            &self,
            _panel: Option<&QLPreviewPanel>,
            index: NSInteger,
        ) -> Option<Retained<ProtocolObject<dyn QLPreviewItem>>> {
            item_at(index)
        }
    }
);

fn item_at(index: NSInteger) -> Option<Retained<ProtocolObject<dyn QLPreviewItem>>> {
    let items = ITEMS.lock().ok()?;
    let path = items.get(usize::try_from(index).ok()?)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    Some(ProtocolObject::from_retained(url))
}

thread_local! {
    static SOURCE: OnceCell<Retained<Source>> = const { OnceCell::new() };
    static INSTALLED: OnceCell<()> = const { OnceCell::new() };
}

fn source(mtm: MainThreadMarker) -> Retained<Source> {
    SOURCE.with(|s| {
        s.get_or_init(|| {
            let this = Source::alloc(mtm).set_ivars(());
            unsafe { msg_send![super(this), init] }
        })
        .clone()
    })
}

extern "C-unwind" fn accepts_control(_: &AnyObject, _: Sel, _panel: *mut AnyObject) -> Bool {
    Bool::YES
}

extern "C-unwind" fn begin_control(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    let (Some(mtm), Some(panel)) = (MainThreadMarker::new(), unsafe { (panel as *const QLPreviewPanel).as_ref() })
    else {
        return;
    };
    let source = source(mtm);
    unsafe { panel.setDataSource(Some(ProtocolObject::from_ref(&*source))) };
}

extern "C-unwind" fn end_control(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    if let Some(panel) = unsafe { (panel as *const QLPreviewPanel).as_ref() } {
        unsafe { panel.setDataSource(None) };
    }
}

/// Teaches the application object to control the panel (once).
fn install(mtm: MainThreadMarker) {
    INSTALLED.with(|i| {
        i.get_or_init(|| {
            let app = NSApplication::sharedApplication(mtm);
            let class: &AnyClass = app.class();
            #[cfg(target_arch = "aarch64")]
            let bool_types = c"B@:@";
            #[cfg(not(target_arch = "aarch64"))]
            let bool_types = c"c@:@";
            unsafe {
                let cls = class as *const AnyClass as *mut AnyClass;
                let add = |name: Sel, imp: objc2::runtime::Imp, types: &std::ffi::CStr| {
                    objc2::ffi::class_addMethod(cls, name, imp, types.as_ptr());
                };
                add(
                    sel!(acceptsPreviewPanelControl:),
                    std::mem::transmute::<
                        extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Bool,
                        objc2::runtime::Imp,
                    >(accepts_control),
                    bool_types,
                );
                add(
                    sel!(beginPreviewPanelControl:),
                    std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), objc2::runtime::Imp>(
                        begin_control,
                    ),
                    c"v@:@",
                );
                add(
                    sel!(endPreviewPanelControl:),
                    std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), objc2::runtime::Imp>(
                        end_control,
                    ),
                    c"v@:@",
                );
            }
        });
    });
}

fn set_items(paths: &[PathBuf]) -> usize {
    let items: Vec<String> = paths.iter().filter_map(|p| p.to_str().map(str::to_string)).collect();
    let count = items.len();
    if let Ok(mut i) = ITEMS.lock() {
        *i = items;
    }
    count
}

/// Is the Quick Look panel on screen?
pub fn visible() -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    unsafe {
        QLPreviewPanel::sharedPreviewPanelExists(mtm)
            && QLPreviewPanel::sharedPreviewPanel(mtm).is_some_and(|p| p.isVisible())
    }
}

/// Shows `paths` in the Quick Look panel, starting at `index`.
pub fn show(paths: &[PathBuf], index: usize) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    if paths.is_empty() {
        return false;
    }
    install(mtm);
    let count = set_items(paths);
    if count == 0 {
        return false;
    }
    let Some(panel) = (unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }) else { return false };
    unsafe {
        panel.updateController();
        if !panel.isVisible() {
            panel.orderFront(None);
        }
        panel.reloadData();
        panel.setCurrentPreviewItemIndex(index.min(count - 1) as NSInteger);
    }
    true
}

/// While the panel shows: follow the pane (new cursor item or selection).
pub fn update(paths: &[PathBuf], index: usize) {
    if visible() {
        if paths.is_empty() {
            close();
        } else {
            show(paths, index);
        }
    }
}

pub fn close() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    if unsafe { QLPreviewPanel::sharedPreviewPanelExists(mtm) }
        && let Some(panel) = unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }
    {
        panel.orderOut(None);
    }
}
