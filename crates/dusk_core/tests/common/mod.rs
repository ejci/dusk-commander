//! Test helpers shared by the transfer tests and the M2 cancel benchmark.
#![allow(dead_code)]

use std::ops::Range;
use std::sync::Arc;

use bytes::Bytes;
use dusk_core::transfer::{self, ConflictAnswer, ConflictChoice, Summary, TransferEvent, TransferRequest};
use dusk_vfs::{
    CancellationToken, CopyPolicy, CopyProgress, DeletePolicy, DirBatchSender, EntryMeta, FileSystem, LocalFs,
    MetadataUpdate, RemoveOutcome, TransferOutcome, VfsCapabilities, VfsError, VfsPath, VfsUri, WritableFs,
    WriteOptions,
};
use tokio::io::{AsyncRead, AsyncWrite};

/// The local disk seen as a different file system with no `copy_within`: forces the engine
/// down the streaming path, as between local and SFTP.
pub struct StreamOnly(pub LocalFs);

#[async_trait::async_trait]
impl FileSystem for StreamOnly {
    fn capabilities(&self, uri: &VfsUri) -> VfsCapabilities {
        self.0.capabilities(uri)
    }
    async fn metadata(&self, uri: &VfsUri, c: CancellationToken) -> Result<EntryMeta, VfsError> {
        self.0.metadata(uri, c).await
    }
    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, c: CancellationToken) -> Result<(), VfsError> {
        self.0.read_dir(uri, tx, c).await
    }
    async fn open_read(
        &self,
        uri: &VfsUri,
        c: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        self.0.open_read(uri, c).await
    }
    async fn read_range(&self, uri: &VfsUri, r: Range<u64>, c: CancellationToken) -> Result<Bytes, VfsError> {
        self.0.read_range(uri, r, c).await
    }
    fn as_writable(&self) -> Option<&dyn WritableFs> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl WritableFs for StreamOnly {
    async fn open_write(
        &self,
        uri: &VfsUri,
        o: WriteOptions,
        c: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError> {
        self.0.open_write(uri, o, c).await
    }
    async fn create_dir(&self, uri: &VfsUri, r: bool, c: CancellationToken) -> Result<(), VfsError> {
        self.0.create_dir(uri, r, c).await
    }
    async fn create_symlink(&self, uri: &VfsUri, t: &VfsPath, c: CancellationToken) -> Result<(), VfsError> {
        self.0.create_symlink(uri, t, c).await
    }
    async fn rename(&self, f: &VfsUri, t: &VfsUri, c: CancellationToken) -> Result<(), VfsError> {
        self.0.rename(f, t, c).await
    }
    async fn remove(&self, uri: &VfsUri, p: DeletePolicy, c: CancellationToken) -> Result<RemoveOutcome, VfsError> {
        self.0.remove(uri, p, c).await
    }
    async fn set_metadata(&self, uri: &VfsUri, m: &MetadataUpdate, c: CancellationToken) -> Result<(), VfsError> {
        self.0.set_metadata(uri, m, c).await
    }
    async fn copy_within(
        &self,
        _: &VfsUri,
        _: &VfsUri,
        _: CopyPolicy,
        _: Arc<CopyProgress>,
        _: CancellationToken,
    ) -> Result<TransferOutcome, VfsError> {
        Err(VfsError::Unsupported)
    }
}

pub fn local() -> Arc<dyn FileSystem> {
    Arc::new(LocalFs)
}

pub fn stream_only() -> Arc<dyn FileSystem> {
    Arc::new(StreamOnly(LocalFs))
}

/// Runs a transfer to the end, answering every conflict with `answer`.
pub async fn run(req: TransferRequest, answer: impl Fn() -> ConflictAnswer) -> Summary {
    let (_handle, mut rx) = transfer::start(req);
    while let Some(event) = rx.recv().await {
        match event {
            TransferEvent::Conflict(c) => {
                let _ = c.reply.send(answer());
            }
            TransferEvent::Finished(summary) => return summary,
            _ => {}
        }
    }
    panic!("the transfer ended without a Finished event");
}

pub fn answer(choice: ConflictChoice) -> impl Fn() -> ConflictAnswer {
    move || ConflictAnswer { choice, apply_to_all: false }
}
