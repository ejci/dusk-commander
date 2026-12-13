//! The AI Config Inspector (SPEC §2.6, M11) in a pane tab, over its folder (`ai-context://`,
//! `Cmd+K I`, or a click on the pane's `AI` badge): what AI coding tools are set up for the
//! folder and globally — rules, skills, commands, subagents, hooks, MCP servers — and whether
//! the rule files that should agree (`AGENTS.md`, `CLAUDE.md`, …) have drifted apart.
//!
//! Read-only: everything comes from `dusk_ai::inspector` on the I/O runtime. The one change it
//! offers, making a rule file a link to the canonical one, goes to the workspace, which asks
//! first.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dusk_ai::inspector::{self, DriftState, Inspection, Kind, Scope};
use dusk_core::IoRuntime;
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window,
    div, prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::theme::Ellipsis;
use crate::theme::Theme;

/// What the Detail tab shows for the row under the cursor.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AiTarget {
    File(PathBuf),
    /// The canonical rule file against another, side by side.
    Drift {
        canonical: PathBuf,
        other: PathBuf,
    },
}

pub enum AiEvent {
    /// The row under the cursor (`open`: even if the Detail tab was closed).
    Show { target: AiTarget, open: bool },
    /// `Shift+Enter`: the file in its folder, in this pane.
    Reveal(PathBuf),
    /// `L` on a drift row: replace `other` with a link to `canonical` (the workspace asks).
    Link { canonical: PathBuf, other: PathBuf },
}

#[derive(Clone, Copy)]
enum Row {
    Header(Option<Kind>, usize),
    Drift(usize),
    Item(usize),
}

pub struct AiView {
    focus: FocusHandle,
    dir: PathBuf,
    data: Option<Arc<Inspection>>,
    rows: Arc<Vec<Row>>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    loading: bool,
    _task: Option<Task<()>>,
}

impl EventEmitter<AiEvent> for AiView {}

impl Focusable for AiView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AiView {
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = AiView {
            focus: cx.focus_handle(),
            dir,
            data: None,
            rows: Arc::default(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
            loading: false,
            _task: None,
        };
        view.reload(cx);
        view
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads everything again (`Cmd+R`, after a link was made, `Cmd+K I` while shown).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let dir = self.dir.clone();
        let job = IoRuntime::spawn_blocking(move || {
            let home = inspector::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
            inspector::inspect(&dir, &home)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(data) => this.set_data(data, cx),
                    Err(e) => tracing::warn!(error = %e, "AI config inspection failed"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_data(&mut self, data: Inspection, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        if !data.drift.is_empty() {
            rows.push(Row::Header(None, data.drift.len()));
            rows.extend((0..data.drift.len()).map(Row::Drift));
        }
        for kind in Kind::ALL {
            let ix: Vec<usize> = (0..data.items.len()).filter(|&i| data.items[i].kind == kind).collect();
            if !ix.is_empty() {
                rows.push(Row::Header(Some(kind), ix.len()));
                rows.extend(ix.into_iter().map(Row::Item));
            }
        }
        let keep = self.target();
        self.data = Some(Arc::new(data));
        self.rows = Arc::new(rows);
        // Stay on the same thing if it's still listed, else the first row that can be shown.
        self.cursor = (0..self.rows.len())
            .find(|&i| keep.is_some() && self.target_at(i) == keep)
            .or_else(|| (0..self.rows.len()).find(|&i| self.target_at(i).is_some()))
            .unwrap_or(0);
        self.emit(false, cx);
    }

    fn target_at(&self, ix: usize) -> Option<AiTarget> {
        let data = self.data.as_ref()?;
        match *self.rows.get(ix)? {
            Row::Header(..) => None,
            Row::Drift(i) => {
                let d = &data.drift[i];
                Some(AiTarget::Drift { canonical: d.canonical.clone(), other: d.other.clone() })
            }
            Row::Item(i) => Some(AiTarget::File(data.items[i].path.clone())),
        }
    }

    fn target(&self) -> Option<AiTarget> {
        self.target_at(self.cursor)
    }

    fn emit(&self, open: bool, cx: &mut Context<Self>) {
        if let Some(target) = self.target() {
            cx.emit(AiEvent::Show { target, open });
        }
    }

    fn move_to(&mut self, to: usize, down: bool, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let to = to.min(n - 1);
        // Headers are skipped, in the direction of travel (or back, at the ends).
        let valid = |i: &usize| self.target_at(*i).is_some();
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

    fn up(&mut self, _: &AiUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(1), false, cx);
    }

    fn down(&mut self, _: &AiDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 1, true, cx);
    }

    fn home(&mut self, _: &AiHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, cx);
    }

    fn end(&mut self, _: &AiEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(usize::MAX, false, cx);
    }

    fn page_up(&mut self, _: &AiPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(20), false, cx);
    }

    fn page_down(&mut self, _: &AiPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 20, true, cx);
    }

    fn open(&mut self, _: &AiOpen, _: &mut Window, cx: &mut Context<Self>) {
        self.emit(true, cx);
    }

    fn reveal(&mut self, _: &AiReveal, _: &mut Window, cx: &mut Context<Self>) {
        let path = match self.target() {
            Some(AiTarget::File(p)) => p,
            Some(AiTarget::Drift { other, .. }) => other,
            None => return,
        };
        cx.emit(AiEvent::Reveal(path));
    }

    fn refresh(&mut self, _: &AiRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    fn link(&mut self, _: &AiLinkCanonical, _: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = &self.data else { return };
        let Some(Row::Drift(i)) = self.rows.get(self.cursor).copied() else { return };
        let d = &data.drift[i];
        if d.state != DriftState::Linked {
            cx.emit(AiEvent::Link { canonical: d.canonical.clone(), other: d.other.clone() });
        }
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.target_at(ix).is_some() {
            self.cursor = ix;
            self.emit(true, cx);
            cx.notify();
        }
    }

    /// A path for display: relative to the folder, or `~/…` for global files.
    fn short(&self, p: &Path) -> String {
        if let Ok(rel) = p.strip_prefix(&self.dir) {
            return rel.display().to_string();
        }
        if let Some(home) = inspector::home_dir()
            && let Ok(rel) = p.strip_prefix(&home)
        {
            return format!("~/{}", rel.display());
        }
        p.display().to_string()
    }

    fn hints(&self) -> &'static str {
        match self.rows.get(self.cursor) {
            Some(Row::Drift(_)) => "↩ diff · ⇧↩ show in folder · L link to canonical · ⌘R refresh",
            _ => "↩ open · ⇧↩ show in folder · ⌘R refresh",
        }
    }
}

impl Render for AiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.contains_focused(window, cx);
        let folder = self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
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
            .child(div().font_weight(gpui::FontWeight::MEDIUM).child("AI Config"))
            .child(div().text_color(theme.text_secondary).child(folder))
            .child(div().flex_1())
            .when(self.loading, |d| d.child(div().text_size(px(11.)).text_color(theme.text_tertiary).child("Reading…")))
            .child(
                div()
                    .id("ai-close")
                    .px_1()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.hover_bg).text_color(theme.text))
                    .child("✕")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Back), cx)),
            );

        let body = match &self.data {
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.text_tertiary)
                .child("Reading AI tool settings…")
                .into_any_element(),
            Some(data) if self.rows.is_empty() => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(px(12.))
                .text_color(theme.text_tertiary)
                .child(format!("No AI tool settings found here or in your home folder ({}).", data.dir.display()))
                .into_any_element(),
            Some(data) => {
                let (rows, data) = (self.rows.clone(), data.clone());
                let cursor = self.cursor;
                let labels: Vec<(String, String, String)> = rows
                    .iter()
                    .map(|r| match *r {
                        Row::Header(kind, n) => {
                            let label = kind.map_or("Rule file drift", |k| k.label());
                            (label.to_uppercase(), n.to_string(), String::new())
                        }
                        Row::Drift(i) => {
                            let d = &data.drift[i];
                            let state = match d.state {
                                DriftState::Linked => "linked".to_string(),
                                DriftState::Imports => "imports it".to_string(),
                                DriftState::Same => "same text".to_string(),
                                DriftState::Differs { added, removed } => format!("differs: +{added} −{removed} lines"),
                            };
                            (self.short(&d.other), format!("vs {}", self.short(&d.canonical)), state)
                        }
                        Row::Item(i) => {
                            let it = &data.items[i];
                            let scope = match it.scope {
                                Scope::Project => it.tool.label().to_string(),
                                Scope::Global => format!("{} · global", it.tool.label()),
                            };
                            (it.name.clone(), it.detail.clone(), scope)
                        }
                    })
                    .collect();
                let drifted: Vec<bool> = rows
                    .iter()
                    .map(|r| matches!(r, Row::Drift(i) if matches!(data.drift[*i].state, DriftState::Differs { .. })))
                    .collect();
                let view = cx.entity().downgrade();
                uniform_list("ai-config", rows.len(), move |range, _, _| {
                    range
                        .filter_map(|ix| {
                            let (a, b, c) = labels.get(ix)?.clone();
                            if let Row::Header(..) = rows[ix] {
                                return Some(
                                    div()
                                        .w_full()
                                        .h(px(24.))
                                        .px_3()
                                        .flex()
                                        .items_end()
                                        .pb(px(3.))
                                        .gap_2()
                                        .text_size(px(11.))
                                        .text_color(theme.text_tertiary)
                                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(a))
                                        .child(b)
                                        .into_any_element(),
                                );
                            }
                            let solid = ix == cursor && focused;
                            let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                            let state_color = if solid {
                                theme.on_accent
                            } else if drifted[ix] {
                                theme.warning_text
                            } else {
                                theme.text_secondary
                            };
                            let view = view.clone();
                            Some(
                                div()
                                    .id(("ai-row", ix))
                                    .w_full()
                                    .h(px(24.))
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(12.))
                                    .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                    .when(!solid && ix == cursor, |d| d.bg(theme.hover_bg))
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |v, cx| {
                                            window.focus(&v.focus);
                                            v.click(ix, cx);
                                        });
                                    })
                                    .child(div().flex_shrink_0().max_w(px(260.)).overflow_hidden().ellipsis().child(a))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .ellipsis()
                                            .text_size(px(11.))
                                            .text_color(secondary)
                                            .child(b),
                                    )
                                    .child(div().flex_shrink_0().text_size(px(11.)).text_color(state_color).child(c))
                                    .into_any_element(),
                            )
                        })
                        .collect()
                })
                .track_scroll(self.scroll.clone())
                .flex_1()
                .into_any_element()
            }
        };
        let problems = self.data.as_ref().map(|d| d.problems.clone()).unwrap_or_default();
        div()
            .key_context("AiView")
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
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::reveal))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::link))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .child(header)
            .child(body)
            .children((!problems.is_empty()).then(|| {
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(theme.warning_text)
                    .overflow_hidden()
                    .ellipsis()
                    .child(SharedString::from(format!("Couldn't read: {}", problems.join("; "))))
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
                    .child(format!("esc close · read-only · secrets are hidden · {}", self.hints())),
            )
    }
}
