//! Batch Rename (SPEC §2.2, M7): rules that turn names into new names, a preview with every
//! problem marked before anything changes, and the renames themselves, safe for swaps and
//! chains (`a → b`, `b → a`) and recorded for Undo.
//!
//! A rule runs on each name in four steps:
//! 1. Find / replace (plain text or a regular expression, `$1` groups) on the name without its
//!    extension, or on the whole name with `include_extension`.
//! 2. A case change.
//! 3. The template builds the new name: `{name}` is the result so far, `{n}` a counter
//!    (`{n:3}` pads to 3 digits), `{date}` / `{time}` the modification time, `{ext}` the
//!    extension without its dot, `{parent}` the folder name. The default template is `{name}`.
//! 4. The extension goes back on, unless it took part in steps 1–3.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local};
use dusk_vfs::{CancellationToken, EntryMeta, VfsError, VfsPath, VfsUri, WritableFs};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaseChange {
    #[default]
    Keep,
    Lower,
    Upper,
    /// First letter of each word upper case, the rest lower.
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    pub case: CaseChange,
    pub template: String,
    pub counter_start: i64,
    pub counter_step: i64,
    /// Steps 1–3 see the whole name, extension included.
    pub include_extension: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            regex: false,
            match_case: false,
            case: CaseChange::Keep,
            template: "{name}".into(),
            counter_start: 1,
            counter_step: 1,
            include_extension: false,
        }
    }
}

/// One item to rename.
#[derive(Debug, Clone)]
pub struct Item {
    pub name: VfsPath,
    pub meta: EntryMeta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Empty, `.`/`..`, or contains `/` or NUL.
    Invalid,
    /// The name isn't UTF-8, so text rules can't apply to it.
    NotText,
    /// Two items would get this name.
    Duplicate,
    /// Something else in the folder already has this name.
    Exists,
}

impl Problem {
    pub fn describe(&self) -> &'static str {
        match self {
            Problem::Invalid => "not a valid name",
            Problem::NotText => "name isn't text",
            Problem::Duplicate => "two items get this name",
            Problem::Exists => "already in this folder",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Planned {
    pub old: VfsPath,
    /// `None` when the rule couldn't produce a name (see `problem`).
    pub new: Option<String>,
    pub problem: Option<Problem>,
}

impl Planned {
    /// Changes something and has no problem.
    pub fn will_rename(&self) -> bool {
        self.problem.is_none() && self.new.as_deref().is_some_and(|n| n.as_bytes() != self.old.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    BadRegex(String),
    /// An unknown `{token}` in the template.
    BadToken(String),
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuleError::BadRegex(e) => write!(f, "{e}"),
            RuleError::BadToken(t) => write!(f, "unknown placeholder {{{t}}}"),
        }
    }
}

enum Finder {
    None,
    Regex(regex::Regex),
}

fn finder(rule: &Rule) -> Result<Finder, RuleError> {
    if rule.find.is_empty() {
        return Ok(Finder::None);
    }
    let pattern = if rule.regex { rule.find.clone() } else { regex::escape(&rule.find) };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!rule.match_case)
        .build()
        .map(Finder::Regex)
        .map_err(|e| RuleError::BadRegex(e.to_string()))
}

fn split_ext(name: &str) -> (&str, &str) {
    // A leading dot (".env") is part of the name, not an extension.
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

/// Expands the template for one item.
fn expand(
    template: &str,
    name: &str,
    ext: &str,
    counter: i64,
    meta: &EntryMeta,
    parent: &str,
) -> Result<String, RuleError> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            return Ok(out);
        };
        let token = &rest[open + 1..open + close];
        let (key, arg) = token.split_once(':').unwrap_or((token, ""));
        let modified = meta.modified.map(DateTime::<Local>::from);
        match key {
            "name" => out.push_str(name),
            "ext" => out.push_str(ext.trim_start_matches('.')),
            "parent" => out.push_str(parent),
            "n" => {
                let width: usize =
                    if arg.is_empty() { 0 } else { arg.parse().map_err(|_| RuleError::BadToken(token.into()))? };
                if width > 32 {
                    return Err(RuleError::BadToken(token.into()));
                }
                let digits = format!("{}", counter.abs());
                if counter < 0 {
                    out.push('-');
                }
                out.push_str(&"0".repeat(width.saturating_sub(digits.len())));
                out.push_str(&digits);
            }
            "date" => out.push_str(&modified.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()),
            "time" => out.push_str(&modified.map(|d| d.format("%H-%M-%S").to_string()).unwrap_or_default()),
            _ => return Err(RuleError::BadToken(token.into())),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn valid(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// The new name for each item, in order, with problems marked. `existing` is every name in
/// the folder (the items included); `case_sensitive` is the volume's.
pub fn plan(
    items: &[Item],
    rule: &Rule,
    parent: &str,
    existing: &HashSet<VfsPath>,
    case_sensitive: bool,
) -> Result<Vec<Planned>, RuleError> {
    let find = finder(rule)?;
    let key = |s: &[u8]| -> Vec<u8> {
        if case_sensitive { s.to_vec() } else { String::from_utf8_lossy(s).to_lowercase().into_bytes() }
    };
    let mut out = Vec::with_capacity(items.len());
    let mut counter = rule.counter_start;
    for item in items {
        let Some(name) = std::str::from_utf8(item.name.as_bytes()).ok() else {
            out.push(Planned { old: item.name.clone(), new: None, problem: Some(Problem::NotText) });
            counter += rule.counter_step;
            continue;
        };
        let (stem, ext) = if rule.include_extension { (name, "") } else { split_ext(name) };
        let replaced = match &find {
            Finder::None => stem.to_string(),
            Finder::Regex(re) if rule.regex => re.replace_all(stem, rule.replace.as_str()).into_owned(),
            Finder::Regex(re) => re.replace_all(stem, regex::NoExpand(&rule.replace)).into_owned(),
        };
        let cased = match rule.case {
            CaseChange::Keep => replaced,
            CaseChange::Lower => replaced.to_lowercase(),
            CaseChange::Upper => replaced.to_uppercase(),
            CaseChange::Title => title_case(&replaced),
        };
        let real_ext = split_ext(name).1;
        let built = expand(&rule.template, &cased, real_ext, counter, &item.meta, parent)?;
        counter += rule.counter_step;
        let new = format!("{built}{ext}");
        let problem = (!valid(&new)).then_some(Problem::Invalid);
        out.push(Planned { old: item.name.clone(), new: Some(new), problem });
    }
    // Collisions: between new names, and with items that aren't being renamed.
    let renamed: HashSet<Vec<u8>> = out.iter().filter(|p| p.will_rename()).map(|p| key(p.old.as_bytes())).collect();
    let staying: HashSet<Vec<u8>> =
        existing.iter().map(|n| key(n.as_bytes())).filter(|k| !renamed.contains(k)).collect();
    let mut seen: HashMap<Vec<u8>, usize> = HashMap::new();
    for p in &out {
        if let (None, Some(n)) = (&p.problem, &p.new) {
            *seen.entry(key(n.as_bytes())).or_default() += 1;
        }
    }
    for p in &mut out {
        let (None, Some(n)) = (&p.problem, &p.new) else { continue };
        let k = key(n.as_bytes());
        let unchanged = n.as_bytes() == p.old.as_bytes();
        if seen.get(&k).copied().unwrap_or(0) > 1 {
            p.problem = Some(Problem::Duplicate);
        } else if !unchanged && staying.contains(&k) && k != key(p.old.as_bytes()) {
            p.problem = Some(Problem::Exists);
        }
    }
    Ok(out)
}

/// What [`apply`] did.
#[derive(Debug, Default)]
pub struct Applied {
    pub renamed: usize,
    pub failed: Vec<(VfsPath, VfsError)>,
    /// For Undo; empty when the folder isn't on this Mac.
    pub undo: Vec<crate::undo::Step>,
}

/// Renames every item that [`Planned::will_rename`], inside `dir`. Each goes to a hidden
/// temporary name first, then to its new name, so swaps and chains work and nothing is ever
/// replaced. An item whose second step fails keeps its temporary name only if it can't be
/// renamed back.
pub async fn apply(w: &dyn WritableFs, dir: &VfsUri, plan: &[Planned], cancel: CancellationToken) -> Applied {
    let mut rec = crate::undo::Recorder::new(dir.is_local());
    let mut out = Applied::default();
    let tag = std::process::id();
    let mut moved: Vec<(VfsUri, VfsUri, &Planned)> = Vec::new();
    for (i, p) in plan.iter().filter(|p| p.will_rename()).enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        let from = dir.join(&p.old);
        let tmp = dir.join(&VfsPath::from_bytes(format!(".duskc-rename-{tag}-{i}").into_bytes()));
        match w.rename(&from, &tmp, cancel.clone()).await {
            Ok(()) => {
                rec.moved(&from, &tmp);
                moved.push((from, tmp, p));
            }
            Err(e) => out.failed.push((p.old.clone(), e)),
        }
    }
    for (from, tmp, p) in moved {
        let to = dir.join(&VfsPath::from_bytes(p.new.clone().unwrap_or_default().into_bytes()));
        match w.rename(&tmp, &to, CancellationToken::new()).await {
            Ok(()) => {
                rec.moved(&tmp, &to);
                out.renamed += 1;
            }
            Err(e) => {
                if w.rename(&tmp, &from, CancellationToken::new()).await.is_ok() {
                    rec.moved(&tmp, &from);
                }
                out.failed.push((p.old.clone(), e));
            }
        }
    }
    out.undo = rec.finish();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_vfs::EntryKind;
    use std::time::{Duration, UNIX_EPOCH};

    fn item(name: &str) -> Item {
        let meta = EntryMeta {
            kind: EntryKind::File,
            size: Some(1),
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            created: None,
            permissions: None,
            hidden: false,
            dataless: false,
        };
        Item { name: VfsPath::from_bytes(name.as_bytes()), meta }
    }

    fn names(plan: &[Planned]) -> Vec<String> {
        plan.iter().map(|p| p.new.clone().unwrap_or_default()).collect()
    }

    fn set(names: &[&str]) -> HashSet<VfsPath> {
        names.iter().map(|n| VfsPath::from_bytes(n.as_bytes())).collect()
    }

    #[test]
    fn find_replace_case_and_template() {
        let items = [item("IMG_0001.JPG"), item("IMG_0002.JPG")];
        let rule = Rule {
            find: "img_".into(),
            replace: "Trip ".into(),
            case: CaseChange::Lower,
            template: "{name} {n:3}".into(),
            ..Default::default()
        };
        let p = plan(&items, &rule, "Photos", &set(&["IMG_0001.JPG", "IMG_0002.JPG"]), false).unwrap();
        assert_eq!(names(&p), ["trip 0001 001.JPG", "trip 0002 002.JPG"]);
        let rule = Rule { find: r"IMG_(\d+)".into(), replace: "$1-{parent}".into(), regex: true, ..Default::default() };
        let p = plan(&items, &rule, "Photos", &HashSet::new(), false).unwrap();
        assert_eq!(names(&p), ["0001-{parent}.JPG", "0002-{parent}.JPG"]);
        let rule = Rule { template: "{parent}_{date}_{n}.{ext}".into(), include_extension: true, ..Default::default() };
        let p = plan(&items[..1], &rule, "Photos", &HashSet::new(), false).unwrap();
        let date = DateTime::<Local>::from(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).format("%Y-%m-%d");
        assert_eq!(names(&p), [format!("Photos_{date}_1.JPG")]);
        assert_eq!(title_case("hello wORLD-again"), "Hello World-Again");
        let rule = Rule { find: "a.b".into(), replace: "$x".into(), ..Default::default() };
        let p = plan(&[item("a.b.c.txt")], &rule, "", &HashSet::new(), false).unwrap();
        assert_eq!(names(&p), ["$x.c.txt"], "plain mode: no regex, no $ groups");
    }

    #[test]
    fn problems_are_marked() {
        let items = [item("a.txt"), item("b.txt"), item("c.txt")];
        // Everything to the same name.
        let rule = Rule { template: "same".into(), ..Default::default() };
        let p = plan(&items, &rule, "", &set(&["a.txt", "b.txt", "c.txt"]), true).unwrap();
        assert!(p.iter().all(|x| x.problem == Some(Problem::Duplicate)));
        // Onto an item that stays: case-insensitively on macOS volumes.
        let rule = Rule { find: "a".into(), replace: "D".into(), match_case: true, ..Default::default() };
        let p = plan(&items[..1], &rule, "", &set(&["a.txt", "d.txt"]), false).unwrap();
        assert_eq!(p[0].problem, Some(Problem::Exists));
        let p = plan(&items[..1], &rule, "", &set(&["a.txt", "d.txt"]), true).unwrap();
        assert_eq!(p[0].problem, None);
        // Swapping names is fine: both are being renamed.
        let rule = Rule { template: "{n}".into(), counter_start: 2, counter_step: -1, ..Default::default() };
        let p = plan(&[item("1.txt"), item("2.txt")], &rule, "", &set(&["1.txt", "2.txt"]), true).unwrap();
        assert_eq!(names(&p), ["2.txt", "1.txt"]);
        assert!(p.iter().all(|x| x.problem.is_none()));
        // Bad names and bad rules.
        let rule = Rule { template: "a/b".into(), ..Default::default() };
        assert_eq!(plan(&items[..1], &rule, "", &HashSet::new(), true).unwrap()[0].problem, Some(Problem::Invalid));
        let rule = Rule { template: "{nope}".into(), ..Default::default() };
        assert_eq!(plan(&items, &rule, "", &HashSet::new(), true).unwrap_err(), RuleError::BadToken("nope".into()));
        let rule = Rule { template: "{n:999999999}".into(), ..Default::default() };
        assert_eq!(
            plan(&items, &rule, "", &HashSet::new(), true).unwrap_err(),
            RuleError::BadToken("n:999999999".into())
        );
        let rule = Rule { find: "(".into(), regex: true, ..Default::default() };
        assert!(matches!(plan(&items, &rule, "", &HashSet::new(), true), Err(RuleError::BadRegex(_))));
        // A name that isn't UTF-8.
        let odd = Item { name: VfsPath::from_bytes(b"\xff.txt".to_vec()), meta: item("x").meta };
        assert_eq!(
            plan(&[odd], &Rule::default(), "", &HashSet::new(), true).unwrap()[0].problem,
            Some(Problem::NotText)
        );
        // Only a case change on a case-insensitive volume is not a collision with itself.
        let rule = Rule { case: CaseChange::Upper, ..Default::default() };
        let p = plan(&items[..1], &rule, "", &set(&["a.txt"]), false).unwrap();
        assert_eq!((names(&p)[0].as_str(), &p[0].problem), ("A.txt", &None));
    }
}
