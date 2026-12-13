//! File Compare and the safe `.env` key diff (SPEC §2.2, M7, `Cmd+K F`): the cursor files of
//! both panes, on any pair of file systems, as a side-by-side line diff — or, for `.env*`
//! files, as a list of keys that are missing, extra or changed, with values kept out of
//! sight until the user reveals them for that diff. Values are never logged.

use std::sync::Arc;

use similar::{Algorithm, DiffOp};
use tokio::io::AsyncReadExt as _;

use crate::IoRuntime;
use crate::highlight::{self, Language, StyledLine};
use dusk_vfs::{CancellationToken, EntryKind, EntryMeta, FileSystem, VfsError, VfsUri};

/// Text larger than this compares by content hash only.
pub const TEXT_LIMIT: u64 = 4 << 20;
const MAX_LINE: usize = 2_000;

/// One side of a comparison.
#[derive(Clone)]
pub struct Side {
    pub fs: Arc<dyn FileSystem>,
    pub uri: VfsUri,
}

impl Side {
    pub fn name(&self) -> String {
        self.uri.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
    }
}

#[derive(Debug, Clone)]
pub enum Comparison {
    Text(TextDiff),
    Env(EnvDiff),
    /// Binary or too large for a line diff: compared byte for byte.
    Bytes {
        identical: bool,
        sizes: (u64, u64),
    },
    /// An iCloud placeholder: Dusk Commander doesn't download files to compare them.
    NotDownloaded,
}

#[derive(Debug, Clone, Default)]
pub struct TextDiff {
    pub rows: Vec<DiffRow>,
    pub added: usize,
    pub removed: usize,
    pub language: Option<&'static str>,
}

impl TextDiff {
    pub fn identical(&self) -> bool {
        self.added == 0 && self.removed == 0
    }
}

/// A row of the side-by-side view. A line only on one side leaves the other empty.
#[derive(Debug, Clone)]
pub struct DiffRow {
    pub left: Option<Cell>,
    pub right: Option<Cell>,
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct Cell {
    /// 1-based.
    pub line: usize,
    pub text: StyledLine,
}

#[derive(Debug, Clone, Default)]
pub struct EnvDiff {
    /// Every key of either file, in the left file's order, then keys only on the right.
    pub entries: Vec<EnvEntry>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct EnvEntry {
    pub key: String,
    pub left: Option<String>,
    pub right: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvStatus {
    Same,
    Changed,
    OnlyLeft,
    OnlyRight,
}

impl EnvEntry {
    pub fn status(&self) -> EnvStatus {
        match (&self.left, &self.right) {
            (Some(a), Some(b)) if a == b => EnvStatus::Same,
            (Some(_), Some(_)) => EnvStatus::Changed,
            (Some(_), None) => EnvStatus::OnlyLeft,
            _ => EnvStatus::OnlyRight,
        }
    }
}

impl EnvDiff {
    pub fn count(&self, status: EnvStatus) -> usize {
        self.entries.iter().filter(|e| e.status() == status).count()
    }
}

// Values stay out of debug output, so a stray `{:?}` never prints a secret.
impl std::fmt::Debug for EnvEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvEntry").field("key", &self.key).field("status", &self.status()).finish_non_exhaustive()
    }
}

/// `.env`, `.env.local`, `prod.env`, `.envrc`.
pub fn is_env_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".env") || lower.ends_with(".env")
}

/// Compares two files. Either side may be on any file system.
pub async fn compare(left: Side, right: Side, cancel: CancellationToken) -> Result<Comparison, VfsError> {
    let (lm, rm) =
        tokio::try_join!(left.fs.metadata(&left.uri, cancel.clone()), right.fs.metadata(&right.uri, cancel.clone()))?;
    for m in [&lm, &rm] {
        if m.is_dir_like() {
            return Err(VfsError::IsADirectory);
        }
        if m.dataless {
            return Ok(Comparison::NotDownloaded);
        }
    }
    let sizes = (lm.size.unwrap_or(0), rm.size.unwrap_or(0));
    let env = is_env_file(&left.name()) || is_env_file(&right.name());
    if sizes.0 <= TEXT_LIMIT && sizes.1 <= TEXT_LIMIT {
        let (a, b) = tokio::try_join!(read_all(&left, &lm, &cancel), read_all(&right, &rm, &cancel))?;
        let name = right.name();
        let same = a == b;
        let job = IoRuntime::spawn_blocking(move || match (text(&a), text(&b)) {
            (Some(x), Some(y)) if env => Some(Comparison::Env(env_diff(x, y))),
            (Some(x), Some(y)) => Some(Comparison::Text(text_diff(x, y, Language::detect(&name)))),
            _ => None,
        });
        let result = job.await.map_err(|e| VfsError::Other(e.to_string().into()))?;
        if let Some(c) = result {
            return Ok(c);
        }
        if env {
            // A secrets file that isn't text: say only whether it differs.
            return Ok(Comparison::Bytes { identical: same, sizes });
        }
    }
    let identical = sizes.0 == sizes.1 && hash(&left, &cancel).await? == hash(&right, &cancel).await?;
    Ok(Comparison::Bytes { identical, sizes })
}

/// Compares two in-memory versions of the file `name` (a Git diff, SPEC §2.4): a line diff
/// for text, the key-only diff for `.env*` files, otherwise whether the bytes differ. CPU work:
/// call it off the UI thread.
pub fn compare_contents(name: &str, a: &[u8], b: &[u8]) -> Comparison {
    let file = name.rsplit('/').next().unwrap_or(name);
    let env = is_env_file(file);
    match (text(a), text(b)) {
        (Some(x), Some(y)) if env => Comparison::Env(env_diff(x, y)),
        (Some(x), Some(y)) => Comparison::Text(text_diff(x, y, Language::detect(file))),
        _ => Comparison::Bytes { identical: a == b, sizes: (a.len() as u64, b.len() as u64) },
    }
}

async fn read_all(side: &Side, meta: &EntryMeta, cancel: &CancellationToken) -> Result<Vec<u8>, VfsError> {
    if !matches!(meta.kind, EntryKind::File | EntryKind::Symlink { .. }) {
        return Err(VfsError::Unsupported);
    }
    let len = meta.size.unwrap_or(0);
    if len == 0 {
        return Ok(Vec::new());
    }
    Ok(crate::preview::read_head(&*side.fs, &side.uri, len, cancel).await?.to_vec())
}

pub(crate) async fn hash(side: &Side, cancel: &CancellationToken) -> Result<blake3::Hash, VfsError> {
    let mut reader = side.fs.open_read(&side.uri, cancel.clone()).await?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let n = reader.read(&mut buf).await.map_err(|e| VfsError::Other(e.to_string().into()))?;
        if n == 0 {
            return Ok(hasher.finalize());
        }
        hasher.update(&buf[..n]);
    }
}

fn text(bytes: &[u8]) -> Option<&str> {
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// A side-by-side line diff. Changed blocks pair their lines up; leftovers sit alone.
pub fn text_diff(a: &str, b: &str, language: Option<Language>) -> TextDiff {
    let left = highlight::highlight(a, language, MAX_LINE);
    let right = highlight::highlight(b, language, MAX_LINE);
    let old: Vec<&str> = a.lines().collect();
    let new: Vec<&str> = b.lines().collect();
    let ops = similar::capture_diff_slices(Algorithm::Patience, &old, &new);
    let cell = |lines: &[StyledLine], i: usize| Cell {
        line: i + 1,
        text: lines.get(i).cloned().unwrap_or_else(|| StyledLine { text: String::new(), spans: Vec::new() }),
    };
    let mut out = TextDiff { language: language.map(Language::name), ..Default::default() };
    for op in ops {
        match op {
            DiffOp::Equal { old_index, new_index, len } => {
                for k in 0..len {
                    out.rows.push(DiffRow {
                        left: Some(cell(&left, old_index + k)),
                        right: Some(cell(&right, new_index + k)),
                        changed: false,
                    });
                }
            }
            DiffOp::Delete { old_index, old_len, .. } => {
                out.removed += old_len;
                for k in 0..old_len {
                    out.rows.push(DiffRow { left: Some(cell(&left, old_index + k)), right: None, changed: true });
                }
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                out.added += new_len;
                for k in 0..new_len {
                    out.rows.push(DiffRow { left: None, right: Some(cell(&right, new_index + k)), changed: true });
                }
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                out.removed += old_len;
                out.added += new_len;
                for k in 0..old_len.max(new_len) {
                    out.rows.push(DiffRow {
                        left: (k < old_len).then(|| cell(&left, old_index + k)),
                        right: (k < new_len).then(|| cell(&right, new_index + k)),
                        changed: true,
                    });
                }
            }
        }
    }
    out
}

/// `KEY=value` lines; `export KEY=value` too. Comments and blank lines are skipped, quotes
/// around a value removed, and a repeated key keeps its last value (as dotenv loaders do).
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            continue;
        }
        let value = value.trim();
        let value =
            ['"', '\''].iter().find_map(|q| value.strip_prefix(*q).and_then(|v| v.strip_suffix(*q))).unwrap_or(value);
        match out.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.to_string(),
            None => out.push((key.to_string(), value.to_string())),
        }
    }
    out
}

pub fn env_diff(a: &str, b: &str) -> EnvDiff {
    let left = parse_env(a);
    let right = parse_env(b);
    let mut entries: Vec<EnvEntry> = left
        .iter()
        .map(|(k, v)| EnvEntry {
            key: k.clone(),
            left: Some(v.clone()),
            right: right.iter().find(|(rk, _)| rk == k).map(|(_, rv)| rv.clone()),
        })
        .collect();
    for (k, v) in &right {
        if !left.iter().any(|(lk, _)| lk == k) {
            entries.push(EnvEntry { key: k.clone(), left: None, right: Some(v.clone()) });
        }
    }
    EnvDiff { entries }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_by_side_rows() {
        let d = text_diff("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n", None);
        assert_eq!((d.added, d.removed), (2, 1));
        let shape: Vec<(Option<usize>, Option<usize>, bool)> = d
            .rows
            .iter()
            .map(|r| (r.left.as_ref().map(|c| c.line), r.right.as_ref().map(|c| c.line), r.changed))
            .collect();
        assert_eq!(
            shape,
            [
                (Some(1), Some(1), false),
                (Some(2), Some(2), true),
                (Some(3), Some(3), false),
                (Some(4), Some(4), false),
                (None, Some(5), true)
            ]
        );
        assert_eq!(d.rows[1].right.as_ref().unwrap().text.text, "B");
        assert!(text_diff("x\n", "x\n", None).identical());
    }

    #[test]
    fn env_keys() {
        let a = "# db\nexport DB_URL=\"postgres://a\"\nAPI_KEY=one\nDEBUG=1\nDEBUG=0\n\nbroken line\n";
        let b = "API_KEY=two\nDB_URL='postgres://a'\nNEW=x\n";
        let d = env_diff(a, b);
        let got: Vec<(&str, EnvStatus)> = d.entries.iter().map(|e| (e.key.as_str(), e.status())).collect();
        assert_eq!(
            got,
            [
                ("DB_URL", EnvStatus::Same),
                ("API_KEY", EnvStatus::Changed),
                ("DEBUG", EnvStatus::OnlyLeft),
                ("NEW", EnvStatus::OnlyRight)
            ]
        );
        assert_eq!(d.entries[2].left.as_deref(), Some("0"), "last value wins");
        assert!(is_env_file(".env.local") && is_env_file("prod.env") && is_env_file(".envrc"));
        assert!(!is_env_file("environment.rs"));
        assert!(!format!("{d:?}").contains("two"), "values never show in debug output");
    }

    #[test]
    fn compares_through_the_vfs() {
        IoRuntime::init();
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::write(p("a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(p("b.rs"), "fn b() {}\n").unwrap();
        std::fs::write(p(".env"), "K=secret\n").unwrap();
        std::fs::write(p(".env.prod"), "K=other\n").unwrap();
        std::fs::write(p("x.bin"), [0u8, 1, 2]).unwrap();
        std::fs::write(p("y.bin"), [0u8, 1, 2]).unwrap();
        let fs: Arc<dyn FileSystem> = Arc::new(dusk_vfs::LocalFs);
        let side = |n: &str| Side { fs: fs.clone(), uri: VfsUri::local(p(n)) };
        let run = |a: &str, b: &str| {
            IoRuntime::handle().block_on(compare(side(a), side(b), CancellationToken::new())).unwrap()
        };
        assert!(matches!(run("a.rs", "b.rs"), Comparison::Text(d) if d.added == 1 && d.language == Some("Rust")));
        assert!(matches!(run(".env", ".env.prod"), Comparison::Env(d) if d.count(EnvStatus::Changed) == 1));
        assert!(matches!(run("x.bin", "y.bin"), Comparison::Bytes { identical: true, .. }));
        assert!(matches!(run("x.bin", "a.rs"), Comparison::Bytes { identical: false, .. }));
        // `.env` files that aren't text: equal bytes are reported as equal.
        std::fs::write(p(".env.bin"), [0u8, 1, 2]).unwrap();
        assert!(matches!(run(".env.bin", "y.bin"), Comparison::Bytes { identical: true, .. }));
    }
}

/// One line of a unified diff (a commit's changes, SPEC §2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnifiedKind {
    /// `@@ -a,b +c,d @@`
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedLine {
    pub kind: UnifiedKind,
    /// 1-based line numbers in the old and new text.
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

/// A unified diff of `a` → `b` with `context` unchanged lines around each change, and the
/// numbers of added and removed lines. Long lines are cut at [`MAX_LINE`] characters.
pub fn unified(a: &str, b: &str, context: usize) -> (Vec<UnifiedLine>, usize, usize) {
    let old: Vec<&str> = a.lines().collect();
    let new: Vec<&str> = b.lines().collect();
    let ops = similar::capture_diff_slices(Algorithm::Patience, &old, &new);
    let cut = |s: &str| s.chars().take(MAX_LINE).collect::<String>();
    let (mut out, mut added, mut removed) = (Vec::new(), 0, 0);
    for group in similar::group_diff_ops(ops, context) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else { continue };
        let (o0, n0) = (first.old_range().start, first.new_range().start);
        let (o1, n1) = (last.old_range().end, last.new_range().end);
        out.push(UnifiedLine {
            kind: UnifiedKind::Hunk,
            old: None,
            new: None,
            text: format!("@@ -{},{} +{},{} @@", o0 + 1, o1 - o0, n0 + 1, n1 - n0),
        });
        for op in &group {
            for change in op.iter_changes(&old, &new) {
                let (kind, o, n) = match change.tag() {
                    similar::ChangeTag::Equal => (UnifiedKind::Context, change.old_index(), change.new_index()),
                    similar::ChangeTag::Delete => {
                        removed += 1;
                        (UnifiedKind::Removed, change.old_index(), None)
                    }
                    similar::ChangeTag::Insert => {
                        added += 1;
                        (UnifiedKind::Added, None, change.new_index())
                    }
                };
                out.push(UnifiedLine { kind, old: o.map(|i| i + 1), new: n.map(|i| i + 1), text: cut(change.value()) });
            }
        }
    }
    (out, added, removed)
}

/// Whether `bytes` look like text (no NUL in the first 8 KB, valid UTF-8).
pub fn as_text(bytes: &[u8]) -> Option<&str> {
    text(bytes)
}

#[cfg(test)]
mod unified_tests {
    use super::*;

    #[test]
    fn hunks_with_context() {
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let b = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n11\n";
        let (lines, added, removed) = unified(a, b, 1);
        assert_eq!((added, removed), (2, 1));
        let hunks: Vec<&str> = lines.iter().filter(|l| l.kind == UnifiedKind::Hunk).map(|l| l.text.as_str()).collect();
        assert_eq!(hunks, ["@@ -4,3 +4,3 @@", "@@ -10,1 +10,2 @@"]);
        let five = lines.iter().find(|l| l.text == "five").unwrap();
        assert_eq!((five.kind, five.old, five.new), (UnifiedKind::Added, None, Some(5)));
        assert!(unified("same\n", "same\n", 3).0.is_empty());
    }
}
