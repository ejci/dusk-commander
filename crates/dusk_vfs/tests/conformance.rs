//! The VFS conformance suite (SPEC §4.2). Every case is written against the `FileSystem`
//! traits only, sets up its own files through them, and runs in a fresh root folder, so a new
//! backend runs the same cases by adding one `root()` function and one line per case.
//!
//! Covered: listing, metadata, unusual names, cancellation mid-`read_dir` and mid-copy, error
//! mapping, every `WritableFs` primitive, and watching.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use dusk_vfs::{
    CancellationToken, CopyPolicy, CopyProgress, DeletePolicy, DirEntry, EntryKind, FileSystem, LocalFs,
    MetadataUpdate, VfsError, VfsPath, VfsUri, WatchEvent, WriteOptions,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

type Fs = Arc<dyn FileSystem>;

fn name(s: &str) -> VfsPath {
    VfsPath::from_bytes(s)
}

async fn list(fs: &Fs, uri: &VfsUri) -> Result<Vec<DirEntry>, VfsError> {
    let (tx, mut rx) = mpsc::channel(4);
    let (fs2, uri2) = (fs.clone(), uri.clone());
    let task = tokio::spawn(async move { fs2.read_dir(&uri2, tx, CancellationToken::new()).await });
    let mut all = Vec::new();
    while let Some(batch) = rx.recv().await {
        all.extend(batch);
    }
    task.await.unwrap()?;
    Ok(all)
}

async fn names(fs: &Fs, uri: &VfsUri) -> Vec<String> {
    let mut v: Vec<String> = list(fs, uri).await.unwrap().iter().map(|e| e.name.to_string_lossy().into()).collect();
    v.sort();
    v
}

async fn write(fs: &Fs, uri: &VfsUri, data: &[u8]) {
    let w = fs.as_writable().unwrap();
    let mut f = w.open_write(uri, WriteOptions::default(), CancellationToken::new()).await.unwrap();
    f.write_all(data).await.unwrap();
    f.shutdown().await.unwrap();
}

async fn read(fs: &Fs, uri: &VfsUri) -> Vec<u8> {
    let mut r = fs.open_read(uri, CancellationToken::new()).await.unwrap();
    let mut buf = Vec::new();
    r.read_to_end(&mut buf).await.unwrap();
    buf
}

fn never() -> CancellationToken {
    CancellationToken::new()
}

// ---- cases ------------------------------------------------------------------------------------

async fn listing_and_metadata(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    write(&fs, &root.join(&name("a.txt")), b"hello").await;
    write(&fs, &root.join(&name(".hidden")), b"").await;
    w.create_dir(&root.join(&name("sub")), false, never()).await.unwrap();
    if fs.capabilities(&root).symlinks {
        w.create_symlink(&root.join(&name("link")), &name("sub"), never()).await.unwrap();
        w.create_symlink(&root.join(&name("broken")), &name("missing"), never()).await.unwrap();
    }
    let entries = list(&fs, &root).await.unwrap();
    let get = |n: &str| entries.iter().find(|e| e.name.as_bytes() == n.as_bytes()).unwrap();
    assert_eq!(get("a.txt").meta.kind, EntryKind::File);
    assert_eq!(get("a.txt").meta.size, Some(5));
    assert!(get("a.txt").meta.modified.is_some());
    assert_eq!(get("sub").meta.kind, EntryKind::Dir);
    assert!(get(".hidden").meta.hidden);
    assert!(!get("a.txt").meta.hidden);
    if fs.capabilities(&root).symlinks {
        assert_eq!(entries.len(), 5);
        assert!(
            matches!(&get("link").meta.kind, EntryKind::Symlink { target, target_is_dir: Some(true) } if target.as_bytes() == b"sub")
        );
        assert!(get("link").meta.is_dir_like());
        assert!(matches!(get("broken").meta.kind, EntryKind::Symlink { target_is_dir: None, .. }));
    }
    let md = fs.metadata(&root.join(&name("a.txt")), never()).await.unwrap();
    assert_eq!(md.size, Some(5));
    let bytes = fs.read_range(&root.join(&name("a.txt")), 1..4, never()).await.unwrap();
    assert_eq!(&bytes[..], b"ell");
    assert_eq!(read(&fs, &root.join(&name("a.txt"))).await, b"hello");
}

/// Names that need byte-exact handling. Invalid UTF-8 is used where the backend accepts it;
/// APFS and HFS+ reject it, which must surface as an error, not a panic.
async fn unusual_names(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    let unusual = name("caf\u{e9}\u{301} \u{1F600} 'q\" $x.txt");
    write(&fs, &root.join(&unusual), b"1").await;
    let invalid = VfsPath::from_bytes(vec![b'b', 0xff, b'd']);
    let invalid_ok = w.open_write(&root.join(&invalid), WriteOptions::default(), never()).await.is_ok();
    let entries = list(&fs, &root).await.unwrap();
    assert_eq!(entries.len(), if invalid_ok { 2 } else { 1 });
    for e in &entries {
        // Whatever the volume did to normalize the name, the listed bytes must open the file.
        fs.metadata(&root.join(&e.name), never()).await.unwrap();
    }
    if invalid_ok {
        assert!(entries.iter().any(|e| e.name == invalid));
    }
}

async fn cancel_mid_listing(fs: Fs, root: VfsUri) {
    for i in 0..3000 {
        write(&fs, &root.join(&name(&format!("f{i}"))), b"").await;
    }
    let (tx, mut rx) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let (fs2, uri, c2) = (fs.clone(), root.clone(), cancel.clone());
    let task = tokio::spawn(async move { fs2.read_dir(&uri, tx, c2).await });
    let first = rx.recv().await.unwrap();
    assert!(!first.is_empty() && first.len() < 3000);
    cancel.cancel();
    drop(rx);
    assert!(matches!(task.await.unwrap(), Err(VfsError::Cancelled)));
}

async fn error_mapping(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    let missing = root.join(&name("missing"));
    assert!(matches!(fs.metadata(&missing, never()).await, Err(VfsError::NotFound)));
    assert!(matches!(list(&fs, &missing).await, Err(VfsError::NotFound)));
    let file = root.join(&name("f"));
    write(&fs, &file, b"x").await;
    let r = list(&fs, &file).await;
    assert!(matches!(r, Err(VfsError::NotADirectory)), "{r:?}");
    assert!(matches!(
        w.open_write(&file, WriteOptions { create_new: true }, never()).await,
        Err(VfsError::AlreadyExists)
    ));
    assert!(matches!(w.create_dir(&file, false, never()).await, Err(VfsError::AlreadyExists)));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(fs.metadata(&file, cancelled.clone()).await, Err(VfsError::Cancelled)));
    assert!(matches!(w.create_dir(&root.join(&name("d")), false, cancelled).await, Err(VfsError::Cancelled)));
}

async fn create_rename_remove(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    w.create_dir(&root.join(&name("a/b/c")), true, never()).await.unwrap();
    write(&fs, &root.join(&name("a/b/c/f.txt")), b"x").await;
    write(&fs, &root.join(&name("one")), b"1").await;
    write(&fs, &root.join(&name("two")), b"2").await;

    // Rename never replaces.
    assert!(matches!(
        w.rename(&root.join(&name("one")), &root.join(&name("two")), never()).await,
        Err(VfsError::AlreadyExists)
    ));
    assert_eq!(read(&fs, &root.join(&name("two"))).await, b"2");
    w.rename(&root.join(&name("one")), &root.join(&name("three")), never()).await.unwrap();
    assert_eq!(names(&fs, &root).await, ["a", "three", "two"]);
    // A case-only rename works on case-insensitive volumes too.
    w.rename(&root.join(&name("three")), &root.join(&name("Three")), never()).await.unwrap();
    assert_eq!(names(&fs, &root).await, ["Three", "a", "two"]);
    assert!(matches!(
        w.rename(&root.join(&name("nope")), &root.join(&name("x")), never()).await,
        Err(VfsError::NotFound)
    ));

    // Permanent delete is recursive.
    w.remove(&root.join(&name("a")), DeletePolicy::Permanent, never()).await.unwrap();
    assert_eq!(names(&fs, &root).await, ["Three", "two"]);
    assert!(matches!(
        w.remove(&root.join(&name("a")), DeletePolicy::Permanent, never()).await,
        Err(VfsError::NotFound)
    ));
}

async fn trash_records_location(fs: Fs, root: VfsUri) {
    if !fs.capabilities(&root).supports_trash {
        return;
    }
    let w = fs.as_writable().unwrap();
    let file = root.join(&name(&format!("duskc-conformance-{}.txt", std::process::id())));
    write(&fs, &file, b"trash me").await;
    let outcome = w.remove(&file, DeletePolicy::Trash, never()).await.unwrap();
    assert!(matches!(fs.metadata(&file, never()).await, Err(VfsError::NotFound)));
    let trashed = outcome.trashed_to.expect("the trashed location is recorded");
    assert_eq!(read(&fs, &trashed).await, b"trash me");
    // Leave the user's Trash as it was.
    w.remove(&trashed, DeletePolicy::Permanent, never()).await.unwrap();
}

async fn set_metadata(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    let file = root.join(&name("m"));
    write(&fs, &file, b"x").await;
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let posix = fs.capabilities(&root).posix_permissions;
    let update = MetadataUpdate { modified: Some(when), permissions: posix.then_some(0o640) };
    w.set_metadata(&file, &update, never()).await.unwrap();
    let md = fs.metadata(&file, never()).await.unwrap();
    let precision = fs.capabilities(&root).mtime_precision;
    let diff = md.modified.unwrap().duration_since(when).unwrap_or_else(|e| e.duration());
    assert!(diff <= precision, "mtime off by {diff:?}");
    if posix {
        assert_eq!(md.permissions.unwrap() & 0o777, 0o640);
    }
}

async fn copy_within(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    let src = root.join(&name("src.bin"));
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    write(&fs, &src, &data).await;
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    w.set_metadata(&src, &MetadataUpdate { modified: Some(when), permissions: None }, never()).await.unwrap();

    let dst = root.join(&name("dst.bin"));
    let progress = Arc::new(CopyProgress::default());
    match w.copy_within(&src, &dst, CopyPolicy::default(), progress.clone(), never()).await {
        Err(VfsError::Unsupported) => return, // the engine streams instead
        r => assert_eq!(r.unwrap().bytes, data.len() as u64),
    }
    assert_eq!(read(&fs, &dst).await, data);
    assert_eq!(progress.copied.load(std::sync::atomic::Ordering::Relaxed), data.len() as u64);
    let md = fs.metadata(&dst, never()).await.unwrap();
    assert_eq!(md.modified, Some(when), "modification time is preserved");
    // Never overwrites.
    assert!(matches!(
        w.copy_within(&src, &dst, CopyPolicy::default(), Arc::default(), never()).await,
        Err(VfsError::AlreadyExists)
    ));
    // Symlinks are copied as links unless asked to follow them.
    if fs.capabilities(&root).symlinks {
        let link = root.join(&name("link"));
        w.create_symlink(&link, &name("src.bin"), never()).await.unwrap();
        let copy = root.join(&name("link-copy"));
        w.copy_within(&link, &copy, CopyPolicy::default(), Arc::default(), never()).await.unwrap();
        assert!(matches!(fs.metadata(&copy, never()).await.unwrap().kind, EntryKind::Symlink { .. }));
        let followed = root.join(&name("link-followed"));
        w.copy_within(
            &link,
            &followed,
            CopyPolicy { follow_symlinks: true, ..Default::default() },
            Arc::default(),
            never(),
        )
        .await
        .unwrap();
        assert_eq!(fs.metadata(&followed, never()).await.unwrap().kind, EntryKind::File);
    }
}

/// Cancels a copy as soon as it has made progress: the call returns `Cancelled` and leaves
/// nothing at the destination. The source is sparse where the volume allows, so little is written.
async fn cancel_mid_copy(fs: Fs, root: VfsUri) {
    let w = fs.as_writable().unwrap();
    let src = root.join(&name("big.bin"));
    // SFTP runs make the file on the server first (see `mod sftp`).
    if matches!(fs.metadata(&src, never()).await, Err(VfsError::NotFound)) {
        // 512 MiB of zeros: written as one seek on sparse volumes.
        let mut f = w.open_write(&src, WriteOptions::default(), never()).await.unwrap();
        let chunk = vec![1u8; 1 << 20];
        f.write_all(&chunk).await.unwrap();
        f.shutdown().await.unwrap();
        let path = src.path().to_std_path().to_path_buf();
        tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new().write(true).open(path).unwrap().set_len(512 << 20)
        })
        .await
        .unwrap()
        .unwrap();
    }

    let dst = root.join(&name("big-copy.bin"));
    let progress = Arc::new(CopyProgress::default());
    let cancel = CancellationToken::new();
    let (p2, c2) = (progress.clone(), cancel.clone());
    tokio::spawn(async move {
        while p2.copied.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        c2.cancel();
    });
    match w.copy_within(&src, &dst, CopyPolicy { clone: false, ..Default::default() }, progress, cancel).await {
        Err(VfsError::Unsupported) => return,
        Err(VfsError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert!(matches!(fs.metadata(&dst, never()).await, Err(VfsError::NotFound)), "no partial file is left");
}

async fn watch_reports_children(fs: Fs, root: VfsUri) {
    let Some(watchable) = fs.as_watchable() else { return };
    let w = fs.as_writable().unwrap();
    w.create_dir(&root.join(&name("deep")), false, never()).await.unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    let cancel = CancellationToken::new();
    let (fs2, uri, c2) = (fs.clone(), root.clone(), cancel.clone());
    let task = tokio::spawn(async move { fs2.as_watchable().unwrap().watch(&uri, tx, c2).await });
    let _ = watchable;
    // FSEvents needs a moment before the stream is live, longer when the machine is busy
    // (the whole test suite runs in parallel): write again until the change is reported.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut seen = false;
    while !seen && tokio::time::Instant::now() < deadline {
        write(&fs, &root.join(&name("new.txt")), b"x").await;
        let Ok(Some(event)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await else { continue };
        match event {
            WatchEvent::Changed { names } if names.iter().any(|n| n.as_bytes() == b"new.txt") => {
                seen = true;
                break;
            }
            WatchEvent::Rescan => {
                seen = true;
                break;
            }
            _ => {}
        }
    }
    assert!(seen, "creating a file is reported");
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task).await.expect("watch stops when cancelled").unwrap().unwrap();
}

// ---- LocalFs ------------------------------------------------------------------------------------

mod local {
    use super::*;

    fn run<F: std::future::Future<Output = ()>>(case: impl FnOnce(Fs, VfsUri) -> F) {
        let dir = tempfile::tempdir().unwrap();
        let root = VfsUri::local(dir.path().canonicalize().unwrap());
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(case(Arc::new(LocalFs), root));
    }

    #[test]
    fn listing_and_metadata() {
        run(super::listing_and_metadata);
    }
    #[test]
    fn unusual_names() {
        run(super::unusual_names);
    }
    #[test]
    fn cancel_mid_listing() {
        run(super::cancel_mid_listing);
    }
    #[test]
    fn error_mapping() {
        run(super::error_mapping);
    }
    #[test]
    fn create_rename_remove() {
        run(super::create_rename_remove);
    }
    #[test]
    fn trash_records_location() {
        run(super::trash_records_location);
    }
    #[test]
    fn set_metadata() {
        run(super::set_metadata);
    }
    #[test]
    fn copy_within() {
        run(super::copy_within);
    }
    #[test]
    fn cancel_mid_copy() {
        run(super::cancel_mid_copy);
    }
    #[test]
    fn watch_reports_children() {
        run(super::watch_reports_children);
    }

    /// Specific to the local disk: protected folders map to a Full Disk Access hint, and an
    /// unreadable folder to `PermissionDenied`.
    #[test]
    fn permission_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let fs: Fs = Arc::new(LocalFs);
        let r = tokio::runtime::Runtime::new().unwrap().block_on(list(&fs, &VfsUri::local(locked.as_path())));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(r, Err(VfsError::PermissionDenied { .. })));
    }
}

// ---- SftpFs -------------------------------------------------------------------------------------

/// The same cases against a real OpenSSH server (see `support/sshd.rs`), through the system
/// `ssh`. Skipped with a note where `sshd` can't run.
#[path = "support/sshd.rs"]
mod sshd;

mod sftp {
    use super::*;

    fn run<F: std::future::Future<Output = ()>>(case: impl FnOnce(Fs, VfsUri) -> F) {
        run_with(|_, _| {}, case)
    }

    fn run_with<F: std::future::Future<Output = ()>>(
        prepare: impl FnOnce(&sshd::Sshd, &std::path::Path),
        case: impl FnOnce(Fs, VfsUri) -> F,
    ) {
        let Some(server) = sshd::Sshd::start() else {
            eprintln!("sshd unavailable; SFTP conformance skipped");
            return;
        };
        let root = server.root("case");
        prepare(&server, &root);
        let vfs = dusk_vfs::Vfs::with_ssh(server.dir.path().join("scratch"), 64 << 20, server.options.clone());
        let uri = VfsUri::sftp(server.host.clone(), root.as_path());
        let fs = vfs.backend(&uri);
        tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(case(fs, uri));
    }

    #[test]
    fn listing_and_metadata() {
        run(super::listing_and_metadata);
    }
    #[test]
    fn unusual_names() {
        run(super::unusual_names);
    }
    #[test]
    fn cancel_mid_listing() {
        run(super::cancel_mid_listing);
    }
    #[test]
    fn error_mapping() {
        run(super::error_mapping);
    }
    #[test]
    fn create_rename_remove() {
        run(super::create_rename_remove);
    }
    #[test]
    fn trash_records_location() {
        run(super::trash_records_location);
    }
    #[test]
    fn set_metadata() {
        run(super::set_metadata);
    }
    #[test]
    fn copy_within() {
        run(super::copy_within);
    }
    #[test]
    fn cancel_mid_copy() {
        run_with(|server, root| server.sparse(&root.join("big.bin"), 512 << 20), super::cancel_mid_copy);
    }
}
