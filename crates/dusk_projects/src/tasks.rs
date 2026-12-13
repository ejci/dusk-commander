//! Tasks a project defines, for the Scripts view: `package.json` scripts and cargo aliases
//! (from their providers), plus `Makefile` targets, `justfile` recipes, `Taskfile` tasks and
//! `mise` tasks. Each one carries the exact argv that runs it; nothing here runs anything.

use std::path::{Path, PathBuf};

use crate::read_small;

/// Where a task is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Scripts,
    Cargo,
    Make,
    Just,
    Task,
    Mise,
}

impl Source {
    /// The group header in the Scripts view.
    pub fn label(self) -> &'static str {
        match self {
            Self::Scripts => "package.json scripts",
            Self::Cargo => "cargo aliases",
            Self::Make => "Makefile",
            Self::Just => "justfile",
            Self::Task => "Taskfile",
            Self::Mise => "mise tasks",
        }
    }
}

/// One task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub source: Source,
    pub name: String,
    /// What runs it, e.g. `["pnpm", "run", "dev"]`.
    pub argv: Vec<String>,
    /// What it does, as written in its file (the script, the recipe's lines).
    pub body: String,
    /// The file it is defined in, and the line (0-based) of its definition.
    pub file: PathBuf,
    pub line: u64,
}

const MAKEFILES: &[&str] = &["GNUmakefile", "makefile", "Makefile"];
const JUSTFILES: &[&str] = &["justfile", "Justfile", ".justfile"];
const TASKFILES: &[&str] = &["Taskfile.yml", "Taskfile.yaml", "taskfile.yml", "taskfile.yaml"];
const MISEFILES: &[&str] = &["mise.toml", ".mise.toml", ".config/mise.toml", "mise/config.toml"];

/// The task runners with a file in `dir` (badge order).
pub(crate) fn runners_in(dir: &Path) -> Vec<&'static str> {
    let has = |names: &[&str]| names.iter().any(|n| dir.join(n).is_file());
    let mut out = Vec::new();
    if has(MAKEFILES) {
        out.push("make");
    }
    if has(JUSTFILES) {
        out.push("just");
    }
    if has(TASKFILES) {
        out.push("task");
    }
    if MISEFILES.iter().any(|n| read_small(&dir.join(n)).is_some_and(|t| t.contains("[tasks"))) {
        out.push("mise");
    }
    out
}

/// Tasks from the task files in `root`.
pub(crate) fn from_task_files(root: &Path) -> Vec<Task> {
    let mut out = Vec::new();
    let first = |names: &[&str]| names.iter().map(|n| root.join(n)).find(|p| p.is_file());
    if let Some(file) = first(MAKEFILES)
        && let Some(text) = read_small(&file)
    {
        out.extend(make_targets(&text, &file));
    }
    if let Some(file) = first(JUSTFILES)
        && let Some(text) = read_small(&file)
    {
        out.extend(just_recipes(&text, &file));
    }
    if let Some(file) = first(TASKFILES)
        && let Some(text) = read_small(&file)
    {
        out.extend(taskfile_tasks(&text, &file));
    }
    for name in MISEFILES {
        let file = root.join(name);
        if let Some(text) = read_small(&file) {
            out.extend(mise_tasks(&text, &file));
        }
    }
    out
}

/// The 0-based line holding byte `at`.
pub(crate) fn line_of(text: &str, at: usize) -> u64 {
    text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count() as u64
}

/// The indented lines after line `i`, trimmed (a recipe's body).
fn body_after(lines: &[&str], i: usize, indented: impl Fn(&str) -> bool) -> String {
    lines[i + 1..]
        .iter()
        .take_while(|l| l.trim().is_empty() || indented(l))
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `name:` lines (one name, not a pattern, special target or variable).
fn make_targets(text: &str, file: &Path) -> Vec<Task> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Task> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t', '#', '.']) {
            continue;
        }
        let Some((name, rest)) = line.split_once(':') else { continue };
        if rest.starts_with('=') || rest.starts_with(':') {
            continue; // `VAR := x`, `a:: b`
        }
        let name = name.trim();
        let plain = !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
            && !name.contains("..");
        if !plain || out.iter().any(|t| t.name == name) {
            continue;
        }
        out.push(Task {
            source: Source::Make,
            name: name.to_string(),
            argv: vec!["make".into(), name.to_string()],
            body: body_after(&lines, i, |l| l.starts_with('\t')),
            file: file.to_path_buf(),
            line: i as u64,
        });
    }
    out
}

/// Recipe lines: `name params…:` at the start of a line, skipping settings, assignments,
/// aliases and private (`_name`) recipes.
fn just_recipes(text: &str, file: &Path) -> Vec<Task> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t', '#', '[']) || line.trim().is_empty() {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or_default();
        if ["set", "alias", "export", "import", "mod"].contains(&first) || line.contains(":=") {
            continue;
        }
        let Some((head, _)) = line.split_once(':') else { continue };
        let name = head.trim_start_matches('@').split_whitespace().next().unwrap_or_default();
        if name.is_empty()
            || name.starts_with('_')
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        out.push(Task {
            source: Source::Just,
            name: name.to_string(),
            argv: vec!["just".into(), name.to_string()],
            body: body_after(&lines, i, |l| l.starts_with([' ', '\t'])),
            file: file.to_path_buf(),
            line: i as u64,
        });
    }
    out
}

/// The keys of the top-level `tasks:` map (a small YAML reader: keys at the first indent).
fn taskfile_tasks(text: &str, file: &Path) -> Vec<Task> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim_end() == "tasks:") else { return Vec::new() };
    let mut indent: Option<usize> = None;
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let depth = line.len() - trimmed.len();
        if depth == 0 {
            break; // the next top-level key
        }
        let want = *indent.get_or_insert(depth);
        if depth != want {
            continue;
        }
        let key = match trimmed.split_once(": ") {
            Some((k, _)) => k,
            None => trimmed.trim_end().strip_suffix(':').unwrap_or_default(),
        };
        let name = key.trim().trim_matches(|c| c == '"' || c == '\'');
        if name.is_empty() {
            continue;
        }
        out.push(Task {
            source: Source::Task,
            name: name.to_string(),
            argv: vec!["task".into(), name.to_string()],
            body: body_after(&lines, i, |l| l.len() - l.trim_start().len() > want),
            file: file.to_path_buf(),
            line: i as u64,
        });
    }
    out
}

/// `[tasks.name]` tables (`run = …`) and `[tasks]` entries (`name = "cmd"`).
fn mise_tasks(text: &str, file: &Path) -> Vec<Task> {
    let Ok(v) = text.parse::<toml::Table>() else { return Vec::new() };
    let Some(tasks) = v.get("tasks").and_then(|t| t.as_table()) else { return Vec::new() };
    let mut out: Vec<Task> = tasks
        .iter()
        .filter_map(|(name, value)| {
            let run = match value {
                toml::Value::String(s) => s.clone(),
                toml::Value::Table(t) => match t.get("run") {
                    Some(toml::Value::String(s)) => s.clone(),
                    Some(toml::Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"),
                    _ => t.get("description").and_then(|d| d.as_str()).unwrap_or_default().to_string(),
                },
                _ => return None,
            };
            let at = text
                .find(&format!("[tasks.{name}]"))
                .or_else(|| text.find(&format!("\n{name} =")).map(|i| i + 1))
                .or_else(|| text.find(&format!("\n{name}=")).map(|i| i + 1))
                .map_or(0, |i| line_of(text, i));
            Some(Task {
                source: Source::Mise,
                name: name.clone(),
                argv: vec!["mise".into(), "run".into(), name.clone()],
                body: run,
                file: file.to_path_buf(),
                line: at,
            })
        })
        .collect();
    out.sort_by_key(|t| t.line);
    out
}
