//! M6 exit: a transfer to or from an SFTP server survives the connection dropping mid-file
//! (SPEC §2.3, §5). The local side of each transfer is wrapped so that, once 2 MiB of the
//! file have passed through it, every server-side session is killed. The engine reports
//! the retry, reconnects, and the file arrives complete.

#[path = "../../dusk_vfs/tests/support/sshd.rs"]
mod sshd;

use std::ops::Range;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use bytes::Bytes;
use dusk_core::IoRuntime;
use dusk_core::transfer::{self, TransferEvent, TransferKind, TransferRequest};
use dusk_vfs::{
    CancellationToken, CopyPolicy, CopyProgress, DeletePolicy, DirBatchSender, EntryMeta, FileSystem, LocalFs,
    MetadataUpdate, RemoveOutcome, TransferOutcome, VfsCapabilities, VfsError, VfsPath, VfsUri, WritableFs,
    WriteOptions,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const SIZE: usize = 8 << 20;
const DROP_AT: usize = 2 << 20;

fn data() -> Vec<u8> {
    (0..SIZE as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

type Trigger = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// A stream that runs `trigger` once after `DROP_AT` bytes went through it.
struct Tripwire<S> {
    inner: S,
    seen: usize,
    trigger: Trigger,
}

impl<S> Tripwire<S> {
    fn count(&mut self, n: usize) {
        self.seen += n;
        if self.seen >= DROP_AT
            && let Some(f) = self.trigger.lock().unwrap().take()
        {
            f();
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Tripwire<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        self.count(n);
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Tripwire<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = r {
            self.count(n);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The local disk, with a tripwire on every file read or written.
struct Wired {
    fs: LocalFs,
    trigger: Trigger,
}

#[async_trait::async_trait]
impl FileSystem for Wired {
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
        let inner = self.fs.open_read(uri, c).await?;
        Ok(Box::new(Tripwire { inner, seen: 0, trigger: self.trigger.clone() }))
    }
    async fn read_range(&self, uri: &VfsUri, r: Range<u64>, c: CancellationToken) -> Result<Bytes, VfsError> {
        self.fs.read_range(uri, r, c).await
    }
    fn as_writable(&self) -> Option<&dyn WritableFs> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl WritableFs for Wired {
    async fn open_write(
        &self,
        uri: &VfsUri,
        o: WriteOptions,
        c: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError> {
        let inner = self.fs.open_write(uri, o, c).await?;
        Ok(Box::new(Tripwire { inner, seen: 0, trigger: self.trigger.clone() }))
    }
    async fn create_dir(&self, uri: &VfsUri, r: bool, c: CancellationToken) -> Result<(), VfsError> {
        self.fs.create_dir(uri, r, c).await
    }
    async fn create_symlink(&self, uri: &VfsUri, t: &VfsPath, c: CancellationToken) -> Result<(), VfsError> {
        self.fs.create_symlink(uri, t, c).await
    }
    async fn rename(&self, a: &VfsUri, b: &VfsUri, c: CancellationToken) -> Result<(), VfsError> {
        self.fs.rename(a, b, c).await
    }
    async fn remove(&self, uri: &VfsUri, p: DeletePolicy, c: CancellationToken) -> Result<RemoveOutcome, VfsError> {
        self.fs.remove(uri, p, c).await
    }
    async fn set_metadata(&self, uri: &VfsUri, m: &MetadataUpdate, c: CancellationToken) -> Result<(), VfsError> {
        self.fs.set_metadata(uri, m, c).await
    }
    async fn copy_within(
        &self,
        a: &VfsUri,
        b: &VfsUri,
        p: CopyPolicy,
        g: Arc<CopyProgress>,
        c: CancellationToken,
    ) -> Result<TransferOutcome, VfsError> {
        self.fs.copy_within(a, b, p, g, c).await
    }
}

/// Runs one transfer to the end. Returns whether the engine reported a retry and the errors.
async fn run(req: TransferRequest) -> (bool, Vec<String>) {
    let (_handle, mut rx) = transfer::start(req);
    let mut saw_retry = false;
    while let Some(event) = rx.recv().await {
        match event {
            TransferEvent::Progress(p) => saw_retry |= p.retrying.is_some(),
            TransferEvent::Conflict(_) => panic!("no conflicts expected"),
            TransferEvent::Failed(_) => {}
            TransferEvent::Finished(s) => return (saw_retry, s.failed.into_iter().map(|f| f.error).collect()),
        }
    }
    panic!("the transfer ended without a summary");
}

#[test]
fn upload_and_download_survive_a_dropped_connection() {
    IoRuntime::init();
    let Some(server) = sshd::Sshd::start() else {
        eprintln!("sshd unavailable; skipped");
        return;
    };
    let local_dir = tempfile::tempdir().unwrap();
    let src = local_dir.path().join("payload.bin");
    let payload = data();
    std::fs::write(&src, &payload).unwrap();
    let remote_root = server.root("transfer");
    let vfs = dusk_vfs::Vfs::with_ssh(server.dir.path().join("scratch"), 64 << 20, server.options.clone());
    let remote_dir = VfsUri::sftp(server.host.clone(), remote_root.as_path());
    let remote: Arc<dyn FileSystem> = vfs.backend(&remote_dir);
    let arm = || -> (Arc<dyn FileSystem>, Trigger) {
        let trigger: Trigger = Arc::new(Mutex::new(Some(Box::new(server.dropper()))));
        (Arc::new(Wired { fs: LocalFs::new(), trigger: trigger.clone() }), trigger)
    };

    IoRuntime::handle().block_on(async {
        // Upload: local → SFTP; the connection drops after 2 MiB are read.
        let (local, trigger) = arm();
        let up = TransferRequest {
            kind: TransferKind::Copy,
            src_fs: local,
            sources: vec![VfsUri::local(src.as_path())],
            dest_fs: remote.clone(),
            dest_dir: remote_dir.clone(),
            follow_symlinks: false,
            options: Default::default(),
        };
        let (retried, failed) = run(up).await;
        assert!(trigger.lock().unwrap().is_none(), "the connection was dropped mid-file");
        assert!(failed.is_empty(), "{failed:?}");
        assert!(retried, "the drop was reported as a retry");
        assert!(server.read(&remote_root.join("payload.bin")) == payload, "upload is complete");

        // Download: SFTP → local; the connection drops after 2 MiB are written.
        let back = local_dir.path().join("back");
        std::fs::create_dir(&back).unwrap();
        let (local, trigger) = arm();
        let down = TransferRequest {
            kind: TransferKind::Copy,
            src_fs: remote.clone(),
            sources: vec![remote_dir.join(&VfsPath::from_bytes("payload.bin"))],
            dest_fs: local,
            dest_dir: VfsUri::local(back.as_path()),
            follow_symlinks: false,
            options: Default::default(),
        };
        let (retried, failed) = run(down).await;
        assert!(trigger.lock().unwrap().is_none(), "the connection was dropped mid-file");
        assert!(failed.is_empty(), "{failed:?}");
        assert!(retried, "the drop was reported as a retry");
        assert_eq!(std::fs::read(back.join("payload.bin")).unwrap(), payload, "download is complete");
    });
}
