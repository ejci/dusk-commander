//! The Detail tab (SPEC §2.1, M3): a temporary preview of the active pane's cursor item,
//! layered over the opposite pane's location. It follows the cursor, renders asynchronously
//! (loading and highlighting run on the I/O runtime), and never changes the pane underneath.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::SystemTime;

use dusk_core::IoRuntime;
use dusk_core::compare::{self, Comparison, EnvStatus, Side};
use dusk_core::folder_size::{self, FolderSize};
use dusk_core::highlight::StyledLine;
use dusk_core::preview::{self, Block, Content, ImageKind, Inline, Preview};
use dusk_vfs::{CancellationToken, EntryKind, FileSystem, VfsError, VfsPath, VfsUri};
use gpui::{
    App, Context, FocusHandle, Focusable, FontStyle, FontWeight, HighlightStyle, ObjectFit, ScrollHandle, SharedString,
    StrikethroughStyle, StyledText, Task, UniformListScrollHandle, Window, div, img, point, prelude::*, px,
    uniform_list,
};

use crate::actions::*;
use crate::format;
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

const LINE_HEIGHT: f32 = 17.0;
const SCROLL_STEP: f32 = 40.0;

pub struct DetailView {
    focus_handle: FocusHandle,
    fs: Arc<dyn FileSystem>,
    target: Option<VfsUri>,
    /// A line to scroll to and highlight (1-based), e.g. a search hit.
    line: Option<u64>,
    shown: Option<Shown>,
    loading: bool,
    error: Option<(VfsUri, String)>,
    scroll: ScrollHandle,
    lines_scroll: UniformListScrollHandle,
    cancel: CancellationToken,
    _task: Option<Task<()>>,
    /// A previewed folder's total size (SPEC §2.2, Folder Sizes).
    total: Option<Total>,
    /// The `..` row: the folder as a breakdown of its items' sizes.
    breakdown: Option<Breakdown>,
    /// Signature, Gatekeeper and quarantine of an app, installer or binary (SPEC M8).
    code: Option<CodeCheck>,
    /// File Compare (`Cmd+K F`): a fixed comparison that doesn't follow the cursor.
    compare: Option<CompareState>,
    /// Directory Compare (`Cmd+K C`).
    dir_compare: Option<gpui::Entity<crate::dir_compare::DirCompareView>>,
    docker: Option<gpui::Entity<crate::docker_detail::DockerDetail>>,
    /// A fact sheet (Dependency, Homebrew, Cleanup and Ports views).
    info: Option<gpui::Entity<crate::info_detail::InfoView>>,
    /// A commit from the Git view's History (SPEC §2.4).
    commit: Option<gpui::Entity<crate::git_detail::CommitView>>,
    /// Branch, status and last commit of a previewed item in a repository.
    git: Option<GitFacts>,
    /// A file's attributes instead of its content (the Content / Info switch).
    show_info: bool,
}

struct GitFacts {
    /// `None` while reading.
    info: Option<Option<GitInfo>>,
    _task: Task<()>,
}

/// The preview's Git rows (SPEC §2.4): where the item stands in its repository.
struct GitInfo {
    branch: String,
    status: String,
    last: Option<dusk_git::Commit>,
}

/// Reads an item's Git facts (blocking: run on the I/O runtime). `None` outside a repository.
fn git_info(path: &std::path::Path, is_dir: bool, options: dusk_git::Options) -> Option<GitInfo> {
    let dir = if is_dir { path } else { path.parent()? };
    let repo = dusk_git::discover(dir)?;
    let rel = path.strip_prefix(&repo.root).ok()?.to_path_buf();
    if rel.components().next().is_some_and(|c| c.as_os_str() == ".git") {
        return None;
    }
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let status = dusk_git::scan_shared(&repo, options, cancel, Duration::from_secs(10)).ok()?;
    let h = &status.head;
    let mut branch = match (&h.branch, &h.commit) {
        (Some(b), _) => b.clone(),
        (None, Some(c)) => format!("detached at {c}"),
        (None, None) => "no commits yet".into(),
    };
    if let Some(up) = &h.upstream {
        branch.push_str(&format!(" → {up}"));
        if h.ahead > 0 || h.behind > 0 {
            branch.push_str(&format!(" (↑{} ↓{} as of the last fetch)", h.ahead, h.behind));
        } else {
            branch.push_str(" (up to date as of the last fetch)");
        }
    }
    if let Some(state) = status.state {
        branch.push_str(&format!(" · {state}"));
    }
    let item = if rel.as_os_str().is_empty() {
        let n = status.files.values().filter(|f| f.shown().is_some_and(dusk_git::Kind::is_change)).count();
        if n == 0 { "clean".to_string() } else { format!("{n} changed item{}", if n == 1 { "" } else { "s" }) }
    } else if let Some(f) = status.files.get(&rel) {
        let mut parts = Vec::new();
        if let Some(k) = f.staged {
            parts.push(format!("{} (staged)", k.label()));
        }
        if let Some(k) = f.unstaged {
            parts.push(if matches!(k, dusk_git::Kind::Untracked | dusk_git::Kind::Ignored) {
                k.label().to_string()
            } else {
                format!("{} (not staged)", k.label())
            });
        }
        parts.join(", ")
    } else if let Some(k) =
        rel.ancestors().skip(1).find_map(|a| status.files.get(a).filter(|f| f.is_dir).and_then(|f| f.shown()))
    {
        format!("{} (inside an {} folder)", k.label(), k.label().to_lowercase())
    } else if is_dir {
        let n = status.files.keys().filter(|p| p.starts_with(&rel)).count();
        if n == 0 { "unchanged".into() } else { format!("{n} changed item{} inside", if n == 1 { "" } else { "s" }) }
    } else if status.skipped.is_some() {
        "not scanned (above the Git status limit)".into()
    } else {
        "unchanged".into()
    };
    let last = dusk_git::last_change(&repo, &rel, 5000).ok().flatten();
    Some(GitInfo { branch, status: item, last })
}

struct CompareState {
    left: String,
    right: String,
    /// `None` while comparing.
    result: Option<Result<Comparison, String>>,
    /// `.env` values shown, for this comparison only.
    reveal: bool,
    /// Unchanged lines shown in full instead of folded.
    show_all: bool,
    /// What the list shows: indexes into the diff's rows, or folded runs.
    view: Arc<Vec<ViewRow>>,
    /// A lockfile's package summary (SPEC §2.11, M13), shown instead of the raw diff until
    /// `show_raw` is set.
    lock: Option<Arc<dusk_projects::lockfile::LockDiff>>,
    show_raw: bool,
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for CompareState {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Clone, Copy)]
enum ViewRow {
    Row(usize),
    /// `n` unchanged lines starting at row `from`.
    Folded {
        from: usize,
        n: usize,
    },
}

/// Unchanged lines kept around each change when folding.
const CONTEXT: usize = 3;

fn fold(rows: &[compare::DiffRow], show_all: bool) -> Vec<ViewRow> {
    if show_all {
        return (0..rows.len()).map(ViewRow::Row).collect();
    }
    let near: Vec<bool> = {
        let mut near = vec![false; rows.len()];
        for (i, r) in rows.iter().enumerate() {
            if r.changed {
                let lo = i.saturating_sub(CONTEXT);
                let hi = (i + CONTEXT + 1).min(rows.len());
                near[lo..hi].iter_mut().for_each(|n| *n = true);
            }
        }
        near
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if near[i] {
            out.push(ViewRow::Row(i));
            i += 1;
            continue;
        }
        let from = i;
        while i < rows.len() && !near[i] {
            i += 1;
        }
        out.push(ViewRow::Folded { from, n: i - from });
    }
    out
}

struct CodeCheck {
    /// `None` while `codesign` runs.
    info: Option<Option<dusk_core::codesign::CodeInfo>>,
    _task: Task<()>,
}

struct Total {
    so_far: Arc<AtomicU64>,
    /// `None` while measuring.
    result: Option<Result<FolderSize, String>>,
    _task: Task<()>,
}

/// One item of a size breakdown.
#[derive(Clone)]
pub struct SizeItem {
    pub name: VfsPath,
    pub display: Arc<str>,
    pub is_dir: bool,
    /// Known size: a file's, or a folder's already measured.
    pub size: Option<u64>,
}

struct Breakdown {
    folder: VfsUri,
    /// Largest first once measured.
    items: Arc<Vec<(SizeItem, Option<Option<u64>>)>>,
    pending: usize,
    cancel: CancellationToken,
    _task: Option<Task<()>>,
}

impl Drop for Breakdown {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Shown {
    preview: Preview,
    image: Option<Arc<gpui::Image>>,
}

impl Focusable for DetailView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for DetailView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl DetailView {
    pub fn new(fs: Arc<dyn FileSystem>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            fs,
            target: None,
            line: None,
            shown: None,
            loading: false,
            error: None,
            scroll: ScrollHandle::new(),
            lines_scroll: UniformListScrollHandle::new(),
            cancel: CancellationToken::new(),
            _task: None,
            total: None,
            breakdown: None,
            code: None,
            compare: None,
            dir_compare: None,
            docker: None,
            info: None,
            commit: None,
            git: None,
            show_info: crate::config::AppConfig::config(cx).panes.preview_shows == dusk_config::PreviewShows::Info,
        }
    }

    /// Content / Info: flips between a file's content and its attributes.
    pub fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.show_info = !self.show_info;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// Reads where a previewed local item stands in its Git repository, if it's in one.
    fn check_git(&mut self, p: &Preview, cx: &mut Context<Self>) {
        let Some(path) = p.uri.local_path().map(|p| p.to_path_buf()) else { return };
        let is_dir = p.meta.kind == EntryKind::Dir;
        let config = crate::config::AppConfig::config(cx).git.clone();
        let options =
            dusk_git::Options { max_files: config.status_limit.max(1) as usize, show_ignored: config.show_ignored };
        let job = IoRuntime::spawn_blocking(move || git_info(&path, is_dir, options));
        let task = cx.spawn(async move |this, cx| {
            let info = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if let Some(g) = &mut this.git {
                    g.info = Some(info);
                    cx.notify();
                }
            });
        });
        self.git = Some(GitFacts { info: None, _task: task });
    }

    /// Shows a commit (Git History).
    pub fn show_commit(&mut self, view: gpui::Entity<crate::git_detail::CommitView>, cx: &mut Context<Self>) {
        self.show_at(self.fs.clone(), None, None, cx);
        self.compare = None;
        self.breakdown = None;
        self.commit = Some(view);
        cx.notify();
    }

    pub fn commit(&self) -> Option<&gpui::Entity<crate::git_detail::CommitView>> {
        self.commit.as_ref()
    }

    pub fn show_docker(&mut self, view: gpui::Entity<crate::docker_detail::DockerDetail>, cx: &mut Context<Self>) {
        self.docker = Some(view);
        cx.notify();
    }

    pub fn show_info(&mut self, view: gpui::Entity<crate::info_detail::InfoView>, cx: &mut Context<Self>) {
        self.info = Some(view);
        cx.notify();
    }

    pub fn docker(&self) -> Option<&gpui::Entity<crate::docker_detail::DockerDetail>> {
        self.docker.as_ref()
    }

    pub fn show_dir_compare(&mut self, view: gpui::Entity<crate::dir_compare::DirCompareView>, cx: &mut Context<Self>) {
        self.dir_compare = Some(view);
        cx.notify();
    }

    /// Compares two files side by side (`Cmd+K F`, SPEC §2.2).
    pub fn show_compare(&mut self, left: Side, right: Side, cx: &mut Context<Self>) {
        let cancel = CancellationToken::new();
        let (l, r) = (left.name(), right.name());
        let fs = left.fs.clone();
        let job = IoRuntime::spawn(compare::compare(left, right, cancel.clone()));
        let result = async move {
            match job.await {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            }
        };
        self.show_comparison(fs, l, r, cancel, result, cx);
    }

    /// Shows a comparison worked out elsewhere — a Git diff (SPEC §2.4) — side by side,
    /// with `left` and `right` as the column titles. Replaces whatever is shown.
    pub fn show_comparison(
        &mut self,
        fs: Arc<dyn FileSystem>,
        left: String,
        right: String,
        cancel: CancellationToken,
        result: impl std::future::Future<Output = Result<Comparison, String>> + 'static,
        cx: &mut Context<Self>,
    ) {
        let result = async move { result.await.map(|c| (c, None)) };
        self.show_comparison_with_lock(fs, left, right, cancel, result, cx);
    }

    /// Like [`show_comparison`](Self::show_comparison), with a lockfile's package summary
    /// that is shown first (the raw diff one toggle away).
    pub fn show_comparison_with_lock(
        &mut self,
        fs: Arc<dyn FileSystem>,
        left: String,
        right: String,
        cancel: CancellationToken,
        result: impl std::future::Future<Output = Result<(Comparison, Option<dusk_projects::lockfile::LockDiff>), String>>
        + 'static,
        cx: &mut Context<Self>,
    ) {
        self.show_at(fs, None, None, cx);
        self.breakdown = None;
        self.commit = None;
        let task = cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                let Some(c) = &mut this.compare else { return };
                let result = result.map(|(comparison, lock)| {
                    c.lock = lock.map(Arc::new);
                    comparison
                });
                if let Ok(Comparison::Text(d)) = &result {
                    c.view = Arc::new(fold(&d.rows, c.show_all));
                }
                c.result = Some(result);
                this.lines_scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
        });
        self.compare = Some(CompareState {
            left,
            right,
            result: None,
            reveal: false,
            show_all: false,
            view: Arc::default(),
            lock: None,
            show_raw: false,
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn compare_toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        let Some(c) = &mut self.compare else { return };
        match which {
            0 => c.reveal = !c.reveal,
            2 => c.show_raw = !c.show_raw,
            _ => {
                c.show_all = !c.show_all;
                if let Some(Ok(Comparison::Text(d))) = &c.result {
                    c.view = Arc::new(fold(&d.rows, c.show_all));
                }
            }
        }
        cx.notify();
    }

    /// Shows `folder` as a breakdown of its items' sizes (the `..` row, SPEC §2.2). Folders
    /// without a size yet are measured here.
    pub fn show_breakdown(
        &mut self,
        fs: Arc<dyn FileSystem>,
        folder: VfsUri,
        items: Vec<SizeItem>,
        cx: &mut Context<Self>,
    ) {
        if self.breakdown.as_ref().is_some_and(|b| b.folder == folder) {
            return;
        }
        self.show_at(fs.clone(), None, None, cx);
        let todo: Vec<VfsPath> =
            items.iter().filter(|i| i.is_dir && i.size.is_none()).map(|i| i.name.clone()).collect();
        let mut rows: Vec<(SizeItem, Option<Option<u64>>)> = items
            .into_iter()
            .map(|i| {
                let known = if i.is_dir && i.size.is_none() { None } else { Some(i.size) };
                (i, known)
            })
            .collect();
        sort_breakdown(&mut rows);
        let cancel = CancellationToken::new();
        let pending = todo.len();
        let task = (!todo.is_empty()).then(|| {
            let mut rx = folder_size::sizes_of(fs, folder.clone(), todo, cancel.clone());
            let folder = folder.clone();
            cx.spawn(async move |this, cx| {
                while let Some(first) = rx.recv().await {
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    let mut batch = vec![first];
                    while let Ok(more) = rx.try_recv() {
                        batch.push(more);
                    }
                    let alive = this.update(cx, |this, cx| {
                        let Some(b) = this.breakdown.as_mut().filter(|b| b.folder == folder) else { return };
                        let rows = Arc::make_mut(&mut b.items);
                        for (name, result) in batch {
                            b.pending = b.pending.saturating_sub(1);
                            if matches!(result, Err(VfsError::Cancelled)) {
                                continue;
                            }
                            if let Some(row) = rows.iter_mut().find(|(i, _)| i.name == name) {
                                row.1 = Some(result.ok().map(|s| s.bytes));
                            }
                        }
                        sort_breakdown(rows);
                        cx.notify();
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
        });
        self.breakdown = Some(Breakdown { folder, items: Arc::new(rows), pending, cancel, _task: task });
        cx.notify();
    }

    /// Measures the previewed folder, after a short pause so holding an arrow key doesn't
    /// start a walk per folder passed.
    fn measure(&mut self, uri: VfsUri, cx: &mut Context<Self>) {
        let so_far = Arc::new(AtomicU64::new(0));
        let (fs, cancel, progress) = (self.fs.clone(), self.cancel.clone(), so_far.clone());
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            if cancel.is_cancelled() {
                return;
            }
            let job = IoRuntime::spawn(folder_size::folder_size(fs, uri, cancel.clone(), Some(progress)));
            loop {
                if job.is_finished() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let result = job.await;
            if cancel.is_cancelled() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(t) = &mut this.total {
                    t.result = Some(match result {
                        Ok(r) => r.map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    });
                }
                cx.notify();
            });
        });
        self.total = Some(Total { so_far, result: None, _task: task });
    }

    /// Asks `codesign` / `spctl` about an app, bundle, installer, disk image or binary.
    fn check_code(&mut self, p: &Preview, cx: &mut Context<Self>) {
        use dusk_core::codesign;
        let is_dir = p.meta.kind == EntryKind::Dir;
        let Some(path) = p.uri.local_path().map(|p| p.to_path_buf()) else { return };
        if !codesign::worth_checking(&p.name, is_dir, p.meta.permissions) || p.meta.dataless {
            return;
        }
        let job = IoRuntime::spawn(codesign::inspect(path, is_dir, self.cancel.clone()));
        let task = cx.spawn(async move |this, cx| {
            let info = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if info.is_none() && this.code.is_some() {
                    // Not signable after all (a script with an exec bit): no rows.
                    this.code = None;
                } else if let Some(c) = &mut this.code {
                    c.info = Some(info);
                }
                cx.notify();
            });
        });
        self.code = Some(CodeCheck { info: None, _task: task });
    }

    /// Reads signature and quarantine again (after Remove Quarantine).
    pub fn refresh_code(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let preview = shown.preview.clone();
        self.check_code(&preview, cx);
        cx.notify();
    }

    pub fn fs(&self) -> Arc<dyn FileSystem> {
        self.fs.clone()
    }

    pub fn target(&self) -> Option<&VfsUri> {
        self.target.as_ref()
    }

    /// Shows `uri` (or nothing). The previous preview stays visible, dimmed, until the new
    /// one is ready, so holding an arrow key never flashes an empty pane.
    pub fn show(&mut self, fs: Arc<dyn FileSystem>, uri: Option<VfsUri>, cx: &mut Context<Self>) {
        self.show_at(fs, uri, None, cx);
    }

    /// Like [`show`](Self::show), scrolled to `line` (1-based) with that line highlighted.
    pub fn show_at(&mut self, fs: Arc<dyn FileSystem>, uri: Option<VfsUri>, line: Option<u64>, cx: &mut Context<Self>) {
        if self.target == uri {
            if self.line != line {
                self.line = line;
                self.scroll_to_line();
                cx.notify();
            }
            return;
        }
        self.line = line;
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        self.breakdown = None;
        self.total = None;
        self.code = None;
        self.compare = None;
        self.commit = None;
        self.git = None;
        self.fs = fs;
        self.target = uri.clone();
        self.error = None;
        let Some(uri) = uri else {
            self.shown = None;
            self.loading = false;
            self._task = None;
            cx.notify();
            return;
        };
        self.loading = true;
        let (fs, cancel) = (self.fs.clone(), self.cancel.clone());
        let job = IoRuntime::spawn(preview::load(fs, uri.clone(), cancel.clone()));
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            if cancel.is_cancelled() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(preview)) => {
                        let image = match &preview.content {
                            Content::Image { kind, bytes } => {
                                Some(Arc::new(gpui::Image::from_bytes(image_format(*kind), bytes.to_vec())))
                            }
                            _ => None,
                        };
                        let folder = (preview.meta.kind == EntryKind::Dir).then(|| preview.uri.clone());
                        this.check_code(&preview, cx);
                        this.check_git(&preview, cx);
                        this.shown = Some(Shown { preview, image });
                        if let Some(uri) = folder {
                            this.measure(uri, cx);
                        }
                        this.scroll.set_offset(point(px(0.), px(0.)));
                        this.lines_scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
                        this.scroll_to_line();
                    }
                    Ok(Err(e)) => {
                        this.shown = None;
                        this.error = Some((uri, e.to_string()));
                    }
                    Err(e) => {
                        this.shown = None;
                        this.error = Some((uri, e.to_string()));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn scroll_to_line(&self) {
        if let Some(line) = self.line {
            self.lines_scroll.scroll_to_item(line.saturating_sub(1) as usize, gpui::ScrollStrategy::Center);
        }
    }

    fn active_scroll(&self, cx: &App) -> ScrollHandle {
        if let Some(c) = &self.commit {
            return c.read(cx).scroll_handle();
        }
        if self.compare.is_some() {
            return self.lines_scroll.0.borrow().base_handle.clone();
        }
        match self.shown.as_ref().map(|s| &s.preview.content) {
            Some(Content::Text { .. }) => self.lines_scroll.0.borrow().base_handle.clone(),
            _ => self.scroll.clone(),
        }
    }

    fn scroll_by(&mut self, dy: f32, cx: &mut Context<Self>) {
        let handle = self.active_scroll(cx);
        let max = handle.max_offset().height;
        let offset = handle.offset();
        let y = (offset.y - px(dy)).clamp(-max, px(0.));
        handle.set_offset(point(offset.x, y));
        cx.notify();
    }

    fn page(&self, cx: &App) -> f32 {
        let h: f32 = self.active_scroll(cx).bounds().size.height.into();
        (h - 40.).max(SCROLL_STEP)
    }

    fn scroll_up(&mut self, _: &DetailScrollUp, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_by(-SCROLL_STEP, cx);
    }

    fn scroll_down(&mut self, _: &DetailScrollDown, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_by(SCROLL_STEP, cx);
    }

    fn page_up(&mut self, _: &DetailPageUp, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.page(cx);
        self.scroll_by(-p, cx);
    }

    fn page_down(&mut self, _: &DetailPageDown, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.page(cx);
        self.scroll_by(p, cx);
    }

    fn top(&mut self, _: &DetailTop, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_by(-1e9, cx);
    }

    fn bottom(&mut self, _: &DetailBottom, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_by(1e9, cx);
    }

    // ---- rendering --------------------------------------------------------------------------

    fn render_header(&self, p: &Preview, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let has_content = matches!(p.content, Content::Text { .. } | Content::Markdown { .. } | Content::Image { .. });
        let switch = has_content.then(|| {
            let seg = |label: &'static str, on: bool, id: &'static str| {
                div()
                    .id(id)
                    .px_2()
                    .py(px(1.))
                    .rounded(px(4.))
                    .text_size(px(11.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent).text_color(theme.on_accent))
                    .when(!on, |d| d.text_color(theme.text_secondary).hover(|h| h.bg(theme.hover_bg)))
                    .child(label)
            };
            div()
                .flex_shrink_0()
                .flex()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(6.))
                .bg(theme.key_bg)
                .child(seg("Content", !self.show_info, "preview-content").on_click(cx.listener(|this, _, _, cx| {
                    if this.show_info {
                        this.toggle_info(cx);
                    }
                })))
                .child(seg("Info", self.show_info, "preview-info").on_click(cx.listener(|this, _, _, cx| {
                    if !this.show_info {
                        this.toggle_info(cx);
                    }
                })))
        });
        let mut facts: Vec<String> = vec![kind_label(p)];
        if let (EntryKind::File, Some(size)) = (&p.meta.kind, p.meta.size) {
            facts.push(format::size(size));
        }
        match &p.content {
            Content::Text { language: Some(l), truncated, .. } => {
                facts.push(l.to_string());
                if *truncated {
                    facts.push(format!("first {} shown", format::size(preview::TEXT_LIMIT)));
                }
            }
            Content::Markdown { truncated: true, .. } => {
                facts.push(format!("first {} shown", format::size(preview::MARKDOWN_LIMIT)));
            }
            Content::Folder { entries: Some(n), more } => {
                facts.push(if *more { format!("more than {n} items") } else { count(*n, "item") })
            }
            _ => {}
        }
        if let Some(t) = &self.total {
            match &t.result {
                Some(Ok(s)) => facts.push(format::size(s.bytes)),
                Some(Err(_)) => {}
                None => facts.push(format!("{}…", format::size(t.so_far.load(Ordering::Relaxed)))),
            }
        }
        div()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.separator)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .ellipsis()
                            .child(SharedString::from(p.name.clone())),
                    )
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(facts.join(" · "))),
            )
            .children(switch)
    }

    fn render_info(&self, p: &Preview, theme: &Theme) -> impl IntoElement {
        let now = crate::format::now();
        let date = |t: Option<SystemTime>| t.map(|t| format::modified(t, now)).unwrap_or_else(|| "—".into());
        let mut rows: Vec<(&'static str, String)> = vec![("Kind", kind_label(p))];
        if let Some(size) = p.meta.size.filter(|_| matches!(p.meta.kind, EntryKind::File)) {
            rows.push(("Size", format!("{} ({} bytes)", format::size(size), group_digits(size))));
        }
        if let Some(t) = &self.total {
            let measuring = || format!("measuring… {} so far", format::size(t.so_far.load(Ordering::Relaxed)));
            rows.push((
                "Size",
                match &t.result {
                    None => measuring(),
                    Some(Err(e)) => format!("couldn't measure: {e}"),
                    Some(Ok(s)) => {
                        let mut v = format!("{} ({} bytes)", format::size(s.bytes), group_digits(s.bytes));
                        if let Some(d) = s.on_disk {
                            v.push_str(&format!(", {} on disk", format::size(d)));
                        }
                        v
                    }
                },
            ));
            if let Some(Ok(s)) = &t.result {
                let mut v = format!("{}, {}", count(s.files as usize, "file"), count(s.folders as usize, "folder"));
                if s.unreadable > 0 {
                    v.push_str(&format!(", {} unreadable", count(s.unreadable as usize, "folder")));
                }
                if s.cloud > 0 {
                    v.push_str(&format!(", {} in iCloud only", count(s.cloud as usize, "file")));
                }
                rows.push(("Contains", v));
            }
        }
        rows.push(("Created", date(p.meta.created)));
        rows.push(("Modified", date(p.meta.modified)));
        if let Some(mode) = p.meta.permissions {
            rows.push(("Permissions", format!("{} ({:o})", rwx(mode), mode & 0o7777)));
        }
        if let EntryKind::Symlink { target, .. } = &p.meta.kind {
            rows.push(("Points to", target.to_string_lossy().into_owned()));
        }
        if let Some(parent) = p.uri.parent() {
            rows.push(("Where", parent.path().to_string_lossy().into_owned()));
        }
        if p.meta.dataless {
            rows.push(("iCloud", "Not downloaded".into()));
        }
        match self.code.as_ref().map(|c| &c.info) {
            Some(None) => rows.push(("Signature", "checking…".into())),
            Some(Some(Some(info))) => rows.extend(code_rows(info, now)),
            _ => {}
        }
        match self.git.as_ref().map(|g| &g.info) {
            Some(None) => rows.push(("Git", "reading…".into())),
            Some(Some(Some(g))) => {
                rows.push(("Branch", g.branch.clone()));
                rows.push(("Git status", g.status.clone()));
                match &g.last {
                    Some(c) => {
                        let at = std::time::UNIX_EPOCH + Duration::from_secs(c.time.max(0) as u64);
                        rows.push(("Last commit", c.summary.clone()));
                        rows.push((
                            "Commit",
                            format!(
                                "{} · {} · {} ({})",
                                c.short,
                                c.author,
                                format::modified(at, now),
                                crate::docker::ago(c.time)
                            ),
                        ));
                    }
                    None => rows.push(("Last commit", "none (not committed yet)".into())),
                }
            }
            _ => {}
        }
        div().flex().flex_col().gap_1().px_3().py_2().text_size(px(12.)).children(rows.into_iter().map(|(k, v)| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(84.)).flex_shrink_0().text_color(theme.text_secondary).child(k))
                .child(div().flex_1().min_w_0().child(v))
        }))
    }

    fn render_lines(&self, lines: Arc<Vec<StyledLine>>, theme: Theme) -> impl IntoElement {
        let digits = lines.len().max(1).ilog10() as usize + 1;
        let gutter = px(8. + digits as f32 * 7.3);
        let count = lines.len();
        let highlight = self.line.map(|l| l.saturating_sub(1) as usize);
        uniform_list("detail-lines", count, move |range, _, _| {
            range
                .filter_map(|ix| {
                    let line = lines.get(ix)?;
                    Some(
                        div()
                            .w_full()
                            .h(px(LINE_HEIGHT))
                            .flex()
                            .items_center()
                            .whitespace_nowrap()
                            .when(highlight == Some(ix), |d| d.bg(theme.marked_bg))
                            .child(
                                div()
                                    .w(gutter)
                                    .flex_shrink_0()
                                    .pr_2()
                                    .flex()
                                    .justify_end()
                                    .text_color(theme.text_tertiary)
                                    .child(format!("{}", ix + 1)),
                            )
                            .child(styled_code(line, &theme))
                            .into_any_element(),
                    )
                })
                .collect()
        })
        .track_scroll(self.lines_scroll.clone())
        .flex_1()
        .w_full()
        .py_1()
        .font_family(MONO_FONT)
        .text_size(px(11.5))
        .line_height(px(LINE_HEIGHT))
    }

    fn render_markdown(&self, blocks: &[Block], theme: &Theme) -> impl IntoElement {
        div()
            .id("detail-markdown")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .line_height(px(19.))
            // Blocks keep their height: a clipped block (code) would otherwise be squeezed to
            // nothing once the document is taller than the pane.
            .children(blocks.iter().enumerate().map(|(i, b)| div().flex_shrink_0().child(render_block(i, b, theme))))
    }

    fn render_compare(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.compare.as_ref().expect("checked");
        let mut facts: Vec<String> = Vec::new();
        let mut toggle: Option<(&'static str, u8)> = None;
        let lock = c.lock.clone().filter(|_| matches!(c.result, Some(Ok(_))));
        if let Some(lock) = &lock {
            facts.push(format!("lockfile: {}", lock.counts()));
        }
        let body = match &c.result {
            Some(Ok(_)) if lock.is_some() && !c.show_raw => {
                toggle = Some(("Raw diff", 2));
                render_lock_summary(lock.as_ref().expect("checked"), theme).into_any_element()
            }
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.text_tertiary)
                .child("Comparing…")
                .into_any_element(),
            Some(Err(e)) => message(format!("Can't compare: {e}"), &theme),
            Some(Ok(Comparison::NotDownloaded)) => message(
                "In iCloud and not downloaded. Dusk Commander doesn't download files to compare them.".into(),
                &theme,
            ),
            Some(Ok(Comparison::Bytes { identical, sizes })) => {
                facts.push(if *identical { "identical".into() } else { "different".into() });
                let text = if *identical {
                    format!("The files are identical ({}).", format::size(sizes.0))
                } else if sizes.0 == sizes.1 {
                    format!(
                        "The files differ (both {}). They aren't text, so there's no line diff.",
                        format::size(sizes.0)
                    )
                } else {
                    format!(
                        "The files differ: {} and {}. They aren't text (or are over {}), so there's no line diff.",
                        format::size(sizes.0),
                        format::size(sizes.1),
                        format::size(compare::TEXT_LIMIT)
                    )
                };
                message(text, &theme)
            }
            Some(Ok(Comparison::Text(d))) => {
                if d.identical() {
                    facts.push("identical".into());
                } else {
                    facts.push(format!("+{} −{}", d.added, d.removed));
                }
                facts.extend(d.language.map(str::to_string));
                toggle = Some((if c.show_all { "Fold unchanged" } else { "Show all lines" }, 1));
                self.render_text_diff(d, c.view.clone(), theme, cx).into_any_element()
            }
            Some(Ok(Comparison::Env(d))) => {
                let n = |s| d.count(s);
                facts.push(format!(
                    "{} changed · {} only left · {} only right · {} same",
                    n(EnvStatus::Changed),
                    n(EnvStatus::OnlyLeft),
                    n(EnvStatus::OnlyRight),
                    n(EnvStatus::Same)
                ));
                toggle = Some((if c.reveal { "Hide values" } else { "Show values" }, 0));
                render_env_diff(d, c.reveal, theme).into_any_element()
            }
        };
        if lock.is_some() && c.show_raw {
            toggle = Some(("Package summary", 2));
        }
        let column_title = |name: &str| {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .ellipsis()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(SharedString::from(name.to_string()))
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(column_title(&c.left))
                            .child(div().text_color(theme.text_tertiary).child("↔"))
                            .child(column_title(&c.right)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().text_size(px(11.)).text_color(theme.text_secondary).child(
                                    if facts.is_empty() { "File Compare".to_string() } else { facts.join(" · ") },
                                ),
                            )
                            .when_some(toggle, |d, (label, which)| {
                                d.child(
                                    div()
                                        .id("compare-toggle")
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_size(px(11.))
                                        .hover(|s| s.bg(theme.hover_bg))
                                        .child(label)
                                        .on_click(cx.listener(move |this, _, _, cx| this.compare_toggle(which, cx))),
                                )
                            }),
                    ),
            )
            .child(body)
    }

    fn render_text_diff(
        &self,
        d: &compare::TextDiff,
        view: Arc<Vec<ViewRow>>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows = Arc::new(d.rows.clone());
        let digits = d.rows.len().max(1).ilog10() as usize + 1;
        let gutter = px(8. + digits as f32 * 7.3);
        let expand = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.compare_toggle(1, cx));
        let expand = Arc::new(expand);
        uniform_list("compare-lines", view.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    let item = *view.get(ix)?;
                    let row = match item {
                        ViewRow::Folded { n, from } => {
                            let expand = expand.clone();
                            return Some(
                                div()
                                    .w_full()
                                    .id(("fold", from))
                                    .h(px(LINE_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme.hover_bg)
                                    .text_color(theme.text_tertiary)
                                    .font_family(crate::theme::UI_FONT)
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .child(format!("⋯ {n} unchanged line{}", if n == 1 { "" } else { "s" }))
                                    .on_click(move |e, w, cx| expand(e, w, cx))
                                    .into_any_element(),
                            );
                        }
                        ViewRow::Row(i) => rows.get(i)?,
                    };
                    let half = |cell: &Option<compare::Cell>, tint: gpui::Hsla| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when(row.changed && cell.is_some(), |d| d.bg(tint.opacity(0.14)))
                            .when(cell.is_none(), |d| d.bg(theme.hover_bg.opacity(0.5)))
                            .child(
                                div()
                                    .w(gutter)
                                    .flex_shrink_0()
                                    .pr_2()
                                    .flex()
                                    .justify_end()
                                    .text_color(theme.text_tertiary)
                                    .children(cell.as_ref().map(|c| format!("{}", c.line))),
                            )
                            .children(cell.as_ref().map(|c| styled_code(&c.text, &theme)))
                    };
                    Some(
                        div()
                            .w_full()
                            .h(px(LINE_HEIGHT))
                            .flex()
                            .child(half(&row.left, theme.danger))
                            .child(div().w(px(1.)).h_full().bg(theme.separator))
                            .child(half(&row.right, theme.success))
                            .into_any_element(),
                    )
                })
                .collect()
        })
        .track_scroll(self.lines_scroll.clone())
        .flex_1()
        .w_full()
        .py_1()
        .font_family(MONO_FONT)
        .text_size(px(11.5))
        .line_height(px(LINE_HEIGHT))
    }

    fn render_breakdown(&self, b: &Breakdown, theme: Theme) -> impl IntoElement {
        let total: u64 = b.items.iter().filter_map(|(_, s)| s.flatten()).sum();
        let max = b.items.iter().filter_map(|(_, s)| s.flatten()).max().unwrap_or(0).max(1);
        let name = b.folder.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let mut facts = vec![count(b.items.len(), "item"), format::size(total)];
        if b.pending > 0 {
            facts.push(format!("measuring {} folder{}…", b.pending, if b.pending == 1 { "" } else { "s" }));
        }
        let items = b.items.clone();
        let list = uniform_list("size-breakdown", items.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    let (item, size) = items.get(ix)?;
                    let bytes = size.flatten();
                    let share = bytes.map(|s| s as f32 / max as f32).unwrap_or(0.0);
                    let label = match size {
                        None => "…".to_string(),
                        Some(None) => "--".to_string(),
                        Some(Some(s)) => format::size(*s),
                    };
                    let percent = match bytes {
                        Some(s) if total > 0 => format!("{:.0}%", s as f64 * 100.0 / total as f64),
                        _ => String::new(),
                    };
                    Some(
                        div()
                            .w_full()
                            .h(px(22.))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .w(gpui::relative(0.42))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .ellipsis()
                                    .when(item.is_dir, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child(SharedString::from(format!(
                                        "{}{}",
                                        item.display,
                                        if item.is_dir { "/" } else { "" }
                                    ))),
                            )
                            .child(div().flex_1().h(px(10.)).rounded(px(3.)).bg(theme.hover_bg).child(
                                div().h_full().w(gpui::relative(share)).rounded(px(3.)).bg(if item.is_dir {
                                    theme.accent
                                } else {
                                    theme.accent.opacity(0.5)
                                }),
                            ))
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .text_color(theme.text_secondary)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .w(px(34.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .text_color(theme.text_tertiary)
                                    .child(percent),
                            )
                            .into_any_element(),
                    )
                })
                .collect()
        })
        .flex_1()
        .w_full()
        .py_1();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(format!("{name} — sizes"))),
                    )
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(facts.join(" · "))),
            )
            .child(list)
    }

    fn render_scrolling_info(&self, p: &Preview, note: Option<&'static str>, theme: &Theme) -> impl IntoElement {
        div()
            .id("detail-info")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .when_some(note, |d, note| {
                d.child(div().px_3().pt_3().text_size(px(12.)).text_color(theme.text_secondary).child(note))
            })
            .child(self.render_info(p, theme))
    }
}

/// A lockfile's changes, one package a line: `~` changed, `+` added, `−` removed.
fn render_lock_summary(lock: &dusk_projects::lockfile::LockDiff, theme: Theme) -> impl IntoElement {
    if lock.is_empty() {
        return div()
            .flex_1()
            .p_3()
            .text_size(px(12.))
            .text_color(theme.text_tertiary)
            .child("No packages were added, removed or changed (only hashes, sources or formatting).")
            .into_any_element();
    }
    let lines = Arc::new(lock.lines());
    uniform_list("lock-summary", lines.len(), move |range, _, _| {
        range
            .filter_map(|ix| {
                let (sign, text) = lines.get(ix)?.clone();
                let color = match sign {
                    '+' => theme.success,
                    '−' => theme.danger,
                    _ => theme.warning_text,
                };
                Some(
                    div()
                        .w_full()
                        .h(px(20.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .font_family(crate::theme::MONO_FONT)
                        .text_size(px(12.))
                        .child(div().w(px(10.)).flex_shrink_0().text_color(color).child(sign.to_string()))
                        .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(text))
                        .into_any_element(),
                )
            })
            .collect()
    })
    .flex_1()
    .into_any_element()
}

fn message(text: String, theme: &Theme) -> gpui::AnyElement {
    div().p_3().text_size(px(12.)).text_color(theme.text_secondary).child(text).into_any_element()
}

/// The `.env` key diff: differences first, values masked unless revealed.
fn render_env_diff(d: &compare::EnvDiff, reveal: bool, theme: Theme) -> impl IntoElement {
    let mut entries: Vec<&compare::EnvEntry> = d.entries.iter().collect();
    entries.sort_by_key(|e| e.status() == EnvStatus::Same);
    let value = |v: &Option<String>| -> (String, bool) {
        match v {
            None => ("missing".into(), false),
            Some(v) if reveal => (if v.is_empty() { "(empty)".into() } else { v.clone() }, true),
            Some(_) => ("••••••".into(), true),
        }
    };
    div().id("env-diff").flex_1().min_h_0().overflow_y_scroll().py_1().text_size(px(12.)).children(
        entries.into_iter().map(|e| {
            let status = e.status();
            let (badge, color) = match status {
                EnvStatus::Same => ("same", theme.text_tertiary),
                EnvStatus::Changed => ("changed", theme.warning_text),
                EnvStatus::OnlyLeft => ("only left", theme.danger),
                EnvStatus::OnlyRight => ("only right", theme.success),
            };
            let cell = |v: &Option<String>| {
                let (text, present) = value(v);
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .ellipsis()
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .text_color(if present { theme.text_secondary } else { theme.text_tertiary })
                    .when(!present, |d| d.italic())
                    .child(text)
            };
            div()
                .w_full()
                .h(px(22.))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .when(status == EnvStatus::Same, |d| d.opacity(0.6))
                .child(
                    div()
                        .w(gpui::relative(0.34))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .ellipsis()
                        .font_family(MONO_FONT)
                        .text_size(px(11.5))
                        .child(SharedString::from(e.key.clone())),
                )
                .child(div().w(px(70.)).flex_shrink_0().text_size(px(11.)).text_color(color).child(badge))
                .child(cell(&e.left))
                .child(cell(&e.right))
        }),
    )
}

fn image_format(kind: ImageKind) -> gpui::ImageFormat {
    match kind {
        ImageKind::Png => gpui::ImageFormat::Png,
        ImageKind::Jpeg => gpui::ImageFormat::Jpeg,
        ImageKind::Gif => gpui::ImageFormat::Gif,
        ImageKind::Webp => gpui::ImageFormat::Webp,
        ImageKind::Bmp => gpui::ImageFormat::Bmp,
        ImageKind::Tiff => gpui::ImageFormat::Tiff,
        ImageKind::Svg => gpui::ImageFormat::Svg,
    }
}

fn kind_label(p: &Preview) -> String {
    match &p.meta.kind {
        EntryKind::Dir => "Folder".into(),
        EntryKind::Symlink { .. } => "Alias (symbolic link)".into(),
        EntryKind::Other => "Special file".into(),
        EntryKind::File => match &p.content {
            Content::Image { .. } => "Image".into(),
            Content::Markdown { .. } => "Markdown document".into(),
            Content::Text { language: Some(l), .. } => format!("{l} source"),
            Content::Text { .. } => "Plain text".into(),
            _ => match p.name.rsplit_once('.') {
                Some((_, ext)) if !ext.is_empty() => format!("{} file", ext.to_uppercase()),
                _ => "Document".into(),
            },
        },
    }
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn rwx(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

fn styled_code(line: &StyledLine, theme: &Theme) -> StyledText {
    let highlights: Vec<_> = line
        .spans
        .iter()
        .map(|(range, h)| (range.clone(), HighlightStyle { color: Some(theme.syntax(*h)), ..Default::default() }))
        .collect();
    StyledText::new(SharedString::from(line.text.clone())).with_highlights(highlights)
}

fn styled_inline(inline: &Inline, theme: &Theme) -> StyledText {
    let highlights: Vec<_> = inline
        .spans
        .iter()
        .map(|(range, s)| {
            let mut h = HighlightStyle::default();
            if s.bold {
                h.font_weight = Some(FontWeight::BOLD);
            }
            if s.italic {
                h.font_style = Some(FontStyle::Italic);
            }
            if s.code {
                h.background_color = Some(theme.key_bg);
                h.color = Some(theme.syntax_string);
            }
            if s.link {
                h.color = Some(theme.accent);
            }
            if s.strike {
                h.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
            }
            (range.clone(), h)
        })
        .collect();
    StyledText::new(SharedString::from(inline.text.clone())).with_highlights(highlights)
}

fn render_block(ix: usize, block: &Block, theme: &Theme) -> gpui::AnyElement {
    match block {
        Block::Heading { level, text } => {
            let size = match level {
                1 => 22.,
                2 => 18.,
                3 => 15.,
                _ => 13.,
            };
            div()
                .pt_2()
                .text_size(px(size))
                .line_height(px(size * 1.3))
                .font_weight(FontWeight::BOLD)
                .when(*level <= 2, |d| d.pb_1().border_b_1().border_color(theme.separator))
                .child(styled_inline(text, theme))
                .into_any_element()
        }
        Block::Paragraph(text) => div().child(styled_inline(text, theme)).into_any_element(),
        Block::ListItem { depth, marker, text } => div()
            .flex()
            .gap_2()
            .pl(px(*depth as f32 * 18.))
            .child(div().flex_shrink_0().min_w(px(14.)).text_color(theme.text_secondary).child(marker.clone()))
            .child(div().flex_1().min_w_0().child(styled_inline(text, theme)))
            .into_any_element(),
        Block::Quote(text) => div()
            .pl_3()
            .border_l_2()
            .border_color(theme.border)
            .text_color(theme.text_secondary)
            .child(styled_inline(text, theme))
            .into_any_element(),
        Block::Code { lines, .. } => {
            // Long lines scroll sideways; the vertical wheel still scrolls the document.
            let mut code = div()
                .id(("md-code", ix))
                .p_2()
                .rounded(px(6.))
                .bg(theme.chrome_bg)
                .font_family(MONO_FONT)
                .text_size(px(11.5))
                .line_height(px(LINE_HEIGHT))
                .overflow_x_scroll();
            code.style().restrict_scroll_to_axis = Some(true);
            code.children(lines.iter().map(|l| div().whitespace_nowrap().child(styled_code(l, theme))))
                .into_any_element()
        }
        Block::Rule => div().h(px(1.)).my_1().bg(theme.separator).into_any_element(),
        Block::TableRow { cells, header } => div()
            .flex()
            .border_b_1()
            .border_color(theme.separator)
            .when(*header, |d| d.font_weight(FontWeight::SEMIBOLD))
            .children(cells.iter().map(|c| div().flex_1().min_w_0().px_1().child(styled_inline(c, theme))))
            .into_any_element(),
    }
}

impl Render for DetailView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let root = div()
            .key_context("Detail")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_action(cx.listener(Self::scroll_up))
            .on_action(cx.listener(Self::scroll_down))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::top))
            .on_action(cx.listener(Self::bottom))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus_handle)));

        if let Some(view) = &self.dir_compare {
            return root.child(view.clone());
        }
        if let Some(view) = &self.docker {
            return root.child(view.clone());
        }
        if let Some(view) = &self.info {
            return root.child(view.clone());
        }
        if let Some(view) = &self.commit {
            return root.child(view.clone());
        }
        if self.compare.is_some() {
            return root.child(self.render_compare(theme, cx));
        }
        if let Some(b) = &self.breakdown {
            return root.child(self.render_breakdown(b, theme));
        }
        if let Some((_, message)) = &self.error {
            return root.child(
                div()
                    .p_3()
                    .text_size(px(12.))
                    .text_color(theme.text_secondary)
                    .child(format!("Can't preview: {message}")),
            );
        }
        let Some(shown) = &self.shown else {
            let text = if self.loading { "" } else { "Nothing to preview" };
            return root.child(
                div().flex_1().flex().items_center().justify_center().text_color(theme.text_tertiary).child(text),
            );
        };
        let p = &shown.preview;
        let has_content = matches!(p.content, Content::Text { .. } | Content::Markdown { .. } | Content::Image { .. });
        let body = match &p.content {
            _ if has_content && self.show_info => self.render_scrolling_info(p, None, &theme).into_any_element(),
            Content::Text { lines, .. } => self.render_lines(lines.clone(), theme).into_any_element(),
            Content::Markdown { blocks, .. } => self.render_markdown(blocks, &theme).into_any_element(),
            Content::Image { .. } => {
                let image = shown.image.clone().expect("decoded with the preview");
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .p_3()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(img(image).size_full().object_fit(ObjectFit::ScaleDown)),
                    )
                    .child(self.render_info(p, &theme))
                    .into_any_element()
            }
            Content::Folder { .. } => self.render_scrolling_info(p, None, &theme).into_any_element(),
            Content::Binary => self.render_scrolling_info(p, None, &theme).into_any_element(),
            Content::NotDownloaded => self
                .render_scrolling_info(
                    p,
                    Some("In iCloud and not downloaded. Dusk Commander doesn't download files to preview them."),
                    &theme,
                )
                .into_any_element(),
            Content::TooLarge => {
                self.render_scrolling_info(p, Some("Too large to preview."), &theme).into_any_element()
            }
        };
        root.when(self.loading, |d| d.opacity(0.55)).child(self.render_header(p, &theme, cx)).child(body)
    }
}

/// Signature, notarization, Gatekeeper and quarantine rows.
fn code_rows(
    info: &dusk_core::codesign::CodeInfo,
    now: chrono::DateTime<chrono::Local>,
) -> Vec<(&'static str, String)> {
    use dusk_core::codesign::{Kind, Signature};
    let mut rows = Vec::new();
    match &info.signature {
        Signature::Unsigned => rows.push(("Signature", "Not signed".to_string())),
        Signature::AdHoc => rows.push(("Signature", "Ad-hoc (no developer identity)".to_string())),
        Signature::Unknown(e) => rows.push(("Signature", format!("Couldn't read: {e}"))),
        Signature::Signed { authority, team } => {
            let mut v = authority.first().cloned().unwrap_or_default();
            if let Some(t) = team.as_ref().filter(|t| !v.contains(t.as_str())) {
                v.push_str(&format!(" (team {t})"));
            }
            rows.push(("Signature", v));
            if authority.len() > 1 {
                rows.push(("Issued by", authority[1..].join(" → ")));
            }
        }
    }
    if let Some(id) = &info.identifier {
        rows.push(("Identifier", id.clone()));
    }
    if matches!(info.signature, Signature::Signed { .. } | Signature::AdHoc)
        && info.kind != Kind::Installer
        && info.kind != Kind::DiskImage
    {
        rows.push(("Runtime", if info.hardened_runtime { "Hardened" } else { "Not hardened" }.to_string()));
    }
    if matches!(info.signature, Signature::Signed { .. }) {
        rows.push(("Notarization", if info.stapled { "Ticket stapled" } else { "No stapled ticket" }.to_string()));
    }
    if let Some(g) = &info.gatekeeper {
        let verdict = if g.accepted { "✓ Accepted" } else { "✕ Rejected" };
        rows.push((
            "Gatekeeper",
            if g.source.is_empty() { verdict.to_string() } else { format!("{verdict} — {}", g.source) },
        ));
    }
    rows.push((
        "Quarantine",
        match &info.quarantine {
            None => "None".to_string(),
            Some(q) => {
                let mut v = "Downloaded".to_string();
                if !q.agent.is_empty() {
                    v.push_str(&format!(" by {}", q.agent));
                }
                if let Some(t) = q.when {
                    v.push_str(&format!(", {}", format::modified(t, now)));
                }
                v.push_str(" · File ▸ Remove Quarantine…");
                v
            }
        },
    ));
    rows
}

/// Largest first; items still being measured after the measured ones, by name.
fn sort_breakdown(rows: &mut [(SizeItem, Option<Option<u64>>)]) {
    rows.sort_by(|a, b| {
        let key = |r: &(SizeItem, Option<Option<u64>>)| r.1.flatten();
        key(b).cmp(&key(a)).then_with(|| a.0.display.cmp(&b.0.display))
    });
}

#[cfg(test)]
impl DetailView {
    /// What the Detail tab shows, for UI tests.
    pub(crate) fn probe_kind(&self) -> &'static str {
        if self.compare.is_some() {
            "compare"
        } else if self.dir_compare.is_some() {
            "dir-compare"
        } else if self.docker.is_some() {
            "docker"
        } else if self.info.is_some() {
            "info"
        } else if self.commit.is_some() {
            "commit"
        } else if self.error.is_some() {
            "error"
        } else if self.loading {
            "loading"
        } else {
            "preview"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(rwx(0o755), "rwxr-xr-x");
        assert_eq!(rwx(0o640), "rw-r-----");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(12), "12");
    }

    #[test]
    fn folds_unchanged_runs() {
        let old: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let new = old.replace("10\n", "ten\n");
        let d = compare::text_diff(&old, &new, None);
        let view = fold(&d.rows, false);
        let shape: Vec<String> = view
            .iter()
            .map(|v| match v {
                ViewRow::Row(i) => format!("{i}"),
                ViewRow::Folded { from, n } => format!("{from}+{n}"),
            })
            .collect();
        // Rows 0–5 folded, the change (row 9) with 3 rows each side, the rest folded.
        assert_eq!(shape, ["0+6", "6", "7", "8", "9", "10", "11", "12", "13+7"]);
        assert_eq!(fold(&d.rows, true).len(), d.rows.len());
    }
}
