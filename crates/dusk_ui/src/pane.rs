//! One side of the window: a tab strip, a path bar, and a virtualized file table (SPEC §2.1).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use dusk_config::{Choice, Column, KeymapProfile, RowHeight};
use dusk_core::IoRuntime;
use dusk_core::folder_size::{self, FolderSize};
use dusk_core::history::NavHistory;
use dusk_core::icons::IconKey;
use dusk_core::listing::{self, ListingError, ListingEvent, ListingOptions, PasswordNeed, Row, Rows, SortColumn};
use dusk_core::search::{self, SearchQuery};
use dusk_core::session::{PaneSession, TabSession};
use dusk_core::{frecency, launch, metrics};
use dusk_vfs::{
    ArchiveFormat, CancellationToken, EntryKind, FileSystem, IndexProgress, Vfs, VfsCapabilities, VfsError, VfsPath,
    VfsUri,
};
use gpui::{
    App, Bounds, ClickEvent, Context, CursorStyle, ElementInputHandler, Entity, EntityInputHandler, FocusHandle,
    Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollStrategy, SharedString, Subscription,
    Task, UTF16Selection, UniformListScrollHandle, Window, canvas, div, prelude::*, px, uniform_list,
};

#[path = "pane_git.rs"]
mod git;
#[path = "pane_project.rs"]
mod project;
pub(crate) use git::kind_color as git_kind_color;

use crate::actions::*;
use crate::config::AppConfig;
use crate::detail::DetailView;
use crate::file_icons;
use crate::format;
use crate::scroll_bench::{self, ScrollBench};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};
/// The columns shown after Name (`panes.columns`), each once, in the configured order.
fn columns(cx: &App) -> Vec<Column> {
    let mut out: Vec<Column> = Vec::new();
    for c in &AppConfig::config(cx).panes.columns {
        if !out.contains(c) {
            out.push(*c);
        }
    }
    out
}

/// Finder's tag colors by index (1 gray … 7 orange).
fn tag_color(index: u8) -> gpui::Hsla {
    let rgb = match index {
        1 => 0x8e8e93,
        2 => 0x34c759,
        3 => 0xaf52de,
        4 => 0x007aff,
        5 => 0xffcc00,
        6 => 0xff3b30,
        7 => 0xff9500,
        _ => 0x8e8e93,
    };
    gpui::rgb(rgb).into()
}

fn column_width(c: Column) -> f32 {
    match c {
        Column::Size => 84.0,
        Column::Modified | Column::Created => 168.0,
        Column::Permissions => 96.0,
        Column::Tags => 130.0,
        Column::Git => 96.0,
    }
}
const PAGE_ROWS: usize = 20;

/// The `..` row, shared by every pane.
static PARENT_LINK: LazyLock<Arc<Row>> = LazyLock::new(|| Arc::new(Row::parent_link()));

struct Tab {
    id: u64,
    location: VfsUri,
    history: NavHistory,
    options: ListingOptions,
    /// Every entry of the folder, unfiltered, kept for re-sorting.
    raw: Rows,
    /// Sorted rows with hidden files filtered, before Quick Select.
    sorted: Rows,
    /// What the table shows: `sorted`, narrowed by Quick Select when it is open.
    rows: Rows,
    filter: Option<QuickFilter>,
    cursor: usize,
    /// Set once the user moves the cursor while a folder is still loading, so later
    /// snapshots don't pull it back.
    cursor_moved: bool,
    selection: HashSet<VfsPath>,
    loading: bool,
    error: Option<ListingError>,
    scroll: UniformListScrollHandle,
    cancel: CancellationToken,
    _task: Option<Task<()>>,
    /// When the current load started and whether its first rows were shown yet (perf marks).
    load_started: Option<(Instant, bool)>,
    /// A refresh (watcher, file operation): partial snapshots are skipped and the cursor,
    /// selection and scroll position stay put.
    quiet: bool,
    watch: Option<Watch>,
    /// Redraws while an archive is being indexed, so its progress shows.
    _progress: Option<Task<()>>,
    /// A search tab: rows are files under `location` matching this query (SPEC §2.1).
    search: Option<Arc<SearchQuery>>,
    /// Folder Sizes are on for this tab (`Cmd+K S`, SPEC §2.2).
    show_sizes: bool,
    sizes: Option<SizeScan>,
    /// Finder tags of the folder's items (SPEC M8), read when the Tags column shows or a tag
    /// filter is on.
    tags: Option<TagScan>,
    /// Only items with this Finder tag.
    tag_filter: Option<String>,
    /// Git status of the folder (SPEC §2.4, M10).
    git: Option<git::GitScan>,
    /// The project the folder belongs to (SPEC §2.11, M13).
    project: Option<project::ProjectScan>,
    /// `Cmd+K M`: only changed items (in a repository). Stays on while browsing.
    changed_only: bool,
    /// The Docker view (SPEC §2.5), shown instead of the folder while set. The folder stays
    /// underneath: Back returns to it.
    docker: Option<Entity<crate::docker::DockerView>>,
    /// The Git view (SPEC §2.4), like the Docker view: over the folder, Back returns to it.
    git_view: Option<(Entity<crate::git_view::GitView>, crate::git_view::Picks)>,
    /// The AI Config Inspector (SPEC §2.6, M11), like the Git view.
    ai: Option<Entity<crate::ai_view::AiView>>,
    /// The Scripts view (SPEC §2.11, M13), like the AI Config Inspector.
    scripts: Option<Entity<crate::scripts_view::ScriptsView>>,
    tool: Option<Entity<crate::tool_view::ToolView>>,
    /// The kind `tool` shows (for the tab title, read without the app).
    tool_kind: Option<crate::tool_view::ToolKind>,
    caps: Option<(VfsUri, VfsCapabilities)>,
    _caps_task: Option<Task<()>>,
    selection_gen: u64,
    rows_gen: u64,
    sizes_gen: u64,
    status_cache: Cell<Option<StatusCache>>,
}

type StatusCache = (u64, u64, u64, u64, Option<u64>);

fn fallback_capabilities(uri: &VfsUri) -> VfsCapabilities {
    let local = uri.is_local();
    VfsCapabilities {
        seekable_read: local,
        atomic_rename: true,
        case_sensitive: !local,
        symlinks: true,
        posix_permissions: true,
        supports_trash: local,
        mtime_precision: Duration::from_secs(1),
    }
}

/// Finder tags of one folder's items (those that have any).
struct TagScan {
    location: VfsUri,
    map: Arc<HashMap<VfsPath, Vec<dusk_core::tags::Tag>>>,
    _task: Option<Task<()>>,
}

/// Folder Sizes of one folder's items (SPEC §2.2, M7), computed on the I/O runtime and
/// cancelled when the tab leaves the folder.
struct SizeScan {
    location: VfsUri,
    /// `None`: couldn't be measured.
    sizes: Arc<HashMap<VfsPath, Option<FolderSize>>>,
    /// Folders still being measured.
    pending: usize,
    /// The largest item, for the bars.
    max: u64,
    cancel: CancellationToken,
    _task: Option<Task<()>>,
}

impl Drop for SizeScan {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl SizeScan {
    /// An item's size: a folder's total once measured, a file's own size.
    fn of(&self, row: &Row) -> Option<u64> {
        match row.meta.kind {
            EntryKind::Dir => self.sizes.get(&row.name).copied().flatten().map(|s| s.bytes),
            EntryKind::File => row.meta.size,
            _ => None,
        }
    }
}

/// Quick Select (SPEC §2.1): an inline fuzzy filter over the tab's rows.
struct QuickFilter {
    input: Entity<TextInput>,
    query: String,
    /// Bumped per query, so a slow filter result for an old query is dropped.
    generation: u64,
    _changes: Subscription,
    _task: Option<Task<()>>,
}

/// Where a pane starts: its tabs, and which one is active.
#[derive(Clone)]
pub struct PaneStart {
    pub tabs: Vec<TabStart>,
    pub active: usize,
}

#[derive(Clone)]
pub struct TabStart {
    pub location: VfsUri,
    pub cursor: Option<VfsPath>,
    /// `None`: the defaults from `config.toml`.
    pub options: Option<ListingOptions>,
    /// A view to reopen over the folder (see [`TabSession::view`]).
    pub view: Option<String>,
}

impl PaneStart {
    pub fn at(location: VfsUri) -> Self {
        Self { tabs: vec![TabStart { location, cursor: None, options: None, view: None }], active: 0 }
    }

    pub fn from_session(s: &PaneSession) -> Option<Self> {
        let tabs: Vec<TabStart> = s
            .tabs
            .iter()
            .filter_map(|t| {
                Some(TabStart {
                    location: t.location()?,
                    cursor: t.cursor(),
                    options: Some(t.options()),
                    view: t.view().map(str::to_string),
                })
            })
            .collect();
        (!tabs.is_empty()).then(|| Self { active: s.active.min(tabs.len() - 1), tabs })
    }
}

/// The live watch on a tab's folder (SPEC §2.2).
struct Watch {
    location: VfsUri,
    cancel: CancellationToken,
    _task: Task<()>,
}

/// An item a file operation acts on.
#[derive(Clone)]
pub struct Target {
    pub uri: VfsUri,
    pub name: VfsPath,
    pub display: Arc<str>,
    pub is_dir: bool,
}

impl Tab {
    /// The view over the folder, for the session (see `TabSession::view`).
    fn view_note(&self, cx: &App) -> Option<String> {
        if let Some(d) = &self.docker {
            let d = d.read(cx);
            let project = if d.has_project() { ":project" } else { "" };
            return Some(format!("docker:{}{project}", d.engine()));
        }
        if let Some((g, _)) = &self.git_view {
            return Some(
                match g.read(cx).section() {
                    crate::git_view::Section::Changes => "git:changes",
                    crate::git_view::Section::History => "git:history",
                }
                .into(),
            );
        }
        if self.scripts.is_some() {
            return Some("scripts".into());
        }
        if let Some(t) = &self.tool {
            return Some(t.read(cx).kind().note().into());
        }
        self.ai.as_ref().map(|_| "ai".to_string())
    }

    fn new(id: u64, location: VfsUri, options: ListingOptions) -> Self {
        Self {
            id,
            location,
            history: NavHistory::default(),
            options,
            raw: Rows::default(),
            sorted: Rows::default(),
            rows: Rows::default(),
            filter: None,
            cursor: 0,
            cursor_moved: false,
            selection: HashSet::new(),
            loading: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            cancel: CancellationToken::new(),
            _task: None,
            load_started: None,
            quiet: false,
            watch: None,
            _progress: None,
            search: None,
            show_sizes: false,
            sizes: None,
            tags: None,
            tag_filter: None,
            git: None,
            project: None,
            changed_only: false,
            docker: None,
            git_view: None,
            ai: None,
            scripts: None,
            tool: None,
            tool_kind: None,
            caps: None,
            _caps_task: None,
            selection_gen: 0,
            rows_gen: 0,
            sizes_gen: 0,
            status_cache: Cell::new(None),
        }
    }

    fn set_rows(&mut self, rows: Rows) {
        self.rows = rows;
        self.rows_gen = self.rows_gen.wrapping_add(1);
    }

    fn clear_selection(&mut self) {
        if !self.selection.is_empty() {
            self.selection.clear();
            self.selection_gen = self.selection_gen.wrapping_add(1);
        }
    }

    /// A view (Docker, Git) is shown over the folder.
    pub(crate) fn overlaid(&self) -> bool {
        self.docker.is_some()
            || self.git_view.is_some()
            || self.ai.is_some()
            || self.scripts.is_some()
            || self.tool.is_some()
    }

    fn title(&self) -> SharedString {
        if self.docker.is_some() {
            return "Docker".into();
        }
        if self.git_view.is_some() {
            return "Git".into();
        }
        if self.ai.is_some() {
            return "AI Config".into();
        }
        if self.scripts.is_some() {
            return "Scripts".into();
        }
        if let (Some(_), Some(kind)) = (&self.tool, &self.tool_kind) {
            return kind.tab_title().into();
        }
        if let Some(q) = &self.search {
            return format!("“{}”", q.pattern).into();
        }
        match self.location.title() {
            Some(name) => name.to_string_lossy().into_owned().into(),
            None => "Macintosh HD".into(),
        }
    }

    /// The item under the cursor; `None` on the `..` row, which is not an item.
    fn cursor_row(&self) -> Option<&Arc<Row>> {
        self.rows.get(self.cursor).filter(|r| !r.is_parent_link)
    }

    fn on_parent_link(&self) -> bool {
        self.rows.get(self.cursor).is_some_and(|r| r.is_parent_link)
    }

    /// Items shown, not counting the `..` row.
    fn item_count(&self) -> usize {
        self.rows.len() - usize::from(self.rows.first().is_some_and(|r| r.is_parent_link))
    }

    /// Rows as shown: `..` first wherever there is a folder to go up to (not in search
    /// results or while filtering). Shifts `focus` to match.
    fn present(&self, rows: Rows, focus: Option<usize>) -> (Rows, Option<usize>) {
        let (rows, focus) = self.by_tag(rows, focus);
        let (rows, focus) = self.by_changed(rows, focus);
        if self.search.is_some() || self.filter.is_some() || self.location.up().is_none() {
            return (rows, focus);
        }
        let mut shown = Vec::with_capacity(rows.len() + 1);
        shown.push(PARENT_LINK.clone());
        shown.extend(rows.iter().cloned());
        (Arc::new(shown), focus.map(|f| f + 1))
    }

    /// With a tag filter, only the items carrying the tag (none until the tags are read).
    fn by_tag(&self, rows: Rows, focus: Option<usize>) -> (Rows, Option<usize>) {
        let Some(tag) = &self.tag_filter else { return (rows, focus) };
        let map = self.tags.as_ref().filter(|t| t.location == self.location).map(|t| t.map.clone());
        let focused = focus.and_then(|i| rows.get(i)).map(|r| r.name.clone());
        let kept: Vec<Arc<Row>> = rows
            .iter()
            .filter(|r| {
                map.as_ref()
                    .and_then(|m| m.get(&r.name))
                    .is_some_and(|tags| tags.iter().any(|t| t.name.eq_ignore_ascii_case(tag)))
            })
            .cloned()
            .collect();
        let focus = focused.and_then(|n| kept.iter().position(|r| r.name == n));
        (Arc::new(kept), focus)
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(w) = &self.watch {
            w.cancel.cancel();
        }
    }
}

pub struct Pane {
    focus_handle: FocusHandle,
    vfs: Arc<Vfs>,
    tabs: Vec<Tab>,
    active: usize,
    closed: Vec<VfsUri>,
    next_tab_id: u64,
    /// Row and position of a left-button press that may turn into a drag out of the window.
    drag_origin: Option<(usize, Point<Pixels>)>,
    /// Width of the path bar's folder area at the last layout: crumbs that don't fit are
    /// folded into a `…` crumb (0 until measured).
    crumbs_width: f32,
    /// A Detail tab layered over this pane's location (SPEC §2.1).
    detail: Option<Entity<DetailView>>,
    /// Set only under `DUSKC_SCROLL_BENCH` (see `scroll_bench`).
    pub(crate) scroll_bench: Option<ScrollBench>,
    scroll_bench_started: bool,
    /// The token estimate of the current selection (SPEC §2.6).
    tokens: Option<TokenJob>,
    /// An encrypted archive this pane just failed to open; the window asks for its password.
    password_request: Option<PasswordNeed>,
    /// See [`Pane::take_restore_view`].
    restore_view: Option<String>,
}

/// A token count for one selection, identified by [`selection_key`].
struct TokenJob {
    key: u64,
    estimate: Option<dusk_ai::TokenEstimate>,
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for TokenJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Selection changes wait this long before counting starts, so moving with Shift+arrows or
/// Space doesn't start a count per step.
const TOKEN_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

impl Focusable for Pane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Pane {
    pub fn new(vfs: Arc<Vfs>, start: PaneStart, cx: &mut Context<Self>) -> Self {
        let mut pane = Self {
            focus_handle: cx.focus_handle(),
            vfs,
            tabs: Vec::new(),
            active: 0,
            closed: Vec::new(),
            next_tab_id: 0,
            drag_origin: None,
            crumbs_width: 0.,
            detail: None,
            scroll_bench: None,
            scroll_bench_started: false,
            tokens: None,
            password_request: None,
            restore_view: None,
        };
        let active = start.active.min(start.tabs.len().saturating_sub(1));
        pane.restore_view = start.tabs.get(active).and_then(|t| t.view.clone());
        for tab in start.tabs {
            pane.open_tab_with(tab.location, tab.cursor, tab.options, cx);
        }
        pane.active = active.min(pane.tabs.len() - 1);
        pane
    }

    /// The view the visible tab showed when the app quit, to reopen once (taken by the
    /// workspace at launch).
    pub fn take_restore_view(&mut self) -> Option<String> {
        self.restore_view.take()
    }

    /// Tabs and locations for session restore.
    pub fn session(&self, cx: &App) -> PaneSession {
        PaneSession {
            tabs: self
                .tabs
                .iter()
                .map(|t| {
                    TabSession::new(&t.location, t.cursor_row().map(|r| &r.name), t.options).with_view(t.view_note(cx))
                })
                .collect(),
            active: self.active,
        }
    }

    /// Defaults for a new tab, from `config.toml`.
    fn default_options(cx: &App) -> ListingOptions {
        let config = AppConfig::config(cx);
        ListingOptions {
            sort: match config.panes.sort {
                dusk_config::SortColumn::Name => SortColumn::Name,
                dusk_config::SortColumn::Size => SortColumn::Size,
                dusk_config::SortColumn::Modified => SortColumn::Modified,
            },
            ascending: config.panes.sort_ascending,
            show_hidden: config.general.show_hidden,
        }
    }

    pub fn location(&self) -> &VfsUri {
        &self.tab().location
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    // ---- tabs -------------------------------------------------------------------------------

    fn open_tab(&mut self, location: VfsUri, cx: &mut Context<Self>) {
        self.open_tab_with(location, None, None, cx);
    }

    fn open_tab_with(
        &mut self,
        location: VfsUri,
        cursor: Option<VfsPath>,
        options: Option<ListingOptions>,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let options = options.unwrap_or_else(|| Self::default_options(cx));
        let mut tab = Tab::new(id, location, options);
        tab.show_sizes = AppConfig::config(cx).panes.folder_sizes;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.load(cursor, cx);
    }

    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let location = self.location().clone();
        let options = self.tab().options;
        self.open_tab_with(location, None, Some(options), cx);
        self.focus_tab(window, cx);
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_at(self.active, cx);
        self.focus_tab(window, cx);
    }

    /// Gives the keyboard to what the active tab shows: its view, or the folder. After a tab
    /// change the old tab's view is no longer drawn, and keys sent to it would go nowhere.
    fn focus_tab(&self, window: &mut Window, cx: &App) {
        let tab = self.tab();
        let handle = if let Some(v) = &tab.docker {
            v.focus_handle(cx)
        } else if let Some((v, _)) = &tab.git_view {
            v.focus_handle(cx)
        } else if let Some(v) = &tab.ai {
            v.focus_handle(cx)
        } else if let Some(v) = &tab.scripts {
            v.focus_handle(cx)
        } else if let Some(v) = &tab.tool {
            v.focus_handle(cx)
        } else {
            self.focus_handle.clone()
        };
        window.focus(&handle);
    }

    fn close_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        // A pane always keeps one tab: the window is always two panes.
        if self.tabs.len() <= 1 || ix >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(ix);
        self.closed.push(tab.location.clone());
        if self.active > ix || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        cx.notify();
    }

    fn reopen_closed_tab(&mut self, _: &ReopenClosedTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(location) = self.closed.pop() {
            self.open_tab(location, cx);
            self.focus_tab(window, cx);
        }
    }

    fn activate_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() && ix != self.active {
            // Switching tabs closes a Detail tab (SPEC §2.1).
            self.detail = None;
            self.active = ix;
            cx.notify();
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + 1) % self.tabs.len();
        self.activate_tab(ix, cx);
        self.focus_tab(window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + self.tabs.len() - 1) % self.tabs.len();
        self.activate_tab(ix, cx);
        self.focus_tab(window, cx);
    }

    // ---- loading ----------------------------------------------------------------------------

    /// (Re)loads the active tab's folder. `focus` names the entry the cursor should land on.
    fn load(&mut self, focus: Option<VfsPath>, cx: &mut Context<Self>) {
        self.load_tab(self.active, focus, false, cx);
    }

    /// Loads tab `ix`. A `quiet` load is a refresh of the same folder: the old rows stay until
    /// the new listing is complete.
    fn load_tab(&mut self, ix: usize, focus: Option<VfsPath>, quiet: bool, cx: &mut Context<Self>) {
        let fs: Arc<dyn FileSystem> = self.vfs.clone();
        let tab = &mut self.tabs[ix];
        tab.cancel.cancel();
        tab.cancel = CancellationToken::new();
        tab.quiet = quiet;
        if !quiet {
            tab.loading = true;
            tab.error = None;
            tab.cursor_moved = false;
            tab.filter = None;
            tab.sizes = None;
            tab.sizes_gen = tab.sizes_gen.wrapping_add(1);
        }
        tab.load_started = (!quiet).then(|| (Instant::now(), false));
        let id = tab.id;
        if tab.caps.as_ref().is_none_or(|(u, _)| u != &tab.location) && !tab.location.is_unresolved_home() {
            let (vfs, loc) = (fs.clone(), tab.location.clone());
            let caps_job = IoRuntime::spawn_blocking(move || vfs.capabilities(&loc));
            let loc_expected = tab.location.clone();
            tab._caps_task = Some(cx.spawn(async move |this, cx| {
                let Ok(caps) = caps_job.await else { return };
                let _ = this.update(cx, |pane, _cx| {
                    if let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == id && t.location == loc_expected) {
                        tab.caps = Some((loc_expected, caps));
                    }
                });
            }));
        }
        // `sftp://host` with no path is the login folder: ask the server where that is,
        // then list the real path (so crumbs, history and child paths are absolute).
        if tab.search.is_none() && tab.location.is_unresolved_home() {
            let (vfs, uri, cancel) = (self.vfs.clone(), tab.location.clone(), tab.cancel.clone());
            tab._task = Some(cx.spawn(async move |this, cx| {
                let resolved = IoRuntime::spawn({
                    let uri = uri.clone();
                    async move { vfs.resolve(&uri, cancel).await }
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ix) = this.tabs.iter().position(|t| t.id == id && t.location == uri) else { return };
                    match resolved {
                        Ok(Ok(home)) => {
                            this.tabs[ix].location = home;
                            this.load_tab(ix, focus, quiet, cx);
                        }
                        Ok(Err(e)) => this.apply_listing(id, ListingEvent::Failed((&e).into()), cx),
                        Err(_) => {}
                    }
                });
            }));
            return;
        }
        let mut rx = match &tab.search {
            Some(q) => search::start_search(tab.location.clone(), (**q).clone(), tab.options, tab.cancel.clone()),
            None => listing::start_listing(fs, tab.location.clone(), tab.options, focus, tab.cancel.clone()),
        };
        tab._progress = (!quiet && !tab.location.is_local()).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    let loading = this.update(cx, |this, cx| {
                        let loading = this.tabs.iter().any(|t| t.id == id && t.loading);
                        if loading {
                            cx.notify();
                        }
                        loading
                    });
                    if !matches!(loading, Ok(true)) {
                        break;
                    }
                }
            })
        });
        tab._task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.apply_listing(id, event, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn apply_listing(&mut self, tab_id: u64, event: ListingEvent, cx: &mut Context<Self>) {
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        match event {
            ListingEvent::Snapshot { raw, view, complete } if tab.quiet => {
                if !complete {
                    return;
                }
                // Same folder, fresh contents: keep the cursor on its item (or its old
                // position if the item is gone), drop vanished items from the selection, and
                // leave the scroll position alone unless the cursor moved.
                let names: HashSet<&VfsPath> = raw.iter().map(|r| &r.name).collect();
                let prev_sel = tab.selection.len();
                tab.selection.retain(|n| names.contains(n));
                if tab.selection.len() != prev_sel {
                    tab.selection_gen = tab.selection_gen.wrapping_add(1);
                }
                tab.raw = raw;
                tab.quiet = false;
                tab.loading = false;
                tab.error = None;
                if tab.filter.is_some() {
                    tab.sorted = view.rows;
                    self.refilter(tab_id, false, cx);
                    self.ensure_watch(tab_id, cx);
                    cx.notify();
                    return;
                }
                let old = tab.cursor;
                let (rows, focus) = tab.present(view.rows.clone(), view.focus_index);
                tab.sorted = view.rows;
                tab.set_rows(rows);
                tab.cursor = focus.unwrap_or(old).min(tab.rows.len().saturating_sub(1));
                if tab.cursor != old {
                    tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
                }
                tab.quiet = false;
                tab.loading = false;
                tab.error = None;
            }
            ListingEvent::Snapshot { raw, view, complete } => {
                tab.raw = raw;
                let (rows, focus) = tab.present(view.rows.clone(), view.focus_index);
                tab.sorted = view.rows;
                tab.set_rows(rows);
                if !tab.cursor_moved {
                    tab.cursor = focus.unwrap_or(0);
                    tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
                }
                tab.cursor = tab.cursor.min(tab.rows.len().saturating_sub(1));
                tab.loading = !complete;
                if let Some((started, shown)) = &mut tab.load_started {
                    let ms = metrics::ms(started.elapsed());
                    if !*shown {
                        *shown = true;
                        tracing::info!(target: "duskc::perf", ms, rows = tab.rows.len(), "first rows");
                    }
                    if complete {
                        tracing::info!(target: "duskc::perf", ms, rows = tab.rows.len(), "listing complete");
                        tab.load_started = None;
                        if tab.search.is_none() {
                            frecency::record(&tab.location);
                        }
                    }
                }
            }
            ListingEvent::Failed(error) => {
                if active_id == Some(tab_id) {
                    self.password_request = error.password.clone();
                }
                tab.quiet = false;
                tab.loading = false;
                tab.raw = Rows::default();
                tab.sorted = Rows::default();
                tab.set_rows(Rows::default());
                tab.filter = None;
                tab.error = Some(error);
            }
        }
        let watch_now = !tab.loading && tab.error.is_none();
        if watch_now {
            self.ensure_watch(tab_id, cx);
            if let Some(ix) = self.tabs.iter().position(|t| t.id == tab_id) {
                self.scan_sizes(ix, cx);
                self.scan_tags(ix, cx);
                self.scan_git(ix, false, cx);
                self.scan_project(ix, cx);
            }
        }
        cx.notify();
    }

    // ---- Finder tags (SPEC M8) ----------------------------------------------------------

    fn wants_tags(&self, ix: usize, cx: &App) -> bool {
        let tab = &self.tabs[ix];
        tab.tag_filter.is_some() || AppConfig::config(cx).panes.columns.contains(&Column::Tags)
    }

    /// Reads the folder's tags on the I/O runtime (local folders), then redraws.
    fn scan_tags(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.wants_tags(ix, cx) {
            return;
        }
        let tab = &mut self.tabs[ix];
        if tab.search.is_some() || tab.loading || tab.error.is_some() {
            return;
        }
        let Some(dir) = tab.location.local_path().map(|p| p.to_path_buf()) else { return };
        let names: Vec<VfsPath> = tab.raw.iter().filter(|r| !r.is_parent_link).map(|r| r.name.clone()).collect();
        let (id, location) = (tab.id, tab.location.clone());
        let job = IoRuntime::spawn_blocking(move || dusk_core::tags::read_folder(&dir, &names));
        let task = cx.spawn(async move |this, cx| {
            let Ok(map) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) else { return };
                if tab.location != location {
                    return;
                }
                let changed = tab.tags.as_ref().is_none_or(|t| *t.map != map);
                tab.tags = Some(TagScan { location, map: Arc::new(map), _task: None });
                if changed && tab.tag_filter.is_some() {
                    let ix = this.tabs.iter().position(|t| t.id == id).unwrap_or(0);
                    this.reshow(ix);
                }
                cx.notify();
            });
        });
        let keep = tab.tags.take().filter(|t| t.location == tab.location).map(|t| t.map).unwrap_or_default();
        tab.tags = Some(TagScan { location: tab.location.clone(), map: keep, _task: Some(task) });
    }

    /// Shows the sorted rows again (after the tag or changed-files filter changed), the cursor
    /// staying on its item if it is still shown.
    fn reshow(&mut self, ix: usize) {
        let tab = &mut self.tabs[ix];
        if tab.filter.is_some() {
            return;
        }
        let keep = tab.cursor_row().map(|r| r.name.clone());
        let focus = keep.and_then(|k| tab.sorted.iter().position(|r| r.name == k));
        let (rows, focus) = tab.present(tab.sorted.clone(), focus);
        tab.set_rows(rows);
        tab.cursor = focus.unwrap_or(0).min(tab.rows.len().saturating_sub(1));
        tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
    }

    /// Only items tagged `tag` in the active tab, or all again with `None`.
    pub fn set_tag_filter(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        let ix = self.active;
        self.tabs[ix].tag_filter = tag;
        self.reshow(ix);
        self.scan_tags(ix, cx);
        cx.notify();
    }

    pub fn tag_filter(&self) -> Option<&str> {
        self.tab().tag_filter.as_deref()
    }

    /// Reads the tags again (after Edit Tags, or the Tags column was turned on).
    pub fn refresh_tags(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            self.scan_tags(ix, cx);
        }
    }

    /// The tags of the active tab's item `name`, as last read.
    pub fn tags_of(&self, name: &VfsPath) -> Vec<dusk_core::tags::Tag> {
        let tab = self.tab();
        tab.tags
            .as_ref()
            .filter(|t| t.location == tab.location)
            .and_then(|t| t.map.get(name).cloned())
            .unwrap_or_default()
    }

    /// Folder Sizes on or off for the active tab (`Cmd+K S`, SPEC §2.2).
    pub fn toggle_folder_sizes(&mut self, cx: &mut Context<Self>) {
        let ix = self.active;
        let tab = &mut self.tabs[ix];
        tab.show_sizes = !tab.show_sizes;
        tab.sizes = None;
        tab.sizes_gen = tab.sizes_gen.wrapping_add(1);
        if tab.show_sizes {
            self.scan_sizes(ix, cx);
        } else if tab.options.sort == SortColumn::Size {
            // Folders lose their totals: re-list so they sort as before.
            self.load_tab(ix, None, true, cx);
        }
        cx.notify();
    }

    /// With the cursor on `..`: the folder and its items for the Detail tab's size breakdown,
    /// with the sizes already known (files, folders Folder Sizes measured).
    pub fn breakdown_items(&self) -> Option<(VfsUri, Vec<crate::detail::SizeItem>)> {
        let tab = self.tab();
        // `cursor_row()` skips `..` by design, so ask for the `..` row itself.
        if tab.search.is_some() || tab.overlaid() || !tab.on_parent_link() || tab.loading {
            return None;
        }
        let scan = tab.sizes.as_ref().filter(|s| s.location == tab.location);
        let items = tab
            .sorted
            .iter()
            .filter(|r| !r.is_parent_link)
            .map(|r| {
                let is_dir = r.meta.kind == EntryKind::Dir;
                let size = match (is_dir, scan) {
                    (true, Some(scan)) => scan.sizes.get(&r.name).copied().flatten().map(|s| s.bytes),
                    (true, None) => None,
                    (false, _) if r.meta.kind == EntryKind::File => r.meta.size,
                    _ => Some(0),
                };
                crate::detail::SizeItem { name: r.name.clone(), display: r.display.clone(), is_dir, size }
            })
            .collect();
        Some((tab.location.clone(), items))
    }

    pub fn shows_folder_sizes(&self) -> bool {
        self.tab().show_sizes
    }

    /// The measured size of the folder `name` in the active tab, if known.
    pub fn folder_size(&self, name: &VfsPath) -> Option<FolderSize> {
        self.tab().sizes.as_ref().and_then(|s| s.sizes.get(name).copied().flatten())
    }

    /// Measures the folders of tab `ix` that have no size yet.
    fn scan_sizes(&mut self, ix: usize, cx: &mut Context<Self>) {
        let fs: Arc<dyn FileSystem> = self.vfs.clone();
        let tab = &mut self.tabs[ix];
        if !tab.show_sizes || tab.search.is_some() || tab.loading || tab.error.is_some() {
            return;
        }
        if tab.sizes.as_ref().is_some_and(|s| s.location != tab.location) {
            tab.sizes = None;
            tab.sizes_gen = tab.sizes_gen.wrapping_add(1);
        }
        let location = tab.location.clone();
        let scan = tab.sizes.get_or_insert_with(|| SizeScan {
            location: location.clone(),
            sizes: Arc::default(),
            pending: 0,
            max: 0,
            cancel: CancellationToken::new(),
            _task: None,
        });
        if scan.pending > 0 {
            return; // picked up again when the running batch finishes
        }
        let names: HashSet<&VfsPath> = tab.raw.iter().map(|r| &r.name).collect();
        if scan.sizes.keys().any(|k| !names.contains(k)) {
            Arc::make_mut(&mut scan.sizes).retain(|k, _| names.contains(k));
        }
        let todo: Vec<VfsPath> = tab
            .raw
            .iter()
            .filter(|r| !r.is_parent_link && r.meta.kind == EntryKind::Dir && !scan.sizes.contains_key(&r.name))
            .map(|r| r.name.clone())
            .collect();
        scan.max = tab.raw.iter().filter_map(|r| scan.of(r)).max().unwrap_or(0);
        if todo.is_empty() {
            self.apply_sizes(ix, cx);
            return;
        }
        scan.pending = todo.len();
        let mut rx = folder_size::sizes_of(fs, location.clone(), todo, scan.cancel.clone());
        let id = tab.id;
        scan._task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = rx.recv().await {
                // Gather what else finished, so the list redraws a few times a second at most.
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = this.update(cx, |pane, cx| {
                    let Some(ix) = pane.tabs.iter().position(|t| t.id == id) else { return };
                    let tab = &mut pane.tabs[ix];
                    let Some(scan) = tab.sizes.as_mut().filter(|s| s.location == location) else { return };
                    let sizes = Arc::make_mut(&mut scan.sizes);
                    for (name, result) in batch {
                        scan.pending = scan.pending.saturating_sub(1);
                        match result {
                            Err(VfsError::Cancelled) => {}
                            r => {
                                sizes.insert(name, r.ok());
                            }
                        }
                    }
                    scan.max = tab.raw.iter().filter_map(|r| scan.of(r)).max().unwrap_or(0);
                    tab.sizes_gen = tab.sizes_gen.wrapping_add(1);
                    if scan.pending == 0 {
                        pane.scan_sizes(ix, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Gives measured folders their totals in the listing, so sorting by size ranks them.
    fn apply_sizes(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        let Some(scan) = &tab.sizes else { return };
        let mut changed = false;
        let raw: Vec<Arc<Row>> = tab
            .raw
            .iter()
            .map(|r| match (r.meta.kind == EntryKind::Dir).then(|| scan.of(r)).flatten() {
                Some(bytes) if r.meta.size != Some(bytes) => {
                    changed = true;
                    Arc::new(r.with_size(bytes))
                }
                _ => r.clone(),
            })
            .collect();
        if !changed {
            return;
        }
        tab.raw = Arc::new(raw);
        if tab.options.sort == SortColumn::Size {
            self.rebuild_tab(ix, cx);
        }
    }

    /// Starts watching a tab's folder once it has loaded, replacing the watch on its previous
    /// folder. Changes refresh the tab quietly.
    fn ensure_watch(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let vfs = self.vfs.clone();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        if tab.search.is_some() {
            return; // search results are a snapshot; Cmd+R searches again
        }
        let fs = vfs.backend(&tab.location);
        if tab.watch.as_ref().is_some_and(|w| w.location == tab.location) {
            return;
        }
        if let Some(old) = tab.watch.take() {
            old.cancel.cancel();
        }
        let cancel = CancellationToken::new();
        let Some(mut rx) = dusk_core::watch::watch_debounced(fs, tab.location.clone(), cancel.clone()) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            while rx.recv().await.is_some() {
                let alive = this.update(cx, |pane, cx| {
                    if let Some(ix) = pane.tabs.iter().position(|t| t.id == tab_id) {
                        pane.refresh_tab(ix, None, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        tab.watch = Some(Watch { location: tab.location.clone(), cancel, _task: task });
    }

    /// Re-lists tab `ix` in place. `focus` moves the cursor to that item; otherwise it stays.
    fn refresh_tab(&mut self, ix: usize, focus: Option<VfsPath>, cx: &mut Context<Self>) {
        let tab = &self.tabs[ix];
        if tab.loading && !tab.quiet {
            return; // a full load is already on its way
        }
        let focus = focus.or_else(|| tab.cursor_row().map(|r| r.name.clone()));
        self.load_tab(ix, focus, true, cx);
    }

    /// Refreshes the active tab after a file operation, optionally landing on `focus`.
    pub fn refresh(&mut self, focus: Option<VfsPath>, cx: &mut Context<Self>) {
        self.refresh_tab(self.active, focus, cx);
    }

    /// Opens a search tab: files under the current location that match `query`.
    pub fn open_search(&mut self, query: SearchQuery, cx: &mut Context<Self>) {
        let location = self.location().clone();
        let options = self.tab().options;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = Tab::new(id, location, options);
        tab.search = Some(Arc::new(query));
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.detail = None;
        self.load(None, cx);
    }

    pub fn shows_hidden(&self) -> bool {
        self.tab().options.show_hidden
    }

    pub fn is_search(&self) -> bool {
        self.tab().search.is_some()
    }

    /// The first matching line of the cursor's file in a search tab.
    pub fn cursor_hit_line(&self) -> Option<u64> {
        self.tab().cursor_row()?.hits.as_ref().map(|h| h.line)
    }

    /// Cached capabilities of the active tab's location (populated off the UI thread).
    pub fn capabilities(&self) -> VfsCapabilities {
        let tab = self.tab();
        tab.caps
            .as_ref()
            .filter(|(u, _)| u == &tab.location)
            .map(|(_, c)| *c)
            .unwrap_or_else(|| fallback_capabilities(&tab.location))
    }

    /// The file system of the active tab's location (writable and watchable where it is).
    pub fn fs(&self) -> Arc<dyn FileSystem> {
        self.vfs.backend(self.location())
    }

    /// Every file system, dispatched by location (for reading items from any pane).
    pub fn vfs(&self) -> Arc<Vfs> {
        self.vfs.clone()
    }

    /// The selected items in display order, or the item under the cursor when nothing is selected.
    pub fn targets(&self) -> Vec<Target> {
        let tab = self.tab();
        if let Some((_, picks)) = &tab.git_view {
            // The Git view's marked changes, as files in the working tree.
            let picks = picks.lock().map(|p| p.clone()).unwrap_or_default();
            return picks
                .into_iter()
                .filter_map(|(uri, is_dir)| {
                    let name = VfsPath::from(std::path::Path::new(uri.local_path()?.file_name()?));
                    Some(Target { display: name.to_string_lossy().into_owned().into(), name, uri, is_dir })
                })
                .collect();
        }
        if tab.overlaid() {
            return Vec::new();
        }
        let make = |r: &Arc<Row>| Target {
            uri: tab.location.join(&r.name),
            name: r.name.clone(),
            display: r.display.clone(),
            is_dir: r.is_dir_like(),
        };
        if tab.selection.is_empty() {
            tab.cursor_row().map(make).into_iter().collect()
        } else {
            tab.rows.iter().filter(|r| tab.selection.contains(&r.name)).map(make).collect()
        }
    }

    /// Batch Rename's input (SPEC §2.2): the selected items (or the cursor's) in the order
    /// shown, and every name in the folder.
    pub fn rename_items(&self) -> (Vec<dusk_core::batch_rename::Item>, std::collections::HashSet<VfsPath>) {
        let tab = self.tab();
        if tab.overlaid() {
            return (Vec::new(), Default::default());
        }
        let pick = |r: &Arc<Row>| dusk_core::batch_rename::Item { name: r.name.clone(), meta: r.meta.clone() };
        let items = if tab.selection.is_empty() {
            tab.cursor_row().filter(|r| !r.is_parent_link).map(pick).into_iter().collect()
        } else {
            tab.rows.iter().filter(|r| tab.selection.contains(&r.name)).map(pick).collect()
        };
        let existing = tab.raw.iter().map(|r| r.name.clone()).collect();
        (items, existing)
    }

    /// Keeps a renamed item selected under its new name.
    pub fn rename_selected(&mut self, old: &VfsPath, new: &VfsPath) {
        let tab = self.tab_mut();
        if tab.selection.remove(old) {
            tab.selection.insert(new.clone());
            tab.selection_gen = tab.selection_gen.wrapping_add(1);
        }
    }

    /// The item under the cursor.
    pub fn cursor_target(&self) -> Option<Target> {
        let tab = self.tab();
        if tab.overlaid() {
            return None;
        }
        tab.cursor_row().map(|r| Target {
            uri: tab.location.join(&r.name),
            name: r.name.clone(),
            display: r.display.clone(),
            is_dir: r.is_dir_like(),
        })
    }

    /// Whether the pane shows a folder that has finished loading without an error.
    /// Whether the visible tab is still listing its folder.
    pub fn is_loading(&self) -> bool {
        self.tab().loading
    }

    pub fn is_ready(&self) -> bool {
        let tab = self.tab();
        !tab.loading && tab.error.is_none() && !tab.overlaid()
    }

    // ---- Docker view ------------------------------------------------------------------------

    /// Shows the Docker view in the active tab, over its folder.
    pub fn open_docker(&mut self, view: Entity<crate::docker::DockerView>, cx: &mut Context<Self>) {
        self.detail = None;
        self.tab_mut().ai = None;
        self.tab_mut().scripts = None;
        self.tab_mut().tool = None;
        self.tab_mut().docker = Some(view);
        cx.notify();
    }

    /// The Docker view of the active tab, if it shows one.
    pub fn docker(&self) -> Option<&Entity<crate::docker::DockerView>> {
        self.tab().docker.as_ref()
    }

    /// Any tab's Docker view (the first), for reusing it.
    pub fn any_docker(&self) -> Option<(usize, Entity<crate::docker::DockerView>)> {
        self.tabs.iter().enumerate().find_map(|(i, t)| t.docker.clone().map(|d| (i, d)))
    }

    pub fn show_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.activate_tab(ix, cx);
    }

    /// Opens `location` in a new tab (Docker view: Shift+Enter).
    pub fn open_new_tab(&mut self, location: VfsUri, cx: &mut Context<Self>) {
        self.open_tab_with(location, None, None, cx);
    }

    /// Shows the Git view in the active tab, over its folder (replacing a Docker view).
    pub fn open_git_view(&mut self, view: Entity<crate::git_view::GitView>, cx: &mut Context<Self>) {
        self.detail = None;
        let picks = view.read(cx).picks();
        let tab = self.tab_mut();
        tab.docker = None;
        tab.ai = None;
        tab.scripts = None;
        tab.tool = None;
        tab.git_view = Some((view, picks));
        cx.notify();
    }

    /// The Git view of the active tab, if it shows one.
    pub fn git_view(&self) -> Option<&Entity<crate::git_view::GitView>> {
        self.tab().git_view.as_ref().map(|(v, _)| v)
    }

    /// Whether any tab holds `view` (it keeps running in a background tab).
    pub fn holds_git_view(&self, view: &Entity<crate::git_view::GitView>) -> bool {
        self.tabs.iter().any(|t| t.git_view.as_ref().is_some_and(|(v, _)| v == view))
    }

    pub fn close_git_view(&mut self, cx: &mut Context<Self>) {
        if self.tab_mut().git_view.take().is_some() {
            cx.notify();
        }
    }

    /// Shows the AI Config Inspector in the active tab, over its folder.
    pub fn open_ai_view(&mut self, view: Entity<crate::ai_view::AiView>, cx: &mut Context<Self>) {
        self.detail = None;
        let tab = self.tab_mut();
        tab.docker = None;
        tab.git_view = None;
        tab.scripts = None;
        tab.tool = None;
        tab.ai = Some(view);
        cx.notify();
    }

    /// The AI Config Inspector of the active tab, if it shows one.
    pub fn ai_view(&self) -> Option<&Entity<crate::ai_view::AiView>> {
        self.tab().ai.as_ref()
    }

    /// Whether any tab holds `view`.
    pub fn holds_ai_view(&self, view: &Entity<crate::ai_view::AiView>) -> bool {
        self.tabs.iter().any(|t| t.ai.as_ref() == Some(view))
    }

    /// Shows the Scripts view in the active tab, over its folder (SPEC §2.11, M13).
    pub fn open_scripts_view(&mut self, view: Entity<crate::scripts_view::ScriptsView>, cx: &mut Context<Self>) {
        self.detail = None;
        let tab = self.tab_mut();
        tab.docker = None;
        tab.git_view = None;
        tab.ai = None;
        tab.tool = None;
        tab.scripts = Some(view);
        cx.notify();
    }

    /// The Scripts view of the active tab, if it shows one.
    pub fn scripts_view(&self) -> Option<&Entity<crate::scripts_view::ScriptsView>> {
        self.tab().scripts.as_ref()
    }

    /// Whether any tab holds `view`.
    pub fn holds_scripts_view(&self, view: &Entity<crate::scripts_view::ScriptsView>) -> bool {
        self.tabs.iter().any(|t| t.scripts.as_ref() == Some(view))
    }

    /// Shows a Dependency, Homebrew, Cleanup or Ports view in the active tab (SPEC §2.11).
    pub fn open_tool_view(&mut self, view: Entity<crate::tool_view::ToolView>, cx: &mut Context<Self>) {
        self.detail = None;
        let kind = view.read(cx).kind();
        let tab = self.tab_mut();
        tab.docker = None;
        tab.git_view = None;
        tab.ai = None;
        tab.scripts = None;
        tab.tool = Some(view);
        tab.tool_kind = Some(kind);
        cx.notify();
    }

    /// The list view of the active tab, if it shows one.
    pub fn tool_view(&self) -> Option<&Entity<crate::tool_view::ToolView>> {
        self.tab().tool.as_ref()
    }

    /// Whether any tab holds `view`.
    pub fn holds_tool_view(&self, view: &Entity<crate::tool_view::ToolView>) -> bool {
        self.tabs.iter().any(|t| t.tool.as_ref() == Some(view))
    }

    pub fn close_tool_view(&mut self, cx: &mut Context<Self>) {
        if self.tab_mut().tool.take().is_some() {
            cx.notify();
        }
    }

    pub fn close_scripts_view(&mut self, cx: &mut Context<Self>) {
        if self.tab_mut().scripts.take().is_some() {
            cx.notify();
        }
    }

    pub fn close_ai_view(&mut self, cx: &mut Context<Self>) {
        if self.tab_mut().ai.take().is_some() {
            cx.notify();
        }
    }

    pub fn close_docker(&mut self, cx: &mut Context<Self>) {
        if self.tab_mut().docker.take().is_some() {
            cx.notify();
        }
    }

    /// Re-sorts or re-filters the current listing on the I/O runtime, keeping the cursor's entry.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rebuild_tab(self.active, cx);
    }

    fn rebuild_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &self.tabs[ix];
        let (id, raw, options) = (tab.id, tab.raw.clone(), tab.options);
        let focus = tab.cursor_row().map(|r| r.name.clone());
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let Some(view) = listing::rebuild_view(raw, options, focus).await else { return };
            tracing::info!(target: "duskc::perf", ms = metrics::ms(started.elapsed()), rows = view.rows.len(), "re-sort");
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) else { return };
                if tab.options != options {
                    return; // superseded by a newer change
                }
                if tab.filter.is_some() {
                    tab.sorted = view.rows;
                    this.refilter(id, false, cx);
                    return;
                }
                let (rows, focus) = tab.present(view.rows.clone(), view.focus_index);
                tab.sorted = view.rows;
                tab.set_rows(rows);
                tab.cursor = focus.unwrap_or(0).min(tab.rows.len().saturating_sub(1));
                tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- navigation -------------------------------------------------------------------------

    pub fn navigate(&mut self, location: VfsUri, focus: Option<VfsPath>, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.location == location {
            return;
        }
        let previous = std::mem::replace(&mut tab.location, location);
        tab.history.push(previous);
        tab.clear_selection();
        tab.search = None;
        tab.docker = None;
        tab.git_view = None;
        tab.ai = None;
        tab.scripts = None;
        tab.tool = None;
        // A tag filter belongs to the folder it was set in.
        tab.tag_filter = None;
        self.load(focus, cx);
    }

    /// Leaves every tab that is on `host` (after a disconnect): back through history to the
    /// last place that isn't on it, or the home folder.
    pub fn leave_host(&mut self, host: &str, cx: &mut Context<Self>) {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into());
        let mut changed = Vec::new();
        for (ix, tab) in self.tabs.iter_mut().enumerate() {
            if tab.location.ssh_host() != Some(host) {
                continue;
            }
            let mut target = None;
            while let Some(prev) = tab.history.go_back(tab.location.clone()) {
                tab.location = prev.clone();
                if prev.ssh_host() != Some(host) {
                    target = Some(prev);
                    break;
                }
            }
            tab.location = target.unwrap_or_else(|| VfsUri::local(home.as_path()));
            tab.clear_selection();
            tab.search = None;
            tab.tag_filter = None;
            changed.push(ix);
        }
        for ix in changed {
            self.load_tab(ix, None, false, cx);
        }
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        // The Docker view sits over its folder: Back returns to it.
        let tab = self.tab_mut();
        if tab.docker.take().is_some()
            || tab.git_view.take().is_some()
            || tab.ai.take().is_some()
            || tab.scripts.take().is_some()
            || tab.tool.take().is_some()
        {
            window.focus(&self.focus_handle);
            cx.notify();
            return;
        }
        let tab = self.tab_mut();
        let current = tab.location.clone();
        if let Some(target) = tab.history.go_back(current.clone()) {
            tab.location = target.clone();
            tab.clear_selection();
            // Coming back up lands on the folder we came from.
            let focus = child_name_toward(&target, &current);
            self.load(focus, cx);
        }
    }

    fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        let current = tab.location.clone();
        if let Some(target) = tab.history.go_forward(current.clone()) {
            tab.location = target.clone();
            tab.clear_selection();
            let focus = child_name_toward(&target, &current);
            self.load(focus, cx);
        }
    }

    fn parent(&mut self, _: &Parent, _: &mut Window, cx: &mut Context<Self>) {
        self.go_parent(cx);
    }

    fn go_parent(&mut self, cx: &mut Context<Self>) {
        // A search tab goes back to the folder it searched.
        if self.tab().search.is_some() {
            let tab = self.tab_mut();
            tab.search = None;
            tab.tag_filter = None;
            tab.clear_selection();
            self.load(None, cx);
            return;
        }
        // At an archive's root this leaves the archive, landing on its file.
        if let Some((up, focus)) = self.location().up() {
            self.navigate(up, focus, cx);
        }
    }

    fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        self.open_cursor(cx);
    }

    /// `→`: folders (and archives, `..`) open; on a file it shows the preview in the other
    /// pane, or closes it when it is already open.
    fn open_or_preview(&mut self, _: &OpenOrPreview, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let opens = match tab.rows.get(tab.cursor) {
            None => return,
            Some(row) => {
                row.is_parent_link
                    || row.is_dir_like()
                    || (matches!(row.meta.kind, EntryKind::File)
                        && ArchiveFormat::from_name(row.name.as_bytes()).is_some())
            }
        };
        if opens {
            self.open_cursor(cx);
        } else {
            window.dispatch_action(Box::new(TogglePreview), cx);
        }
    }

    fn open_cursor(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        if tab.on_parent_link() {
            self.go_parent(cx);
            return;
        }
        let Some(row) = tab.cursor_row().cloned() else { return };
        let target = tab.location.join(&row.name);
        if row.is_dir_like() {
            self.navigate(target, None, cx);
        } else if let Some(format) = ArchiveFormat::from_name(row.name.as_bytes())
            && matches!(row.meta.kind, EntryKind::File)
        {
            // Enter mounts an archive read-only (SPEC §2.3).
            self.navigate(VfsUri::archive(target, format), None, cx);
        } else {
            launch::open_with_default_app(self.fs(), &target);
        }
    }

    /// Lists the active tab again in place (after an iCloud action changed the items).
    pub fn reload_quietly(&mut self, cx: &mut Context<Self>) {
        let focus = self.tab().cursor_row().map(|r| r.name.clone());
        let ix = self.active;
        self.load_tab(ix, focus, true, cx);
    }

    /// The names of the active tab's items (not `..`).
    pub fn items(&self) -> Vec<VfsPath> {
        self.tab().raw.iter().filter(|r| !r.is_parent_link).map(|r| r.name.clone()).collect()
    }

    fn reload(&mut self, _: &Reload, _: &mut Window, cx: &mut Context<Self>) {
        let focus = self.tab().cursor_row().map(|r| r.name.clone());
        self.load(focus, cx);
    }

    // ---- Quick Select ---------------------------------------------------------------------

    /// Typing in the pane opens Quick Select (not in `vim-modal`, which uses `/`).
    fn type_to_filter(cx: &App) -> bool {
        let k = &AppConfig::config(cx).keymap;
        k.type_to_filter && k.profile != KeymapProfile::VimModal
    }

    fn open_quick_select(&mut self, _: &OpenQuickSelect, window: &mut Window, cx: &mut Context<Self>) {
        self.start_filter("", window, cx);
    }

    /// Opens Quick Select with `text` typed into it, or appends `text` if it is open.
    fn start_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.is_some() || self.tab().error.is_some() {
            return;
        }
        if let Some(f) = &self.tab().filter {
            let input = f.input.clone();
            window.focus(&input.focus_handle(cx));
            if !text.is_empty() {
                input.update(cx, |i, cx| {
                    let t = format!("{}{text}", i.text());
                    i.set_text(&t, cx);
                });
            }
            return;
        }
        let tab_id = self.tab().id;
        let input = cx.new(|cx| TextInput::new(text, text.len()..text.len(), cx).with_placeholder("Filter").bare());
        let changes = cx.subscribe(&input, move |this, input, _: &InputEvent, cx| {
            let query = input.read(cx).text().to_string();
            this.set_filter_query(tab_id, query, cx);
        });
        self.tab_mut().filter = Some(QuickFilter {
            input: input.clone(),
            query: String::new(),
            generation: 0,
            _changes: changes,
            _task: None,
        });
        window.focus(&input.focus_handle(cx));
        if !text.is_empty() {
            self.set_filter_query(tab_id, text.to_string(), cx);
        }
        cx.notify();
    }

    fn set_filter_query(&mut self, tab_id: u64, query: String, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let Some(f) = &mut tab.filter else { return };
        if f.query == query {
            return;
        }
        f.query = query;
        self.refilter(tab_id, true, cx);
    }

    /// Re-runs the filter on the I/O runtime. With `best` (a new query) the cursor goes to the
    /// best match; otherwise (a refresh) it stays on its item.
    fn refilter(&mut self, tab_id: u64, best: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let keep = tab.cursor_row().map(|r| r.name.clone());
        let sorted = tab.sorted.clone();
        let Some(f) = &mut tab.filter else { return };
        f.generation += 1;
        let (generation, query) = (f.generation, f.query.clone());
        f._task = Some(cx.spawn(async move |this, cx| {
            let Some((rows, best_ix)) = listing::filter_view(sorted, query).await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
                if tab.filter.as_ref().map(|f| f.generation) != Some(generation) {
                    return;
                }
                let cursor =
                    if best { best_ix } else { keep.as_ref().and_then(|k| rows.iter().position(|r| &r.name == k)) };
                tab.set_rows(rows);
                tab.cursor = cursor.unwrap_or(0).min(tab.rows.len().saturating_sub(1));
                tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
                cx.notify();
            });
        }));
    }

    fn close_quick_select(&mut self, _: &CloseQuickSelect, window: &mut Window, cx: &mut Context<Self>) {
        self.end_filter(cx);
        window.focus(&self.focus_handle);
    }

    /// Closes Quick Select; the cursor stays on its item.
    fn end_filter(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.filter.take().is_none() {
            return;
        }
        let keep = tab.cursor_row().map(|r| r.name.clone());
        let focus = keep.and_then(|k| tab.sorted.iter().position(|r| r.name == k));
        let (rows, focus) = tab.present(tab.sorted.clone(), focus);
        tab.set_rows(rows);
        tab.cursor = focus.unwrap_or(0);
        tab.scroll.scroll_to_item(tab.cursor, ScrollStrategy::Center);
        cx.notify();
    }

    // ---- Detail tab -----------------------------------------------------------------------

    pub fn detail(&self) -> Option<&Entity<DetailView>> {
        self.detail.as_ref()
    }

    pub fn set_detail(&mut self, detail: Option<Entity<DetailView>>, cx: &mut Context<Self>) {
        self.detail = detail;
        cx.notify();
    }

    /// Whether keyboard focus is inside this pane's Detail tab.
    pub fn detail_focused(&self, window: &Window, cx: &App) -> bool {
        self.detail.as_ref().is_some_and(|d| d.focus_handle(cx).contains_focused(window, cx))
    }

    /// After Full Disk Access is granted: reload tabs that couldn't be read because of it.
    pub fn reload_access_errors(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            if self.tabs[ix].error.as_ref().is_some_and(|e| e.needs_full_disk_access) {
                self.load_tab(ix, None, false, cx);
            }
        }
    }

    // ---- cursor & selection -----------------------------------------------------------------

    fn move_cursor(&mut self, to: usize, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.rows.is_empty() {
            return;
        }
        let to = to.min(tab.rows.len() - 1);
        let strategy = if to < tab.cursor { ScrollStrategy::Top } else { ScrollStrategy::Bottom };
        tab.cursor = to;
        tab.cursor_moved = true;
        tab.scroll.scroll_to_item(to, strategy);
        cx.notify();
    }

    fn cursor_up(&mut self, _: &CursorUp, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.move_cursor(c.saturating_sub(1), cx);
    }

    fn cursor_down(&mut self, _: &CursorDown, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.move_cursor(c + 1, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.move_cursor(c.saturating_sub(PAGE_ROWS), cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.move_cursor(c + PAGE_ROWS, cx);
    }

    fn cursor_home(&mut self, _: &CursorHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(0, cx);
    }

    fn cursor_end(&mut self, _: &CursorEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(usize::MAX, cx);
    }

    fn toggle_row(&mut self, ix: usize) {
        let tab = self.tab_mut();
        if let Some(row) = tab.rows.get(ix)
            && !row.is_parent_link
        {
            if !tab.selection.remove(&row.name) {
                tab.selection.insert(row.name.clone());
            }
            tab.selection_gen = tab.selection_gen.wrapping_add(1);
        }
    }

    fn set_row_selected(&mut self, ix: usize, selected: bool) {
        let tab = self.tab_mut();
        if let Some(row) = tab.rows.get(ix).filter(|r| !r.is_parent_link) {
            let changed =
                if selected { tab.selection.insert(row.name.clone()) } else { tab.selection.remove(&row.name) };
            if changed {
                tab.selection_gen = tab.selection_gen.wrapping_add(1);
            }
        }
    }

    /// `Space`: mark or unmark the cursor row and move down, as in commander-style managers.
    fn toggle_select(&mut self, _: &ToggleSelect, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.toggle_row(c);
        self.move_cursor(c + 1, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.set_row_selected(c, true);
        self.move_cursor(c + 1, cx);
        let c = self.tab().cursor;
        self.set_row_selected(c, true);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let c = self.tab().cursor;
        self.set_row_selected(c, true);
        self.move_cursor(c.saturating_sub(1), cx);
        let c = self.tab().cursor;
        self.set_row_selected(c, true);
    }

    /// `Cmd+A` selects everything; pressed again with everything selected, it clears.
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.item_count() > 0 && tab.selection.len() >= tab.item_count() {
            tab.clear_selection();
        } else {
            tab.selection = tab.rows.iter().filter(|r| !r.is_parent_link).map(|r| r.name.clone()).collect();
            tab.selection_gen = tab.selection_gen.wrapping_add(1);
        }
        cx.notify();
    }

    fn toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        let show = !self.tab().options.show_hidden;
        self.set_show_hidden(show, cx);
    }

    /// Shows or hides hidden files in every tab (`general.show_hidden` changed, or `⇧⌘.`).
    pub fn set_show_hidden(&mut self, show: bool, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            if self.tabs[ix].options.show_hidden == show {
                continue;
            }
            self.tabs[ix].options.show_hidden = show;
            self.rebuild_tab(ix, cx);
        }
        cx.notify();
    }

    fn sort_by(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.options.sort == column {
            tab.options.ascending = !tab.options.ascending;
        } else {
            tab.options.sort = column;
            tab.options.ascending = column == SortColumn::Name;
        }
        self.rebuild(cx);
        cx.notify();
    }

    /// Once the pointer has moved a few pixels with the button held, hands the drag to AppKit
    /// so files can be dropped on Finder and other apps (SPEC §4.3).
    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, _cx: &mut Context<Self>) {
        let Some((ix, origin)) = self.drag_origin else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag_origin = None;
            return;
        }
        let moved = event.position - origin;
        if moved.x.abs() < px(5.) && moved.y.abs() < px(5.) {
            return;
        }
        self.drag_origin = None;
        let tab = self.tab();
        let Some(row) = tab.rows.get(ix).filter(|r| !r.is_parent_link) else { return };
        let names: Vec<VfsPath> = if tab.selection.contains(&row.name) {
            tab.rows.iter().filter(|r| tab.selection.contains(&r.name)).map(|r| r.name.clone()).collect()
        } else {
            vec![row.name.clone()]
        };
        let uris: Vec<VfsUri> = names.iter().map(|n| tab.location.join(n)).collect();
        let Some(ns_view) = native_view(window) else { return };
        // SAFETY: the view belongs to this window, which is handling the current mouse event.
        if !unsafe { launch::start_file_drag(ns_view, &uris) } {
            tracing::debug!("outbound drag could not start");
        }
    }

    fn on_row_click(&mut self, ix: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        let mods = event.modifiers();
        if mods.platform {
            self.toggle_row(ix);
            cx.notify();
            return;
        }
        if mods.shift {
            let from = self.tab().cursor;
            let (lo, hi) = if from <= ix { (from, ix) } else { (ix, from) };
            for i in lo..=hi {
                self.set_row_selected(i, true);
            }
        }
        let tab = self.tab_mut();
        tab.cursor = ix.min(tab.rows.len().saturating_sub(1));
        tab.cursor_moved = true;
        if event.click_count() >= 2 && !mods.shift {
            self.open_cursor(cx);
        }
        cx.notify();
    }

    // ---- rendering --------------------------------------------------------------------------

    fn render_tab_strip(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let many = self.tabs.len() > 1;
        div().flex().h(px(28.)).flex_shrink_0().bg(theme.chrome_bg).border_b_1().border_color(theme.border).children(
            self.tabs.iter().enumerate().map(|(ix, tab)| {
                let active = ix == self.active;
                div()
                    .id(("tab", tab.id))
                    .group("tab")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_6()
                    .relative()
                    .text_size(px(12.))
                    .when(ix > 0, |d| d.border_l_1().border_color(theme.border))
                    .when(active, |d| d.bg(theme.tab_active_bg).text_color(theme.text))
                    .when(!active, |d| d.text_color(theme.text_secondary).hover(|s| s.bg(theme.hover_bg)))
                    .child(div().overflow_hidden().ellipsis().child(tab.title()))
                    .when(many, |d| {
                        d.child(
                            div()
                                .id(("close-tab", tab.id))
                                .absolute()
                                .left(px(6.))
                                .size(px(16.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.))
                                .text_color(theme.text_secondary)
                                .invisible()
                                .group_hover("tab", |s| s.visible())
                                .hover(|s| s.bg(theme.hover_bg))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab_at(ix, cx);
                                    this.focus_tab(window, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_tab(ix, cx);
                        this.focus_tab(window, cx);
                    }))
            }),
        )
    }

    /// The host chip at the start of the path bar for remote locations (SPEC §2.3, §2.9):
    /// the host, a dot for its connection state, and DANGER for hosts marked so.
    fn render_host_badge(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use dusk_vfs::ConnState;
        let host = self.location().ssh_host()?.to_string();
        let danger = AppConfig::config(cx).ssh.is_danger(&host);
        // Why a connection failed shows in the pane's error view; the dot is the summary.
        let dot = match self.vfs.sftp().state(&host) {
            Some(ConnState::Connected) => theme.success,
            Some(ConnState::Connecting | ConnState::Lost) | None => theme.warning_border,
            Some(ConnState::Failed(_)) => theme.danger,
        };
        let fg = if danger { theme.on_accent } else { theme.text };
        Some(
            div()
                .id("host-badge")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .mr_1()
                .px_1p5()
                .h(px(18.))
                .rounded(px(4.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .when(danger, |d| d.bg(theme.danger))
                .when(!danger, |d| d.border_1().border_color(theme.separator))
                .text_color(fg)
                .child(div().size(px(7.)).rounded_full().bg(dot))
                .child(host)
                .when(danger, |d| d.child("DANGER"))
                .child(div().ml_0p5().text_color(fg.opacity(0.6)).child("✕"))
                .hover(|s| s.opacity(0.85))
                .on_click(cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle);
                    window.dispatch_action(Box::new(Disconnect), cx);
                }))
                .into_any_element(),
        )
    }

    /// Whether this pane shows a location marked `danger = true`.
    pub fn is_danger(&self, cx: &App) -> bool {
        let config = AppConfig::config(cx);
        if let Some((_, engine, _)) = self.location().docker_object() {
            return config.is_danger_engine(engine);
        }
        self.location().ssh_host().is_some_and(|h| config.ssh.is_danger(h))
    }

    /// A banner when this location lists only part of its folders (a stopped container).
    fn render_listing_note(&self, theme: &Theme) -> Option<gpui::AnyElement> {
        let location = self.location();
        location.docker_object()?;
        let note = self.fs().listing_note(location)?;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .flex_shrink_0()
                .bg(theme.warning_border.opacity(0.12))
                .border_b_1()
                .border_color(theme.separator)
                .text_size(px(11.))
                .child(div().flex_1().min_w_0().whitespace_normal().text_color(theme.text_secondary).child(note))
                .child(
                    div()
                        .id("open-path")
                        .flex_shrink_0()
                        .px_2()
                        .py(px(1.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|h| h.bg(theme.hover_bg))
                        .child("Open Path…")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::actions::GoToLocationHere), cx)
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_path_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let location = self.location().clone();
        let crumbs = crumbs(&location);
        let badge = self.render_host_badge(theme, cx);
        let git_badge = self.render_git_badge(theme);
        let ai_badge = self.render_ai_badge(theme);
        let project_badge = self.render_project_badge(theme);
        let danger = self.is_danger(cx);
        let pane = cx.entity().downgrade();
        let shown_last = fit_crumbs(crumbs.clone(), self.crumbs_width).len() - 1;
        let searching = self.tab().search.as_ref().map(|q| {
            let flags = match (q.regex, q.match_case) {
                (true, true) => " (regex, match case)",
                (true, false) => " (regex)",
                (false, true) => " (match case)",
                (false, false) => "",
            };
            div()
                .flex_shrink_0()
                .pr_1()
                .text_color(theme.text_secondary)
                .child(SharedString::from(format!("Search “{}”{flags} in", q.pattern)))
        });
        div()
            .flex()
            .items_center()
            .h(px(26.))
            .flex_shrink_0()
            .px_2()
            .gap_0p5()
            .overflow_hidden()
            .text_size(px(12.))
            .children(badge)
            .children(searching)
            .when(danger, |d| d.bg(theme.danger.opacity(0.12)).border_t_2().border_color(theme.danger))
            .border_b_1()
            .when(!danger, |d| d.border_color(theme.separator))
            // The folders: when they don't fit, the ones nearest the root fold into `…`, and
            // the badges keep their size.
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                let width = f32::from(bounds.size.width);
                                let _ = pane.update(cx, |p, cx| {
                                    if (p.crumbs_width - width).abs() > 1. {
                                        p.crumbs_width = width;
                                        cx.notify();
                                    }
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(fit_crumbs(crumbs, self.crumbs_width).into_iter().enumerate().map(
                        |(ix, (label, target))| {
                            let current = ix == shown_last;
                            let next = child_name_toward(&target, &location);
                            let folded = label.as_ref() == "…";
                            div()
                                .flex()
                                .items_center()
                                .when(current, |d| d.min_w_0())
                                .when(!current, |d| d.flex_shrink_0())
                                .when(ix > 0, |d| {
                                    d.child(div().flex_shrink_0().px_0p5().text_color(theme.text_tertiary).child("›"))
                                })
                                .child(
                                    div()
                                        .id(("crumb", ix))
                                        .flex()
                                        .items_center()
                                        .min_w_0()
                                        .gap_1()
                                        .px_1()
                                        .rounded(px(4.))
                                        .hover(|s| s.bg(theme.hover_bg))
                                        .text_color(if current { theme.text } else { theme.text_secondary })
                                        .when(current, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                                        .when(!folded, |d| {
                                            d.child(match file_icons::get(&IconKey::Folder, None, cx) {
                                                Some(image) => {
                                                    gpui::img(image).size(px(14.)).flex_shrink_0().into_any_element()
                                                }
                                                None => folder_icon(theme, 13., 10.).into_any_element(),
                                            })
                                        })
                                        .child(div().min_w_0().ellipsis().child(label))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            window.focus(&this.focus_handle);
                                            this.navigate(target.clone(), next.clone(), cx);
                                        })),
                                )
                        },
                    )),
            )
            .when(git_badge.is_some() || ai_badge.is_some() || project_badge.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .flex_shrink_0()
                        .children(project_badge)
                        .children(ai_badge)
                        .children(git_badge),
                )
            })
    }

    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let opts = self.tab().options;
        // Columns without a sort order (Created, Permissions) don't react to clicks.
        let header = |id: &'static str, label: &'static str, column: Option<SortColumn>| {
            let active = column == Some(opts.sort);
            let arrow = if !active {
                ""
            } else if opts.ascending {
                " ⌃"
            } else {
                " ⌄"
            };
            div()
                .id(id)
                .flex()
                .items_center()
                .h_full()
                .px_1()
                .text_color(if active { theme.text } else { theme.text_secondary })
                .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .when(column.is_some(), |d| d.hover(|s| s.bg(theme.hover_bg)))
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(column) = column {
                        this.sort_by(column, cx)
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .h(px(22.))
            .flex_shrink_0()
            .px_2()
            .text_size(px(11.))
            .border_b_1()
            .border_color(theme.separator)
            .child(div().flex_1().min_w_0().pl(px(20.)).child(header("h-name", "Name", Some(SortColumn::Name))))
            .children(columns(cx).into_iter().map(|c| {
                let cell = div().w(px(column_width(c))).flex_shrink_0();
                match c {
                    Column::Size => {
                        cell.flex().justify_end().child(header("h-size", c.label(), Some(SortColumn::Size)))
                    }
                    Column::Modified => cell.pl_3().child(header("h-modified", c.label(), Some(SortColumn::Modified))),
                    Column::Created => cell.pl_3().child(header("h-created", c.label(), None)),
                    Column::Permissions => cell.pl_3().child(header("h-permissions", c.label(), None)),
                    Column::Tags => cell.pl_3().child(header("h-tags", c.label(), None)),
                    Column::Git => cell.pl_3().child(header("h-git", c.label(), None)),
                }
            }))
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let _timer = scroll_bench::WorkTimer::start();
        let theme = Theme::get(cx);
        let focused = self.focus_handle.contains_focused(window, cx);
        let now = crate::format::now();
        let date_format = AppConfig::config(cx).panes.date_format;
        let row_height = row_height(cx);
        let columns = columns(cx);
        let tag_map = {
            let tab = self.tab();
            tab.tags.as_ref().filter(|t| t.location == tab.location).map(|t| t.map.clone())
        };
        let tab = self.tab();
        // Search rows are paths relative to the searched folder, which is the location too.
        let location = tab.location.clone();
        let scan = tab.sizes.as_ref().filter(|s| s.location == tab.location);
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = tab.rows.get(ix).cloned() else { break };
            let is_cursor = ix == tab.cursor;
            let marked = tab.selection.contains(&row.name);
            let solid = is_cursor && focused;
            let (text, secondary) = if solid {
                (theme.on_accent, theme.on_accent.opacity(0.8))
            } else if marked {
                (theme.marked_text, theme.marked_text.opacity(0.8))
            } else {
                (theme.text, theme.text_secondary)
            };
            let size = match (&row.hits, &row.meta.kind) {
                (Some(h), _) if h.count == 1 => "1 line".into(),
                (Some(h), _) => format!("{} lines", h.count),
                (None, EntryKind::File) => row.meta.size.map(format::size).unwrap_or_default(),
                (None, EntryKind::Dir) if !row.is_parent_link && scan.is_some() => {
                    let scan = scan.expect("checked");
                    match scan.sizes.get(&row.name) {
                        Some(Some(s)) => format::size(s.bytes),
                        None if scan.pending > 0 => "…".into(),
                        _ => "--".into(),
                    }
                }
                _ => "--".into(),
            };
            // Folder Sizes: a bar for the item's share of the largest one.
            let bar = scan.filter(|s| s.max > 0 && !row.is_parent_link).and_then(|s| s.of(&row)).map(|b| {
                let max = scan.map_or(1, |s| s.max) as f32;
                (b as f32 / max).clamp(0.0, 1.0)
            });
            let is_link = matches!(row.meta.kind, EntryKind::Symlink { .. });
            let git_mark = tab.git_mark(row.name.as_os_str());
            let icon = if row.is_parent_link {
                file_icons::get(&IconKey::Folder, None, cx)
            } else {
                let (key, fallback) = IconKey::for_entry(&location, &row.name, &row.meta);
                file_icons::get(&key, fallback.as_ref(), cx)
            };
            let el = div()
                .id(("row", ix))
                .h(px(row_height))
                .w_full()
                .px_1()
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_size(px(13.))
                .text_color(text)
                .when(solid, |d| d.bg(theme.accent))
                .when(is_cursor && !focused, |d| d.bg(theme.cursor_inactive_bg))
                .when(marked && !is_cursor, |d| d.bg(theme.marked_bg))
                .when(row.meta.hidden && !solid, |d| d.opacity(0.6))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .children(icon.map(|image| gpui::img(image).size(px(16.)).into_any_element())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .ellipsis()
                                .max_w(gpui::relative(if row.hits.is_some() { 0.55 } else { 1. }))
                                .when(marked, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                .child(SharedString::from(row.display.to_string())),
                        )
                        .children(row.hits.as_ref().map(|h| {
                            div()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .ellipsis()
                                .text_size(px(12.))
                                .text_color(secondary)
                                .child(SharedString::from(format!("{}: {}", h.line, h.text)))
                        }))
                        .when(is_link, |d| d.child(div().text_color(secondary).text_size(px(11.)).child("↗")))
                        // iCloud/FileProvider placeholder: content not on this Mac (SPEC §2.3).
                        .when(row.meta.dataless, |d| d.child(div().text_color(secondary).text_size(px(11.)).child("☁")))
                        // Git (M10): a letter on changed items, a dot on folders with changes inside.
                        .when_some(git_mark.filter(|_| !row.is_parent_link), |d, m| {
                            let color = if solid { theme.on_accent } else { git::kind_color(m.kind, &theme) };
                            d.child(div().flex_1()).child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(14.))
                                    .mr_1()
                                    .flex()
                                    .justify_center()
                                    .text_color(color)
                                    .font_family(MONO_FONT)
                                    .text_size(if m.inside { px(8.) } else { px(11.) })
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(if m.inside { "●".to_string() } else { m.kind.glyph().to_string() }),
                            )
                        }),
                )
                .children(columns.iter().map(|&c| {
                    let cell = div()
                        .w(px(column_width(c)))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_size(px(12.))
                        .text_color(secondary);
                    let date = |t: Option<std::time::SystemTime>| {
                        t.map(|t| format::date(t, now, date_format)).unwrap_or_default()
                    };
                    match c {
                        Column::Size => cell
                            .relative()
                            .flex()
                            .justify_end()
                            .when_some(bar, |d, f| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(6.))
                                        .top(px(3.))
                                        .bottom(px(3.))
                                        .w(gpui::relative(f * 0.92))
                                        .rounded(px(2.))
                                        .bg(theme.accent.opacity(if solid { 0.45 } else { 0.2 })),
                                )
                            })
                            .child(div().relative().child(size.clone())),
                        Column::Modified => cell.pl_3().child(date(row.meta.modified)),
                        Column::Created => cell.pl_3().child(date(row.meta.created)),
                        Column::Permissions => cell.pl_3().font_family(MONO_FONT).text_size(px(11.)).child(
                            match (row.is_parent_link, row.meta.permissions) {
                                (false, Some(mode)) => format::permissions(mode, row.is_dir_like(), is_link),
                                _ => String::new(),
                            },
                        ),
                        Column::Tags => {
                            let tags = tag_map.as_ref().and_then(|m| m.get(&row.name)).cloned().unwrap_or_default();
                            let names = tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
                            cell.pl_3()
                                .flex()
                                .items_center()
                                .gap_1()
                                .children(
                                    tags.iter().filter(|t| t.color > 0).take(3).map(|t| {
                                        div().size(px(9.)).flex_shrink_0().rounded(px(5.)).bg(tag_color(t.color))
                                    }),
                                )
                                .child(div().min_w_0().overflow_hidden().ellipsis().child(names))
                        }
                        Column::Git => cell.pl_3().child(match git_mark.filter(|_| !row.is_parent_link) {
                            Some(m) if m.inside => format!("{} inside", m.kind.label()),
                            Some(m) => m.kind.label().to_string(),
                            None => String::new(),
                        }),
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                        this.drag_origin = Some((ix, event.position))
                    }),
                )
                .on_click(
                    cx.listener(move |this, event: &ClickEvent, window, cx| this.on_row_click(ix, event, window, cx)),
                );
            out.push(div().w_full().px_1().child(el).into_any_element());
        }
        out
    }

    /// The password the window should ask for, once (taken by the window).
    pub fn take_password_request(&mut self) -> Option<PasswordNeed> {
        self.password_request.take()
    }

    /// The encrypted archive the active tab is waiting on, if any.
    pub fn password_need(&self) -> Option<PasswordNeed> {
        self.tab().error.as_ref()?.password.clone()
    }

    fn render_error(&self, error: &ListingError, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let fda = error.needs_full_disk_access;
        let locked = error.password.is_some();
        // A server's root (or a login folder that couldn't be found) has no enclosing folder:
        // offer Back, and Disconnect for remote locations.
        let has_parent = self.location().up().is_some() && !self.location().is_unresolved_home();
        let can_back = self.tab().history.can_go_back();
        let remote = self.location().ssh_host().is_some();
        div().flex_1().p_3().child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.warning_border)
                .bg(theme.warning_bg)
                .text_color(theme.warning_text)
                .text_size(px(12.))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(error.message.clone()))
                .when(fda, |d| {
                    d.child("Dusk Commander never asks for this on its own. Other folders keep working.").child(
                        div().flex().child(
                            button("fda", "Open Privacy Settings", theme)
                                .on_click(|_, _, _| launch::open_full_disk_access_settings()),
                        ),
                    )
                })
                .when(locked, |d| {
                    d.child("Dusk Commander keeps the password in memory while the archive is open and never saves it.")
                })
                .when(!fda, |d| {
                    d.child(
                        div()
                            .flex()
                            .gap_2()
                            .when(locked, |d| {
                                d.child(button("password", "Enter Password…", theme).on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(EnterArchivePassword), cx)
                                }))
                            })
                            .when(can_back, |d| {
                                d.child(
                                    button("back", "Back", theme)
                                        .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx))),
                                )
                            })
                            .when(has_parent, |d| {
                                d.child(
                                    button("up", "Go to enclosing folder", theme)
                                        .on_click(cx.listener(|this, _, window, cx| this.parent(&Parent, window, cx))),
                                )
                            })
                            .when(remote, |d| {
                                d.child(button("disconnect", "Disconnect", theme).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        window.focus(&this.focus_handle);
                                        window.dispatch_action(Box::new(Disconnect), cx);
                                    },
                                )))
                            }),
                    )
                }),
        )
    }

    /// Indexing a large archive (SPEC §2.3): progress, a warning above the configured size, and
    /// a way out. Leaving the folder cancels the indexing.
    fn render_indexing(&self, p: IndexProgress, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let warn_above =
            (AppConfig::config(cx).archives.index_warning_mb.clamp(0, 65_536) as u64).saturating_mul(1024 * 1024);
        let (headline, fraction) = if p.entries || p.total == 0 {
            (format!("Reading the archive… {} entries", p.done), None)
        } else {
            let f = (p.done as f64 / p.total as f64).clamp(0., 1.);
            (
                format!(
                    "Indexing the archive… {}% · {} of {}",
                    (f * 100.).floor(),
                    format::size(p.done),
                    format::size(p.total)
                ),
                Some(f),
            )
        };
        let large = !p.entries && p.total > warn_above;
        div().flex_1().p_3().child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(if large { theme.warning_border } else { theme.border })
                .when(large, |d| d.bg(theme.warning_bg).text_color(theme.warning_text))
                .text_size(px(12.))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(headline))
                .children(fraction.map(|f| {
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded(px(2.))
                        .bg(theme.separator)
                        .child(div().h_full().rounded(px(2.)).bg(theme.accent).w(gpui::relative(f as f32)))
                }))
                .when(large, |d| {
                    d.child(
                        "This is a large compressed archive: Dusk Commander reads all of it once to list what is inside. \
                         Later visits are instant while it stays open.",
                    )
                })
                .child(
                    div().flex().child(
                        button("stop-index", "Stop", theme)
                            .on_click(cx.listener(|this, _, window, cx| this.stop_indexing(window, cx))),
                    ),
                ),
        )
    }

    /// Leaves an archive that is still being indexed (the indexing is cancelled with it).
    fn stop_indexing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.cancel.cancel();
        if tab.history.can_go_back() {
            self.back(&Back, window, cx);
        } else {
            self.parent(&Parent, window, cx);
        }
    }

    /// Order-independent identity of the location and selection, so a recount starts only
    /// when either changes.
    fn selection_key(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let tab = self.tab();
        if tab.selection.is_empty() || tab.search.is_some() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        tab.id.hash(&mut h);
        tab.location.hash(&mut h);
        tab.selection_gen.hash(&mut h);
        Some(h.finish())
    }

    /// Starts, keeps or drops the token count to match the selection.
    fn sync_tokens(&mut self, cx: &mut Context<Self>) {
        let key = self.selection_key();
        match (key, &self.tokens) {
            (None, None) => return,
            (Some(k), Some(job)) if job.key == k => return,
            _ => {}
        }
        self.tokens = None;
        let Some(key) = key else { return };
        let targets: Vec<dusk_ai::Target> =
            self.targets().into_iter().map(|t| dusk_ai::Target { uri: t.uri, is_dir: t.is_dir }).collect();
        let fs: Arc<dyn dusk_vfs::FileSystem> = self.vfs.clone();
        let ai = AppConfig::config(cx).ai.clone();
        let mb = |v: i64, max: i64| (v.clamp(0, max) as u64).saturating_mul(1024 * 1024);
        let limits =
            dusk_ai::TokenLimits { file_cap: mb(ai.file_cap_mb, 1024), total_cap: mb(ai.total_cap_mb, 10_240) };
        let cancel = CancellationToken::new();
        let job_cancel = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOKEN_DEBOUNCE).await;
            if cancel.is_cancelled() {
                return;
            }
            let mut rx = dusk_ai::estimate(fs, targets, limits, cancel);
            loop {
                let value = rx.borrow_and_update().clone();
                let done = value.complete;
                let alive = this.update(cx, |pane, cx| {
                    if let Some(job) = pane.tokens.as_mut().filter(|j| j.key == key) {
                        job.estimate = Some(value);
                        cx.notify();
                    }
                });
                if done || alive.is_err() || rx.changed().await.is_err() {
                    break;
                }
            }
        });
        self.tokens = Some(TokenJob { key, estimate: None, cancel: job_cancel, _task: task });
    }

    fn render_status(&self, theme: &Theme, cx: &App) -> impl IntoElement {
        let tab = self.tab();
        let mut text = match &tab.search {
            Some(q) if q.names && tab.rows.len() == 1 => "1 result from Spotlight".to_string(),
            Some(q) if q.names => format!(
                "{} results from Spotlight{}",
                tab.rows.len(),
                if tab.rows.len() >= dusk_core::search::NAME_LIMIT { " (first ones only)" } else { "" }
            ),
            Some(_) if tab.rows.len() == 1 => "1 file".to_string(),
            Some(_) => format!("{} files", tab.rows.len()),
            None if tab.item_count() == 1 => "1 item".to_string(),
            None => format!("{} items", tab.item_count()),
        };
        let scan = tab.sizes.as_ref().filter(|s| s.location == tab.location);
        let cached =
            tab.status_cache.get().filter(|c| c.0 == tab.rows_gen && c.1 == tab.selection_gen && c.2 == tab.sizes_gen);
        let (total_measured, selected_bytes) = match cached {
            Some((_, _, _, total, selected)) => (total, selected),
            None => {
                let mut total = 0u64;
                let mut sel_any = false;
                let mut sel_sum = 0u64;
                for r in tab.rows.iter() {
                    if r.is_parent_link {
                        continue;
                    }
                    if let Some(s) = scan.and_then(|s| s.of(r)) {
                        total = total.saturating_add(s);
                    }
                    if !tab.selection.is_empty() && tab.selection.contains(&r.name) {
                        let bytes = match scan {
                            Some(s) => s.of(r),
                            None if matches!(r.meta.kind, EntryKind::File) => r.meta.size,
                            None => None,
                        };
                        if let Some(b) = bytes {
                            sel_any = true;
                            sel_sum = sel_sum.saturating_add(b);
                        }
                    }
                }
                let selected = sel_any.then_some(sel_sum);
                tab.status_cache.set(Some((tab.rows_gen, tab.selection_gen, tab.sizes_gen, total, selected)));
                (total, selected)
            }
        };
        if let Some(scan) = scan.filter(|_| tab.selection.is_empty()) {
            if scan.pending > 0 {
                text.push_str(&format!(
                    " · measuring {} folder{}…",
                    scan.pending,
                    if scan.pending == 1 { "" } else { "s" }
                ));
            } else {
                text.push_str(&format!(" · {}", format::size(total_measured)));
            }
        }
        if !tab.selection.is_empty() {
            // Folders count once Folder Sizes (Cmd+K S) measured them.
            text = format!("{} of {} selected", tab.selection.len(), tab.item_count());
            if let Some(bytes) = selected_bytes {
                text.push_str(&format!(" · {}", format::size(bytes)));
            }
        }
        // `~5.1k tokens`, amber near the model budget and red past it; `…` while counting.
        let tokens =
            self.tokens.as_ref().and_then(|j| j.estimate.as_ref()).filter(|e| e.files > 0 || e.complete).map(|e| {
                let ai = &AppConfig::config(cx).ai;
                let budget = ai.budget_tokens.clamp(1, 100_000_000) as u64;
                let color = if e.tokens > budget {
                    theme.danger
                } else if e.tokens.saturating_mul(100) >= budget.saturating_mul(ai.warn_percent.clamp(1, 100) as u64) {
                    theme.warning_text
                } else {
                    theme.text_secondary
                };
                let skipped = e.binary + e.in_cloud + e.unreadable;
                let mut label = format!("~{} tokens", format::tokens(e.tokens));
                if !e.complete {
                    label.push('…');
                }
                if skipped > 0 {
                    label.push_str(&format!(" ({skipped} skipped)"));
                }
                div().text_color(color).child(label)
            });
        div()
            .flex()
            .items_center()
            .h(px(22.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .text_size(px(11.))
            .text_color(theme.text_secondary)
            .border_t_1()
            .border_color(theme.separator)
            .child(div().flex_1().flex().gap_1().child(text).when_some(tokens, |d, t| d.child("·").child(t)))
            .when(tab.loading && tab.search.is_some(), |d| d.child("Searching…"))
            .when(tab.loading && tab.search.is_none(), |d| d.child("Loading…"))
            .when_some(tab.tag_filter.clone(), |d, t| d.child(format!("Tag: {t}")))
            .when_some(self.git_status_text(), |d, t| d.child(t))
            .when(tab.options.show_hidden, |d| d.child("Hidden files shown"))
    }
}

/// The child of `ancestor` on the way to `descendant`, so going back up lands on the folder
/// we came from.
fn child_name_toward(ancestor: &VfsUri, descendant: &VfsUri) -> Option<VfsPath> {
    let mut current = descendant.clone();
    loop {
        let (up, name) = current.up()?;
        if &up == ancestor {
            return name;
        }
        current = up;
    }
}

/// The crumbs that fit in `width` pixels: from the root end, folders are folded into one `…`
/// crumb (which opens the last folded folder) until the rest fit. The current folder always
/// stays. An unknown width (0) keeps them all.
fn fit_crumbs(crumbs: Vec<(SharedString, VfsUri)>, width: f32) -> Vec<(SharedString, VfsUri)> {
    // Icon, gaps, padding and the `›` before it, plus the label at about 7 px a character.
    let cost = |label: &str| 36. + label.chars().count() as f32 * 6.5;
    let total = |c: &[(SharedString, VfsUri)]| c.iter().map(|(l, _)| cost(l)).sum::<f32>();
    if width <= 0. || total(&crumbs) <= width || crumbs.len() < 3 {
        return crumbs;
    }
    let mut kept = crumbs;
    let mut folded: Option<(SharedString, VfsUri)> = None;
    while kept.len() > 1 && total(&kept) + 30. > width {
        folded = Some(kept.remove(0));
    }
    let mut out = Vec::with_capacity(kept.len() + 1);
    if let Some((_, target)) = folded {
        out.push(("…".into(), target));
    }
    out.extend(kept);
    out
}

/// Path bar crumbs: the folders down to the location, through any archives it is inside.
fn crumbs(location: &VfsUri) -> Vec<(SharedString, VfsUri)> {
    let (mut out, root_label): (Vec<_>, SharedString) = match location.container() {
        Some(container) => (
            container.parent().map(|p| crumbs(&p)).unwrap_or_default(),
            container.title().map_or_else(|| "Archive".into(), |n| n.to_string_lossy().into_owned().into()),
        ),
        None => match location {
            VfsUri::Sftp { host, .. } => (Vec::new(), host.clone().into()),
            VfsUri::Docker { .. } => (Vec::new(), crate::docker_ws::root_label(location).unwrap_or_default().into()),
            VfsUri::GitTree { .. } => (
                Vec::new(),
                location
                    .with_path(VfsPath::root())
                    .title()
                    .map(|t| t.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .into(),
            ),
            _ => (Vec::new(), "Macintosh HD".into()),
        },
    };
    out.push((root_label, location.with_path(VfsPath::root())));
    let mut path = VfsPath::root();
    for part in location.path().components() {
        path = path.join(&part);
        out.push((part.to_string_lossy().into_owned().into(), location.with_path(path.clone())));
    }
    out
}

fn row_height(cx: &App) -> f32 {
    match AppConfig::config(cx).panes.row_height {
        RowHeight::Compact => 20.,
        RowHeight::Regular => 22.,
        RowHeight::Large => 26.,
    }
}

fn native_view(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()),
        _ => None,
    }
}

fn folder_icon(theme: &Theme, w: f32, h: f32) -> impl IntoElement {
    div()
        .w(px(w))
        .h(px(h))
        .relative()
        .child(div().absolute().top_0().left_0().w(px(w * 0.45)).h(px(3.)).rounded_t(px(1.5)).bg(theme.folder))
        .child(div().absolute().top(px(2.)).left_0().w(px(w)).h(px(h - 2.)).rounded(px(2.)).bg(theme.folder))
}

fn button(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded(px(6.))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .text_size(px(12.))
        .cursor(CursorStyle::PointingHand)
        .child(label)
}

impl Pane {
    /// A Detail tab over this pane: the tab strip stays, a thin bar names the location
    /// underneath, and the preview fills the rest (SPEC §2.1).
    fn render_detail_host(
        &mut self,
        detail: Entity<DetailView>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = detail.focus_handle(cx).contains_focused(window, cx);
        let under = self.tab().title();
        div()
            .key_context("DetailHost")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.pane_bg)
            .text_color(theme.text)
            .border_t_2()
            .border_color(if focused { theme.accent } else { gpui::transparent_black() })
            .child(self.render_tab_strip(theme, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px_3()
                    .bg(theme.chrome_bg)
                    .border_b_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.text_secondary)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text).child("Preview"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .ellipsis()
                            .child(SharedString::from(format!("over {under} · transfers still go to {under}"))),
                    )
                    .child(
                        div()
                            .id("close-detail")
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(theme.hover_bg))
                            .child("✕")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.detail = None;
                                window.focus(&this.focus_handle);
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(detail))
    }
}

impl Pane {
    /// A tab showing the Docker view: only tab keys and Back reach the pane, so file
    /// operations never act on the folder underneath.
    fn render_view_host(
        &mut self,
        view: gpui::AnyView,
        handle: FocusHandle,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Focus given to the pane (Tab, a click on its header) goes on to the view.
        if self.focus_handle.is_focused(window) {
            window.defer(cx, move |window, _| window.focus(&handle));
        }
        let focused = self.focus_handle.contains_focused(window, cx);
        div()
            .key_context("ViewHost")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.pane_bg)
            .text_color(theme.text)
            .border_t_2()
            .border_color(if focused { theme.accent } else { gpui::transparent_black() })
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(|this, _: &ActivateTab1, window, cx| {
                this.activate_tab(0, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab2, window, cx| {
                this.activate_tab(1, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab3, window, cx| {
                this.activate_tab(2, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab4, window, cx| {
                this.activate_tab(3, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab5, window, cx| {
                this.activate_tab(4, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab6, window, cx| {
                this.activate_tab(5, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab7, window, cx| {
                this.activate_tab(6, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab8, window, cx| {
                this.activate_tab(7, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab9, window, cx| {
                let last = this.tabs.len() - 1;
                this.activate_tab(last, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(Self::back))
            .child(self.render_tab_strip(theme, cx))
            .child(div().flex_1().min_h_0().child(view))
    }
}

impl EntityInputHandler for Pane {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        Some(String::new())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !text.is_empty() && !text.chars().any(char::is_control) {
            self.start_filter(text, window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // IME composition started in the pane: open Quick Select and hand it the marked text.
        self.start_filter("", window, cx);
        if let Some(f) = &self.tab().filter {
            f.input.update(cx, |i, cx| i.replace_and_mark_text_in_range(None, text, selected, window, cx));
        }
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = scroll_bench::WorkTimer::start();
        self.sync_tokens(cx);
        let theme = Theme::get(cx);
        if let Some(detail) = self.detail.clone() {
            return self.render_detail_host(detail, &theme, window, cx).into_any_element();
        }
        if let Some(view) = self.tab().docker.clone() {
            let handle = view.focus_handle(cx);
            return self.render_view_host(view.into(), handle, &theme, window, cx).into_any_element();
        }
        if let Some((view, _)) = self.tab().git_view.clone() {
            let handle = view.focus_handle(cx);
            return self.render_view_host(view.into(), handle, &theme, window, cx).into_any_element();
        }
        if let Some(view) = self.tab().ai.clone() {
            let handle = view.focus_handle(cx);
            return self.render_view_host(view.into(), handle, &theme, window, cx).into_any_element();
        }
        if let Some(view) = self.tab().scripts.clone() {
            let handle = view.focus_handle(cx);
            return self.render_view_host(view.into(), handle, &theme, window, cx).into_any_element();
        }
        if let Some(view) = self.tab().tool.clone() {
            let handle = view.focus_handle(cx);
            return self.render_view_host(view.into(), handle, &theme, window, cx).into_any_element();
        }
        let focused = self.focus_handle.contains_focused(window, cx);
        let tab = self.tab();
        let filter_bar = tab.filter.as_ref().map(|f| (f.input.clone(), tab.rows.len(), tab.sorted.len()));
        let count = tab.rows.len();
        let error = tab.error.clone();
        let empty = count == 0 && !tab.loading && error.is_none();
        let indexing = (tab.loading && count == 0).then(|| self.vfs.archive_progress(&tab.location)).flatten();
        let scroll = tab.scroll.clone();
        if !self.scroll_bench_started && !tab.loading && count > 0 {
            self.scroll_bench_started = true;
            self.scroll_bench = ScrollBench::claim(scroll.clone());
            if self.scroll_bench.is_some() {
                let pane = cx.entity().downgrade();
                window.on_next_frame(move |window, cx| scroll_bench::run(pane, window, cx));
            }
        }

        let body = if let Some(error) = error {
            self.render_error(&error, &theme, cx).into_any_element()
        } else if let Some(progress) = indexing {
            self.render_indexing(progress, &theme, cx).into_any_element()
        } else if empty {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.text_tertiary)
                .child(if self.tab().search.is_some() { "No matches" } else { "Empty folder" })
                .into_any_element()
        } else {
            uniform_list("rows", count, cx.processor(Self::render_rows))
                .track_scroll(scroll)
                .flex_1()
                .w_full()
                .py_1()
                .into_any_element()
        };

        let typing = Self::type_to_filter(cx) && filter_bar.is_none() && self.focus_handle.is_focused(window);
        let entity = cx.entity();
        let focus = self.focus_handle.clone();
        div()
            .key_context(if filter_bar.is_some() { "FilePane QuickSelect" } else { "FilePane" })
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.pane_bg)
            .text_color(theme.text)
            .border_t_2()
            .border_color(if focused { theme.accent } else { gpui::transparent_black() })
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus_handle)))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag_origin = None))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(|this, _: &ActivateTab1, window, cx| {
                this.activate_tab(0, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab2, window, cx| {
                this.activate_tab(1, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab3, window, cx| {
                this.activate_tab(2, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab4, window, cx| {
                this.activate_tab(3, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab5, window, cx| {
                this.activate_tab(4, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab6, window, cx| {
                this.activate_tab(5, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab7, window, cx| {
                this.activate_tab(6, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab8, window, cx| {
                this.activate_tab(7, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab9, window, cx| {
                let last = this.tabs.len() - 1;
                this.activate_tab(last, cx);
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::forward))
            .on_action(cx.listener(Self::parent))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_or_preview))
            .on_action(cx.listener(Self::reload))
            .on_action(cx.listener(Self::cursor_up))
            .on_action(cx.listener(Self::cursor_down))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::cursor_home))
            .on_action(cx.listener(Self::cursor_end))
            .on_action(cx.listener(Self::toggle_select))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::toggle_hidden))
            .on_action(cx.listener(Self::open_quick_select))
            .on_action(cx.listener(Self::close_quick_select))
            // Typing in the pane goes to Quick Select, IME composition included.
            .when(typing, |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .child(self.render_tab_strip(&theme, cx))
            .child(self.render_path_bar(&theme, cx))
            .children(self.render_listing_note(&theme))
            .child(self.render_header(&theme, cx))
            .child(body)
            .children(filter_bar.map(|(input, shown, total)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px_3()
                    .bg(theme.chrome_bg)
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(12.))
                    .child(div().text_color(theme.text_secondary).child("Filter"))
                    .child(div().flex_1().min_w_0().child(input))
                    .child(div().text_color(theme.text_secondary).child(format!("{shown} of {total}")))
                    .child(div().px(px(5.)).rounded(px(4.)).bg(theme.key_bg).text_size(px(10.5)).child("esc"))
            }))
            .child(self.render_status(&theme, cx))
            .into_any_element()
    }
}

#[cfg(test)]
impl Pane {
    /// What a UI test can see of this pane (`ui_tests`).
    pub(crate) fn probe(&self, cx: &App) -> crate::ui_tests::PaneProbe {
        let tab = self.tab();
        let view = if tab.docker.is_some() {
            Some("docker")
        } else if tab.git_view.is_some() {
            Some("git")
        } else if tab.ai.is_some() {
            Some("ai")
        } else if tab.scripts.is_some() {
            Some("scripts")
        } else {
            tab.tool.as_ref().and(tab.tool_kind).map(|k| match k {
                crate::tool_view::ToolKind::Deps => "deps",
                crate::tool_view::ToolKind::Brew => "brew",
                crate::tool_view::ToolKind::Cleanup => "cleanup",
                crate::tool_view::ToolKind::Ports => "ports",
            })
        };
        let name = |p: &VfsPath| p.to_string_lossy().into_owned();
        let mut selection: Vec<String> = tab.selection.iter().map(name).collect();
        selection.sort();
        crate::ui_tests::PaneProbe {
            location: tab.location.to_string(),
            cursor: tab.cursor_row().map(|r| name(&r.name)),
            on_parent: tab.rows.get(tab.cursor).is_some_and(|r| r.is_parent_link),
            rows: tab.rows.iter().filter(|r| !r.is_parent_link).map(|r| name(&r.name)).collect(),
            selection,
            loading: tab.loading,
            error: tab.error.as_ref().map(|e| format!("{e:?}")),
            view,
            detail: self.detail.as_ref().map(|d| d.read(cx).probe_kind()),
            tabs: self.tabs.len(),
            active_tab: self.active,
            filter: tab.filter.as_ref().map(|f| f.query.clone()),
        }
    }
}

#[cfg(test)]
mod crumb_tests {
    use super::*;

    fn labels(width: f32) -> Vec<String> {
        let uri = VfsUri::local(VfsPath::from_bytes(b"/Users/Shared/demo/Projects/lumen/src".to_vec()));
        fit_crumbs(crumbs(&uri), width).into_iter().map(|(l, _)| l.to_string()).collect()
    }

    #[test]
    fn crumbs_fold_from_the_root_end() {
        assert_eq!(labels(0.).len(), 7, "unknown width keeps them all");
        assert_eq!(labels(2000.)[0], "Macintosh HD");
        let narrow = labels(260.);
        assert_eq!(narrow[0], "…");
        assert_eq!(narrow.last().unwrap(), "src");
        assert!(narrow.len() < 7);
        // The `…` crumb opens the last folder it hides.
        let uri = VfsUri::local(VfsPath::from_bytes(b"/Users/Shared/demo/Projects/lumen/src".to_vec()));
        let fitted = fit_crumbs(crumbs(&uri), 260.);
        let hidden = 7 - (fitted.len() - 1);
        assert_eq!(fitted[0].1, crumbs(&uri)[hidden - 1].1);
        // Never folds the current folder away.
        assert_eq!(labels(10.), vec!["…", "src"]);
    }
}
