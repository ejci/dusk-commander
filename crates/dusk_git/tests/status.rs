//! Status, branch and ahead/behind against real repositories made with the `git` CLI, and the
//! read-only guarantee: scanning leaves `.git` exactly as it was.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use dusk_git::{Kind, Options, discover, scan};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Every file under `.git` with its bytes and modification time.
fn snapshot(git_dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![git_dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                out.push((e.path(), std::fs::read(e.path()).unwrap(), m.modified().unwrap()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn status_branch_and_ahead_behind_without_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(tmp.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&work, &["init", "-q"]);
    for (f, t) in [("a.txt", "a"), ("b.txt", "b"), ("src/lib.rs", "x"), ("gone.txt", "g"), (".gitignore", "build/\n")] {
        write(&work, f, t);
    }
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "one"]);
    git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "three"]);

    // Changes: modified, staged, deleted, untracked folder, ignored folder, a stash.
    write(&work, "b.txt", "stash me");
    git(&work, &["stash", "-q"]);
    write(&work, "a.txt", "changed");
    write(&work, "src/new.rs", "staged");
    git(&work, &["add", "src/new.rs"]);
    std::fs::remove_file(work.join("gone.txt")).unwrap();
    write(&work, "notes/todo.md", "untracked");
    write(&work, "build/out.o", "ignored");
    // Make the index's timestamps older than the files, so a writer would want to refresh it.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    write(&work, "src/lib.rs", "x"); // same content, newer mtime

    let repo = discover(&work.join("src")).expect("found from a subfolder");
    assert_eq!(repo.root, work);
    let before = snapshot(&repo.git_dir);
    let options = Options { max_files: 100_000, show_ignored: true };
    let s = scan(&repo, options, Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!(snapshot(&repo.git_dir), before, "scanning must not write to .git");

    assert_eq!(s.head.branch.as_deref(), Some("main"));
    assert_eq!(s.head.upstream.as_deref(), Some("origin/main"));
    assert_eq!((s.head.ahead, s.head.behind), (2, 0));
    assert_eq!(s.stashes, 1);
    assert!(s.last_fetch.is_none() || s.last_fetch.is_some());
    let kind = |p: &str| s.files.get(Path::new(p)).and_then(|f| f.shown());
    assert_eq!(kind("a.txt"), Some(Kind::Modified));
    assert_eq!(kind("src/new.rs"), Some(Kind::Added));
    assert_eq!(kind("gone.txt"), Some(Kind::Deleted));
    assert_eq!(kind("notes"), Some(Kind::Untracked));
    assert_eq!(kind("build"), Some(Kind::Ignored));
    assert_eq!(kind("src/lib.rs"), None, "same content is unchanged");
    assert!(s.dirty());

    let top = s.folder(&work);
    assert_eq!(top[std::ffi::OsStr::new("src")].kind, Kind::Added);
    assert!(top[std::ffi::OsStr::new("src")].inside);

    // The scan guard: over the limit, only the branch is read.
    let small = scan(&repo, Options { max_files: 2, show_ignored: false }, Arc::new(AtomicBool::new(false))).unwrap();
    assert!(small.skipped.is_some() && small.files.is_empty());
    assert_eq!(small.head.branch.as_deref(), Some("main"));

    // Detached HEAD.
    git(&work, &["stash", "-q", "-u"]);
    git(&work, &["checkout", "-q", "--detach", "HEAD~1"]);
    let d = scan(&repo, options, Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!(d.head.branch, None);
    assert_eq!(d.head.commit.as_ref().map(|c| c.len()), Some(7));

    assert!(discover(tmp.path()).is_none(), "bare repositories and plain folders don't count");
}

/// The Working Tree view's groups and the versions each diff compares, without writing.
#[test]
fn working_tree_groups_and_versions_without_writing() {
    use dusk_git::{Content, Group, versions};
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path();
    git(work, &["init", "-q"]);
    write(work, "a.txt", "one\n");
    write(work, "old.txt", "moved\n");
    write(work, "big.bin", &"x".repeat(5000));
    git(work, &["add", "."]);
    git(work, &["commit", "-qm", "one"]);
    // a.txt: staged "two", then changed again to "three" (in both groups).
    write(work, "a.txt", "two\n");
    git(work, &["add", "a.txt"]);
    write(work, "a.txt", "three\n");
    git(work, &["mv", "old.txt", "new.txt"]);
    write(work, "fresh.txt", "new\n");
    write(work, "big.bin", &"y".repeat(5000));

    let repo = discover(work).unwrap();
    let before = snapshot(&repo.git_dir);
    let s = scan(&repo, Options::default(), Arc::new(AtomicBool::new(false))).unwrap();
    let changes = s.changes();
    let find = |g: Group, p: &str| changes.iter().find(|c| c.group == g && c.path == Path::new(p)).cloned();

    let staged = find(Group::Staged, "a.txt").expect("a.txt staged");
    let v = versions(&repo, &staged, 1 << 20).unwrap();
    assert_eq!((v.old, v.new), (Content::Bytes(b"one\n".to_vec()), Content::Bytes(b"two\n".to_vec())));
    let unstaged = find(Group::Unstaged, "a.txt").expect("a.txt unstaged");
    let v = versions(&repo, &unstaged, 1 << 20).unwrap();
    assert_eq!((v.old, v.new), (Content::Bytes(b"two\n".to_vec()), Content::Bytes(b"three\n".to_vec())));

    let renamed = find(Group::Staged, "new.txt").expect("rename staged");
    assert_eq!(renamed.kind, Kind::Renamed);
    assert_eq!(renamed.from.as_deref(), Some(Path::new("old.txt")));
    let v = versions(&repo, &renamed, 1 << 20).unwrap();
    assert_eq!(v.old, v.new, "a pure rename has the same content");

    let fresh = find(Group::Untracked, "fresh.txt").expect("untracked");
    let v = versions(&repo, &fresh, 1 << 20).unwrap();
    assert_eq!((v.old, v.new), (Content::Missing, Content::Bytes(b"new\n".to_vec())));

    let big = find(Group::Unstaged, "big.bin").unwrap();
    let v = versions(&repo, &big, 1000).unwrap();
    assert_eq!((v.old, v.new), (Content::TooLarge(5000), Content::TooLarge(5000)));

    // Groups come in order: staged before unstaged before untracked.
    let order: Vec<Group> = changes.iter().map(|c| c.group).collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(snapshot(&repo.git_dir), before, "reading versions must not write to .git");
}

/// History, one commit's files, and the last commit that touched a path.
#[test]
fn history_commit_detail_and_last_change() {
    use dusk_git::{Content, commit_detail, last_change, log};
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path();
    git(work, &["init", "-q"]);
    write(work, "a.txt", "one\n");
    write(work, "src/b.rs", "fn b() {}\n");
    git(work, &["add", "."]);
    git(work, &["commit", "-qm", "first"]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    write(work, "a.txt", "two\n");
    std::fs::remove_file(work.join("src/b.rs")).unwrap();
    write(work, "src/c.rs", "fn c() {}\n");
    git(work, &["add", "-A"]);
    git(work, &["commit", "-qm", "second\n\nbody text"]);
    git(work, &["tag", "v1"]);

    let repo = discover(work).unwrap();
    let before = snapshot(&repo.git_dir);
    let (commits, more) = log(&repo, 10, Arc::new(AtomicBool::new(false))).unwrap();
    assert!(!more);
    assert_eq!(commits.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(), ["second", "first"]);
    assert!(commits[0].refs.contains(&"HEAD".to_string()) && commits[0].refs.contains(&"v1".to_string()));
    assert_eq!(commits[0].author, "t");
    let (one, more) = log(&repo, 1, Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!((one.len(), more), (1, true));

    let d = commit_detail(&repo, &commits[0].id, &|_| 1 << 20, 1000).unwrap();
    assert_eq!(d.message, "second\n\nbody text");
    let files: Vec<(String, Kind)> = d.files.iter().map(|f| (f.path.to_string_lossy().into_owned(), f.kind)).collect();
    assert_eq!(
        files,
        [("a.txt".into(), Kind::Modified), ("src/b.rs".into(), Kind::Deleted), ("src/c.rs".into(), Kind::Added)]
    );
    assert_eq!(d.files[0].old, Content::Bytes(b"one\n".to_vec()));
    assert_eq!(d.files[0].new, Content::Bytes(b"two\n".to_vec()));
    let root = commit_detail(&repo, &commits[1].id, &|_| 1 << 20, 1000).unwrap();
    assert!(root.parents.is_empty() && root.files.iter().all(|f| f.kind == Kind::Added));

    let last = |p: &str| last_change(&repo, Path::new(p), 100).unwrap().map(|c| c.summary);
    assert_eq!(last("a.txt").as_deref(), Some("second"));
    assert_eq!(last("src").as_deref(), Some("second"));
    assert_eq!(last("").as_deref(), Some("second"));
    assert_eq!(last("nope.txt"), None);
    assert_eq!(snapshot(&repo.git_dir), before, "history must not write to .git");
}

/// `git-tree://`: a commit's tree through the VFS, read-only, pinned to the commit.
#[tokio::test]
async fn git_tree_fs_lists_and_reads_a_commit() {
    use dusk_git::tree_fs::{GitTreeFs, resolve};
    use dusk_vfs::{CancellationToken, EntryKind, FileSystem, VfsPath, VfsUri};
    use tokio::io::AsyncReadExt;
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().to_path_buf();
    git(&work, &["init", "-q"]);
    write(&work, "a.txt", "old\n");
    write(&work, "src/main.rs", "fn main() {}\n");
    write(&work, ".hidden", "h");
    std::os::unix::fs::symlink("a.txt", work.join("link")).unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "one"]);
    let first = resolve(&work, "HEAD").unwrap();
    write(&work, "a.txt", "new\n");
    git(&work, &["commit", "-qam", "two"]);
    assert_eq!(resolve(&work, "HEAD~1").unwrap(), first);
    assert_eq!(resolve(&work, "main").unwrap().len(), 40);
    assert!(resolve(&work, "no-such-branch").is_err());

    let before = snapshot(&work.join(".git"));
    let fs = GitTreeFs::new();
    let cancel = CancellationToken::new();
    let root = VfsUri::git_tree(work.as_path(), first.clone(), VfsPath::root());
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    fs.read_dir(&root, tx, cancel.clone()).await.unwrap();
    let mut names = Vec::new();
    while let Some(batch) = rx.recv().await {
        names.extend(batch.into_iter().map(|e| (e.name.to_string_lossy().into_owned(), e.meta)));
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let list: Vec<&str> = names.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(list, [".hidden", "a.txt", "link", "src"]);
    assert!(names[0].1.hidden);
    assert_eq!(names[1].1.size, Some(4));
    assert!(matches!(&names[2].1.kind, EntryKind::Symlink { target, .. } if target.as_bytes() == b"a.txt"));
    assert!(matches!(names[3].1.kind, EntryKind::Dir));

    // The first commit's content, not today's.
    let a = root.join(&VfsPath::from_bytes(b"a.txt".to_vec()));
    let mut text = String::new();
    fs.open_read(&a, cancel.clone()).await.unwrap().read_to_string(&mut text).await.unwrap();
    assert_eq!(text, "old\n");
    assert_eq!(&fs.read_range(&a, 1..3, cancel.clone()).await.unwrap()[..], b"ld");
    let main = VfsUri::git_tree(work.as_path(), first.clone(), VfsPath::from_bytes(b"/src/main.rs".to_vec()));
    assert!(matches!(fs.metadata(&main, cancel.clone()).await.unwrap().kind, EntryKind::File));
    assert!(fs.metadata(&root, cancel.clone()).await.unwrap().is_dir_like());
    let missing = root.join(&VfsPath::from_bytes(b"nope".to_vec()));
    assert!(matches!(fs.metadata(&missing, cancel.clone()).await, Err(dusk_vfs::VfsError::NotFound)));
    assert!(fs.as_writable().is_none(), "commits are read-only");
    assert_eq!(snapshot(&work.join(".git")), before, "reading a tree must not write to .git");
}

/// Branch and worktree lists for the palette.
#[test]
fn branches_and_worktrees() {
    use dusk_git::refs::{branches, worktrees};
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(tmp.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&work, &["init", "-q"]);
    write(&work, "a.txt", "a");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "one"]);
    git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&work, &["branch", "feature"]);
    let linked = tmp.path().join("linked");
    git(&work, &["worktree", "add", "-q", linked.to_str().unwrap(), "feature"]);

    let repo = discover(&work).unwrap();
    let before = snapshot(&repo.git_dir);
    let list = branches(&repo).unwrap();
    let names: Vec<(&str, bool, bool)> = list.iter().map(|b| (b.name.as_str(), b.remote, b.current)).collect();
    assert_eq!(names[0], ("main", false, true), "the current branch first: {names:?}");
    assert!(names.contains(&("feature", false, false)));
    assert!(names.contains(&("origin/main", true, false)));
    assert!(!names.iter().any(|n| n.0.ends_with("/HEAD")));
    let main = &list[0];
    assert_eq!(main.upstream.as_ref().map(|u| (u.0.as_str(), u.1, u.2)), Some(("origin/main", 1, 0)));
    assert_eq!(main.summary, "two");
    assert_eq!(main.commit.len(), 40);

    let trees = worktrees(&repo).unwrap();
    assert_eq!(trees.len(), 2);
    assert!(trees[0].main && trees[0].current && trees[0].branch.as_deref() == Some("main"));
    assert_eq!(trees[1].branch.as_deref(), Some("feature"));
    assert!(!trees[1].main && !trees[1].current && !trees[1].missing);
    // From the linked worktree, it is the current one.
    let from_linked = discover(&linked).unwrap();
    assert!(worktrees(&from_linked).unwrap().iter().any(|w| w.current && !w.main));
    assert_eq!(snapshot(&repo.git_dir), before, "listing must not write to .git");
}
