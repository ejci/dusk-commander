//! iCloud Drive actions (SPEC M8): Download Now and Free Up Space. Browsing never downloads
//! (SPEC §2.3); these run only when asked. Local files only; blocking — call on the I/O runtime.

use std::path::{Path, PathBuf};

/// Items under `roots` to act on: the roots themselves and, inside folders, every file.
fn files_under(roots: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(p) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => {
                if let Ok(rd) = std::fs::read_dir(&p) {
                    stack.extend(rd.flatten().map(|e| e.path()));
                }
            }
            Ok(m) if m.is_file() => out.push(p),
            _ => {}
        }
    }
    out
}

/// What happened, for the toast.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub done: usize,
    pub not_in_icloud: usize,
    pub failed: Option<String>,
}

fn run(paths: &[PathBuf], act: impl Fn(&Path) -> Result<(), String>) -> Outcome {
    let mut outcome = Outcome::default();
    for file in files_under(paths, 100_000) {
        if !dusk_macos::is_ubiquitous(&file) {
            outcome.not_in_icloud += 1;
            continue;
        }
        match act(&file) {
            Ok(()) => outcome.done += 1,
            Err(e) => {
                outcome.failed.get_or_insert(e);
            }
        }
    }
    outcome
}

/// Starts downloading the items (and everything in selected folders) from iCloud.
pub fn download(paths: &[PathBuf]) -> Outcome {
    run(paths, dusk_macos::start_downloading)
}

/// Removes the local copies; the items stay in iCloud and download again when opened.
pub fn free_up_space(paths: &[PathBuf]) -> Outcome {
    run(paths, dusk_macos::evict)
}
