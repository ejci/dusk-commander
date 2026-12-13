//! Read-only Git for Dusk Commander (SPEC §2.4, M10).
//!
//! Everything here only reads: status is computed in memory (`.git/index` is never refreshed
//! or rewritten), and nothing creates objects, refs, stashes or config, or touches the
//! network. All functions block: call them on `IoRuntime::spawn_blocking`.

pub mod app;
pub mod diff;
pub mod log;
pub mod refs;
pub mod status;
pub mod tree_fs;

pub use diff::{Change, Content, Group, Versions, versions};
pub use log::{Commit, CommitDetail, FileChange, commit_detail, last_change, log};
pub use status::{FileStatus, Head, Kind, Mark, Options, Repo, RepoStatus, discover, scan, scan_shared};
