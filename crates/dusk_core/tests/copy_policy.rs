//! M7 copy policy (SPEC §2.2): APFS clones, which metadata a copy keeps, atomic writes and
//! blake3-verified copies.

mod common;

use std::ops::Range;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use common::*;
use dusk_core::transfer::{TransferKind, TransferOptions, TransferRequest};
use dusk_vfs::{
    CancellationToken, CopyPolicy, DirBatchSender, EntryMeta, FileSystem, LocalFs, TAGS_XATTR, VfsCapabilities,
    VfsError, VfsUri,
};
use tokio::io::{AsyncRead, AsyncReadExt};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn xattr(path: &Path, name: &str) -> Option<String> {
    let out = Command::new("/usr/bin/xattr").args(["-p", name]).arg(path).output().unwrap();
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn has_acl(path: &Path) -> bool {
    let out = Command::new("/bin/ls").arg("-le").arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout).contains("deny delete")
}

/// A file with mode 0700, a plain extended attribute, Finder tags and an ACL entry.
fn rich_file(dir: &Path) -> std::path::PathBuf {
    let f = dir.join("rich.txt");
    std::fs::write(&f, b"rich content").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        Command::new("/usr/bin/xattr").args(["-w", "com.example.duskc", "hello"]).arg(&f).status().unwrap().success()
    );
    assert!(Command::new("/usr/bin/xattr").args(["-w", TAGS_XATTR, "Red"]).arg(&f).status().unwrap().success());
    assert!(Command::new("/bin/chmod").args(["+a", "everyone deny delete"]).arg(&f).status().unwrap().success());
    f
}

fn request(src: &Path, dest: &Path, fs: Arc<dyn FileSystem>, options: TransferOptions) -> TransferRequest {
    TransferRequest {
        kind: TransferKind::Copy,
        src_fs: fs.clone(),
        sources: vec![VfsUri::local(src)],
        dest_fs: fs,
        dest_dir: VfsUri::local(dest),
        follow_symlinks: false,
        options,
    }
}

fn copy(src: &Path, dest: &Path, fs: Arc<dyn FileSystem>, options: TransferOptions) -> Vec<String> {
    let summary =
        rt().block_on(run(request(src, dest, fs, options), answer(dusk_core::transfer::ConflictChoice::Skip)));
    summary.failed.into_iter().map(|f| f.error).collect()
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn keeps_everything_by_default_and_clones() {
    let dir = tempfile::tempdir().unwrap();
    let src = rich_file(dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    assert!(copy(&src, &out, local(), TransferOptions::default()).is_empty());
    let c = out.join("rich.txt");
    assert_eq!(std::fs::read(&c).unwrap(), b"rich content");
    assert_eq!(mode(&c), 0o700);
    assert_eq!(xattr(&c, "com.example.duskc").as_deref(), Some("hello"));
    assert_eq!(xattr(&c, TAGS_XATTR).as_deref(), Some("Red"));
    assert!(has_acl(&c));
    // A clone is a separate file: changing it leaves the source alone.
    std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&c, b"changed").unwrap();
    assert_eq!(std::fs::read(&src).unwrap(), b"rich content");
}

#[test]
fn metadata_can_be_left_behind_piece_by_piece() {
    let dir = tempfile::tempdir().unwrap();
    let src = rich_file(dir.path());

    // Nothing but the tags.
    let out = dir.path().join("bare");
    std::fs::create_dir(&out).unwrap();
    let copy_policy = CopyPolicy { permissions: false, xattrs: false, acls: false, ..Default::default() };
    assert!(copy(&src, &out, local(), TransferOptions { copy: copy_policy, ..Default::default() }).is_empty());
    let c = out.join("rich.txt");
    assert_eq!(std::fs::read(&c).unwrap(), b"rich content");
    assert_eq!(mode(&c), 0o644);
    assert_eq!(xattr(&c, "com.example.duskc"), None);
    assert_eq!(xattr(&c, TAGS_XATTR).as_deref(), Some("Red"));
    assert!(!has_acl(&c));

    // Attributes without the tags.
    let out = dir.path().join("untagged");
    std::fs::create_dir(&out).unwrap();
    let copy_policy = CopyPolicy { tags: false, ..Default::default() };
    assert!(copy(&src, &out, local(), TransferOptions { copy: copy_policy, ..Default::default() }).is_empty());
    let c = out.join("rich.txt");
    assert_eq!(mode(&c), 0o700);
    assert_eq!(xattr(&c, "com.example.duskc").as_deref(), Some("hello"));
    assert_eq!(xattr(&c, TAGS_XATTR), None);
    assert!(has_acl(&c));
}

#[test]
fn atomic_and_verified_copies_land_complete() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("data.bin");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let options = TransferOptions { atomic: true, verify: true, ..Default::default() };
    for (name, fs) in [("same", local()), ("streamed", stream_only())] {
        let out = dir.path().join(name);
        std::fs::create_dir(&out).unwrap();
        assert!(copy(&src, &out, fs, options).is_empty(), "{name}");
        assert_eq!(std::fs::read(out.join("data.bin")).unwrap(), data, "{name}");
        let names: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{name}: no temporary file is left: {names:?}");
    }
}

/// Serves the real bytes the first time a file is read, and one changed byte after that: the
/// verification read sees different content than the copy did.
struct Flaky {
    fs: LocalFs,
    reads: AtomicUsize,
}

#[async_trait::async_trait]
impl FileSystem for Flaky {
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities {
        self.fs.capabilities(uri)
    }
    async fn metadata(&self, uri: &VfsUri, c: CancellationToken) -> Result<EntryMeta, VfsError> {
        self.fs.metadata(uri, c).await
    }
    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, c: CancellationToken) -> Result<(), VfsError> {
        self.fs.read_dir(uri, tx, c).await
    }
    async fn open_read(
        &self,
        uri: &VfsUri,
        c: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        let mut data = Vec::new();
        self.fs.open_read(uri, c).await?.read_to_end(&mut data).await.unwrap();
        if self.reads.fetch_add(1, Ordering::SeqCst) > 0 {
            data[0] ^= 1;
        }
        Ok(Box::new(std::io::Cursor::new(data)))
    }
    async fn read_range(&self, uri: &VfsUri, r: Range<u64>, c: CancellationToken) -> Result<Bytes, VfsError> {
        self.fs.read_range(uri, r, c).await
    }
}

#[test]
fn verification_catches_a_bad_copy() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("data.bin");
    std::fs::write(&src, b"important bytes").unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut req = request(&src, &out, local(), TransferOptions { verify: true, atomic: true, ..Default::default() });
    req.src_fs = Arc::new(Flaky { fs: LocalFs, reads: AtomicUsize::new(0) });
    let summary = rt().block_on(run(req, answer(dusk_core::transfer::ConflictChoice::Skip)));
    assert_eq!(summary.failed.len(), 1);
    assert!(summary.failed[0].error.contains("verification failed"), "{}", summary.failed[0].error);
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "the bad copy is removed");
}
