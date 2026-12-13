//! Command Runner (SPEC §2.6, M9): custom commands stream their output into a tab of the
//! bottom drawer (`Ctrl+\``), one tab per run. Stdin is closed; a partial line left waiting is
//! shown as a possible prompt, with the terminal offered instead. `Cmd+.` stops the run shown.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dusk_core::custom_commands::{Finished, RunEvent, Running};
use gpui::{
    AnyElement, ClickEvent, Context, ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::ops::button;
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};
use crate::workspace::Workspace;

/// Lines kept per run; older ones are dropped (and counted).
const MAX_LINES: usize = 20_000;
/// Runs kept in the drawer; the oldest finished one goes first.
const MAX_RUNS: usize = 8;
const LINE_HEIGHT: f32 = 16.;

enum RunState {
    Starting,
    Running,
    Done(Finished, Duration),
    Failed(String),
}

pub(crate) struct Run {
    id: u64,
    name: SharedString,
    argv: Vec<OsString>,
    cwd: PathBuf,
    lines: Arc<Vec<(SharedString, bool)>>,
    dropped: usize,
    /// A partial line the command left waiting on, while it still runs.
    prompt: Option<SharedString>,
    state: RunState,
    running: Option<Running>,
    started: Instant,
    stopped: bool,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
}

impl Run {
    fn is_running(&self) -> bool {
        matches!(self.state, RunState::Starting | RunState::Running)
    }
}

#[derive(Default)]
pub(crate) struct Runner {
    runs: Vec<Run>,
    next_id: u64,
    /// The drawer tab shown: a run, or `None` for Tasks.
    pub(crate) shown: Option<u64>,
}

impl Workspace {
    /// Starts `argv` in `cwd` as a new run and shows it in the drawer.
    pub(crate) fn start_run(&mut self, name: String, argv: Vec<OsString>, cwd: PathBuf, cx: &mut Context<Self>) {
        let job = dusk_core::IoRuntime::spawn(dusk_core::custom_commands::start(argv.clone(), cwd.clone()));
        let job = async move { job.await.map_err(|e| e.to_string()).and_then(|r| r) };
        self.start_run_with(name, argv, cwd, job, cx);
    }

    /// A run whose output comes from `job` (a command, or Compose from `dusk_docker`).
    pub(crate) fn start_run_with(
        &mut self,
        name: String,
        argv: Vec<OsString>,
        cwd: PathBuf,
        job: impl std::future::Future<
            Output = Result<(dusk_core::custom_commands::Running, tokio::sync::mpsc::Receiver<RunEvent>), String>,
        > + 'static,
        cx: &mut Context<Self>,
    ) {
        let runner = &mut self.runner;
        runner.next_id += 1;
        let id = runner.next_id;
        if runner.runs.len() >= MAX_RUNS
            && let Some(old) = runner.runs.iter().position(|r| !r.is_running())
        {
            runner.runs.remove(old);
        }
        runner.runs.push(Run {
            id,
            name: name.into(),
            argv: argv.clone(),
            cwd: cwd.clone(),
            lines: Arc::new(Vec::new()),
            dropped: 0,
            prompt: None,
            state: RunState::Starting,
            running: None,
            started: Instant::now(),
            stopped: false,
            scroll: UniformListScrollHandle::new(),
            _task: None,
        });
        runner.shown = Some(id);
        self.term.shown = None;
        self.ops.drawer_open = true;
        let task = cx.spawn(async move |this, cx| {
            let started = match job.await {
                Ok(s) => s,
                Err(e) => {
                    let _ = this.update(cx, |ws, cx| ws.run_failed(id, e, cx));
                    return;
                }
            };
            let (running, mut rx) = started;
            let _ = this.update(cx, |ws, cx| {
                if let Some(r) = ws.runner.runs.iter_mut().find(|r| r.id == id) {
                    r.state = RunState::Running;
                    if r.stopped {
                        running.stop(); // Stop was pressed before the process existed
                    }
                    r.running = Some(running);
                }
                cx.notify();
            });
            while let Some(first) = rx.recv().await {
                // Gather what else arrived, so fast output redraws ~20 times a second at most.
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = this.update(cx, |ws, cx| {
                    ws.apply_run_events(id, batch);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        if let Some(r) = self.runner.runs.iter_mut().find(|r| r.id == id) {
            r._task = Some(task);
        }
        // The elapsed time in the header moves while the command runs quietly.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let running = this.update(cx, |ws, cx| {
                    let running = ws.runner.runs.iter().any(|r| r.id == id && r.is_running());
                    if running && ws.ops.drawer_open && ws.term.shown.is_none() && ws.runner.shown == Some(id) {
                        cx.notify();
                    }
                    running
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn run_failed(&mut self, id: u64, e: String, cx: &mut Context<Self>) {
        if let Some(r) = self.runner.runs.iter_mut().find(|r| r.id == id) {
            r.state = RunState::Failed(e);
        }
        cx.notify();
    }

    fn apply_run_events(&mut self, id: u64, events: Vec<RunEvent>) {
        let Some(r) = self.runner.runs.iter_mut().find(|r| r.id == id) else { return };
        let at_end = {
            let state = r.scroll.0.borrow();
            let offset = state.base_handle.offset();
            let max = state.base_handle.max_offset();
            -offset.y >= max.height - px(LINE_HEIGHT * 2.)
        };
        let mut finished = None;
        let lines = Arc::make_mut(&mut r.lines);
        for e in events {
            match e {
                RunEvent::Line { text, stderr } => {
                    r.prompt = None;
                    lines.push((text.into(), stderr));
                }
                RunEvent::Prompt { text, .. } => r.prompt = Some(text.trim_end().to_string().into()),
                RunEvent::Exited(f) => finished = Some(f),
            }
        }
        if lines.len() > MAX_LINES {
            let extra = lines.len() - MAX_LINES;
            lines.drain(..extra);
            r.dropped += extra;
        }
        if let Some(f) = finished {
            // The name only: the command line can hold paths the user selected.
            tracing::info!(command = %r.name, code = ?f.code, "custom command finished");
            r.state = RunState::Done(f, r.started.elapsed());
            r.running = None;
            r.prompt = None;
        }
        // Follow the output while the view is at its end (the user may have scrolled up).
        if at_end && !r.lines.is_empty() {
            r.scroll.scroll_to_item(r.lines.len() - 1, ScrollStrategy::Bottom);
        }
    }

    /// `Cmd+.`: stops the run shown in the drawer (or the newest one still running).
    pub(crate) fn stop_run(&mut self, _: &StopRun, _: &mut Window, cx: &mut Context<Self>) {
        let runner = &mut self.runner;
        let shown = runner.shown.and_then(|id| runner.runs.iter().position(|r| r.id == id && r.is_running()));
        let ix = shown.or_else(|| runner.runs.iter().rposition(|r| r.is_running()));
        let Some(ix) = ix else { return };
        let r = &mut runner.runs[ix];
        r.stopped = true;
        if let Some(running) = &r.running {
            running.stop();
        }
        cx.notify();
    }

    fn rerun(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(r) = self.runner.runs.iter().find(|r| r.id == id) else { return };
        let (name, argv, cwd) = (r.name.to_string(), r.argv.clone(), r.cwd.clone());
        self.close_run(id, cx);
        self.start_run(name, argv, cwd, cx);
    }

    fn close_run(&mut self, id: u64, cx: &mut Context<Self>) {
        let runner = &mut self.runner;
        let Some(ix) = runner.runs.iter().position(|r| r.id == id) else { return };
        let r = runner.runs.remove(ix);
        if let Some(running) = r.running {
            running.stop();
        }
        if runner.shown == Some(id) {
            runner.shown = runner.runs.get(ix.min(runner.runs.len().saturating_sub(1))).map(|r| r.id);
        }
        cx.notify();
    }

    /// A command run (not Tasks) is the drawer's shown tab, unless a terminal is.
    pub(crate) fn runner_tab_shown(&self) -> bool {
        self.runner.shown.is_some()
    }

    /// The drawer's tab strip: Tasks, one tab per run, then the terminals and "+".
    pub(crate) fn render_drawer_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let no_term = self.term.shown.is_none();
        let tab = |id: SharedString, label: SharedString, active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(22.))
                .rounded(px(4.))
                .text_size(px(11.))
                .when(active, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
                .when(!active, |d| d.text_color(theme.text_secondary).hover(|s| s.bg(theme.hover_bg)))
                .child(label)
        };
        let mut tabs: Vec<AnyElement> = vec![
            tab("drawer-tab-tasks".into(), "Tasks".into(), no_term && self.runner.shown.is_none())
                .on_click(cx.listener(|ws, _: &ClickEvent, _, cx| {
                    ws.runner.shown = None;
                    ws.term.shown = None;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        for r in &self.runner.runs {
            let id = r.id;
            let (mark, color) = match &r.state {
                RunState::Starting | RunState::Running => ("●", theme.accent),
                RunState::Done(f, _) if f.code == Some(0) => ("✓", theme.success),
                RunState::Done(..) | RunState::Failed(_) => ("✕", theme.danger),
            };
            tabs.push(
                tab(format!("drawer-tab-{id}").into(), r.name.clone(), no_term && self.runner.shown == Some(id))
                    .child(div().text_color(color).child(mark))
                    .child(
                        div()
                            .id(SharedString::from(format!("drawer-close-{id}")))
                            .px_0p5()
                            .text_color(theme.text_tertiary)
                            .hover(|s| s.text_color(theme.text))
                            .child("×")
                            .on_click(cx.listener(move |ws, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                ws.close_run(id, cx);
                            })),
                    )
                    .on_click(cx.listener(move |ws, _: &ClickEvent, _, cx| {
                        ws.runner.shown = Some(id);
                        ws.term.shown = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(theme.separator)
                .children(tabs)
                .children(self.render_terminal_tabs(theme, cx))
                .into_any_element(),
        )
    }

    /// The run shown in the drawer, if a run tab is selected.
    pub(crate) fn render_run(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.term.shown.is_some() {
            return None;
        }
        let id = self.runner.shown?;
        let r = self.runner.runs.iter().find(|r| r.id == id)?;
        let status: SharedString = match &r.state {
            RunState::Starting => "Starting…".into(),
            RunState::Running if r.stopped => "Stopping…".into(),
            RunState::Running => format!("Running · {}", seconds(r.started.elapsed())).into(),
            RunState::Done(f, took) => match f.code {
                Some(0) => format!("Finished in {}", seconds(*took)).into(),
                Some(c) => format!("Exit code {c} after {}", seconds(*took)).into(),
                None if r.stopped => format!("Stopped after {}", seconds(*took)).into(),
                None => format!("Ended by a signal after {}", seconds(*took)).into(),
            },
            RunState::Failed(e) => e.clone().into(),
        };
        let running = r.is_running();
        let cwd = r.cwd.clone();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(r.name.clone()))
            .child(div().flex_1().min_w_0().ellipsis().text_color(theme.text_tertiary).child(SharedString::from(
                crate::jump::pretty(&dusk_vfs::VfsUri::local(r.cwd.as_path()), &crate::jump::home()),
            )))
            .child(div().text_color(theme.text_secondary).child(status))
            .when(running, |d| {
                d.child(
                    button("run-stop", "Stop ⌘.", theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.stop_run(&StopRun, w, cx))),
                )
            })
            .when(!running, |d| {
                d.child(
                    button("run-again", "Run Again", theme)
                        .on_click(cx.listener(move |ws, _: &ClickEvent, _, cx| ws.rerun(id, cx))),
                )
            });
        let prompt = r.prompt.clone().filter(|_| running).map(|p| {
            let dir = cwd.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .mx_2()
                .mb_1()
                .px_2()
                .py_1()
                .rounded(px(4.))
                .bg(theme.marked_bg)
                .text_color(theme.warning_text)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .child(SharedString::from(format!(
                            "Waiting for input? “{p}” — commands here can't be typed into. Stop it and run it in a terminal instead."
                        ))),
                )
                .child(button("run-terminal", "Open Terminal Here", theme).on_click(cx.listener(
                    move |ws, _: &ClickEvent, w, cx| ws.open_terminal_tab(dir.clone(), None, None, w, cx),
                )))
        });
        let lines = r.lines.clone();
        let dropped = r.dropped;
        let count = lines.len() + usize::from(dropped > 0);
        let t = *theme;
        let body = if count == 0 {
            div()
                .px_2()
                .text_color(theme.text_tertiary)
                .child(if running { "No output yet." } else { "No output." })
                .into_any_element()
        } else {
            uniform_list("run-lines", count, move |range, _, _| {
                range
                    .map(|ix| {
                        let row = div().w_full().h(px(LINE_HEIGHT)).px_2().whitespace_nowrap();
                        if dropped > 0 && ix == 0 {
                            return row
                                .text_color(t.text_tertiary)
                                .child(format!("… {dropped} earlier lines not kept"))
                                .into_any_element();
                        }
                        let (text, stderr) = &lines[ix - usize::from(dropped > 0)];
                        row.when(*stderr, |d| d.text_color(t.warning_text)).child(text.clone()).into_any_element()
                    })
                    .collect()
            })
            .track_scroll(r.scroll.clone())
            .flex_1()
            .w_full()
            .font_family(MONO_FONT)
            .text_size(px(11.5))
            .line_height(px(LINE_HEIGHT))
            .into_any_element()
        };
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(header)
                .children(prompt)
                .child(div().flex_1().min_h_0().flex().flex_col().child(body))
                .into_any_element(),
        )
    }
}

fn seconds(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10. {
        format!("{s:.1} s")
    } else if s < 120. {
        format!("{s:.0} s")
    } else {
        format!("{}:{:02} min", d.as_secs() / 60, d.as_secs() % 60)
    }
}
