//! Project & Package Awareness (SPEC §2.11, M13): which projects and package managers a folder
//! belongs to, the toolchain versions pinned for it, and the tasks it defines.
//!
//! Everything here reads files: manifests, lockfiles and version files. Nothing runs a package
//! manager, and nothing writes. Calls are blocking; the UI runs them on the I/O runtime.
//!
//! Detection walks up from a folder to the nearest one that holds a manifest (`package.json`,
//! `Cargo.toml`, `Brewfile`) or a task file (`Makefile`, `justfile`, `Taskfile.yml`, `mise.toml`).
//! It stops at the home folder, so a stray `~/package.json` doesn't make every folder a project.

pub mod brew;
pub mod cleanup;
pub mod deps;
pub mod lockfile;
mod pins;
mod providers;
pub mod tasks;

use std::path::{Path, PathBuf};

pub use pins::{Pin, Pins};
pub use providers::{Brew, Cargo, Node, PROVIDERS};
pub use tasks::{Source, Task};

/// One ecosystem (SPEC §2.11): detection, tasks and toolchains. Dependencies and lockfile
/// summaries come in later parts of M13 through the same trait.
pub trait ProjectProvider: Send + Sync {
    /// The project kind this provider found in `dir` (its manifest is there), if any.
    fn detect(&self, dir: &Path, limit: &Path) -> Option<Detected>;

    /// The tasks the project's manifest defines (`package.json` scripts, cargo aliases).
    fn tasks(&self, _root: &Path, _detected: &Detected, _home: &Path) -> Vec<Task> {
        Vec::new()
    }

    /// The toolchains to show for this kind of project, from the pins found.
    fn toolchains(&self, _detected: &Detected, _pins: &Pins) -> Vec<Pin> {
        Vec::new()
    }
}

/// A project kind found in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// The provider's index in [`PROVIDERS`].
    pub provider: usize,
    /// What the badge says: `pnpm`, `npm`, `cargo`, `brew`.
    pub manager: String,
    /// The package manager's version, when the project pins it (`packageManager`).
    pub version: Option<String>,
    /// The file that made it a project (`package.json`).
    pub manifest: PathBuf,
}

/// The project a folder belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub root: PathBuf,
    pub kinds: Vec<Detected>,
    /// Task runners with a file in the root (`make`, `just`, `task`, `mise`).
    pub runners: Vec<&'static str>,
    /// Pinned toolchains worth showing, e.g. `node 22.11 (mise)`.
    pub toolchains: Vec<Pin>,
}

impl Project {
    /// The pane badge: `pnpm 9.1 · node 22.11 (mise)`, `cargo · rust 1.83`, `make`.
    pub fn badge(&self) -> String {
        let mut parts: Vec<String> = self
            .kinds
            .iter()
            .map(|k| match &k.version {
                Some(v) => format!("{} {}", k.manager, short_version(v)),
                None => k.manager.clone(),
            })
            .collect();
        if parts.is_empty() {
            parts.extend(self.runners.iter().map(|r| r.to_string()));
        }
        parts.extend(self.toolchains.iter().map(Pin::label));
        parts.join(" · ")
    }

    /// The project's folder name, for headers.
    pub fn name(&self) -> String {
        self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
    }
}

/// `9.12.3+sha512.abc` → `9.12`; `22.11.0` → `22.11`; `stable` stays.
fn short_version(v: &str) -> String {
    let v = v.split('+').next().unwrap_or(v);
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() >= 3 && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())) {
        format!("{}.{}", parts[0], parts[1])
    } else {
        v.to_string()
    }
}

/// The user's home folder.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Folders from `dir` up to where detection stops: the home folder ends the walk for anything
/// below it (it is searched only when `dir` is home itself); elsewhere the walk goes to `/`.
fn walk<'a>(dir: &'a Path, home: &'a Path) -> impl Iterator<Item = &'a Path> {
    let below_home = dir != home && dir.starts_with(home);
    dir.ancestors().take(64).take_while(move |d| !(below_home && (*d == home || home.starts_with(d))))
}

/// The project `dir` belongs to, if any. Blocking (reads a few small files).
pub fn detect(dir: &Path, home: &Path) -> Option<Project> {
    for d in walk(dir, home) {
        let limit = if dir.starts_with(home) { home } else { Path::new("/") };
        let kinds: Vec<Detected> = PROVIDERS.iter().filter_map(|p| p.detect(d, limit)).collect();
        let runners = tasks::runners_in(d);
        if kinds.is_empty() && runners.is_empty() {
            continue;
        }
        let pins = Pins::read(d, home);
        let mut toolchains: Vec<Pin> = Vec::new();
        for k in &kinds {
            for pin in PROVIDERS[k.provider].toolchains(k, &pins) {
                if !toolchains.iter().any(|t| t.tool == pin.tool) {
                    toolchains.push(pin);
                }
            }
        }
        return Some(Project { root: d.to_path_buf(), kinds, runners, toolchains });
    }
    None
}

/// All tasks of `project`: its manifests' first, then each task file's, in file order.
pub fn list_tasks(project: &Project, home: &Path) -> Vec<Task> {
    let mut out = Vec::new();
    for k in &project.kinds {
        out.extend(PROVIDERS[k.provider].tasks(&project.root, k, home));
    }
    out.extend(tasks::from_task_files(&project.root));
    out
}

/// `argv` run through the user's login shell, so tools installed by Homebrew, rustup or a
/// version manager are on `PATH` as in Terminal. The arguments are passed as `"$@"`, never
/// spliced into a command string.
pub fn through_login_shell(argv: &[String], shell: Option<&Path>) -> Vec<std::ffi::OsString> {
    let shell = shell
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("SHELL").map(PathBuf::from))
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
    let mut out: Vec<std::ffi::OsString> =
        vec![shell.into(), "-l".into(), "-c".into(), "exec \"$@\"".into(), "duskc".into()];
    out.extend(argv.iter().map(Into::into));
    out
}

/// `argv` as one line for display (each word shell-quoted when it needs it).
pub fn command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b)) {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads a small text file (manifests, version files); `None` if missing or over 4 MiB.
pub(crate) fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 4 << 20 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn detects_a_pnpm_project_with_pinned_node() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let root = home.join("src/app");
        write(
            &root,
            "package.json",
            r#"{"name":"app","packageManager":"pnpm@9.12.3+sha512.abc","scripts":{"dev":"vite","build":"vite build"}}"#,
        );
        write(&root, "mise.toml", "[tools]\nnode = \"22.11.0\"\n");
        write(&root, "src/deep/x.ts", "");
        let p = detect(&root.join("src/deep"), &home).unwrap();
        assert_eq!(p.root, root);
        assert_eq!(p.badge(), "pnpm 9.12 · node 22.11 (mise)");
        let tasks = list_tasks(&p, &home);
        let names: Vec<_> = tasks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["dev", "build"], "file order");
        assert_eq!(tasks[1].argv, ["pnpm", "run", "build"]);
        assert_eq!(tasks[1].body, "vite build");
        assert_eq!(tasks[1].line, 0, "one-line file");
    }

    #[test]
    fn manager_from_lockfile_and_nvmrc_above() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let mono = home.join("mono");
        write(&mono, "yarn.lock", "");
        write(&mono, ".nvmrc", "v20.10.0\n");
        write(&mono, "packages/web/package.json", r#"{"scripts":{"test":"jest"}}"#);
        let p = detect(&mono.join("packages/web"), &home).unwrap();
        assert_eq!(p.badge(), "yarn · node 20.10 (.nvmrc)");
    }

    #[test]
    fn cargo_with_toolchain_file_and_aliases() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let root = home.join("rs");
        write(&root, "Cargo.toml", "[package]\nname = \"x\"\n");
        write(&root, "rust-toolchain.toml", "[toolchain]\nchannel = \"1.83.0\"\n");
        write(&root, ".cargo/config.toml", "[alias]\nxtask = \"run -p xtask --\"\nci = [\"test\", \"--all\"]\n");
        write(
            &root,
            "Makefile",
            ".PHONY: all\nall: build\n\tcargo build\n\nbuild:\n\tcargo build --release\n%.o: %.c\n\tcc $<\nVAR := 1\n",
        );
        let p = detect(&root, &home).unwrap();
        assert_eq!(p.badge(), "cargo · rust 1.83 (rust-toolchain.toml)");
        let tasks = list_tasks(&p, &home);
        let got: Vec<(String, Vec<String>)> = tasks.iter().map(|t| (t.name.clone(), t.argv.clone())).collect();
        assert!(got.contains(&("xtask".into(), vec!["cargo".into(), "xtask".into()])));
        assert!(got.contains(&("ci".into(), vec!["cargo".into(), "ci".into()])));
        assert!(got.contains(&("all".into(), vec!["make".into(), "all".into()])));
        assert!(got.contains(&("build".into(), vec!["make".into(), "build".into()])));
        assert!(!got.iter().any(|(n, _)| n.contains('%') || n == "VAR" || n.starts_with('.')));
        let build = tasks.iter().find(|t| t.name == "build" && t.source == Source::Make).unwrap();
        assert_eq!(build.body, "cargo build --release");
    }

    #[test]
    fn just_task_and_mise_tasks() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let root = home.join("j");
        write(
            &root,
            "justfile",
            "set shell := [\"zsh\", \"-c\"]\nversion := \"1\"\n\n# Build it\nbuild target='debug':\n    cargo build\n\n@test: build\n    cargo test\n_private:\n    echo no\nalias b := build\n",
        );
        write(
            &root,
            "Taskfile.yml",
            "version: '3'\n\ntasks:\n  lint:\n    cmds:\n      - golangci-lint run\n  \"build:web\":\n    cmds:\n      - npm run build\n  docs:web:\n    cmds: [mkdocs build]\nvars:\n  X: 1\n",
        );
        write(&root, "mise.toml", "[tasks.fmt]\nrun = \"cargo fmt\"\n\n[tasks]\nhello = \"echo hi\"\n");
        let p = detect(&root, &home).unwrap();
        assert_eq!(p.badge(), "just · task · mise");
        let tasks = list_tasks(&p, &home);
        let got: Vec<(Source, &str)> = tasks.iter().map(|t| (t.source, t.name.as_str())).collect();
        assert_eq!(
            got,
            [
                (Source::Just, "build"),
                (Source::Just, "test"),
                (Source::Task, "lint"),
                (Source::Task, "build:web"),
                (Source::Task, "docs:web"),
                (Source::Mise, "fmt"),
                (Source::Mise, "hello"),
            ]
        );
        assert_eq!(tasks[0].argv, ["just", "build"]);
        assert_eq!(tasks[3].argv, ["task", "build:web"]);
        assert_eq!(tasks[5].argv, ["mise", "run", "fmt"]);
        assert_eq!(tasks[5].body, "cargo fmt");
    }

    #[test]
    fn home_itself_is_not_every_folders_project() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        write(&home, "package.json", "{}");
        write(&home, "notes/a.txt", "");
        assert!(detect(&home.join("notes"), &home).is_none());
        assert!(detect(&home, &home).is_some());
    }

    #[test]
    fn login_shell_passes_arguments_as_arguments() {
        let argv =
            through_login_shell(&["pnpm".into(), "run".into(), "a; rm -rf ~".into()], Some(Path::new("/bin/zsh")));
        let s: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(s, ["/bin/zsh", "-l", "-c", "exec \"$@\"", "duskc", "pnpm", "run", "a; rm -rf ~"]);
        assert_eq!(command_line(&["pnpm".into(), "run".into(), "it's".into()]), "pnpm run 'it'\\''s'");
    }
}
