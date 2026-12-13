//! Two ways to get somewhere fast (SPEC §2.1):
//!
//! * **Frecency Jump (`Cmd+P`)**: fuzzy search over visited locations (ranked by how often and
//!   how recently they were opened) and the files under the active pane's folder.
//! * **Go to Location (`Cmd+Shift+G`)**: type a path, `~/…`, a path relative to the active
//!   pane, or any Dusk Commander URI; `Tab` completes names. A file opens its folder with the file
//!   under the cursor; an archive file opens the archive.
//!
//! Matching runs on the I/O runtime, so large file lists never slow typing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dusk_core::{IoRuntime, frecency, search};
use dusk_vfs::{ArchiveFormat, CancellationToken, EntryKind, FileSystem, Vfs, VfsPath, VfsUri};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use tokio::sync::mpsc;

use crate::actions::*;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Ellipsis;
use crate::theme::Theme;

/// Most files `Cmd+P` lists from the active folder.
const FILE_LIMIT: usize = 100_000;
const SHOWN: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JumpMode {
    Jump,
    GoTo,
}

pub enum JumpEvent {
    /// Go there; `focus` is the item to put the cursor on.
    Go {
        uri: VfsUri,
        focus: Option<VfsPath>,
    },
    Dismissed,
}

#[derive(Clone)]
struct Item {
    uri: VfsUri,
    /// What is matched and shown.
    label: Arc<str>,
    is_dir: bool,
    /// Frecency of a visited location; 0 for files.
    visits: f64,
}

pub struct Jump {
    mode: JumpMode,
    input: Entity<TextInput>,
    vfs: Arc<Vfs>,
    /// The active pane's location: where files come from and relative paths start.
    base: VfsUri,
    home: PathBuf,
    items: Arc<Vec<Item>>,
    matches: Vec<usize>,
    selected: usize,
    /// The user picked a row with the arrows (Go to Location then goes there, not to the text).
    moved: bool,
    scanning: bool,
    error: Option<SharedString>,
    /// Go to Location: the folder whose entries are listed, and the typed name prefix.
    listed: Option<VfsUri>,
    generation: u64,
    cancel: CancellationToken,
    scroll: UniformListScrollHandle,
    /// The file walk (`Cmd+P`) and the last "go there" check.
    _tasks: Vec<Task<()>>,
    /// Replaced on every keystroke: dropping the old one cancels it.
    match_task: Option<Task<()>>,
    list_task: Option<Task<()>>,
    _changes: Subscription,
}

impl EventEmitter<JumpEvent> for Jump {}

impl Focusable for Jump {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Drop for Jump {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// A location for display: `~/src/duskc`, or the URI for archives.
pub fn pretty(uri: &VfsUri, home: &Path) -> String {
    match uri.local_path() {
        Some(p) => match p.strip_prefix(home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => p.display().to_string(),
        },
        None => uri.to_string(),
    }
}

/// What the user typed in Go to Location, as a location.
fn resolve(text: &str, base: &VfsUri, home: &Path) -> Option<VfsUri> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text == "~" || text.starts_with("~/") {
        let rest = text.trim_start_matches('~').trim_start_matches('/');
        return Some(VfsUri::local(if rest.is_empty() { home.to_path_buf() } else { home.join(rest) }));
    }
    // `user@host`, `user@host:/path` or `user@host:relative` (as scp and ssh take it): SFTP.
    if !text.contains("://") && !text.starts_with('/') && text.contains('@') {
        let (host, path) = text.split_once(':').unwrap_or((text, ""));
        if !dusk_vfs::valid_ssh_host(host) {
            return None;
        }
        // An empty or relative path is resolved against the login folder later.
        let path = path.trim();
        return Some(VfsUri::sftp(host, VfsPath::from_bytes(path.as_bytes())));
    }
    if text.starts_with('/') || text.contains(':') {
        return VfsUri::parse(text.as_bytes()).ok();
    }
    let mut uri = base.clone();
    for comp in text.split('/') {
        match comp {
            "" | "." => {}
            ".." => uri = uri.parent().unwrap_or(uri),
            name => uri = uri.join(&VfsPath::from_bytes(name)),
        }
    }
    Some(uri)
}

impl Jump {
    /// `initial` fills the field, all selected, so typing or pasting replaces it.
    pub fn new(mode: JumpMode, vfs: Arc<Vfs>, base: VfsUri, initial: &str, cx: &mut Context<Self>) -> Self {
        let placeholder = match mode {
            JumpMode::Jump => "Jump to a folder or file",
            JumpMode::GoTo => "Path, ~/folder, user@host, or a Dusk Commander location",
        };
        let input = cx.new(|cx| TextInput::new(initial, 0..initial.len(), cx).with_placeholder(placeholder).bare());
        let changes = cx.subscribe(&input, |this, _, _: &InputEvent, cx| this.changed(cx));
        let mut this = Self {
            mode,
            input,
            vfs,
            base,
            home: home(),
            items: Arc::default(),
            matches: Vec::new(),
            selected: 0,
            moved: false,
            scanning: false,
            error: None,
            listed: None,
            generation: 0,
            cancel: CancellationToken::new(),
            scroll: UniformListScrollHandle::new(),
            _tasks: Vec::new(),
            match_task: None,
            list_task: None,
            _changes: changes,
        };
        match mode {
            JumpMode::Jump => this.load_jump_items(cx),
            JumpMode::GoTo => this.changed(cx),
        }
        this
    }

    fn load_jump_items(&mut self, cx: &mut Context<Self>) {
        let home = self.home.clone();
        let mut items: Vec<Item> = frecency::ranked()
            .into_iter()
            .map(|(uri, visits)| Item { label: pretty(&uri, &home).into(), uri, is_dir: true, visits })
            .collect();
        items.truncate(5000);
        self.items = Arc::new(items);
        self.rematch(cx);
        let Some(root) = self.base.local_path().map(Path::to_path_buf) else { return };
        self.scanning = true;
        let mut rx = search::walk_files(root, false, true, FILE_LIMIT, self.cancel.clone());
        let base = self.base.clone();
        self._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(batch) = rx.recv().await {
                let new: Vec<Item> = batch
                    .into_iter()
                    .map(|rel| {
                        let uri = base.with_path(base.path().join(&VfsPath::from(rel.as_path())));
                        Item { label: rel.to_string_lossy().into_owned().into(), uri, is_dir: false, visits: 0. }
                    })
                    .collect();
                let alive = this.update(cx, |this, cx| {
                    let mut all = (*this.items).clone();
                    all.extend(new);
                    this.items = Arc::new(all);
                    this.rematch(cx);
                });
                if alive.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                cx.notify();
            });
        }));
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.moved = false;
        if self.mode == JumpMode::Jump {
            self.rematch(cx);
            return;
        }
        // Go to Location: list the folder being typed, then match the name after the last `/`.
        let text = self.input.read(cx).text().to_string();
        let dir_text = match text.rfind('/') {
            Some(i) => &text[..=i],
            None => "",
        };
        let dir = if dir_text.is_empty() { Some(self.base.clone()) } else { resolve(dir_text, &self.base, &self.home) };
        if dir != self.listed {
            self.listed = dir.clone();
            self.items = Arc::default();
            // The old matches point into the old items: drop them with it (they're rematched
            // off the UI thread, and a frame may be drawn before that finishes).
            self.matches.clear();
            self.selected = 0;
            if let Some(dir) = dir {
                self.list_folder(dir, cx);
            }
        }
        self.rematch(cx);
    }

    fn list_folder(&mut self, dir: VfsUri, cx: &mut Context<Self>) {
        let (tx, mut rx) = mpsc::channel(8);
        let vfs = self.vfs.clone();
        let cancel = self.cancel.child_token();
        let d = dir.clone();
        IoRuntime::spawn(async move {
            let _ = vfs.read_dir(&d, tx, cancel).await;
        });
        self.list_task = Some(cx.spawn(async move |this, cx| {
            let mut items = Vec::new();
            while let Some(batch) = rx.recv().await {
                for e in batch {
                    if e.meta.hidden {
                        continue;
                    }
                    let is_dir = e.meta.is_dir_like();
                    let label: Arc<str> = e.name.to_string_lossy().into_owned().into();
                    items.push(Item { uri: dir.join(&e.name), label, is_dir, visits: 0. });
                }
            }
            items.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.label.cmp(&b.label)));
            let _ = this.update(cx, |this, cx| {
                if this.listed.as_ref() == Some(&dir) {
                    this.items = Arc::new(items);
                    this.rematch(cx);
                }
            });
        }));
    }

    /// The query matched against the items.
    fn query(&self, cx: &App) -> String {
        let text = self.input.read(cx).text();
        match self.mode {
            JumpMode::Jump => text.to_string(),
            JumpMode::GoTo => text.rsplit('/').next().unwrap_or("").to_string(),
        }
    }

    fn rematch(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let (items, query, mode) = (self.items.clone(), self.query(cx), self.mode);
        let job = IoRuntime::spawn_blocking(move || match_items(&items, &query, mode));
        self.match_task = Some(cx.spawn(async move |this, cx| {
            let Ok(matches) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.matches = matches;
                if !this.moved {
                    this.selected = 0;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                this.selected = this.selected.min(this.matches.len().saturating_sub(1));
                cx.notify();
            });
        }));
    }

    fn up(&mut self, _: &PaletteUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.selected = (self.selected + self.matches.len() - 1) % self.matches.len();
            self.moved = true;
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn down(&mut self, _: &PaletteDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.selected = (self.selected + 1) % self.matches.len();
            self.moved = true;
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// `Tab` in Go to Location: completes the selected name.
    fn complete(&mut self, _: &PaletteComplete, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != JumpMode::GoTo {
            return;
        }
        let Some(item) = self.matches.get(self.selected).and_then(|&i| self.items.get(i).cloned()) else { return };
        let text = self.input.read(cx).text().to_string();
        let dir_text = text.rfind('/').map_or("", |i| &text[..=i]).to_string();
        let completed = format!("{dir_text}{}{}", item.label, if item.is_dir { "/" } else { "" });
        self.input.update(cx, |i, cx| i.set_text(&completed, cx));
    }

    fn confirm(&mut self, _: &PaletteConfirm, _: &mut Window, cx: &mut Context<Self>) {
        let picked = self.matches.get(self.selected).and_then(|&i| self.items.get(i).cloned());
        let target = match self.mode {
            JumpMode::Jump => picked.map(|i| i.uri),
            JumpMode::GoTo if self.moved => picked.map(|i| i.uri),
            JumpMode::GoTo => resolve(self.input.read(cx).text(), &self.base, &self.home),
        };
        let Some(target) = target else { return };
        self.go(target, cx);
    }

    /// Checks the target, then goes to it: folders and archives open, files open their folder.
    fn go(&mut self, target: VfsUri, cx: &mut Context<Self>) {
        let vfs = self.vfs.clone();
        let cancel = self.cancel.child_token();
        let t = target.clone();
        // `sftp://host` and `user@host:relative` are relative to the login folder: ask the
        // server where that is first (this also connects).
        let job = IoRuntime::spawn(async move {
            let t = vfs.resolve(&t, cancel.clone()).await?;
            vfs.metadata(&t, cancel).await.map(|m| (t, m))
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
            let (target, result) = match result {
                Ok((t, m)) => (t, Ok(m)),
                Err(e) => (target, Err(e)),
            };
            let _ = this.update(cx, |this, cx| match result {
                Ok(meta) if meta.is_dir_like() => cx.emit(JumpEvent::Go { uri: target, focus: None }),
                Ok(meta) => {
                    let name = target.path().file_name();
                    if let (Some(format), EntryKind::File) =
                        (name.as_ref().and_then(|n| ArchiveFormat::from_name(n.as_bytes())), &meta.kind)
                    {
                        cx.emit(JumpEvent::Go { uri: VfsUri::archive(target, format), focus: None });
                    } else if let Some((up, focus)) = target.up() {
                        cx.emit(JumpEvent::Go { uri: up, focus });
                    }
                }
                Err(e) => {
                    this.error = Some(format!("Can't go to {}: {e}", pretty(&target, &this.home)).into());
                    cx.notify();
                }
            });
        }));
    }

    fn cancel(&mut self, _: &PaletteCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(JumpEvent::Dismissed);
    }
}

/// Best matches first. Visited locations get a bonus by frecency, so a folder you use often
/// beats a file with a similar name.
fn match_items(items: &[Item], query: &str, mode: JumpMode) -> Vec<usize> {
    if query.trim().is_empty() {
        return match mode {
            // Visited locations come ranked already; files only once something is typed.
            JumpMode::Jump => (0..items.len()).filter(|&i| items[i].visits > 0.).take(SHOWN).collect(),
            JumpMode::GoTo => (0..items.len().min(SHOWN)).collect(),
        };
    }
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let s = pattern.score(Utf32Str::new(&item.label, &mut buf), &mut matcher)?;
            let bonus = if item.visits > 0. { 20 + (item.visits * 8.).min(200.) as u32 } else { 0 };
            Some((s + bonus, i))
        })
        .collect();
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| items[a.1].label.len().cmp(&items[b.1].label.len())));
    scored.truncate(SHOWN);
    scored.into_iter().map(|(_, i)| i).collect()
}

impl Render for Jump {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let count = self.matches.len();
        let (matches, items, selected) = (self.matches.clone(), self.items.clone(), self.selected);
        let entity = cx.entity().downgrade();
        let home = self.home.clone();
        let title = match self.mode {
            JumpMode::Jump => "Jump",
            JumpMode::GoTo => "Go to Location",
        };
        let hint: SharedString = match (self.mode, self.scanning) {
            (JumpMode::Jump, true) => format!("Listing files in {}…", pretty(&self.base, &home)).into(),
            (JumpMode::Jump, false) if self.base.is_local() => {
                format!("Visited folders, and files in {}", pretty(&self.base, &home)).into()
            }
            (JumpMode::Jump, false) => "Visited folders".into(),
            (JumpMode::GoTo, _) => "⇥ completes · ↩ goes there · a file opens its folder".into(),
        };
        let empty_text = match self.mode {
            JumpMode::Jump if self.input.read(cx).text().trim().is_empty() => "Folders you visit show up here",
            _ => "Nothing matches",
        };
        div()
            .key_context("Palette")
            .w(px(620.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome_bg)
            .shadow_lg()
            .overflow_hidden()
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::complete))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(title))
                    .child(div().flex_1().text_size(px(14.)).line_height(px(20.)).child(self.input.clone())),
            )
            .children(
                self.error.clone().map(|e| div().px_3().py_1().text_size(px(12.)).text_color(theme.danger).child(e)),
            )
            .child(if count == 0 {
                div().p_3().text_color(theme.text_secondary).text_size(px(12.)).child(empty_text).into_any_element()
            } else {
                uniform_list("jump", count, move |range, _, _| {
                    range
                        .map(|ix| {
                            // A stale frame (matches from items being replaced) draws a blank row.
                            let Some(item) = matches.get(ix).and_then(|&m| items.get(m)) else {
                                return div().h(px(28.)).into_any_element();
                            };
                            let active = ix == selected;
                            let entity = entity.clone();
                            let uri = item.uri.clone();
                            let kind = if item.visits > 0. {
                                "Visited"
                            } else if item.is_dir {
                                "Folder"
                            } else {
                                "File"
                            };
                            div()
                                .w_full()
                                .id(("jump", ix))
                                .h(px(28.))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .rounded(px(5.))
                                .text_size(px(13.))
                                .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                .when(!active, |d| d.hover(|s| s.bg(theme.hover_bg)))
                                .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(SharedString::from(
                                    format!(
                                        "{}{}",
                                        item.label,
                                        if item.is_dir && item.visits == 0. { "/" } else { "" }
                                    ),
                                )))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(if active { theme.on_accent } else { theme.text_tertiary })
                                        .child(kind),
                                )
                                .on_click(move |_, _, cx| {
                                    let uri = uri.clone();
                                    let _ = entity.update(cx, |this, cx| this.go(uri, cx));
                                })
                                .into_any_element()
                        })
                        .collect()
                })
                .track_scroll(self.scroll.clone())
                .px_1()
                .h(px((count.min(12) * 28 + 8) as f32))
                .py_1()
                .into_any_element()
            })
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .child(hint),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_typed_locations() {
        let home = Path::new("/Users/me");
        let base = VfsUri::local(Path::new("/src/duskc"));
        assert_eq!(resolve("~", &base, home), Some(VfsUri::local(home)));
        assert_eq!(resolve("~/Downloads", &base, home), Some(VfsUri::local(Path::new("/Users/me/Downloads"))));
        assert_eq!(resolve("/etc", &base, home), Some(VfsUri::local(Path::new("/etc"))));
        assert_eq!(resolve("../x/./y", &base, home), Some(VfsUri::local(Path::new("/src/x/y"))));
        let zip = resolve("zip:local:///a/b.zip!/etc", &base, home).unwrap();
        assert_eq!(zip.scheme(), "zip");
        assert_eq!(resolve("  ", &base, home), None);
        assert_eq!(resolve("miro@nas", &base, home), Some(VfsUri::sftp("miro@nas", VfsPath::from_bytes(""))));
        assert_eq!(resolve("miro@nas:/srv", &base, home), Some(VfsUri::sftp("miro@nas", Path::new("/srv"))));
        assert_eq!(resolve("sftp://nas/srv", &base, home), Some(VfsUri::sftp("nas", Path::new("/srv"))));
        assert_eq!(pretty(&VfsUri::local(Path::new("/Users/me/src")), home), "~/src");
    }

    #[test]
    fn visited_folders_beat_similar_files() {
        let item = |label: &str, visits: f64| Item {
            uri: VfsUri::local(Path::new("/")),
            label: label.into(),
            is_dir: visits > 0.,
            visits,
        };
        let items = vec![item("src/dusk_ui/src/pane.rs", 0.), item("~/src/duskc", 6.), item("docs/duskc.md", 0.)];
        let m = match_items(&items, "duskc", JumpMode::Jump);
        assert_eq!(m[0], 1);
        assert_eq!(match_items(&items, "", JumpMode::Jump), vec![1]);
    }
}
