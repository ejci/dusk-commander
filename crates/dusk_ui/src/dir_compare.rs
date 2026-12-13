//! Directory Compare & Sync (`Cmd+K C`, SPEC §2.2): the folders of both panes compared item
//! by item, shown in a Detail tab. Differences can be marked and synced with one key; the
//! workspace confirms and runs the copies through the transfer engine.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use dusk_core::IoRuntime;
use dusk_core::compare::Side;
use dusk_core::dir_compare::{self, Item, Options, Status, SyncItem};
use dusk_vfs::{CancellationToken, EntryMeta, VfsUri};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Task, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::format;
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

pub enum DirCompareEvent {
    Sync(Vec<SyncItem>),
}

enum State {
    Scanning(Arc<AtomicU64>),
    /// Reading files to compare their contents: bytes read of `total`.
    Hashing(Arc<AtomicU64>, u64),
    Ready,
    Failed(String),
}

pub struct DirCompareView {
    focus: FocusHandle,
    left: Side,
    right: Side,
    left_label: String,
    right_label: String,
    tolerance: Duration,
    items: Arc<Vec<Item>>,
    /// Indexes into `items` that are shown.
    visible: Arc<Vec<usize>>,
    hide_same: bool,
    cursor: usize,
    marked: HashSet<usize>,
    /// Directions the user chose (`true`: to the right), overriding the default.
    directions: HashMap<usize, bool>,
    state: State,
    contents_checked: bool,
    /// Content mode was asked for once and its cost shown; asking again starts it.
    cost_shown: bool,
    note: Option<String>,
    scroll: UniformListScrollHandle,
    cancel: CancellationToken,
    _task: Option<Task<()>>,
}

impl EventEmitter<DirCompareEvent> for DirCompareView {}

impl Focusable for DirCompareView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for DirCompareView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl DirCompareView {
    pub fn new(left: Side, right: Side, labels: (String, String), tolerance: Duration, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            left,
            right,
            left_label: labels.0,
            right_label: labels.1,
            tolerance,
            items: Arc::default(),
            visible: Arc::default(),
            hide_same: true,
            cursor: 0,
            marked: HashSet::new(),
            directions: HashMap::new(),
            state: State::Ready,
            contents_checked: false,
            cost_shown: false,
            note: None,
            scroll: UniformListScrollHandle::new(),
            cancel: CancellationToken::new(),
            _task: None,
        };
        this.rescan(cx);
        this
    }

    /// Compares both folders again (after a sync, or `Cmd+R`).
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        let progress = Arc::new(AtomicU64::new(0));
        self.state = State::Scanning(progress.clone());
        self.contents_checked = false;
        self.cost_shown = false;
        let options = Options { tolerance: self.tolerance, include_hidden: true };
        let job = IoRuntime::spawn(dir_compare::compare_dirs(
            self.left.clone(),
            self.right.clone(),
            options,
            progress,
            self.cancel.clone(),
        ));
        self._task = Some(self.follow(job, cx));
        cx.notify();
    }

    /// Redraws while `job` runs, then takes its result.
    fn follow(
        &self,
        job: tokio::task::JoinHandle<Result<Vec<Item>, dusk_vfs::VfsError>>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let cancel = self.cancel.clone();
        cx.spawn(async move |this, cx| {
            while !job.is_finished() {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let result = job.await;
            if cancel.is_cancelled() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(items)) => {
                        this.items = Arc::new(items);
                        this.marked.clear();
                        this.directions.clear();
                        this.state = State::Ready;
                        this.refilter();
                    }
                    Ok(Err(e)) => this.state = State::Failed(e.to_string()),
                    Err(e) => this.state = State::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
    }

    fn refilter(&mut self) {
        let keep = |i: &Item| !self.hide_same || i.status.differs();
        let visible: Vec<usize> = (0..self.items.len()).filter(|&ix| keep(&self.items[ix])).collect();
        self.cursor = self.cursor.min(visible.len().saturating_sub(1));
        self.visible = Arc::new(visible);
    }

    fn current(&self) -> Option<usize> {
        self.visible.get(self.cursor).copied()
    }

    fn move_cursor(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.visible.is_empty() {
            return;
        }
        self.cursor = to.min(self.visible.len() - 1);
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Center);
        cx.notify();
    }

    fn up(&mut self, _: &DirCompareUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(self.cursor.saturating_sub(1), cx);
    }

    fn down(&mut self, _: &DirCompareDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(self.cursor + 1, cx);
    }

    fn mark(&mut self, _: &DirCompareMark, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.current()
            && !self.marked.remove(&ix)
        {
            self.marked.insert(ix);
        }
        self.move_cursor(self.cursor + 1, cx);
    }

    /// The marked items, or the cursor's.
    fn chosen(&self) -> Vec<usize> {
        if self.marked.is_empty() {
            self.current().into_iter().collect()
        } else {
            let mut v: Vec<usize> = self.marked.iter().copied().collect();
            v.sort_unstable();
            v
        }
    }

    fn set_direction(&mut self, to_right: bool, cx: &mut Context<Self>) {
        for ix in self.chosen() {
            self.directions.insert(ix, to_right);
        }
        self.note = None;
        cx.notify();
    }

    fn sync_right(&mut self, _: &DirCompareToRight, _: &mut Window, cx: &mut Context<Self>) {
        self.set_direction(true, cx);
    }

    fn sync_left(&mut self, _: &DirCompareToLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.set_direction(false, cx);
    }

    fn direction(&self, ix: usize) -> Option<bool> {
        self.directions.get(&ix).copied().or_else(|| dir_compare::default_direction(self.items[ix].status))
    }

    /// The copies for the chosen items. A chosen folder that exists on both sides stands for
    /// every difference inside it.
    fn plan(&self) -> (Vec<SyncItem>, Vec<String>) {
        let mut picked: Vec<usize> = Vec::new();
        for ix in self.chosen() {
            if matches!(self.items[ix].status, Status::Folder(_)) {
                let depth = self.items[ix].depth;
                picked.extend(
                    (ix + 1..self.items.len()).take_while(|&c| self.items[c].depth > depth).filter(|&c| {
                        !matches!(self.items[c].status, Status::Folder(_)) && self.items[c].status.differs()
                    }),
                );
            } else {
                picked.push(ix);
            }
        }
        picked.sort_unstable();
        picked.dedup();
        let (mut plan, mut skipped) = (Vec::new(), Vec::new());
        for ix in picked {
            let item = &self.items[ix];
            let Some(to_right) = self.direction(ix) else {
                skipped.push(format!("{}: choose a direction with ← or →", item.path));
                continue;
            };
            match dir_compare::sync_item(item, to_right, &self.left.uri, &self.right.uri) {
                Ok(s) => plan.push(s),
                Err(why) => skipped.push(format!("{}: {why}", item.path)),
            }
        }
        (plan, skipped)
    }

    fn sync(&mut self, _: &DirCompareSync, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Ready) {
            return;
        }
        let (plan, skipped) = self.plan();
        self.note = skipped.first().map(|s| {
            if skipped.len() == 1 {
                format!("Not synced: {s}")
            } else {
                format!("{} not synced, e.g. {s}", skipped.len())
            }
        });
        if !plan.is_empty() {
            cx.emit(DirCompareEvent::Sync(plan));
        } else if self.note.is_none() {
            self.note = Some("Nothing to sync here.".into());
        }
        cx.notify();
    }

    fn toggle_same(&mut self, _: &DirCompareToggleSame, _: &mut Window, cx: &mut Context<Self>) {
        let keep = self.current();
        self.hide_same = !self.hide_same;
        self.refilter();
        if let Some(pos) = keep.and_then(|k| self.visible.iter().position(|&v| v == k)) {
            self.move_cursor(pos, cx);
        }
        cx.notify();
    }

    fn select_differences(&mut self, _: &DirCompareMarkAll, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = self
            .visible
            .iter()
            .copied()
            .filter(|&ix| self.items[ix].status.differs() && !matches!(self.items[ix].status, Status::Folder(_)))
            .collect();
        cx.notify();
    }

    fn rescan_action(&mut self, _: &DirCompareRescan, _: &mut Window, cx: &mut Context<Self>) {
        self.rescan(cx);
    }

    /// Content mode: first shows how much it will read, then (asked again) reads it.
    fn contents(&mut self, _: &DirCompareContents, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Ready) || self.contents_checked {
            return;
        }
        let (here, elsewhere) = dir_compare::content_cost(&self.items);
        if elsewhere > 0 && !self.cost_shown {
            self.cost_shown = true;
            self.note = Some(format!(
                "Comparing contents reads {} on this Mac and {} from the other location. Press C again to start.",
                format::size(here),
                format::size(elsewhere)
            ));
            cx.notify();
            return;
        }
        self.note = None;
        let progress = Arc::new(AtomicU64::new(0));
        self.state = State::Hashing(progress.clone(), here + elsewhere);
        self.contents_checked = true;
        let items = (*self.items).clone();
        let job = IoRuntime::spawn(dir_compare::compare_contents(
            self.left.fs.clone(),
            self.right.fs.clone(),
            items,
            progress,
            self.cancel.clone(),
        ));
        self._task = Some(self.follow(job, cx));
        cx.notify();
    }

    fn counts(&self) -> (usize, usize) {
        let files = self.items.iter().filter(|i| !matches!(i.status, Status::Folder(_)));
        let differ = files.clone().filter(|i| i.status.differs()).count();
        (differ, files.count() - differ)
    }
}

/// Preferred width of each side's size and date; they shrink, to an ellipsis, in a narrow pane.
const SIDE_WIDTH: f32 = 160.;

fn side_text(meta: Option<&(VfsUri, EntryMeta)>, now: chrono::DateTime<chrono::Local>) -> String {
    match meta {
        None => String::new(),
        Some((_, m)) if m.kind == dusk_vfs::EntryKind::Dir => "folder".into(),
        Some((_, m)) => {
            let size = m.size.map(format::size).unwrap_or_default();
            let date = m.modified.map(|t| format::modified(t, now)).unwrap_or_default();
            format!("{size} · {date}")
        }
    }
}

impl Render for DirCompareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.is_focused(window);
        let (differ, same) = self.counts();
        let status_line = match &self.state {
            State::Scanning(p) => format!("Comparing… {} items", p.load(Ordering::Relaxed)),
            State::Hashing(p, total) => {
                format!("Comparing contents… {} of {}", format::size(p.load(Ordering::Relaxed)), format::size(*total))
            }
            State::Failed(e) => format!("Can't compare: {e}"),
            State::Ready if self.items.is_empty() => "Both folders are empty.".into(),
            State::Ready if differ == 0 => format!(
                "No differences ({} compared{}).",
                same,
                if self.contents_checked { ", contents included" } else { "" }
            ),
            State::Ready => format!(
                "{differ} differ · {same} same{}",
                if self.contents_checked { " · contents compared" } else { " · by size and date" }
            ),
        };
        let items = self.items.clone();
        let visible = self.visible.clone();
        let cursor = self.cursor;
        let marked = self.marked.clone();
        let directions: Vec<Option<bool>> = (0..items.len()).map(|ix| self.direction(ix)).collect();
        let now = crate::format::now();
        let list = uniform_list("dir-compare", visible.len(), move |range, _, _| {
            range
                .filter_map(|row| {
                    let ix = *visible.get(row)?;
                    let item = &items[ix];
                    let is_cursor = row == cursor;
                    let is_marked = marked.contains(&ix);
                    let (glyph, color) = match (item.status, directions[ix]) {
                        (Status::Same | Status::Folder(false), _) => ("=", theme.text_tertiary),
                        (Status::Folder(true), _) => ("•", theme.warning_text),
                        (Status::Unknown, _) => ("?", theme.text_tertiary),
                        (_, Some(true)) => ("→", theme.accent),
                        (_, Some(false)) => ("←", theme.accent),
                        (_, None) => ("≠", theme.warning_text),
                    };
                    let name = item.path.rsplit('/').next().unwrap_or(&item.path).to_string();
                    let label = if item.is_dir() { format!("{name}/") } else { name };
                    let dim = |present: bool| if present { theme.text_secondary } else { theme.text_tertiary };
                    Some(
                        div()
                            .w_full()
                            .h(px(22.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .when(is_cursor && focused, |d| d.bg(theme.accent).text_color(theme.on_accent))
                            .when(is_cursor && !focused, |d| d.bg(theme.cursor_inactive_bg))
                            .when(is_marked && !is_cursor, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(item.depth as f32 * 14.))
                                    .overflow_hidden()
                                    .ellipsis()
                                    .when(is_marked, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                    .when(item.names_differ, |d| d.italic())
                                    .child(SharedString::from(label)),
                            )
                            .child(
                                div()
                                    .w(px(SIDE_WIDTH))
                                    .flex_shrink()
                                    .min_w(px(60.))
                                    .overflow_hidden()
                                    .ellipsis()
                                    .text_right()
                                    .text_size(px(11.))
                                    .when(!(is_cursor && focused), |d| d.text_color(dim(item.left.is_some())))
                                    .child(side_text(item.left.as_ref(), now)),
                            )
                            .child(
                                div()
                                    .w(px(22.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_center()
                                    .font_family(MONO_FONT)
                                    .when(!(is_cursor && focused), |d| d.text_color(color))
                                    .child(glyph),
                            )
                            .child(
                                div()
                                    .w(px(SIDE_WIDTH))
                                    .flex_shrink()
                                    .min_w(px(60.))
                                    .overflow_hidden()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .when(!(is_cursor && focused), |d| d.text_color(dim(item.right.is_some())))
                                    .child(side_text(item.right.as_ref(), now)),
                            )
                            .into_any_element(),
                    )
                })
                .collect()
        })
        .track_scroll(self.scroll.clone())
        .flex_1()
        .w_full();
        let title = |s: &str| {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .ellipsis()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(SharedString::from(s.to_string()))
        };
        div()
            .key_context("DirCompare")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::mark))
            .on_action(cx.listener(Self::sync_right))
            .on_action(cx.listener(Self::sync_left))
            .on_action(cx.listener(Self::sync))
            .on_action(cx.listener(Self::toggle_same))
            .on_action(cx.listener(Self::select_differences))
            .on_action(cx.listener(Self::rescan_action))
            .on_action(cx.listener(Self::contents))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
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
                            .child(title(&self.left_label))
                            .child(div().text_color(theme.text_tertiary).child("↔"))
                            .child(title(&self.right_label)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if matches!(self.state, State::Failed(_)) {
                                theme.danger
                            } else {
                                theme.text_secondary
                            })
                            .child(status_line),
                    )
                    .children(self.note.clone().map(|n| {
                        div().text_size(px(11.)).text_color(theme.warning_text).whitespace_normal().child(n)
                    })),
            )
            .child(list)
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
                    .child(format!(
                        "Space mark · ⌘A mark all · ← → direction · ↩ sync · H {} identical · C contents · ⌘R again · esc close",
                        if self.hide_same { "show" } else { "hide" }
                    )),
            )
    }
}
