//! The Scripts view (SPEC §2.11, M13) in a pane tab, over its folder (`scripts://`, `Cmd+K P`,
//! or a click on the project badge): the tasks the project defines — `package.json` scripts,
//! cargo aliases, `Makefile` targets, `justfile` recipes, `Taskfile` tasks, `mise` tasks —
//! grouped by where they come from.
//!
//! The row under the cursor shows its definition in a Detail tab over the other pane. A task
//! runs only when the user picks it: `Enter` in the drawer's command runner, `Cmd+Enter` in a
//! terminal tab (for interactive ones). Listing reads files only (`dusk_projects`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dusk_core::IoRuntime;
use dusk_projects::{Project, Source, Task};
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::theme::Ellipsis;
use crate::theme::Theme;

pub enum ScriptsEvent {
    /// The definition of the task under the cursor (`open`: even if the Detail tab was closed).
    Show { file: PathBuf, line: u64, open: bool },
    /// Run a task the user picked, in the drawer (or a terminal tab).
    Run { task: Task, root: PathBuf, terminal: bool },
    /// `Shift+Enter`: the task's file in its folder, in this pane.
    Reveal(PathBuf),
}

#[derive(Clone, Copy)]
enum Row {
    Header(Source, usize),
    Task(usize),
}

struct Loaded {
    project: Option<Project>,
    tasks: Vec<Task>,
}

pub struct ScriptsView {
    focus: FocusHandle,
    dir: PathBuf,
    data: Option<Arc<Loaded>>,
    rows: Arc<Vec<Row>>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    loading: bool,
    _task: Option<gpui::Task<()>>,
}

impl EventEmitter<ScriptsEvent> for ScriptsView {}

impl Focusable for ScriptsView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ScriptsView {
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = ScriptsView {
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

    /// Reads the project's task files again (`Cmd+R`, `Cmd+K P` while shown).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let dir = self.dir.clone();
        let job = IoRuntime::spawn_blocking(move || {
            let home = dusk_projects::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
            let project = dusk_projects::detect(&dir, &home);
            let tasks = project.as_ref().map(|p| dusk_projects::list_tasks(p, &home)).unwrap_or_default();
            Loaded { project, tasks }
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(data) => this.set_data(data, cx),
                    Err(e) => tracing::warn!(error = %e, "reading project tasks failed"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_data(&mut self, data: Loaded, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        let mut sources: Vec<Source> = Vec::new();
        for t in &data.tasks {
            if !sources.contains(&t.source) {
                sources.push(t.source);
            }
        }
        for source in sources {
            let ix: Vec<usize> = (0..data.tasks.len()).filter(|&i| data.tasks[i].source == source).collect();
            rows.push(Row::Header(source, ix.len()));
            rows.extend(ix.into_iter().map(Row::Task));
        }
        let keep = self.task().map(|t| (t.source, t.name.clone()));
        self.data = Some(Arc::new(data));
        self.rows = Arc::new(rows);
        self.cursor = (0..self.rows.len())
            .find(|&i| keep.is_some() && self.task_at(i).map(|t| (t.source, t.name.clone())) == keep)
            .or_else(|| (0..self.rows.len()).find(|&i| self.task_at(i).is_some()))
            .unwrap_or(0);
        self.emit(false, cx);
    }

    fn task_at(&self, ix: usize) -> Option<&Task> {
        let data = self.data.as_ref()?;
        match *self.rows.get(ix)? {
            Row::Header(..) => None,
            Row::Task(i) => data.tasks.get(i),
        }
    }

    fn task(&self) -> Option<&Task> {
        self.task_at(self.cursor)
    }

    fn root(&self) -> Option<PathBuf> {
        self.data.as_ref()?.project.as_ref().map(|p| p.root.clone())
    }

    fn emit(&self, open: bool, cx: &mut Context<Self>) {
        if let Some(t) = self.task() {
            cx.emit(ScriptsEvent::Show { file: t.file.clone(), line: t.line, open });
        }
    }

    fn move_to(&mut self, to: usize, down: bool, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let to = to.min(n - 1);
        let valid = |i: &usize| self.task_at(*i).is_some();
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

    fn up(&mut self, _: &ScriptsUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(1), false, cx);
    }

    fn down(&mut self, _: &ScriptsDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 1, true, cx);
    }

    fn home(&mut self, _: &ScriptsHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, cx);
    }

    fn end(&mut self, _: &ScriptsEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(usize::MAX, false, cx);
    }

    fn page_up(&mut self, _: &ScriptsPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor.saturating_sub(20), false, cx);
    }

    fn page_down(&mut self, _: &ScriptsPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor + 20, true, cx);
    }

    fn run(&mut self, terminal: bool, cx: &mut Context<Self>) {
        let (Some(task), Some(root)) = (self.task().cloned(), self.root()) else { return };
        cx.emit(ScriptsEvent::Run { task, root, terminal });
    }

    fn run_here(&mut self, _: &ScriptsRun, _: &mut Window, cx: &mut Context<Self>) {
        self.run(false, cx);
    }

    fn run_in_terminal(&mut self, _: &ScriptsRunInTerminal, _: &mut Window, cx: &mut Context<Self>) {
        self.run(true, cx);
    }

    fn show(&mut self, _: &ScriptsShow, _: &mut Window, cx: &mut Context<Self>) {
        self.emit(true, cx);
    }

    fn reveal(&mut self, _: &ScriptsReveal, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.task() {
            cx.emit(ScriptsEvent::Reveal(t.file.clone()));
        }
    }

    fn refresh(&mut self, _: &ScriptsRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    fn click(&mut self, ix: usize, count: usize, cx: &mut Context<Self>) {
        if self.task_at(ix).is_none() {
            return;
        }
        self.cursor = ix;
        // A double click runs it: the user picked it.
        if count >= 2 {
            self.run(false, cx);
        } else {
            self.emit(true, cx);
        }
        cx.notify();
    }
}

impl Render for ScriptsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.contains_focused(window, cx);
        let project = self.data.as_ref().and_then(|d| d.project.as_ref());
        let title = project.map(|p| p.name()).unwrap_or_else(|| {
            self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
        });
        let badge = project.map(|p| p.badge()).unwrap_or_default();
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
            .child(div().font_weight(gpui::FontWeight::MEDIUM).child("Scripts"))
            .child(div().text_color(theme.text_secondary).child(title))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .child(badge),
            )
            .child(div().flex_1())
            .when(self.loading, |d| d.child(div().text_size(px(11.)).text_color(theme.text_tertiary).child("Reading…")))
            .child(
                div()
                    .id("scripts-close")
                    .px_1()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.hover_bg).text_color(theme.text))
                    .child("✕")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Back), cx)),
            );

        let message = |text: String| {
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
        };
        let body = match &self.data {
            None => message("Reading the project's tasks…".into()),
            Some(data) if data.project.is_none() => message(format!(
                "No project here: no package.json, Cargo.toml, Makefile, justfile, Taskfile or mise.toml in {} or above it.",
                self.dir.display()
            )),
            Some(_) if self.rows.is_empty() => message("This project defines no tasks.".into()),
            Some(data) => {
                let (rows, data) = (self.rows.clone(), data.clone());
                let cursor = self.cursor;
                let view = cx.entity().downgrade();
                uniform_list("scripts", rows.len(), move |range, _, _| {
                    range
                        .map(|ix| {
                            let task = match rows[ix] {
                                Row::Header(source, n) => {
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
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(source.label().to_uppercase()),
                                        )
                                        .child(n.to_string())
                                        .into_any_element();
                                }
                                Row::Task(i) => &data.tasks[i],
                            };
                            let solid = ix == cursor && focused;
                            let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                            let tertiary = if solid { theme.on_accent } else { theme.text_tertiary };
                            let body: SharedString = task.body.lines().next().unwrap_or_default().to_string().into();
                            let command: SharedString = dusk_projects::command_line(&task.argv).into();
                            let view = view.clone();
                            div()
                                .id(("script-row", ix))
                                .w_full()
                                .h(px(24.))
                                .px_3()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.))
                                .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                                .when(!solid && ix == cursor, |d| d.bg(theme.hover_bg))
                                .on_click(move |e, window, cx| {
                                    let count = e.click_count();
                                    let _ = view.update(cx, |v, cx| {
                                        window.focus(&v.focus);
                                        v.click(ix, count, cx);
                                    });
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(220.))
                                        .overflow_hidden()
                                        .ellipsis()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(task.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .ellipsis()
                                        .text_size(px(11.))
                                        .text_color(secondary)
                                        .child(body),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(200.))
                                        .overflow_hidden()
                                        .ellipsis()
                                        .text_size(px(11.))
                                        .text_color(tertiary)
                                        .child(command),
                                )
                                .into_any_element()
                        })
                        .collect()
                })
                .track_scroll(self.scroll.clone())
                .flex_1()
                .into_any_element()
            }
        };
        let hint = match self.task() {
            Some(t) => format!(
                "↩ run {} · ⌘↩ in a terminal · ⇧↩ show in folder · ⌘R refresh · esc close",
                dusk_projects::command_line(&t.argv)
            ),
            None => "⌘R refresh · esc close".into(),
        };
        div()
            .key_context("ScriptsView")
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
            .on_action(cx.listener(Self::run_here))
            .on_action(cx.listener(Self::run_in_terminal))
            .on_action(cx.listener(Self::show))
            .on_action(cx.listener(Self::reveal))
            .on_action(cx.listener(Self::refresh))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .child(header)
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
                    .child(hint),
            )
    }
}
