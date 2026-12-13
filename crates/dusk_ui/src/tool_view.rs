//! The list views of SPEC §2.11 (M13 parts 3–4), each a tab mode over its folder like the
//! Scripts view:
//!
//! * **Dependencies** (`deps://`, `Cmd+K E`): the project's direct dependencies — declared range,
//!   locked and installed version, and what doesn't line up. Newer versions from the registry
//!   only after `O` (opt-in, per project).
//! * **Homebrew** (`brew://`, `Cmd+K B`): installed formulae and casks from Homebrew's own JSON
//!   files, with size, outdated status and why each is installed.
//! * **Build-Folder Cleanup** (`Cmd+K X`): build and dependency folders under this folder (and,
//!   with `C`, the macOS developer caches), largest first; marked ones go to the Trash.
//! * **Local Ports** (`ports://`, `Cmd+K L`): listening TCP/UDP ports with their process.
//!
//! Package changes are never run here: `U` (update), `Cmd+Backspace` (remove) and `I` (install)
//! open a terminal tab with the command typed in, for the user to run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dusk_core::IoRuntime;
use dusk_core::ports::Listener;
use dusk_projects::brew::{BrewKind, Installed};
use dusk_projects::cleanup::Candidate;
use dusk_projects::deps::Dependency;
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::theme::Ellipsis;
use crate::theme::Theme;

/// Narrowest a data column gets.
const MIN_COLUMN: f32 = 44.;
/// Narrowest the name column gets.
const MIN_NAME: f32 = 110.;
/// Preferred width of the flag column ("out of sync", "not installed").
const FLAG_WIDTH: f32 = 110.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolKind {
    Deps,
    Brew,
    Cleanup,
    Ports,
}

impl ToolKind {
    /// Column widths after the name column (a flag column follows them).
    /// Preferred widths of the columns between the name and the flag. In a narrow pane they
    /// shrink (to [`MIN_COLUMN`]) before the name drops below [`MIN_NAME`].
    fn widths(self) -> &'static [f32] {
        match self {
            Self::Deps => &[120., 110., 110.],
            Self::Brew => &[150., 80., 80.],
            Self::Cleanup => &[160., 110., 80.],
            Self::Ports => &[110., 190., 260.],
        }
    }

    /// Column titles: the name column, the columns of [`Self::widths`], then the flag.
    fn columns(self) -> (&'static str, &'static [&'static str], &'static str) {
        match self {
            Self::Deps => ("Package", &["Declared", "Locked", "Installed"], ""),
            Self::Brew => ("Name", &["Installed", "Size", "Used by"], "Status"),
            Self::Cleanup => ("Folder", &["Project", "Last changed", "Size"], ""),
            Self::Ports => ("Port", &["Address", "Process", "Folder or container"], ""),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Deps => "Dependencies",
            Self::Brew => "Homebrew",
            Self::Cleanup => "Build-Folder Cleanup",
            Self::Ports => "Local Ports",
        }
    }

    /// The tab's short title.
    pub fn tab_title(self) -> &'static str {
        match self {
            Self::Deps => "Dependencies",
            Self::Brew => "Homebrew",
            Self::Cleanup => "Cleanup",
            Self::Ports => "Ports",
        }
    }

    /// The session's view note.
    pub fn note(self) -> &'static str {
        match self {
            Self::Deps => "deps",
            Self::Brew => "brew",
            Self::Cleanup => "cleanup",
            Self::Ports => "ports",
        }
    }

    pub fn from_note(note: &str) -> Option<Self> {
        [Self::Deps, Self::Brew, Self::Cleanup, Self::Ports].into_iter().find(|k| k.note() == note)
    }
}

#[derive(Clone)]
pub enum Item {
    Dep(Dependency),
    Brew(Installed),
    Clean(Candidate),
    Port(Listener),
}

pub enum ToolEvent {
    /// The item under the cursor, for the Detail tab (`open`: even if it was closed).
    Show { item: Box<Item>, open: bool },
    /// `Enter`: this folder in the pane.
    Open(PathBuf),
    /// A package change, typed into a terminal tab in `dir` for the user to run.
    Command { dir: PathBuf, argv: Vec<String> },
    /// Marked folders to move to the Trash (after confirmation).
    Trash(Vec<(PathBuf, u64)>),
    /// `k`: stop a process (after confirmation).
    Signal { pid: i32, name: String },
    /// `O` in the Dependency view: the user opted this project in to registry checks.
    CheckedRegistry(PathBuf),
}

/// A row's name, its columns, and a flag (`true`: a problem).
type Cells = (String, Vec<String>, Option<(String, bool)>);

#[derive(Clone)]
enum Row {
    Header(SharedString, usize),
    Item(usize),
}

pub struct ToolView {
    kind: ToolKind,
    focus: FocusHandle,
    dir: PathBuf,
    engines: Option<Arc<dusk_docker::Engines>>,
    items: Arc<Vec<Item>>,
    rows: Arc<Vec<Row>>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    loaded: bool,
    busy: Option<&'static str>,
    /// The project's root and label (Dependencies).
    project: Option<(PathBuf, String)>,
    /// Newer versions from the registry (Dependencies, opt-in).
    latest: Arc<BTreeMap<String, String>>,
    /// Sizes on disk (Homebrew), filled in after the list.
    sizes: Arc<HashMap<String, u64>>,
    /// Folders marked for the Trash (Cleanup).
    marked: HashSet<PathBuf>,
    /// The macOS developer caches are listed too (Cleanup).
    caches: bool,
    /// Ports forwarded by a container engine: port → container (Ports).
    containers: Arc<HashMap<u16, String>>,
    cancel: Arc<AtomicBool>,
    _task: Option<gpui::Task<()>>,
    _extra: Option<gpui::Task<()>>,
}

impl EventEmitter<ToolEvent> for ToolView {}

impl Focusable for ToolView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ToolView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn home() -> PathBuf {
    dusk_projects::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

impl ToolView {
    pub fn new(
        kind: ToolKind,
        dir: PathBuf,
        engines: Option<Arc<dusk_docker::Engines>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = ToolView {
            kind,
            focus: cx.focus_handle(),
            dir,
            engines,
            items: Arc::default(),
            rows: Arc::default(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
            loaded: false,
            busy: None,
            project: None,
            latest: Arc::default(),
            sizes: Arc::default(),
            marked: HashSet::new(),
            caches: false,
            containers: Arc::default(),
            cancel: Arc::default(),
            _task: None,
            _extra: None,
        };
        view.reload(cx);
        view
    }

    pub fn kind(&self) -> ToolKind {
        self.kind
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn project_root(&self) -> Option<&Path> {
        self.project.as_ref().map(|(r, _)| r.as_path())
    }

    /// Reads everything again (`Cmd+R`, reopening the view).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        let cancel = self.cancel.clone();
        self.busy = Some("Reading…");
        self._extra = None;
        let (kind, dir, caches) = (self.kind, self.dir.clone(), self.caches);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<Item>>();
        let job = IoRuntime::spawn_blocking(move || -> (Vec<Item>, Option<(PathBuf, String)>) {
            let home = home();
            match kind {
                ToolKind::Deps => {
                    let Some(p) = dusk_projects::detect(&dir, &home) else { return (Vec::new(), None) };
                    let deps = dusk_projects::deps::list(&p, &home);
                    let label = format!("{} · {}", p.name(), p.badge());
                    (deps.into_iter().map(Item::Dep).collect(), Some((p.root.clone(), label)))
                }
                ToolKind::Brew => {
                    let Some(prefix) = dusk_projects::deps::brew_prefix() else { return (Vec::new(), None) };
                    let all = dusk_projects::brew::installed(&prefix, &home);
                    (all.into_iter().map(Item::Brew).collect(), Some((prefix.clone(), prefix.display().to_string())))
                }
                ToolKind::Cleanup => {
                    let found = dusk_projects::cleanup::scan(&dir, &home, caches, &cancel, |first| {
                        let _ = tx.send(first.into_iter().map(Item::Clean).collect());
                    });
                    (found.into_iter().map(Item::Clean).collect(), None)
                }
                ToolKind::Ports => (dusk_core::ports::listeners().into_iter().map(Item::Port).collect(), None),
            }
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            // Cleanup: show the folders while their sizes are still counted.
            let early = async {
                while let Some(first) = rx.recv().await {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = Some("Measuring…");
                        this.set_items(first, cx);
                    });
                }
            };
            let (result, ()) = futures_util::future::join(job, early).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.loaded = true;
                match result {
                    Ok((items, project)) => {
                        this.project = project;
                        this.set_items(items, cx);
                        this.after_load(cx);
                    }
                    Err(e) => tracing::warn!(error = %e, view = this.kind.note(), "reading failed"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Follow-up reads that would slow the list: Homebrew sizes, container ports.
    fn after_load(&mut self, cx: &mut Context<Self>) {
        match self.kind {
            ToolKind::Brew => {
                let kegs: Vec<Installed> = self
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Brew(b) => Some(b.clone()),
                        _ => None,
                    })
                    .collect();
                let cancel = self.cancel.clone();
                let job = IoRuntime::spawn_blocking(move || {
                    let mut sizes = HashMap::new();
                    for keg in kegs {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        sizes.insert(keg.name.clone(), keg.disk_usage());
                    }
                    sizes
                });
                self.busy = Some("Measuring…");
                self._extra = Some(cx.spawn(async move |this, cx| {
                    let sizes = job.await.unwrap_or_default();
                    let _ = this.update(cx, |this, cx| {
                        this.sizes = Arc::new(sizes);
                        this.busy = None;
                        cx.notify();
                    });
                }));
            }
            ToolKind::Ports => {
                let wanted = self.items.iter().any(|i| matches!(i, Item::Port(l) if l.is_container_engine()));
                let Some(engines) = self.engines.clone().filter(|_| wanted) else { return };
                let job = IoRuntime::spawn(async move {
                    let mut map = HashMap::new();
                    let endpoints =
                        tokio::task::spawn_blocking(dusk_docker::endpoint::discover).await.unwrap_or_default();
                    for e in endpoints.into_iter().filter(|e| e.socket().is_some()) {
                        let Ok(docker) = engines.client(&e).await else { continue };
                        let Ok(snap) = dusk_docker::client::snapshot(&docker).await else { continue };
                        for c in snap.containers {
                            for p in c.ports.iter().filter_map(|p| p.public) {
                                map.entry(p).or_insert_with(|| c.name.clone());
                            }
                        }
                    }
                    map
                });
                self._extra = Some(cx.spawn(async move |this, cx| {
                    let Ok(map) = job.await else { return };
                    let _ = this.update(cx, |this, cx| {
                        this.containers = Arc::new(map);
                        cx.notify();
                    });
                }));
            }
            _ => {}
        }
    }

    fn key(item: &Item) -> String {
        match item {
            Item::Dep(d) => format!("{:?}:{}", d.kind, d.name),
            Item::Brew(b) => format!("{:?}:{}", b.kind, b.name),
            Item::Clean(c) => c.path.display().to_string(),
            Item::Port(l) => format!("{}:{}:{}", l.port, l.udp, l.pid),
        }
    }

    fn section(item: &Item) -> String {
        match item {
            Item::Dep(d) => format!("{} · {}", d.manager, d.kind.label()),
            Item::Brew(b) if b.kind == BrewKind::Cask => "casks".into(),
            Item::Brew(b) if b.on_request => "formulae installed on request".into(),
            Item::Brew(_) => "formulae installed as dependencies".into(),
            Item::Clean(c) if c.cache => "macOS developer caches".into(),
            Item::Clean(_) => "build and dependency folders".into(),
            Item::Port(l) if l.udp => "UDP".into(),
            Item::Port(_) => "TCP".into(),
        }
    }

    fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        let keep = self.item().map(Self::key);
        let mut sections: Vec<String> = Vec::new();
        for i in &items {
            let s = Self::section(i);
            if !sections.contains(&s) {
                sections.push(s);
            }
        }
        if self.kind == ToolKind::Brew {
            // On request first, then dependencies, then casks.
            sections.sort_by_key(|s| (s == "casks", s.contains("dependencies")));
        }
        let mut rows = Vec::new();
        for s in sections {
            let ix: Vec<usize> = (0..items.len()).filter(|&i| Self::section(&items[i]) == s).collect();
            rows.push(Row::Header(s.into(), ix.len()));
            rows.extend(ix.into_iter().map(Row::Item));
        }
        let paths: HashSet<PathBuf> = items
            .iter()
            .filter_map(|i| match i {
                Item::Clean(c) => Some(c.path.clone()),
                _ => None,
            })
            .collect();
        self.marked.retain(|p| paths.contains(p));
        self.items = Arc::new(items);
        self.rows = Arc::new(rows);
        self.cursor = (0..self.rows.len())
            .find(|&i| keep.is_some() && self.item_at(i).map(Self::key) == keep)
            .or_else(|| (0..self.rows.len()).find(|&i| self.item_at(i).is_some()))
            .unwrap_or(0);
        self.emit(false, cx);
        cx.notify();
    }

    fn item_at(&self, ix: usize) -> Option<&Item> {
        match self.rows.get(ix)? {
            Row::Header(..) => None,
            Row::Item(i) => self.items.get(*i),
        }
    }

    fn item(&self) -> Option<&Item> {
        self.item_at(self.cursor)
    }

    fn emit(&self, open: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.item() {
            cx.emit(ToolEvent::Show { item: Box::new(item.clone()), open });
        }
    }

    fn move_to(&mut self, to: usize, down: bool, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let to = to.min(n - 1);
        let valid = |i: &usize| self.item_at(*i).is_some();
        let found = if down {
            (to..n).find(valid).or_else(|| (0..to).rev().find(valid))
        } else {
            (0..=to).rev().find(valid).or_else(|| (to..n).find(valid))
        };
        let Some(to) = found else { return };
        if to != self.cursor {
            self.cursor = to;
            self.scroll.scroll_to_item(to, ScrollStrategy::Center);
            self.emit(false, cx);
            cx.notify();
        }
    }

    fn up(&mut self, _: &ToolUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(1), false, cx);
    }

    fn down(&mut self, _: &ToolDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 1, true, cx);
    }

    fn home(&mut self, _: &ToolHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, cx);
    }

    fn end(&mut self, _: &ToolEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(usize::MAX, false, cx);
    }

    fn page_up(&mut self, _: &ToolPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(20), false, cx);
    }

    fn page_down(&mut self, _: &ToolPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 20, true, cx);
    }

    fn refresh(&mut self, _: &ToolRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    /// `Enter`: the item's folder in the pane.
    fn open(&mut self, _: &ToolOpen, _: &mut Window, cx: &mut Context<Self>) {
        let path = match self.item() {
            Some(Item::Dep(d)) => d.path.clone(),
            Some(Item::Brew(b)) => Some(b.path.clone()),
            Some(Item::Clean(c)) => Some(c.path.clone()),
            Some(Item::Port(l)) => l.cwd.clone(),
            None => None,
        };
        if let Some(path) = path {
            cx.emit(ToolEvent::Open(path));
        }
    }

    /// `Space`: marks a folder (Cleanup), else shows the Detail tab.
    fn toggle(&mut self, _: &ToolToggle, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Item::Clean(c)) = self.item() {
            let p = c.path.clone();
            if !self.marked.remove(&p) {
                self.marked.insert(p);
            }
            self.move_to(self.cursor + 1, true, cx);
            cx.notify();
        } else {
            self.emit(true, cx);
        }
    }

    fn mark_all(&mut self, _: &ToolMarkAll, _: &mut Window, cx: &mut Context<Self>) {
        let all: HashSet<PathBuf> = self
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Clean(c) => Some(c.path.clone()),
                _ => None,
            })
            .collect();
        self.marked = if self.marked == all { HashSet::new() } else { all };
        cx.notify();
    }

    /// `C` (Cleanup): list the macOS developer caches too, or not.
    fn toggle_caches(&mut self, _: &ToolToggleCaches, _: &mut Window, cx: &mut Context<Self>) {
        if self.kind == ToolKind::Cleanup {
            self.caches = !self.caches;
            self.reload(cx);
        }
    }

    /// Drops folders that went to the Trash.
    pub fn forget(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let items: Vec<Item> =
            self.items.iter().filter(|i| !matches!(i, Item::Clean(c) if paths.contains(&c.path))).cloned().collect();
        self.set_items(items, cx);
    }

    /// The directory a package command runs in.
    fn command_dir(&self) -> PathBuf {
        match self.kind {
            ToolKind::Deps => self.project_root().map(Path::to_path_buf).unwrap_or_else(|| self.dir.clone()),
            _ => home(),
        }
    }

    fn command(&self, action: &str, all: bool, cx: &mut Context<Self>) {
        let (manager, name, cask) = match self.item() {
            Some(Item::Dep(d)) => (d.manager.clone(), d.name.clone(), false),
            Some(Item::Brew(b)) => ("brew".to_string(), b.name.clone(), b.kind == BrewKind::Cask),
            _ => return,
        };
        let Some(mut argv) = dusk_projects::deps::change_command(&manager, action, (!all).then_some(name.as_str()))
        else {
            return;
        };
        if cask && !all {
            argv.insert(argv.len() - 1, "--cask".into());
        }
        cx.emit(ToolEvent::Command { dir: self.command_dir(), argv });
    }

    fn update(&mut self, _: &ToolUpdate, _: &mut Window, cx: &mut Context<Self>) {
        self.command("update", false, cx);
    }

    fn update_all(&mut self, _: &ToolUpdateAll, _: &mut Window, cx: &mut Context<Self>) {
        self.command("update", true, cx);
    }

    fn install(&mut self, _: &ToolInstall, _: &mut Window, cx: &mut Context<Self>) {
        if self.kind == ToolKind::Deps {
            self.command("install", true, cx);
        }
    }

    /// `Cmd+Backspace`: remove a package (typed into a terminal) or trash marked folders.
    fn remove(&mut self, _: &ToolRemove, _: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            ToolKind::Cleanup => {
                let mut picked: Vec<(PathBuf, u64)> = self
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Clean(c) if self.marked.contains(&c.path) => Some((c.path.clone(), c.size)),
                        _ => None,
                    })
                    .collect();
                if picked.is_empty()
                    && let Some(Item::Clean(c)) = self.item()
                {
                    picked.push((c.path.clone(), c.size));
                }
                if !picked.is_empty() {
                    cx.emit(ToolEvent::Trash(picked));
                }
            }
            ToolKind::Deps | ToolKind::Brew => self.command("remove", false, cx),
            ToolKind::Ports => {}
        }
    }

    fn kill(&mut self, _: &ToolKill, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Item::Port(l)) = self.item() {
            cx.emit(ToolEvent::Signal { pid: l.pid, name: l.process.clone() });
        }
    }

    /// `O` (Dependencies): newer versions from the registry — the one network check, opt-in.
    fn check(&mut self, _: &ToolCheckRegistry, _: &mut Window, cx: &mut Context<Self>) {
        self.check_registry(cx);
    }

    pub fn check_registry(&mut self, cx: &mut Context<Self>) {
        if self.kind != ToolKind::Deps || self.busy.is_some() && self.loaded {
            return;
        }
        let deps: Vec<Dependency> = self
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Dep(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        if let Some(root) = self.project_root() {
            cx.emit(ToolEvent::CheckedRegistry(root.to_path_buf()));
        }
        let cancel = self.cancel.clone();
        let job = IoRuntime::spawn_blocking(move || dusk_projects::deps::latest_versions(&deps, &cancel));
        self.busy = Some("Checking the registry…");
        self._extra = Some(cx.spawn(async move |this, cx| {
            let latest = job.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.latest = Arc::new(latest);
                this.busy = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Checks the registry once the list is read (the project was opted in before).
    pub fn check_when_loaded(&mut self, cx: &mut Context<Self>) {
        if self.loaded {
            self.check_registry(cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                let Ok(done) = this.update(cx, |this, cx| {
                    if this.loaded {
                        this.check_registry(cx);
                    }
                    this.loaded
                }) else {
                    return;
                };
                if done {
                    return;
                }
            }
        })
        .detach();
    }

    fn click(&mut self, ix: usize, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.item_at(ix).is_none() {
            return;
        }
        self.cursor = ix;
        if count >= 2 {
            self.open(&ToolOpen, window, cx);
        } else {
            self.emit(true, cx);
        }
        cx.notify();
    }

    /// The row's cells: name, up to four columns, and a flag (`true`: a problem).
    fn cells(&self, item: &Item) -> Cells {
        match item {
            Item::Dep(d) => {
                let newer = self
                    .latest
                    .get(&d.name)
                    .filter(|l| d.locked.as_deref().is_none_or(|v| !v.split(", ").any(|v| v == l.as_str())));
                let flag = if d.state.is_problem() {
                    Some((d.state.label().to_string(), true))
                } else if let Some(l) = newer {
                    Some((format!("newer {l}"), false))
                } else if d.state == dusk_projects::deps::DepState::Local {
                    Some(("local".into(), false))
                } else {
                    None
                };
                let dash = || "–".to_string();
                (
                    d.name.clone(),
                    vec![
                        d.declared.clone(),
                        d.locked.clone().unwrap_or_else(dash),
                        d.installed.clone().unwrap_or_else(dash),
                    ],
                    flag,
                )
            }
            Item::Brew(b) => {
                let size = self.sizes.get(&b.name).map(|s| crate::format::size(*s)).unwrap_or_default();
                let flag = b.outdated().then(|| (format!("outdated → {}", b.latest.as_deref().unwrap_or("?")), true));
                let used = if b.used_by.is_empty() { String::new() } else { format!("used by {}", b.used_by.len()) };
                (b.name.clone(), vec![b.versions.join(", "), size, used], flag)
            }
            Item::Clean(c) => {
                let shown = c
                    .path
                    .strip_prefix(&self.dir)
                    .ok()
                    .filter(|p| !c.cache && !p.as_os_str().is_empty())
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| tilde(&c.path));
                let when = c.modified.map(|t| crate::format::modified(t, crate::format::now())).unwrap_or_default();
                let size = if c.size == 0 && self.busy.is_some() { "…".into() } else { crate::format::size(c.size) };
                let mark = if self.marked.contains(&c.path) { "[x] " } else { "[ ] " };
                (format!("{mark}{shown}"), vec![c.owner.clone(), when, size], None)
            }
            Item::Port(l) => {
                let what = match self.containers.get(&l.port).filter(|_| l.is_container_engine()) {
                    Some(c) => format!("container {c}"),
                    None => l.cwd.as_ref().map(|p| tilde(p)).unwrap_or_default(),
                };
                let flag = (!l.loopback() && l.address == "*").then(|| ("all interfaces".to_string(), false));
                (
                    format!("{}{}", l.port, if l.udp { "/udp" } else { "" }),
                    vec![l.address.clone(), format!("{} ({})", l.process, l.pid), what],
                    flag,
                )
            }
        }
    }

    fn hint(&self) -> String {
        let more = match self.kind {
            ToolKind::Deps => {
                "↩ open folder · U update · ⇧U update all · I install · ⌘⌫ remove (typed into a terminal) · O check registry"
            }
            ToolKind::Brew => "↩ open in pane · U upgrade · ⇧U upgrade all · ⌘⌫ uninstall (typed into a terminal)",
            ToolKind::Cleanup if self.caches => {
                "Space mark · ⌘A mark all · ⌘⌫ move to the Trash · C hide developer caches · ↩ open"
            }
            ToolKind::Cleanup => "Space mark · ⌘A mark all · ⌘⌫ move to the Trash · C show developer caches · ↩ open",
            ToolKind::Ports => "↩ go to its folder · K stop the process (asks first)",
        };
        format!("{more} · ⌘R refresh · esc close")
    }

    fn empty_message(&self) -> String {
        match self.kind {
            ToolKind::Deps if self.project.is_none() => format!(
                "No project here: no package.json, Cargo.toml or Brewfile in {} or above it.",
                self.dir.display()
            ),
            ToolKind::Deps => "This project declares no dependencies.".into(),
            ToolKind::Brew if self.project.is_none() => {
                "Homebrew isn't installed (no /opt/homebrew or /usr/local Cellar).".into()
            }
            ToolKind::Brew => "Nothing is installed with Homebrew.".into(),
            ToolKind::Cleanup => format!(
                "No build or dependency folders under {}{}.",
                self.dir.display(),
                if self.caches { "" } else { " (C lists the macOS developer caches)" }
            ),
            ToolKind::Ports => "No process of yours is listening on a port.".into(),
        }
    }
}

fn tilde(p: &Path) -> String {
    match dusk_projects::home_dir().and_then(|h| p.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

impl Render for ToolView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.contains_focused(window, cx);
        let subtitle = match (&self.project, self.kind) {
            (Some((_, label)), ToolKind::Deps | ToolKind::Brew) => label.clone(),
            (_, ToolKind::Ports) => String::new(),
            _ => tilde(&self.dir),
        };
        let summary = match self.kind {
            ToolKind::Cleanup => {
                let total: u64 = self.items.iter().map(|i| if let Item::Clean(c) = i { c.size } else { 0 }).sum();
                let marked: u64 = self
                    .items
                    .iter()
                    .map(|i| match i {
                        Item::Clean(c) if self.marked.contains(&c.path) => c.size,
                        _ => 0,
                    })
                    .sum();
                if self.marked.is_empty() {
                    format!("{} in all", crate::format::size(total))
                } else {
                    format!("{} marked of {}", crate::format::size(marked), crate::format::size(total))
                }
            }
            ToolKind::Deps => {
                let n = self.items.iter().filter(|i| matches!(i, Item::Dep(d) if d.state.is_problem())).count();
                if n > 0 { format!("{n} to look at") } else { String::new() }
            }
            ToolKind::Brew => {
                let n = self.items.iter().filter(|i| matches!(i, Item::Brew(b) if b.outdated())).count();
                if n > 0 { format!("{n} outdated") } else { String::new() }
            }
            ToolKind::Ports => String::new(),
        };
        let header = div()
            .flex_shrink_0()
            .px_3()
            .pt_2()
            .pb_1()
            .border_b_1()
            .border_color(theme.separator)
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .child(div().font_weight(gpui::FontWeight::MEDIUM).child(self.kind.title()))
            .child(div().min_w_0().overflow_hidden().ellipsis().text_color(theme.text_secondary).child(subtitle))
            .child(div().flex_1())
            .child(div().text_size(px(11.)).text_color(theme.text_tertiary).child(summary))
            .when_some(self.busy, |d, b| d.child(div().text_size(px(11.)).text_color(theme.text_tertiary).child(b)))
            .child(
                div()
                    .id("tool-close")
                    .px_1()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.hover_bg).text_color(theme.text))
                    .child("✕")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Back), cx)),
            );
        let body = if self.rows.is_empty() {
            let text = if self.loaded { self.empty_message() } else { "Reading…".into() };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(px(12.))
                .text_color(theme.text_tertiary)
                .child(text)
                .into_any_element()
        } else {
            let rows = self.rows.clone();
            let cursor = self.cursor;
            let view = cx.entity().downgrade();
            let cells: Arc<Vec<Option<Cells>>> =
                Arc::new((0..rows.len()).map(|i| self.item_at(i).map(|item| self.cells(item))).collect());
            let widths = self.kind.widths();
            uniform_list("tool-rows", rows.len(), move |range, _, _| {
                range
                    .map(|ix| {
                        let Some((name, cols, flag)) = cells[ix].clone() else {
                            let Row::Header(title, n) = &rows[ix] else { return div().into_any_element() };
                            return div()
                                .w_full()
                                .h(px(24.))
                                .px_3()
                                .flex()
                                .items_end()
                                .pb(px(3.))
                                .gap_2()
                                .text_size(px(11.))
                                .text_color(theme.text_tertiary)
                                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_uppercase()))
                                .child(n.to_string())
                                .into_any_element();
                        };
                        let solid = ix == cursor && focused;
                        let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                        let view = view.clone();
                        // Columns shrink together in a narrow pane (header alike), each to an
                        // ellipsis; the name keeps the most room.
                        let cell = |text: String, w: f32| {
                            div()
                                .w(px(w))
                                .flex_shrink()
                                .min_w(px(MIN_COLUMN))
                                .overflow_hidden()
                                .ellipsis()
                                .text_size(px(11.))
                                .text_color(secondary)
                                .child(text)
                        };
                        let mut row = div()
                            .id(("tool-row", ix))
                            .w_full()
                            .h(px(24.))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_size(px(12.))
                            .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                            .when(!solid && ix == cursor, |d| d.bg(theme.hover_bg))
                            .on_click(move |e, window, cx| {
                                let count = e.click_count();
                                let _ = view.update(cx, |v, cx| {
                                    window.focus(&v.focus);
                                    v.click(ix, count, window, cx);
                                });
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(MIN_NAME))
                                    .overflow_hidden()
                                    .ellipsis()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(name),
                            );
                        for (text, w) in cols.into_iter().zip(widths.iter().copied().chain(std::iter::repeat(100.))) {
                            row = row.child(cell(text, w));
                        }
                        let (flag_text, problem) = flag.unwrap_or_default();
                        let color = if solid {
                            theme.on_accent
                        } else if problem {
                            theme.warning_text
                        } else {
                            theme.text_tertiary
                        };
                        row.child(
                            div()
                                .w(px(FLAG_WIDTH))
                                .flex_shrink()
                                .min_w(px(MIN_COLUMN))
                                .overflow_hidden()
                                .ellipsis()
                                .text_size(px(11.))
                                .text_color(color)
                                .child(if problem { format!("! {flag_text}") } else { flag_text }),
                        )
                        .into_any_element()
                    })
                    .collect()
            })
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };
        div()
            .key_context("ToolView")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::toggle))
            .on_action(cx.listener(Self::mark_all))
            .on_action(cx.listener(Self::toggle_caches))
            .on_action(cx.listener(Self::update))
            .on_action(cx.listener(Self::update_all))
            .on_action(cx.listener(Self::install))
            .on_action(cx.listener(Self::remove))
            .on_action(cx.listener(Self::kill))
            .on_action(cx.listener(Self::check))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .child(header)
            .when(!self.rows.is_empty(), |d| {
                let (name, cols, flag) = self.kind.columns();
                let cell = |text: &'static str, w: f32| {
                    div().w(px(w)).flex_shrink().min_w(px(MIN_COLUMN)).overflow_hidden().ellipsis().child(text)
                };
                let mut row = div()
                    .w_full()
                    .flex_shrink_0()
                    .h(px(22.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .child(div().flex_1().min_w(px(MIN_NAME)).child(name));
                for (text, w) in cols.iter().zip(self.kind.widths()) {
                    row = row.child(cell(text, *w));
                }
                d.child(row.child(cell(flag, FLAG_WIDTH)))
            })
            .child(body)
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .overflow_hidden()
                    .ellipsis()
                    .child(self.hint()),
            )
    }
}
