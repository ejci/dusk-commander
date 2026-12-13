//! The Git view (SPEC §2.4) in a pane tab, over its folder: **Changes** (`git-status://`,
//! `Cmd+K G`) groups what's staged, unstaged, untracked and conflicted; **History**
//! (`git-log://`, `Cmd+K H`) lists the commits reachable from HEAD. The focused change's diff
//! or commit shows in a Detail tab over the other pane (`git_ws.rs`, `git_detail.rs`).
//!
//! Read-only: everything comes from `dusk_git` on the I/O runtime.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dusk_core::IoRuntime;
use dusk_git::{Change, Commit, Group, Options, Repo, RepoStatus};
use dusk_vfs::{CancellationToken, FileSystem, VfsUri};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Task, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

/// Commits listed in History.
const LOG_LIMIT: usize = 5000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Changes,
    History,
}

impl Section {
    fn index(self) -> usize {
        match self {
            Section::Changes => 0,
            Section::History => 1,
        }
    }
}

pub enum GitEvent {
    /// The focused change: its diff goes in the Detail tab (`open`: even if it was closed).
    ShowChange {
        change: Change,
        open: bool,
    },
    ShowCommit {
        id: String,
        open: bool,
    },
    /// `Enter` on a change: the file in its folder, in this pane.
    OpenFile(PathBuf),
    /// `Enter` / `Shift+Enter` on a commit: its tree as `git-tree://`, in a new tab here or
    /// in the other pane.
    MountCommit {
        id: String,
        other_pane: bool,
    },
}

#[derive(Clone, Copy)]
enum Row {
    Header(Group, usize),
    Change(usize),
}

/// What `F5` and Copy as LLM Context act on: the marked changes (or the cursor's), as
/// files in the working tree. Shared with the pane that hosts the view.
pub type Picks = Arc<Mutex<Vec<(VfsUri, bool)>>>;

pub struct GitView {
    focus: FocusHandle,
    repo: Repo,
    options: Options,
    fs: Arc<dyn FileSystem>,
    section: Section,
    status: Option<Arc<RepoStatus>>,
    changes: Arc<Vec<Change>>,
    rows: Arc<Vec<Row>>,
    marked: HashSet<(Group, PathBuf)>,
    commits: Arc<Vec<Commit>>,
    more: bool,
    history_loaded: bool,
    log_loading: bool,
    error: Option<String>,
    loading: bool,
    cursors: [usize; 2],
    scrolls: [UniformListScrollHandle; 2],
    picks: Picks,
    detail_open: bool,
    last_focus: Option<String>,
    cancel: Arc<AtomicBool>,
    _scan: Option<Task<()>>,
    _log: Option<Task<()>>,
    watch: Option<(CancellationToken, Task<()>)>,
}

impl EventEmitter<GitEvent> for GitView {}

impl Focusable for GitView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for GitView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some((c, _)) = &self.watch {
            c.cancel();
        }
    }
}

impl GitView {
    pub fn new(
        repo: Repo,
        fs: Arc<dyn FileSystem>,
        options: Options,
        section: Section,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            repo,
            options,
            fs,
            section,
            status: None,
            changes: Arc::default(),
            rows: Arc::default(),
            marked: HashSet::new(),
            commits: Arc::default(),
            more: false,
            history_loaded: false,
            log_loading: false,
            error: None,
            loading: true,
            cursors: [0; 2],
            scrolls: Default::default(),
            picks: Picks::default(),
            detail_open: true,
            last_focus: None,
            cancel: Arc::new(AtomicBool::new(false)),
            _scan: None,
            _log: None,
            watch: None,
        };
        this.scan(cx);
        if section == Section::History {
            this.load_log(cx);
        }
        this.watch_git_dir(cx);
        this
    }

    pub fn picks(&self) -> Picks {
        self.picks.clone()
    }

    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    pub fn title(&self) -> &'static str {
        match self.section {
            Section::Changes => "Git Changes",
            Section::History => "Git History",
        }
    }

    /// The workspace closed the Detail tab (or a file opened over it).
    pub fn detail_closed(&mut self) {
        self.detail_open = false;
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn set_section(&mut self, s: Section, cx: &mut Context<Self>) {
        self.section = s;
        if s == Section::History && !self.history_loaded {
            self.load_log(cx);
        }
        self.last_focus = None;
        self.focus_changed(cx);
        cx.notify();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let (repo, options, cancel) = (self.repo.clone(), self.options, self.cancel.clone());
        let job = IoRuntime::spawn_blocking(move || dusk_git::scan_shared(&repo, options, cancel, Duration::ZERO));
        self._scan = Some(cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(status) => {
                        this.error = None;
                        this.changes = Arc::new(status.changes());
                        this.status = Some(status);
                        this.rebuild();
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => this.error = Some(e),
                }
                this.focus_changed(cx);
                cx.notify();
            });
        }));
    }

    fn load_log(&mut self, cx: &mut Context<Self>) {
        self.history_loaded = true;
        self.log_loading = true;
        let (repo, cancel) = (self.repo.clone(), self.cancel.clone());
        let job = IoRuntime::spawn_blocking(move || dusk_git::log(&repo, LOG_LIMIT, cancel));
        self._log = Some(cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.log_loading = false;
                match result {
                    Ok((commits, more)) => {
                        // Keep the cursor on the same commit when it's still there.
                        let id = this.commits.get(this.cursors[1]).map(|c| c.id.clone());
                        let at = id.and_then(|id| commits.iter().position(|c| c.id == id));
                        this.cursors[1] = at.unwrap_or(0).min(commits.len().saturating_sub(1));
                        this.commits = Arc::new(commits);
                        this.more = more;
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => this.error = Some(e),
                }
                this.focus_changed(cx);
                cx.notify();
            });
        }));
    }

    /// Refreshes when Git's own files change (a commit, `git add`, a checkout, a fetch).
    /// Edits to the working tree show after `Cmd+R` or the next one of those.
    fn watch_git_dir(&mut self, cx: &mut Context<Self>) {
        let cancel = CancellationToken::new();
        let uri = VfsUri::local(self.repo.git_dir.as_path());
        let Some(mut rx) = dusk_core::watch::watch_debounced(self.fs.clone(), uri, cancel.clone()) else { return };
        let task = cx.spawn(async move |this, cx| {
            while rx.recv().await.is_some() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        self.watch = Some((cancel, task));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.scan(cx);
        if self.history_loaded {
            self.load_log(cx);
        }
    }

    fn rebuild(&mut self) {
        let cursor_key = self.current_change().map(|c| (c.group, c.path.clone()));
        let mut rows = Vec::new();
        for g in Group::ALL {
            let n = self.changes.iter().filter(|c| c.group == g).count();
            if n == 0 {
                continue;
            }
            rows.push(Row::Header(g, n));
            rows.extend(self.changes.iter().enumerate().filter(|(_, c)| c.group == g).map(|(i, _)| Row::Change(i)));
        }
        self.rows = Arc::new(rows);
        let keep = self.changes.iter().map(|c| (c.group, c.path.clone())).collect::<HashSet<_>>();
        self.marked.retain(|k| keep.contains(k));
        let at = cursor_key.and_then(|k| {
            self.rows.iter().position(
                |r| matches!(r, Row::Change(i) if (self.changes[*i].group, &self.changes[*i].path) == (k.0, &k.1)),
            )
        });
        let first = self.rows.iter().position(|r| matches!(r, Row::Change(_))).unwrap_or(0);
        self.cursors[0] = at.unwrap_or(first).min(self.rows.len().saturating_sub(1));
        if !matches!(self.rows.get(self.cursors[0]), Some(Row::Change(_))) {
            self.cursors[0] = first;
        }
        self.update_picks();
    }

    fn current_change(&self) -> Option<&Change> {
        match self.rows.get(self.cursors[0])? {
            Row::Change(i) => self.changes.get(*i),
            Row::Header(..) => None,
        }
    }

    fn current_commit(&self) -> Option<&Commit> {
        self.commits.get(self.cursors[1])
    }

    fn update_picks(&self) {
        let root = &self.repo.root;
        let pick = |c: &Change| {
            (c.kind != dusk_git::Kind::Deleted).then(|| (VfsUri::local(root.join(&c.path).as_path()), c.is_dir))
        };
        let mut out: Vec<(VfsUri, bool)> = if self.marked.is_empty() {
            self.current_change().and_then(pick).into_iter().collect()
        } else {
            self.changes.iter().filter(|c| self.marked.contains(&(c.group, c.path.clone()))).filter_map(pick).collect()
        };
        out.dedup();
        if let Ok(mut p) = self.picks.lock() {
            *p = out;
        }
    }

    fn focus_changed(&mut self, cx: &mut Context<Self>) {
        self.update_picks();
        let key = match self.section {
            Section::Changes => self.current_change().map(|c| format!("c:{:?}:{}", c.group, c.path.display())),
            Section::History => self.current_commit().map(|c| format!("h:{}", c.id)),
        };
        if key == self.last_focus {
            return;
        }
        self.last_focus = key;
        if self.detail_open {
            self.emit_focus(false, cx);
        }
    }

    fn emit_focus(&mut self, open: bool, cx: &mut Context<Self>) {
        match self.section {
            Section::Changes => {
                if let Some(change) = self.current_change().cloned() {
                    cx.emit(GitEvent::ShowChange { change, open });
                }
            }
            Section::History => {
                if let Some(c) = self.current_commit() {
                    cx.emit(GitEvent::ShowCommit { id: c.id.clone(), open });
                }
            }
        }
    }

    fn len(&self) -> usize {
        match self.section {
            Section::Changes => self.rows.len(),
            Section::History => self.commits.len(),
        }
    }

    fn move_to(&mut self, to: usize, down: bool, cx: &mut Context<Self>) {
        let len = self.len();
        if len == 0 {
            return;
        }
        let ix = self.section.index();
        let mut to = to.min(len - 1);
        if self.section == Section::Changes {
            // Group headers aren't stops.
            while matches!(self.rows.get(to), Some(Row::Header(..))) {
                if down && to + 1 < len {
                    to += 1;
                } else if to > 0 {
                    to -= 1;
                } else {
                    to += 1;
                }
            }
        }
        self.cursors[ix] = to.min(len - 1);
        self.scrolls[ix].scroll_to_item(self.cursors[ix], ScrollStrategy::Center);
        self.focus_changed(cx);
        cx.notify();
    }

    fn cursor(&self) -> usize {
        self.cursors[self.section.index()]
    }

    fn up(&mut self, _: &GitUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor().saturating_sub(1), false, cx);
    }
    fn down(&mut self, _: &GitDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor() + 1, true, cx);
    }
    fn home(&mut self, _: &GitHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, cx);
    }
    fn end(&mut self, _: &GitEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(usize::MAX, false, cx);
    }
    fn page_up(&mut self, _: &GitPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor().saturating_sub(20), false, cx);
    }
    fn page_down(&mut self, _: &GitPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor() + 20, true, cx);
    }
    fn changes_section(&mut self, _: &GitShowChanges, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::Changes, cx);
    }
    fn history_section(&mut self, _: &GitShowHistory, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::History, cx);
    }
    fn other_section(&mut self, _: &GitOtherSection, _: &mut Window, cx: &mut Context<Self>) {
        let s = if self.section == Section::Changes { Section::History } else { Section::Changes };
        self.set_section(s, cx);
    }
    fn refresh_action(&mut self, _: &GitRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
    }
    fn show_detail(&mut self, _: &GitShowDetail, _: &mut Window, cx: &mut Context<Self>) {
        self.detail_open = true;
        self.emit_focus(true, cx);
    }

    fn mark(&mut self, _: &GitMark, _: &mut Window, cx: &mut Context<Self>) {
        if self.section != Section::Changes {
            return;
        }
        if let Some(c) = self.current_change() {
            let key = (c.group, c.path.clone());
            if !self.marked.remove(&key) {
                self.marked.insert(key);
            }
        }
        self.move_to(self.cursor() + 1, true, cx);
        self.update_picks();
        cx.notify();
    }

    fn open(&mut self, _: &GitOpen, _: &mut Window, cx: &mut Context<Self>) {
        match self.section {
            Section::Changes => {
                if let Some(c) = self.current_change() {
                    cx.emit(GitEvent::OpenFile(self.repo.root.join(&c.path)));
                }
            }
            Section::History => {
                if let Some(c) = self.current_commit() {
                    cx.emit(GitEvent::MountCommit { id: c.id.clone(), other_pane: false });
                }
            }
        }
    }

    fn open_other(&mut self, _: &GitOpenInOtherPane, _: &mut Window, cx: &mut Context<Self>) {
        if self.section == Section::History
            && let Some(c) = self.current_commit()
        {
            cx.emit(GitEvent::MountCommit { id: c.id.clone(), other_pane: true });
        }
    }

    fn hints(&self) -> &'static str {
        match self.section {
            Section::Changes => "↩ show in folder · space mark · F5 copy marked · d diff · ⌘R refresh · → history",
            Section::History => "↩ browse files · ⇧↩ files in other pane · d details · ⌘R refresh · ← changes",
        }
    }
}

impl Render for GitView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.contains_focused(window, cx);
        let section = self.section;
        let chip = |text: String, color: gpui::Hsla| {
            div().px_2().py(px(1.)).rounded(px(9.)).bg(theme.key_bg).text_size(px(11.)).text_color(color).child(text)
        };
        let mut chips: Vec<gpui::AnyElement> = Vec::new();
        if let Some(s) = &self.status {
            let h = &s.head;
            let mut branch = match (&h.branch, &h.commit) {
                (Some(b), _) => format!("⎇ {b}"),
                (None, Some(c)) => format!("HEAD {c} (detached)"),
                (None, None) => "No commits yet".into(),
            };
            if h.ahead > 0 {
                branch.push_str(&format!(" ↑{}", h.ahead));
            }
            if h.behind > 0 {
                branch.push_str(&format!(" ↓{}", h.behind));
            }
            chips.push(chip(branch, theme.text_secondary).into_any_element());
            if let Some(state) = s.state {
                chips.push(chip(state.to_string(), theme.warning_text).into_any_element());
            }
            if s.stashes > 0 {
                let n = s.stashes;
                chips.push(
                    chip(format!("{n} stash{}", if n == 1 { "" } else { "es" }), theme.text_secondary)
                        .into_any_element(),
                );
            }
        }
        let counts = [self.changes.len(), self.commits.len()];
        let tabs = [(Section::Changes, "Changes"), (Section::History, "History")];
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
            .children(tabs.iter().enumerate().map(|(i, (s, label))| {
                let active = *s == section;
                let s = *s;
                let count =
                    if s == Section::History && !self.history_loaded { String::new() } else { counts[i].to_string() };
                div()
                    .id(SharedString::from(format!("git-section-{i}")))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                    .when(!active, |d| d.text_color(theme.text_secondary).hover(|h| h.bg(theme.hover_bg)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(*label)
                    .child(div().text_size(px(11.)).when(active, |d| d.opacity(0.75)).child(count))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_section(s, cx)))
            }))
            .child(div().flex_1())
            .children(chips)
            .child(
                div()
                    .id("git-close")
                    .px_1()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.hover_bg).text_color(theme.text))
                    .child("✕")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Back), cx)),
            );

        let cursor = self.cursor();
        let empty = |text: String, error: bool| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(px(12.))
                .text_color(if error { theme.danger } else { theme.text_tertiary })
                .child(text)
                .into_any_element()
        };
        let body = if let Some(e) = &self.error {
            empty(format!("Can't read the repository: {e}"), true)
        } else {
            match section {
                Section::Changes => {
                    let skipped = self.status.as_ref().and_then(|s| s.skipped.clone());
                    if self.rows.is_empty() {
                        let text = if self.loading && self.status.is_none() {
                            "Reading status…".to_string()
                        } else if let Some(why) = skipped {
                            format!("Not scanned: {why}.")
                        } else {
                            "Nothing to commit: the working tree is clean.".to_string()
                        };
                        empty(text, false)
                    } else {
                        let (rows, changes) = (self.rows.clone(), self.changes.clone());
                        let marked = self.marked.clone();
                        uniform_list("git-changes", rows.len(), move |range, _, _| {
                            range
                                .filter_map(|ix| {
                                    let row = *rows.get(ix)?;
                                    Some(match row {
                                        Row::Header(g, n) => div()
                                            .w_full()
                                            .h(px(24.))
                                            .px_3()
                                            .flex()
                                            .items_end()
                                            .pb(px(3.))
                                            .gap_2()
                                            .text_size(px(11.))
                                            .text_color(theme.text_tertiary)
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(g.label().to_uppercase()),
                                            )
                                            .child(n.to_string())
                                            .into_any_element(),
                                        Row::Change(i) => {
                                            let c = &changes[i];
                                            let solid = ix == cursor && focused;
                                            let is_marked = marked.contains(&(c.group, c.path.clone()));
                                            let name = c
                                                .path
                                                .file_name()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_default();
                                            let dir =
                                                c.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                                            let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                                            div()
                                                .w_full()
                                                .h(px(24.))
                                                .px_3()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_size(px(12.))
                                                .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                                .when(!solid && ix == cursor, |d| d.bg(theme.hover_bg))
                                                .when(is_marked && !solid, |d| d.text_color(theme.accent))
                                                .child(
                                                    div()
                                                        .w(px(14.))
                                                        .flex_shrink_0()
                                                        .font_family(MONO_FONT)
                                                        .font_weight(gpui::FontWeight::BOLD)
                                                        .text_color(if solid {
                                                            theme.on_accent
                                                        } else {
                                                            crate::pane::git_kind_color(c.kind, &theme)
                                                        })
                                                        .child(c.kind.glyph().to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .when(c.kind == dusk_git::Kind::Deleted, |d| d.line_through())
                                                        .child(if c.is_dir { format!("{name}/") } else { name }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .ellipsis()
                                                        .text_size(px(11.))
                                                        .text_color(secondary)
                                                        .child(match &c.from {
                                                            Some(from) => format!("{dir}  ← {}", from.display()),
                                                            None => dir,
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(11.))
                                                        .text_color(secondary)
                                                        .child(if is_marked {
                                                            "● ".to_string() + c.kind.label()
                                                        } else {
                                                            c.kind.label().to_string()
                                                        }),
                                                )
                                                .into_any_element()
                                        }
                                    })
                                })
                                .collect()
                        })
                        .track_scroll(self.scrolls[0].clone())
                        .flex_1()
                        .into_any_element()
                    }
                }
                Section::History => {
                    if self.commits.is_empty() {
                        let text = if !self.log_loading { "No commits yet." } else { "Reading history…" };
                        empty(text.into(), false)
                    } else {
                        let commits = self.commits.clone();
                        uniform_list("git-history", commits.len(), move |range, _, _| {
                            range
                                .filter_map(|ix| {
                                    let c = commits.get(ix)?;
                                    let solid = ix == cursor && focused;
                                    let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                                    Some(
                                        div()
                                            .w_full()
                                            .h(px(24.))
                                            .px_3()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_size(px(12.))
                                            .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                            .when(!solid && ix == cursor, |d| d.bg(theme.hover_bg))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_family(MONO_FONT)
                                                    .text_size(px(11.))
                                                    .text_color(secondary)
                                                    .child(c.short.clone()),
                                            )
                                            .children(c.refs.iter().map(|r| {
                                                let head = r == "HEAD";
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(5.))
                                                    .rounded(px(3.))
                                                    .text_size(px(10.))
                                                    .border_1()
                                                    .border_color(if solid {
                                                        theme.on_accent
                                                    } else if head {
                                                        theme.success
                                                    } else {
                                                        theme.accent
                                                    })
                                                    .text_color(if solid {
                                                        theme.on_accent
                                                    } else if head {
                                                        theme.success
                                                    } else {
                                                        theme.accent
                                                    })
                                                    .child(r.clone())
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .ellipsis()
                                                    .when(c.parents > 1, |d| d.text_color(secondary))
                                                    .child(c.summary.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .w(px(120.))
                                                    .overflow_hidden()
                                                    .ellipsis()
                                                    .text_size(px(11.))
                                                    .text_color(secondary)
                                                    .child(c.author.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .w(px(90.))
                                                    .text_size(px(11.))
                                                    .text_color(secondary)
                                                    .child(crate::docker::ago(c.time)),
                                            )
                                            .into_any_element(),
                                    )
                                })
                                .collect()
                        })
                        .track_scroll(self.scrolls[1].clone())
                        .flex_1()
                        .into_any_element()
                    }
                }
            }
        };
        let note = match section {
            Section::History if self.more => Some(format!("Showing the newest {LOG_LIMIT} commits.")),
            Section::Changes => self.status.as_ref().and_then(|s| s.skipped.clone()).filter(|_| !self.rows.is_empty()),
            _ => None,
        };
        div()
            .key_context("GitView")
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
            .on_action(cx.listener(Self::changes_section))
            .on_action(cx.listener(Self::history_section))
            .on_action(cx.listener(Self::other_section))
            .on_action(cx.listener(Self::refresh_action))
            .on_action(cx.listener(Self::show_detail))
            .on_action(cx.listener(Self::mark))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_other))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .child(header)
            .child(body)
            .children(note.map(|text| {
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.text_secondary)
                    .child(text)
            }))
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
                    .child(format!("esc close · {}", self.hints())),
            )
    }
}
