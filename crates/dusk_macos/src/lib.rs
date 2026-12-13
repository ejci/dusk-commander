//! Native macOS integration through `objc2` (SPEC §4.3). Called from backend crates only.

pub mod app_icon;
pub mod capture;
pub mod drag;
mod files;
pub mod icons;
pub mod quicklook;
pub mod services;
pub mod spotlight;

pub use files::{has_full_disk_access, read_file_urls, trash_item, write_file_urls, write_text};

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

/// Whether hand-offs to other apps are switched off (`DUSKC_NO_HANDOFF`): set by the UI tests
/// and UI snapshot runs, so nothing they press opens a file in another app, shows Finder,
/// opens a terminal or changes a default app. Each hand-off then does nothing and reports
/// success.
pub fn handoffs_disabled() -> bool {
    std::env::var_os("DUSKC_NO_HANDOFF").is_some()
}

/// Opens a file with its default application, like a double-click in Finder.
pub fn open_with_default_app(path: &Path) -> bool {
    if handoffs_disabled() {
        return true;
    }
    autoreleasepool(|_| {
        let Ok(s) = std::str::from_utf8(path.as_os_str().as_bytes()) else {
            return false;
        };
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        NSWorkspace::sharedWorkspace().openURL(&url)
    })
}

fn file_url(path: &Path) -> Option<objc2::rc::Retained<NSURL>> {
    let s = std::str::from_utf8(path.as_os_str().as_bytes()).ok()?;
    Some(NSURL::fileURLWithPath(&NSString::from_str(s)))
}

/// Selects the items in a Finder window (Reveal in Finder).
pub fn reveal_in_finder(paths: &[std::path::PathBuf]) -> bool {
    if handoffs_disabled() {
        return true;
    }
    autoreleasepool(|_| {
        let urls: Vec<_> = paths.iter().filter_map(|p| file_url(p)).collect();
        if urls.is_empty() {
            return false;
        }
        let array = objc2_foundation::NSArray::from_retained_slice(&urls);
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&array);
        true
    })
}

/// An application that can open a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub path: std::path::PathBuf,
    pub is_default: bool,
}

/// The apps Launch Services offers for `path`, default first, then by name.
pub fn apps_for(path: &Path) -> Vec<App> {
    autoreleasepool(|_| {
        let Some(url) = file_url(path) else { return Vec::new() };
        let ws = NSWorkspace::sharedWorkspace();
        let default = ws.URLForApplicationToOpenURL(&url).and_then(|u| u.path()).map(|p| p.to_string());
        let fm = objc2_foundation::NSFileManager::defaultManager();
        let mut apps: Vec<App> = ws
            .URLsForApplicationsToOpenURL(&url)
            .iter()
            .filter_map(|u| u.path())
            .map(|p| {
                let path = p.to_string();
                let name = fm.displayNameAtPath(&p).to_string();
                let name = name.strip_suffix(".app").unwrap_or(&name).to_string();
                App { is_default: default.as_deref() == Some(path.as_str()), name, path: path.into() }
            })
            .collect();
        apps.sort_by(|a, b| {
            b.is_default.cmp(&a.is_default).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        // Several copies of one app (e.g. in /Applications and a backup volume): keep the first.
        let mut seen = std::collections::HashSet::new();
        apps.retain(|a| seen.insert(a.path.clone()));
        apps
    })
}

/// Opens `paths` with the app at `app` (Open With).
pub fn open_with(paths: &[std::path::PathBuf], app: &Path) -> bool {
    if handoffs_disabled() {
        return true;
    }
    autoreleasepool(|_| {
        let urls: Vec<_> = paths.iter().filter_map(|p| file_url(p)).collect();
        let Some(app) = file_url(app) else { return false };
        if urls.is_empty() {
            return false;
        }
        let array = objc2_foundation::NSArray::from_retained_slice(&urls);
        let config = objc2_app_kit::NSWorkspaceOpenConfiguration::configuration();
        NSWorkspace::sharedWorkspace()
            .openURLs_withApplicationAtURL_configuration_completionHandler(&array, &app, &config, None);
        true
    })
}

/// Makes `app` the default for files of `path`'s type (Change Default App).
pub fn set_default_app(path: &Path, app: &Path) -> bool {
    if handoffs_disabled() {
        return true;
    }
    autoreleasepool(|_| {
        let (Some(file), Some(app)) = (file_url(path), file_url(app)) else { return false };
        NSWorkspace::sharedWorkspace()
            .setDefaultApplicationAtURL_toOpenContentTypeOfFileAtURL_completionHandler(&app, &file, None);
        true
    })
}

/// Opens System Settings at Privacy & Security → Full Disk Access.
pub fn open_full_disk_access_settings() -> bool {
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
}

/// Opens a web page in the default browser. `https` only.
pub fn open_web_page(url: &str) -> bool {
    url.starts_with("https://") && open_url(url)
}

fn open_url(url: &str) -> bool {
    if handoffs_disabled() {
        return true;
    }
    autoreleasepool(|_| {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            return false;
        };
        NSWorkspace::sharedWorkspace().openURL(&url)
    })
}

/// The main display's maximum refresh rate in Hz (120 on ProMotion, 60 otherwise).
/// Must be called on the main thread; returns `None` elsewhere.
pub fn display_refresh_hz() -> Option<f64> {
    let mtm = objc2_foundation::MainThreadMarker::new()?;
    let screen = objc2_app_kit::NSScreen::mainScreen(mtm)?;
    Some(screen.maximumFramesPerSecond() as f64)
}

/// Replaces an item's Finder tags (`NSURLTagNamesKey`), so Finder and Spotlight see them.
pub fn set_tag_names(path: &Path, names: &[String]) -> Result<(), String> {
    autoreleasepool(|_| {
        let url = file_url(path).ok_or("this path isn't valid UTF-8")?;
        let strings: Vec<_> = names.iter().map(|n| NSString::from_str(n)).collect();
        let array = objc2_foundation::NSArray::from_retained_slice(&strings);
        // SAFETY: the tag names key takes an array of strings.
        unsafe { url.setResourceValue_forKey_error(Some(&array), objc2_foundation::NSURLTagNamesKey) }
            .map_err(|e| e.localizedDescription().to_string())
    })
}

/// Is the item stored in iCloud Drive (or another ubiquity container)?
pub fn is_ubiquitous(path: &Path) -> bool {
    autoreleasepool(|_| {
        file_url(path).is_some_and(|u| objc2_foundation::NSFileManager::defaultManager().isUbiquitousItemAtURL(&u))
    })
}

/// iCloud: download the item now (returns once the download has started).
pub fn start_downloading(path: &Path) -> Result<(), String> {
    autoreleasepool(|_| {
        let url = file_url(path).ok_or("this path isn't valid UTF-8")?;
        objc2_foundation::NSFileManager::defaultManager()
            .startDownloadingUbiquitousItemAtURL_error(&url)
            .map_err(|e| e.localizedDescription().to_string())
    })
}

/// iCloud: remove the local copy; the item stays in the cloud.
pub fn evict(path: &Path) -> Result<(), String> {
    autoreleasepool(|_| {
        let url = file_url(path).ok_or("this path isn't valid UTF-8")?;
        objc2_foundation::NSFileManager::defaultManager()
            .evictUbiquitousItemAtURL_error(&url)
            .map_err(|e| e.localizedDescription().to_string())
    })
}
