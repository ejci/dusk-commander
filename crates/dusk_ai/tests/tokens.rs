//! Token Counter guards (SPEC §2.6): ignore files, `.git`, binaries and the size caps.

use std::sync::Arc;
use std::time::Duration;

use dusk_ai::{Target, TokenEstimate, TokenLimits, count_tokens, estimate};
use dusk_vfs::{CancellationToken, LocalFs, VfsUri};

fn run(targets: Vec<Target>, limits: TokenLimits) -> TokenEstimate {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut rx = estimate(Arc::new(LocalFs), targets, limits, CancellationToken::new());
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if rx.borrow().complete {
                    return rx.borrow().clone();
                }
                rx.changed().await.expect("the estimate finishes");
            }
        })
        .await
        .unwrap()
    })
}

fn dir_target(p: &std::path::Path) -> Vec<Target> {
    vec![Target { uri: VfsUri::local(p), is_dir: true }]
}

#[test]
fn counts_with_o200k() {
    assert_eq!(count_tokens("hello world"), 2);
    assert_eq!(count_tokens(""), 0);
}

#[test]
fn folders_skip_ignored_git_and_binary_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(root.join("ignored.txt"), "never counted").unwrap();
    std::fs::write(root.join("main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
    std::fs::write(root.join("logo.png"), b"\x89PNG\r\n\x1a\nxxxx").unwrap();
    std::fs::write(root.join("data.bin"), b"ab\0cd").unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let est = run(dir_target(&root), TokenLimits::default());
    assert!(est.complete);
    // main.rs and .gitignore (hidden files count; only ignore rules and .git are skipped).
    assert_eq!(est.files, 2, "{est:?}");
    assert_eq!(est.binary, 2, "{est:?}");
    let expected = count_tokens("fn main() { println!(\"hi\"); }\n") + count_tokens("ignored.txt\n");
    assert_eq!(est.tokens, expected as u64);
    assert_eq!(est.from_size, 0);
}

#[test]
fn a_selected_file_counts_even_if_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join(".gitignore"), "notes.txt\n").unwrap();
    std::fs::write(root.join("notes.txt"), "hello world").unwrap();
    let est = run(vec![Target { uri: VfsUri::local(root.join("notes.txt")), is_dir: false }], TokenLimits::default());
    assert_eq!((est.files, est.tokens), (1, 2));
}

#[test]
fn files_past_the_caps_are_estimated_from_size() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("big.txt"), "word ".repeat(100)).unwrap(); // 500 bytes, over the file cap
    std::fs::write(root.join("small.txt"), "hello world").unwrap();
    let limits = TokenLimits { file_cap: 200, total_cap: 1 << 20 };
    let est = run(dir_target(&root), limits);
    assert_eq!(est.files, 2);
    assert_eq!(est.from_size, 1);
    assert_eq!(est.tokens, 500 / 4 + 2);
    assert_eq!(est.bytes, 511);

    // A total cap smaller than both files: neither is read in full.
    let est = run(dir_target(&root), TokenLimits { file_cap: 1 << 20, total_cap: 5 });
    assert_eq!(est.from_size, 2, "{est:?}");
}
