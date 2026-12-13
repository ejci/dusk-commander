//! Trash and pasteboard access for local files.

use std::ffi::CStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL};

fn file_url(path: &Path) -> Option<Retained<NSURL>> {
    // Paths go through NSString here; Apple file systems only store valid UTF-8 names, and
    // a path that isn't UTF-8 can't be on one, so `None` is the honest answer.
    let s = std::str::from_utf8(path.as_os_str().as_bytes()).ok()?;
    Some(NSURL::fileURLWithPath(&NSString::from_str(s)))
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    let ptr = url.fileSystemRepresentation();
    // SAFETY: `fileSystemRepresentation` returns a NUL-terminated C string that lives as long as `url`.
    let bytes = unsafe { CStr::from_ptr(ptr.as_ptr()) }.to_bytes();
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

/// The pasteboard Copy and Paste use: the general one, or for UI tests the private one named
/// by `DUSKC_PASTEBOARD`, so a test never replaces what the user copied.
fn pasteboard() -> Retained<NSPasteboard> {
    match std::env::var("DUSKC_PASTEBOARD") {
        Ok(name) if !name.is_empty() => NSPasteboard::pasteboardWithName(&NSString::from_str(&name)),
        _ => NSPasteboard::generalPasteboard(),
    }
}

/// Moves `path` to the Trash with `NSFileManager.trashItem`. Returns where it ended up.
///
/// UI tests set `DUSKC_TRASH_DIR`: items then move into that folder instead, so a test never
/// fills the user's Trash.
pub fn trash_item(path: &Path) -> Result<Option<PathBuf>, String> {
    if let Some(dir) = std::env::var_os("DUSKC_TRASH_DIR").filter(|d| !d.is_empty()) {
        return test_trash(path, Path::new(&dir)).map(Some).map_err(|e| e.to_string());
    }
    autoreleasepool(|_| {
        let url = file_url(path).ok_or_else(|| "path is not valid UTF-8".to_string())?;
        let fm = NSFileManager::defaultManager();
        let mut resulting: Option<Retained<NSURL>> = None;
        fm.trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
            .map_err(|e| e.localizedDescription().to_string())?;
        Ok(resulting.as_deref().and_then(url_path))
    })
}

/// Puts files on the general pasteboard the way Finder's Copy does: as file URLs, plus
/// their paths as text (one per line) for pasting into editors and terminals.
pub fn write_file_urls(paths: &[PathBuf]) -> bool {
    autoreleasepool(|_| {
        let urls: Vec<Retained<NSURL>> = paths.iter().filter_map(|p| file_url(p)).collect();
        if urls.is_empty() {
            return false;
        }
        let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
            urls.iter().map(|u| ProtocolObject::from_retained(u.clone())).collect();
        let pb = pasteboard();
        pb.clearContents();
        pb.writeObjects(&NSArray::from_retained_slice(&objects))
    })
}

/// Puts plain text on the general pasteboard.
pub fn write_text(text: &str) -> bool {
    autoreleasepool(|_| {
        let pb = pasteboard();
        pb.clearContents();
        // SAFETY: `NSPasteboardTypeString` is a valid, static pasteboard type.
        pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
    })
}

/// Local file paths on the general pasteboard, in order (empty if there are none).
pub fn read_file_urls() -> Vec<PathBuf> {
    autoreleasepool(|_| {
        let pb = pasteboard();
        let Some(items) = pb.pasteboardItems() else { return Vec::new() };
        let mut out = Vec::new();
        for item in items.iter() {
            // SAFETY: `NSPasteboardTypeFileURL` is a valid, static pasteboard type.
            let Some(s) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) else { continue };
            let Some(url) = NSURL::URLWithString(&s) else { continue };
            if url.isFileURL()
                && let Some(p) = url_path(&url)
            {
                out.push(p);
            }
        }
        out
    })
}

/// Whether Dusk Commander has Full Disk Access: the per-user TCC database can only be opened with it.
/// Blocking (a file open).
pub fn has_full_disk_access() -> bool {
    let Some(home) = std::env::var_os("HOME") else { return false };
    let db = std::path::Path::new(&home).join("Library/Application Support/com.apple.TCC/TCC.db");
    std::fs::File::open(db).is_ok()
}

/// [`trash_item`] under `DUSKC_TRASH_DIR`: a rename into `dir`, under a free name as the
/// Trash would pick.
fn test_trash(path: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| std::io::Error::other("no file name"))?;
    let mut to = dir.join(name);
    let mut n = 2;
    while to.symlink_metadata().is_ok() {
        let mut alt = name.to_os_string();
        alt.push(format!(" {n}"));
        to = dir.join(alt);
        n += 1;
    }
    std::fs::rename(path, &to)?;
    Ok(to)
}
