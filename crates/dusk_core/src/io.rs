use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

/// The dedicated multi-threaded tokio runtime for all I/O (SPEC §4.3).
/// GPUI's foreground thread never blocks: work is spawned here and results come back
/// through runtime-agnostic channels.
pub struct IoRuntime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

impl IoRuntime {
    /// Starts the runtime. Called once at launch; later calls are no-ops.
    pub fn init() {
        Self::runtime();
    }

    fn runtime() -> &'static Runtime {
        RUNTIME.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .thread_name("duskc-io")
                .enable_all()
                .build()
                .expect("failed to start the I/O runtime")
        })
    }

    pub fn handle() -> &'static Handle {
        Self::runtime().handle()
    }

    pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        Self::runtime().spawn(future)
    }

    /// CPU-heavy work (sorting, hashing, tokenizing).
    pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        Self::runtime().spawn_blocking(f)
    }
}
