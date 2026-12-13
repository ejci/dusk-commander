//! `WritableFs` for the local disk (SPEC §2.2, §2.3).

use std::ffi::{CString, OsStr};

use crate::fs::TAGS_XATTR;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use tokio::io::AsyncWrite;
use tokio_util::sync::CancellationToken;

use crate::local::{Volume, local_path, run_blocking};
use crate::{
    CopyPolicy, CopyProgress, DeletePolicy, LocalFs, MetadataUpdate, RemoveOutcome, TransferOutcome, VfsError, VfsPath,
    VfsUri, WritableFs, WriteOptions,
};

fn c_path(path: &Path) -> Result<CString, VfsError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|e| VfsError::Other(Box::new(e)))
}

fn check(cancel: &CancellationToken) -> Result<(), VfsError> {
    if cancel.is_cancelled() { Err(VfsError::Cancelled) } else { Ok(()) }
}

#[async_trait::async_trait]
impl WritableFs for LocalFs {
    async fn open_write(
        &self,
        uri: &VfsUri,
        opts: WriteOptions,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?;
        let mut o = tokio::fs::OpenOptions::new();
        o.write(true);
        if opts.create_new {
            o.create_new(true);
        } else {
            o.create(true).truncate(true);
        }
        let file = o.open(path).await.map_err(|e| VfsError::from_io(e, path))?;
        Ok(Box::new(file))
    }

    async fn create_dir(&self, uri: &VfsUri, recursive: bool, cancel: CancellationToken) -> Result<(), VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?;
        let r = if recursive { tokio::fs::create_dir_all(path).await } else { tokio::fs::create_dir(path).await };
        r.map_err(|e| VfsError::from_io(e, path))
    }

    async fn create_symlink(&self, uri: &VfsUri, target: &VfsPath, cancel: CancellationToken) -> Result<(), VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?.to_path_buf();
        let target = PathBuf::from(OsStr::from_bytes(target.as_bytes()));
        run_blocking(move || std::os::unix::fs::symlink(&target, &path).map_err(|e| VfsError::from_io(e, &path))).await
    }

    async fn rename(&self, from: &VfsUri, to: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        check(&cancel)?;
        let (from, to) = (local_path(from)?.to_path_buf(), local_path(to)?.to_path_buf());
        run_blocking(move || rename_exclusive(&from, &to)).await
    }

    async fn remove(
        &self,
        uri: &VfsUri,
        policy: DeletePolicy,
        cancel: CancellationToken,
    ) -> Result<RemoveOutcome, VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?.to_path_buf();
        match policy {
            DeletePolicy::Trash => {
                if Volume::of(&path).is_network() {
                    return Err(VfsError::Unsupported);
                }
                run_blocking(move || {
                    fs::symlink_metadata(&path).map_err(|e| VfsError::from_io(e, &path))?;
                    let trashed = dusk_macos::trash_item(&path).map_err(|e| VfsError::Other(e.into()))?;
                    Ok(RemoveOutcome { trashed_to: trashed.map(VfsUri::local) })
                })
                .await
            }
            DeletePolicy::Permanent => {
                run_blocking(move || remove_all(&path, &cancel).map(|_| RemoveOutcome::default())).await
            }
        }
    }

    async fn remove_empty_dir(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?.to_path_buf();
        run_blocking(move || fs::remove_dir(&path).map_err(|e| VfsError::from_io(e, &path))).await
    }

    async fn set_metadata(
        &self,
        uri: &VfsUri,
        meta: &MetadataUpdate,
        cancel: CancellationToken,
    ) -> Result<(), VfsError> {
        check(&cancel)?;
        let path = local_path(uri)?.to_path_buf();
        let meta = meta.clone();
        run_blocking(move || {
            let io = |e| VfsError::from_io(e, &path);
            let is_link = fs::symlink_metadata(&path).map_err(io)?.file_type().is_symlink();
            if let (Some(mode), false) = (meta.permissions, is_link) {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o7777)).map_err(io)?;
            }
            if let Some(modified) = meta.modified {
                let d = modified.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
                let times = [
                    libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT },
                    libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long },
                ];
                let c = c_path(&path)?;
                // SAFETY: `c` is a valid path and `times` holds two valid timespecs.
                let r =
                    unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
                if r != 0 {
                    return Err(io(io::Error::last_os_error()));
                }
            }
            Ok(())
        })
        .await
    }

    async fn copy_within(
        &self,
        from: &VfsUri,
        to: &VfsUri,
        policy: CopyPolicy,
        progress: Arc<CopyProgress>,
        cancel: CancellationToken,
    ) -> Result<TransferOutcome, VfsError> {
        check(&cancel)?;
        let (from, to) = (local_path(from)?.to_path_buf(), local_path(to)?.to_path_buf());
        run_blocking(move || copyfile(&from, &to, policy, &progress, &cancel)).await
    }
}

/// `renamex_np(RENAME_EXCL)`: never replaces an existing item. A case-only rename of the same
/// item on a case-insensitive volume is allowed.
fn rename_exclusive(from: &Path, to: &Path) -> Result<(), VfsError> {
    let (cf, ct) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are valid NUL-terminated paths.
    if unsafe { libc::renamex_np(cf.as_ptr(), ct.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EXDEV) => Err(VfsError::Unsupported),
        Some(libc::EEXIST) if same_item(from, to) => fs::rename(from, to).map_err(|e| VfsError::from_io(e, from)),
        // Volumes without RENAME_EXCL (some FAT and network file systems): check, then rename.
        Some(libc::ENOTSUP) | Some(libc::EINVAL) => {
            if fs::symlink_metadata(to).is_ok() && !same_item(from, to) {
                return Err(VfsError::AlreadyExists);
            }
            fs::rename(from, to).map_err(|e| match e.raw_os_error() {
                Some(libc::EXDEV) => VfsError::Unsupported,
                _ => VfsError::from_io(e, from),
            })
        }
        _ => Err(VfsError::from_io(err, from)),
    }
}

fn same_item(a: &Path, b: &Path) -> bool {
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Removes a file, a symlink (not its target), or a folder tree iteratively (avoiding stack
/// overflow on deeply nested directories), checking `cancel` between items.
fn remove_all(path: &Path, cancel: &CancellationToken) -> Result<(), VfsError> {
    let mut stack: Vec<(PathBuf, bool)> = vec![(path.to_path_buf(), false)];
    while let Some((cur, visited)) = stack.pop() {
        check(cancel)?;
        let io = |e| VfsError::from_io(e, &cur);
        if visited {
            fs::remove_dir(&cur).map_err(io)?;
            continue;
        }
        let md = fs::symlink_metadata(&cur).map_err(io)?;
        if md.is_dir() {
            stack.push((cur.clone(), true));
            for entry in fs::read_dir(&cur).map_err(io)? {
                stack.push((entry.map_err(io)?.path(), false));
            }
        } else {
            fs::remove_file(&cur).map_err(io)?;
        }
    }
    Ok(())
}

struct CopyCtx<'a> {
    progress: &'a CopyProgress,
    cancel: &'a CancellationToken,
    reported: u64,
}

extern "C" fn copy_status(
    what: libc::c_int,
    stage: libc::c_int,
    state: libc::copyfile_state_t,
    _src: *const libc::c_char,
    _dst: *const libc::c_char,
    ctx: *mut libc::c_void,
) -> libc::c_int {
    // SAFETY: `ctx` is the `CopyCtx` passed to `copyfile` below, alive for the whole call.
    let ctx = unsafe { &mut *(ctx as *mut CopyCtx) };
    if what == libc::COPYFILE_COPY_DATA && stage == libc::COPYFILE_PROGRESS {
        let mut copied: libc::off_t = 0;
        // SAFETY: `state` is the live copyfile state; `copied` is a valid out-pointer.
        unsafe {
            libc::copyfile_state_get(
                state,
                libc::COPYFILE_STATE_COPIED as u32,
                (&mut copied as *mut libc::off_t).cast(),
            )
        };
        let copied = copied.max(0) as u64;
        ctx.progress.copied.fetch_add(copied.saturating_sub(ctx.reported), Ordering::Relaxed);
        ctx.reported = copied;
    }
    while ctx.progress.paused.load(Ordering::Relaxed) && !ctx.cancel.is_cancelled() {
        std::thread::sleep(Duration::from_millis(20));
    }
    if ctx.cancel.is_cancelled() { libc::COPYFILE_QUIT } else { libc::COPYFILE_CONTINUE }
}

/// One file or symlink with `copyfile(3)`: data plus the metadata `policy` keeps. On APFS,
/// with every kind of metadata kept and `policy.clone` on, the file is cloned (copy-on-write)
/// instead; `copyfile` falls back to a real copy where cloning isn't possible.
fn copyfile(
    from: &Path,
    to: &Path,
    policy: CopyPolicy,
    progress: &CopyProgress,
    cancel: &CancellationToken,
) -> Result<TransferOutcome, VfsError> {
    let md = if policy.follow_symlinks { fs::metadata(from) } else { fs::symlink_metadata(from) }
        .map_err(|e| VfsError::from_io(e, from))?;
    if md.is_dir() {
        return Err(VfsError::IsADirectory);
    }
    // A clone never follows the source link, so follow it here.
    let source = if policy.follow_symlinks && md.is_file() {
        fs::canonicalize(from).map_err(|e| VfsError::from_io(e, from))?
    } else {
        from.to_path_buf()
    };
    let (cf, ct) = (c_path(&source)?, c_path(to)?);
    let mut flags = libc::COPYFILE_DATA | libc::COPYFILE_STAT | libc::COPYFILE_EXCL;
    if policy.xattrs {
        flags |= libc::COPYFILE_XATTR;
    }
    if policy.acls {
        flags |= libc::COPYFILE_ACL;
    }
    if !policy.follow_symlinks {
        flags |= libc::COPYFILE_NOFOLLOW;
    }
    if policy.clone && policy.keeps_all() && md.is_file() {
        flags |= libc::COPYFILE_CLONE;
    }
    let mut ctx = CopyCtx { progress, cancel, reported: 0 };
    // SAFETY: the state is freed below; the callback and its context outlive the `copyfile` call.
    let result = unsafe {
        let state = libc::copyfile_state_alloc();
        let cb: extern "C" fn(_, _, _, _, _, _) -> _ = copy_status;
        libc::copyfile_state_set(state, libc::COPYFILE_STATE_STATUS_CB as u32, cb as *const libc::c_void);
        libc::copyfile_state_set(
            state,
            libc::COPYFILE_STATE_STATUS_CTX as u32,
            (&mut ctx as *mut CopyCtx).cast::<libc::c_void>(),
        );
        let r = libc::copyfile(cf.as_ptr(), ct.as_ptr(), state, flags);
        let err = io::Error::last_os_error();
        libc::copyfile_state_free(state);
        if r == 0 { Ok(()) } else { Err(err) }
    };
    match result {
        Ok(()) => {
            if let Err(e) = apply_policy(&source, to, &md, policy) {
                let _ = fs::remove_file(to);
                return Err(VfsError::from_io(e, to));
            }
            let size = if md.is_file() { md.len() } else { 0 };
            progress.copied.fetch_add(size.saturating_sub(ctx.reported), Ordering::Relaxed);
            Ok(TransferOutcome { bytes: size })
        }
        Err(e) => {
            // EXCL means `to` did not exist before this call, so anything there now is ours.
            if e.raw_os_error() != Some(libc::EEXIST) {
                let _ = fs::remove_file(to);
            }
            if cancel.is_cancelled() { Err(VfsError::Cancelled) } else { Err(VfsError::from_io(e, from)) }
        }
    }
}

/// The parts of the metadata policy `copyfile` flags can't express: default permissions, and
/// Finder tags kept or dropped independently of the other extended attributes.
fn apply_policy(from: &Path, to: &Path, md: &fs::Metadata, policy: CopyPolicy) -> io::Result<()> {
    if md.is_symlink() {
        return Ok(());
    }
    if !policy.permissions {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o644))?;
    }
    match (policy.xattrs, policy.tags) {
        (true, false) => match xattr_remove(to, TAGS_XATTR) {
            Err(e) if e.raw_os_error() == Some(libc::ENOATTR) => {}
            r => r?,
        },
        (false, true) => {
            if let Some(value) = xattr_get(from, TAGS_XATTR)? {
                xattr_set(to, TAGS_XATTR, &value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn xattr_get(path: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let (p, n) = (c_path(path).map_err(io::Error::other)?, CString::new(name).map_err(io::Error::other)?);
    // SAFETY: valid C strings; a null buffer asks for the size.
    let len = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW) };
    if len < 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ENOATTR) { Ok(None) } else { Err(e) };
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: `buf` has `len` bytes.
    let got =
        unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, libc::XATTR_NOFOLLOW) };
    if got < 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(got as usize);
    Ok(Some(buf))
}

fn xattr_set(path: &Path, name: &str, value: &[u8]) -> io::Result<()> {
    let (p, n) = (c_path(path).map_err(io::Error::other)?, CString::new(name).map_err(io::Error::other)?);
    // SAFETY: valid C strings and buffer.
    let r =
        unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), value.as_ptr().cast(), value.len(), 0, libc::XATTR_NOFOLLOW) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn xattr_remove(path: &Path, name: &str) -> io::Result<()> {
    let (p, n) = (c_path(path).map_err(io::Error::other)?, CString::new(name).map_err(io::Error::other)?);
    // SAFETY: valid C strings.
    let r = unsafe { libc::removexattr(p.as_ptr(), n.as_ptr(), libc::XATTR_NOFOLLOW) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
