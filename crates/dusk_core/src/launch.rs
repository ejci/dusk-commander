//! Handing things off to macOS (default apps, System Settings). Runs on the I/O runtime so
//! LaunchServices lookups never stall the UI.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dusk_vfs::{CancellationToken, FileSystem, VfsError, VfsUri};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::IoRuntime;

const QUARANTINE_XATTR: &str = "com.apple.quarantine";

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// Propagates `com.apple.quarantine` from the outermost local archive onto `dest` (as Archive
/// Utility does). With `tag_remote`, files from remote or container locations are tagged too:
/// only for files opened in their default app, never for files the user copies, so copied
/// scripts and tools from a server still run.
pub(crate) fn apply_quarantine(src: &VfsUri, dest: &Path, tag_remote: bool) {
    let raw: Option<Vec<u8>> = if let Some(container) = mac_path(src) {
        if src.is_local() {
            return;
        }
        read_quarantine_xattr(&container)
    } else if tag_remote && !matches!(src, VfsUri::Local { .. } | VfsUri::GitTree { .. }) {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Some(format!("0081;{secs:08x};Dusk Commander;").into_bytes())
    } else {
        None
    };
    let Some(bytes) = raw else { return };
    let (Some(p), Ok(attr)) = (c_path(dest), CString::new(QUARANTINE_XATTR)) else { return };
    // SAFETY: valid C strings and byte buffer.
    unsafe {
        libc::setxattr(p.as_ptr(), attr.as_ptr(), bytes.as_ptr().cast(), bytes.len(), 0, libc::XATTR_NOFOLLOW);
    }
}

fn read_quarantine_xattr(path: &Path) -> Option<Vec<u8>> {
    let (Some(p), Ok(attr)) = (c_path(path), CString::new(QUARANTINE_XATTR)) else { return None };
    let mut buf = [0u8; 1024];
    // SAFETY: valid C strings and stack buffer.
    let n = unsafe {
        libc::getxattr(p.as_ptr(), attr.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, libc::XATTR_NOFOLLOW)
    };
    (n > 0).then(|| buf[..n as usize].to_vec())
}

/// Removes stale staged files in `Caches/Opened` older than 24 hours. Blocking.
pub fn prune_opened_cache() {
    let dir = crate::dirs::cache_dir().join("Opened");
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let cutoff = SystemTime::now().checked_sub(Duration::from_secs(24 * 3600));
    for entry in rd.flatten() {
        let dominated =
            entry.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|t| cutoff.is_some_and(|c| t < c));
        if dominated {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Opens a file with its default app. Files inside archives are copied out to Dusk Commander's cache
/// folder first (`~/Library/Caches/Dusk Commander/Opened`), then opened from there.
pub fn open_with_default_app(fs: Arc<dyn FileSystem>, uri: &VfsUri) {
    if let Some(path) = uri.local_path() {
        let path = path.to_path_buf();
        IoRuntime::spawn_blocking(move || {
            if !dusk_macos::open_with_default_app(&path) {
                tracing::warn!(path = %path.display(), "no default app could open the file");
            }
        });
        return;
    }
    let uri = uri.clone();
    IoRuntime::spawn(async move {
        match copy_out(fs, &uri).await {
            Ok(path) => {
                let _ = IoRuntime::spawn_blocking(move || {
                    if !dusk_macos::open_with_default_app(&path) {
                        tracing::warn!(path = %path.display(), "no default app could open the file");
                    }
                })
                .await;
            }
            Err(e) => tracing::warn!(error = %e, uri = %uri, "could not copy the file out to open it"),
        }
    });
}

/// Copies one file to a fresh private folder under the cache folder and returns its path.
async fn copy_out(fs: Arc<dyn FileSystem>, uri: &VfsUri) -> Result<std::path::PathBuf, VfsError> {
    let name = uri.path().file_name().ok_or(VfsError::IsADirectory)?;
    let nb = name.as_bytes();
    if nb.is_empty() || nb == b"." || nb == b".." || nb.contains(&b'/') || nb.contains(&0) {
        return Err(VfsError::UnsafeArchive("invalid file name".into()));
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = crate::dirs::cache_dir().join("Opened").join(format!("{stamp:x}-{}", std::process::id()));
    let dir_c = dir.clone();
    IoRuntime::spawn_blocking(move || {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir_c).map_err(|e| VfsError::from_io(e, &dir_c))
    })
    .await
    .map_err(|e| VfsError::Other(Box::new(e)))??;
    let dest = dir.join(name.as_os_str());
    let mut reader = fs.open_read(uri, CancellationToken::new()).await?;
    let mut out = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&dest)
        .await
        .map_err(|e| VfsError::from_io(e, &dest))?;
    let mut buf = vec![0u8; 64 * 1024];
    let res: Result<(), VfsError> = async {
        loop {
            let n = reader.read(&mut buf).await.map_err(|e| VfsError::from_io(e, &dest))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await.map_err(|e| VfsError::from_io(e, &dest))?;
        }
        out.flush().await.map_err(|e| VfsError::from_io(e, &dest))
    }
    .await;
    drop(out);
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    let src_u = uri.clone();
    let dest_c = dest.clone();
    let _ = IoRuntime::spawn_blocking(move || apply_quarantine(&src_u, &dest_c, true)).await;
    Ok(dest)
}

pub fn open_full_disk_access_settings() {
    IoRuntime::spawn_blocking(|| {
        dusk_macos::open_full_disk_access_settings();
    });
}

/// Starts an outbound AppKit drag of `uris` from the window's `NSView`. Local files only:
/// returns `false` (and starts nothing) if any item is elsewhere, e.g. inside an archive.
/// Must run on the main thread inside a mouse-dragged event.
///
/// # Safety
/// `ns_view` must be the live `NSView` of the window that received the current mouse event.
pub unsafe fn start_file_drag(ns_view: *mut std::ffi::c_void, uris: &[VfsUri]) -> bool {
    let Some(paths) = uris.iter().map(|u| u.local_path().map(|p| p.to_path_buf())).collect::<Option<Vec<_>>>() else {
        return false;
    };
    unsafe { dusk_macos::drag::start_file_drag(ns_view, &paths) }
}

/// Opens a text file (or folder) with its default app; text files without one open in the
/// default text editor (`open -t`). Blocking: call from the I/O runtime.
pub fn open_text_file(path: &std::path::Path) {
    if dusk_macos::handoffs_disabled() || dusk_macos::open_with_default_app(path) {
        return;
    }
    let status = std::process::Command::new("/usr/bin/open").arg("-t").arg(path).status();
    if !matches!(status, Ok(s) if s.success()) {
        tracing::warn!(path = %path.display(), "could not open the file in a text editor");
    }
}

/// Installs the `duskc` command-line tool as a symlink in `/usr/local/bin` (SPEC §2.10, First
/// Launch). macOS asks for an administrator password. The executable path reaches the shell
/// only through AppleScript's `quoted form of`, never by string interpolation. Blocking.
pub fn install_command_line_tool(executable: &std::path::Path) -> Result<(), String> {
    if dusk_macos::handoffs_disabled() {
        return Err("Cancelled".into());
    }
    let script = [
        "on run argv",
        "do shell script \"/bin/mkdir -p /usr/local/bin && /bin/ln -sf \" & quoted form of (item 1 of argv) & \" /usr/local/bin/duskc\" with administrator privileges",
        "end run",
    ];
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    for line in script {
        cmd.arg("-e").arg(line);
    }
    let out = cmd.arg(executable).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let message = String::from_utf8_lossy(&out.stderr).trim().to_string();
        // -128: the user cancelled the password prompt.
        Err(if message.contains("-128") { "Cancelled".into() } else { message })
    }
}

/// Whether Dusk Commander can read folders protected by Full Disk Access. Blocking.
pub fn has_full_disk_access() -> bool {
    dusk_macos::has_full_disk_access()
}

// ---- M8: Reveal in Finder, Open With, Quick Look ------------------------------------------

pub use dusk_macos::App;

/// The Mac path for `uri`: itself on this Mac, the archive file for items inside an archive
/// on this Mac; `None` for remote locations.
pub fn mac_path(uri: &VfsUri) -> Option<std::path::PathBuf> {
    match uri {
        VfsUri::Archive { container, .. } => mac_path(container),
        _ => uri.local_path().map(|p| p.to_path_buf()),
    }
}

/// Selects the items in Finder. Items inside an archive reveal the archive.
pub fn reveal_in_finder(uris: &[VfsUri]) -> bool {
    let mut paths: Vec<std::path::PathBuf> = uris.iter().filter_map(mac_path).collect();
    paths.dedup();
    if paths.is_empty() {
        return false;
    }
    IoRuntime::spawn_blocking(move || dusk_macos::reveal_in_finder(&paths));
    true
}

/// The apps that can open `uri` (a file on this Mac, or one copied out of an archive or
/// server first), default first. Blocking: call on the I/O runtime.
pub async fn apps_for(fs: Arc<dyn FileSystem>, uri: &VfsUri) -> Result<(std::path::PathBuf, Vec<App>), VfsError> {
    let path = match uri.local_path() {
        Some(p) => p.to_path_buf(),
        None => copy_out(fs, uri).await?,
    };
    let probe = path.clone();
    let apps = IoRuntime::spawn_blocking(move || dusk_macos::apps_for(&probe))
        .await
        .map_err(|e| VfsError::Other(e.to_string().into()))?;
    Ok((path, apps))
}

/// Opens files (already on this Mac, see [`apps_for`]) with `app`.
pub fn open_with(paths: Vec<std::path::PathBuf>, app: std::path::PathBuf) {
    IoRuntime::spawn_blocking(move || {
        if !dusk_macos::open_with(&paths, &app) {
            tracing::warn!(app = %app.display(), "could not open the files with the app");
        }
    });
}

/// Makes `app` the default for files like `path` (a Launch Services setting).
pub fn set_default_app(path: std::path::PathBuf, app: std::path::PathBuf) {
    IoRuntime::spawn_blocking(move || {
        if !dusk_macos::set_default_app(&path, &app) {
            tracing::warn!(app = %app.display(), "could not change the default app");
        }
    });
}

/// Quick Look (main thread): shows the local `uris`, starting at `index`.
pub fn quick_look(uris: &[VfsUri], index: usize) -> bool {
    let paths: Vec<std::path::PathBuf> = uris.iter().filter_map(|u| u.local_path().map(|p| p.to_path_buf())).collect();
    dusk_macos::quicklook::show(&paths, index)
}

/// While Quick Look shows, follows the pane (main thread).
pub fn quick_look_follow(uris: &[VfsUri], index: usize) {
    let paths: Vec<std::path::PathBuf> = uris.iter().filter_map(|u| u.local_path().map(|p| p.to_path_buf())).collect();
    dusk_macos::quicklook::update(&paths, index);
}

pub fn quick_look_visible() -> bool {
    dusk_macos::quicklook::visible()
}

pub fn quick_look_close() {
    dusk_macos::quicklook::close();
}

fn local_paths(uris: &[VfsUri]) -> Vec<std::path::PathBuf> {
    uris.iter().filter_map(mac_path).collect()
}

/// What the Services menu acts on: the pane selection (main thread).
pub fn set_services_selection(uris: &[VfsUri]) {
    let paths = uris.iter().filter_map(|u| u.local_path().map(|p| p.to_path_buf())).collect();
    dusk_macos::services::set_selection(paths);
}

/// An SVG app icon as PNG for the Dock (CPU work: off the main thread).
pub fn render_app_icon(svg: &[u8], px: u32) -> Option<Vec<u8>> {
    dusk_macos::app_icon::render_png(svg, px)
}

/// Shows `png` as the Dock icon while the app runs (main thread).
pub fn set_dock_icon(png: &[u8]) -> bool {
    dusk_macos::app_icon::set_dock_icon(png)
}

/// Hooks the Services menu up once the menu bar exists (main thread).
pub fn install_services() {
    dusk_macos::services::install();
}

/// The Share picker for the items, at `at` in the key window (main thread).
pub fn share(uris: &[VfsUri], at: (f64, f64)) -> bool {
    let paths: Vec<std::path::PathBuf> = uris.iter().filter_map(|u| u.local_path().map(|p| p.to_path_buf())).collect();
    dusk_macos::services::share(&paths, at)
}

/// Asks Finder to open its Get Info window for each item (SPEC M8). The first time, macOS asks
/// whether Dusk Commander may control Finder. Paths go to `osascript` as arguments, never into the
/// script text.
pub async fn get_info(uris: Vec<VfsUri>) -> Result<(), String> {
    const SCRIPT: [&str; 9] = [
        "on run argv",
        "tell application \"Finder\"",
        "repeat with p in argv",
        "open information window of (POSIX file (contents of p) as alias)",
        "end repeat",
        "activate",
        "end tell",
        "end run",
        "",
    ];
    let mut paths = local_paths(&uris);
    paths.dedup();
    if paths.is_empty() {
        return Err("Get Info works on files on this Mac.".into());
    }
    if dusk_macos::handoffs_disabled() {
        return Ok(());
    }
    let mut cmd = tokio::process::Command::new("/usr/bin/osascript");
    for line in SCRIPT.iter().filter(|l| !l.is_empty()) {
        cmd.arg("-e").arg(line);
    }
    cmd.args(&paths).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "Finder didn't answer.".to_string())?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-1743") {
        Err("Allow Dusk Commander to control Finder in System Settings → Privacy & Security → Automation.".into())
    } else {
        Err(err.trim().rsplit(": ").next().unwrap_or("Finder couldn't show Get Info.").to_string())
    }
}

/// The copyright line of the About panel and the app bundle (`xtask/src/bundle.rs` repeats it).
pub const COPYRIGHT: &str = "Copyright © 2026 Miroslav Magda. Licensed under the Apache License 2.0.";

/// The standard macOS About panel. Main thread only.
pub fn show_about(version: &str) {
    if dusk_macos::handoffs_disabled() {
        return;
    }
    let name = if dusk_config::is_dev_build() { "Dusk Commander Dev" } else { "Dusk Commander" };
    dusk_macos::app_icon::show_about_panel(name, version, COPYRIGHT);
}

/// Opens an `https` page in the default browser (Report a Bug). Returns whether it opened.
pub fn open_web_page(url: &str) -> bool {
    dusk_macos::open_web_page(url)
}

/// Saves the window holding `ns_view` as a PNG (UI snapshot tests). Main thread only.
///
/// # Safety
/// `ns_view` must be a live `NSView` of this process.
pub unsafe fn capture_window_png(
    ns_view: *mut std::ffi::c_void,
    path: &std::path::Path,
    showcase: bool,
) -> Result<(), String> {
    // SAFETY: forwarded from the caller.
    unsafe { dusk_macos::capture::capture_window_png(ns_view, path, showcase) }.map(|_| ())
}

/// Keeps the window holding `ns_view` above others without taking the keyboard (UI
/// snapshot runs). Main thread only.
///
/// # Safety
/// `ns_view` must be a live `NSView` of this process.
pub unsafe fn float_window(ns_view: *mut std::ffi::c_void) {
    // SAFETY: forwarded from the caller.
    unsafe { dusk_macos::capture::float_window(ns_view) }
}
