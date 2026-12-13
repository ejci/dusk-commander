//! The Docker view's Detail tab (SPEC §2.5): sub-tabs for the focused container, stack, image
//! or volume — logs (streamed), stats graphs and processes, inspect, image layers and the
//! stack's compose file. `.` / `,` in the Docker view cycle the sub-tabs; `f` toggles
//! following new log lines.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use dusk_core::IoRuntime;
use dusk_docker::live::{self, Layer, LogLine, Section, Top};
use dusk_vfs::CancellationToken;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, Hsla, ScrollStrategy, SharedString, Task, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};

use crate::actions::DockerFilterDone;
use crate::docker::{DockerContext, DockerItem, ago, rate, sparkline};
use crate::format;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

const MAX_LINES: usize = 20_000;

/// A log line with the index of the container it came from (stacks interleave several).
#[derive(Clone)]
struct Line {
    source: usize,
    stderr: bool,
    time: Option<SharedString>,
    text: SharedString,
}

enum Loaded<T> {
    No,
    Loading,
    Ready(T),
    Failed(String),
}

type ShownLinesCache = (u64, String, Arc<Vec<Line>>);

pub struct DockerDetail {
    focus: FocusHandle,
    ctx: DockerContext,
    vfs: Arc<dusk_vfs::Vfs>,
    item: Option<DockerItem>,
    tab: &'static str,
    lines: VecDeque<Line>,
    lines_gen: u64,
    shown_cache: std::cell::RefCell<Option<ShownLinesCache>>,
    sources: Vec<String>,
    follow: bool,
    /// The logs' text filter (case-insensitive) and whether times show.
    filter: Entity<TextInput>,
    show_times: bool,
    /// Where `Esc` / `↩` in the filter return to (the Docker view).
    return_focus: Option<FocusHandle>,
    _filter_sub: Option<gpui::Subscription>,
    logs_scroll: UniformListScrollHandle,
    logs_cancel: CancellationToken,
    _logs: Option<Task<()>>,
    top: Loaded<Top>,
    _top: Option<Task<()>>,
    inspect: Loaded<Vec<Section>>,
    layers: Loaded<Vec<Layer>>,
    compose: Loaded<String>,
    _tick: Option<Task<()>>,
}

impl Focusable for DockerDetail {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for DockerDetail {
    fn drop(&mut self) {
        self.logs_cancel.cancel();
    }
}

pub(crate) use dusk_core::ansi::strip_ansi;

impl DockerDetail {
    pub fn new(ctx: DockerContext, vfs: Arc<dusk_vfs::Vfs>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder("Filter").bare());
        let sub = cx.subscribe(&filter, |this: &mut Self, _, _: &InputEvent, cx| {
            let n = this.shown_lines(cx).len();
            if this.follow && n > 0 {
                this.logs_scroll.scroll_to_item(n - 1, ScrollStrategy::Bottom);
            }
            cx.notify();
        });
        let mut this = Self {
            focus: cx.focus_handle(),
            ctx,
            vfs,
            item: None,
            tab: "Logs",
            lines: VecDeque::new(),
            lines_gen: 0,
            shown_cache: std::cell::RefCell::new(None),
            sources: Vec::new(),
            follow: true,
            filter,
            show_times: true,
            return_focus: None,
            _filter_sub: Some(sub),
            logs_scroll: UniformListScrollHandle::new(),
            logs_cancel: CancellationToken::new(),
            _logs: None,
            top: Loaded::No,
            _top: None,
            inspect: Loaded::No,
            layers: Loaded::No,
            compose: Loaded::No,
            _tick: None,
        };
        // Stats graphs redraw once a second.
        this._tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.tab == "Stats" {
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        this
    }

    fn tabs(&self) -> &'static [&'static str] {
        match &self.item {
            Some(DockerItem::Container { .. }) => &["Logs", "Stats", "Inspect"],
            Some(DockerItem::Stack { .. }) => &["Logs", "Services", "Stats", "Compose file"],
            Some(DockerItem::Image { .. }) => &["Layers", "Inspect", "Used by"],
            Some(DockerItem::Volume(_)) => &["Inspect"],
            None => &[],
        }
    }

    pub fn show(&mut self, item: DockerItem, tab: Option<&'static str>, cx: &mut Context<Self>) {
        let changed = !self.item.as_ref().is_some_and(|i| i.same_target(&item));
        self.item = Some(item);
        let tabs = self.tabs();
        let wanted = tab.or(Some(self.tab)).filter(|t| tabs.contains(t));
        self.tab = wanted.unwrap_or(tabs.first().copied().unwrap_or("Inspect"));
        if changed {
            self.logs_cancel.cancel();
            self._logs = None;
            self._top = None;
            self.lines.clear();
            self.lines_gen = self.lines_gen.wrapping_add(1);
            self.sources.clear();
            self.top = Loaded::No;
            self.inspect = Loaded::No;
            self.layers = Loaded::No;
            self.compose = Loaded::No;
        }
        self.load_tab(cx);
        cx.notify();
    }

    pub fn cycle(&mut self, forward: bool, cx: &mut Context<Self>) {
        let tabs = self.tabs();
        if tabs.is_empty() {
            return;
        }
        let pos = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let next = if forward { (pos + 1) % tabs.len() } else { (pos + tabs.len() - 1) % tabs.len() };
        self.tab = tabs[next];
        self.load_tab(cx);
        cx.notify();
    }

    /// `/` in the Docker view: type in the logs filter; `Esc` / `↩` go back to `from`.
    pub fn focus_filter(&mut self, from: FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs().contains(&"Logs") {
            return;
        }
        if self.tab != "Logs" {
            self.tab = "Logs";
            self.load_tab(cx);
        }
        self.return_focus = Some(from);
        window.focus(&self.filter.focus_handle(cx));
        cx.notify();
    }

    fn filter_done(&mut self, _: &DockerFilterDone, window: &mut Window, _: &mut Context<Self>) {
        if let Some(f) = self.return_focus.take() {
            window.focus(&f);
        }
    }

    pub fn toggle_times(&mut self, cx: &mut Context<Self>) {
        self.show_times = !self.show_times;
        cx.notify();
    }

    /// The lines the filter lets through (all of them without one).
    fn shown_lines(&self, cx: &App) -> Arc<Vec<Line>> {
        let needle = self.filter.read(cx).text().trim().to_lowercase();
        if let Some((cached_gen, cached_needle, cached)) = self.shown_cache.borrow().as_ref()
            && *cached_gen == self.lines_gen
            && *cached_needle == needle
        {
            return Arc::clone(cached);
        }
        let result = Arc::new(if needle.is_empty() {
            self.lines.iter().cloned().collect()
        } else {
            self.lines.iter().filter(|l| line_matches(l, &needle)).cloned().collect()
        });
        *self.shown_cache.borrow_mut() = Some((self.lines_gen, needle, Arc::clone(&result)));
        result
    }

    pub fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        if self.follow && !self.lines.is_empty() {
            self.logs_scroll.scroll_to_item(self.lines.len() - 1, ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    fn load_tab(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.item.clone() else { return };
        match (self.tab, &item) {
            ("Logs", _) if self._logs.is_none() => self.start_logs(&item, cx),
            ("Stats", DockerItem::Container { id, state, .. }) if self._top.is_none() && state.is_running() => {
                self.start_top(id.clone(), cx)
            }
            ("Inspect", _) if matches!(self.inspect, Loaded::No) => self.load_inspect(&item, cx),
            ("Layers", DockerItem::Image { .. }) if matches!(self.layers, Loaded::No) => self.load_inspect(&item, cx),
            ("Compose file", DockerItem::Stack { config_file, .. }) if matches!(self.compose, Loaded::No) => {
                self.load_compose(config_file.clone(), cx)
            }
            _ => {}
        }
    }

    fn start_logs(&mut self, item: &DockerItem, cx: &mut Context<Self>) {
        let sources: Vec<(String, String)> = match item {
            DockerItem::Container { id, name, .. } => vec![(id.clone(), name.clone())],
            DockerItem::Stack { containers, .. } => containers.clone(),
            _ => return,
        };
        self.sources = sources.iter().map(|(_, n)| n.clone()).collect();
        self.logs_cancel = CancellationToken::new();
        let cancel = self.logs_cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(usize, LogLine)>(4096);
        let (engines, engine) = (self.ctx.engines.clone(), self.ctx.engine.clone());
        let tail = (self.ctx.log_lines / sources.len().max(1)).max(50);
        IoRuntime::spawn(async move {
            use futures_util::StreamExt;
            let Ok((_, docker)) = engines.named(&engine).await else { return };
            let mut tasks = Vec::new();
            for (i, (id, _)) in sources.into_iter().enumerate() {
                let (docker, tx, cancel) = (docker.clone(), tx.clone(), cancel.clone());
                tasks.push(tokio::spawn(async move {
                    let mut s = std::pin::pin!(live::logs(&docker, &id, tail, true));
                    loop {
                        tokio::select! {
                            next = s.next() => match next {
                                Some(Ok(line)) => if tx.send((i, line)).await.is_err() { break },
                                _ => break,
                            },
                            _ = cancel.cancelled() => break,
                        }
                    }
                }));
            }
            for t in tasks {
                let _ = t.await;
            }
        });
        self._logs = Some(cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                cx.background_executor().timer(Duration::from_millis(if first { 300 } else { 120 })).await;
                let mut batch = Vec::new();
                while let Ok(l) = rx.try_recv() {
                    batch.push(l);
                }
                if first {
                    // The backlog of several containers isn't in order: sort it by time once.
                    batch.sort_by(|a, b| a.1.time.cmp(&b.1.time));
                    first = false;
                }
                let closed = rx.is_closed() && batch.is_empty();
                if !batch.is_empty() {
                    let alive = this.update(cx, |this, cx| {
                        for (source, l) in batch {
                            let time = l.time.as_deref().map(|t| SharedString::from(short_time(t)));
                            this.lines.push_back(Line {
                                source,
                                stderr: l.stderr,
                                time,
                                text: strip_ansi(&l.text).into(),
                            });
                        }
                        while this.lines.len() > MAX_LINES {
                            this.lines.pop_front();
                        }
                        this.lines_gen = this.lines_gen.wrapping_add(1);
                        if this.follow {
                            this.logs_scroll.scroll_to_item(this.lines.len().saturating_sub(1), ScrollStrategy::Bottom);
                        }
                        cx.notify();
                    });
                    if alive.is_err() {
                        break;
                    }
                }
                if closed {
                    break;
                }
            }
        }));
    }

    fn start_top(&mut self, id: String, cx: &mut Context<Self>) {
        let (engines, engine) = (self.ctx.engines.clone(), self.ctx.engine.clone());
        self.top = Loaded::Loading;
        self._top = Some(cx.spawn(async move |this, cx| {
            loop {
                let (engines, engine, id2) = (engines.clone(), engine.clone(), id.clone());
                let job = IoRuntime::spawn(async move {
                    let (_, docker) = engines.named(&engine).await?;
                    live::top(&docker, &id2).await
                });
                let r = job.await;
                let keep = this.update(cx, |this, cx| {
                    this.top = match r {
                        Ok(Ok(t)) => Loaded::Ready(t),
                        Ok(Err(e)) => Loaded::Failed(e.to_string()),
                        Err(e) => Loaded::Failed(e.to_string()),
                    };
                    cx.notify();
                    this.tab == "Stats"
                });
                match keep {
                    Ok(true) => cx.background_executor().timer(Duration::from_secs(3)).await,
                    Ok(false) => {
                        let _ = this.update(cx, |this, _| this._top = None);
                        break;
                    }
                    Err(_) => break,
                }
            }
        }));
    }

    fn load_inspect(&mut self, item: &DockerItem, cx: &mut Context<Self>) {
        let (engines, engine) = (self.ctx.engines.clone(), self.ctx.engine.clone());
        match item {
            DockerItem::Container { id, .. } => {
                self.inspect = Loaded::Loading;
                let id = id.clone();
                let job = IoRuntime::spawn(async move {
                    let (_, docker) = engines.named(&engine).await?;
                    live::inspect_container(&docker, &id).await
                });
                cx.spawn(async move |this, cx| {
                    let r = job.await;
                    let _ = this.update(cx, |this, cx| {
                        this.inspect = match r {
                            Ok(Ok(s)) => Loaded::Ready(s),
                            Ok(Err(e)) => Loaded::Failed(e.to_string()),
                            Err(e) => Loaded::Failed(e.to_string()),
                        };
                        cx.notify();
                    });
                })
                .detach();
            }
            DockerItem::Image { id, .. } => {
                self.inspect = Loaded::Loading;
                self.layers = Loaded::Loading;
                let id = id.clone();
                let job = IoRuntime::spawn(async move {
                    let (_, docker) = engines.named(&engine).await?;
                    live::inspect_image(&docker, &id).await
                });
                cx.spawn(async move |this, cx| {
                    let r = job.await;
                    let _ = this.update(cx, |this, cx| {
                        match r {
                            Ok(Ok((s, l))) => {
                                this.inspect = Loaded::Ready(s);
                                this.layers = Loaded::Ready(l);
                            }
                            Ok(Err(e)) => {
                                this.inspect = Loaded::Failed(e.to_string());
                                this.layers = Loaded::Failed(e.to_string());
                            }
                            Err(e) => {
                                this.inspect = Loaded::Failed(e.to_string());
                                this.layers = Loaded::Failed(e.to_string());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            DockerItem::Volume(v) => {
                let mut general = Section { title: "Volume".into(), rows: Vec::new() };
                general.rows.push(("Name".into(), v.name.clone()));
                general.rows.push(("Driver".into(), v.driver.clone()));
                general.rows.push(("Mountpoint".into(), v.mountpoint.clone()));
                if let Some(c) = &v.created {
                    general.rows.push(("Created".into(), c.clone()));
                }
                if let Some(s) = v.size {
                    general.rows.push(("Size".into(), format::size(s)));
                }
                let mut used = Section { title: "Used by".into(), rows: Vec::new() };
                used.rows = v.used_by.iter().map(|(c, at)| (c.clone(), at.clone())).collect();
                if used.rows.is_empty() {
                    used.rows.push(("".into(), "No container uses this volume.".into()));
                }
                let labels = Section { title: "Labels".into(), rows: v.labels.clone().into_iter().collect() };
                self.inspect =
                    Loaded::Ready([general, used, labels].into_iter().filter(|s| !s.rows.is_empty()).collect());
            }
            DockerItem::Stack { .. } => {}
        }
    }

    fn load_compose(&mut self, file: Option<String>, cx: &mut Context<Self>) {
        let Some(file) = file else {
            self.compose = Loaded::Failed("This stack doesn't say which compose file started it.".into());
            return;
        };
        self.compose = Loaded::Loading;
        let vfs = self.vfs.clone();
        let job = IoRuntime::spawn(async move {
            use dusk_vfs::FileSystem as _;
            use tokio::io::AsyncReadExt;
            let uri = dusk_vfs::VfsUri::local(dusk_vfs::VfsPath::from_bytes(file.clone().into_bytes()));
            let r = vfs.open_read(&uri, CancellationToken::new()).await.map_err(|e| format!("{file}: {e}"))?;
            let mut bytes = Vec::new();
            r.take(512 * 1024).read_to_end(&mut bytes).await.map_err(|e| e.to_string())?;
            Ok::<_, String>(String::from_utf8_lossy(&bytes).into_owned())
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |this, cx| {
                this.compose = match r {
                    Ok(Ok(s)) => Loaded::Ready(s),
                    Ok(Err(e)) => Loaded::Failed(e),
                    Err(e) => Loaded::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    // ---- rendering --------------------------------------------------------------------------

    fn source_color(i: usize, theme: &Theme) -> Hsla {
        let palette = [
            theme.accent,
            theme.success,
            theme.syntax_keyword,
            theme.syntax_string,
            theme.syntax_function,
            theme.syntax_type,
        ];
        palette[i % palette.len()]
    }

    fn render_logs(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let lines = self.shown_lines(cx);
        let filtering = !self.filter.read(cx).text().trim().is_empty();
        let count = if filtering {
            format!("{} of {} lines", lines.len(), self.lines.len())
        } else {
            format!("{} lines", self.lines.len())
        };
        let bar = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.separator)
            .text_size(px(11.))
            .child(
                div()
                    .key_context("DockerLogFilter")
                    .on_action(cx.listener(Self::filter_done))
                    .w(px(220.))
                    .px_1p5()
                    .py(px(1.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.key_bg)
                    .child(self.filter.clone()),
            )
            .child(div().flex_1().text_color(theme.text_tertiary).child(count))
            .child(
                div()
                    .id("docker-log-times")
                    .cursor_pointer()
                    .text_color(if self.show_times { theme.accent } else { theme.text_tertiary })
                    .child("times")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_times(cx))),
            );
        let list = if self.lines.is_empty() {
            message("No log lines yet.", theme)
        } else if lines.is_empty() {
            message("No lines match the filter.", theme)
        } else {
            self.render_log_list(lines, theme)
        };
        div().flex_1().min_h_0().flex().flex_col().child(bar).child(list).into_any_element()
    }

    fn render_log_list(&self, lines: Arc<Vec<Line>>, theme: &Theme) -> gpui::AnyElement {
        let sources: Arc<Vec<String>> = Arc::new(self.sources.clone());
        let multi = sources.len() > 1;
        let show_times = self.show_times;
        let theme = *theme;
        uniform_list("docker-logs", lines.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    let l = lines.get(ix)?;
                    Some(
                        div()
                            .w_full()
                            .h(px(17.))
                            .px_2()
                            .flex()
                            .gap_2()
                            .font_family(MONO_FONT)
                            .text_size(px(11.))
                            .whitespace_nowrap()
                            .children(
                                l.time
                                    .clone()
                                    .filter(|_| show_times)
                                    .map(|t| div().flex_shrink_0().text_color(theme.text_tertiary).child(t)),
                            )
                            .when(multi, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(90.))
                                        .overflow_hidden()
                                        .ellipsis()
                                        .text_color(Self::source_color(l.source, &theme))
                                        .child(sources.get(l.source).cloned().unwrap_or_default()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .ellipsis()
                                    .when(l.stderr, |d| d.text_color(theme.warning_text))
                                    .child(l.text.clone()),
                            )
                            .into_any_element(),
                    )
                })
                .collect()
        })
        .track_scroll(self.logs_scroll.clone())
        .flex_1()
        .w_full()
        .into_any_element()
    }

    fn render_stats(&self, theme: &Theme) -> gpui::AnyElement {
        let ids: Vec<(String, String)> = match &self.item {
            Some(DockerItem::Container { id, name, state }) => {
                if !state.is_running() {
                    return message("Stats appear while the container is running.", theme);
                }
                vec![(id.clone(), name.clone())]
            }
            Some(DockerItem::Stack { containers, .. }) => containers.clone(),
            _ => Vec::new(),
        };
        let stats = Arc::clone(&*self.ctx.stats.lock().unwrap());
        let graph = |title: String, value: String, hist: Option<&VecDeque<f32>>, max: f32, color: Hsla| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(11.))
                        .child(div().text_color(theme.text_secondary).child(title))
                        .child(div().font_family(MONO_FONT).child(value)),
                )
                .children(hist.map(|h| sparkline(h, max, 90, color, 36.)))
        };
        let mut blocks: Vec<gpui::AnyElement> = Vec::new();
        for (id, name) in &ids {
            let Some(t) = stats.get(id) else {
                blocks.push(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_tertiary)
                        .child(format!("{name}: not running"))
                        .into_any_element(),
                );
                continue;
            };
            let s = t.latest;
            let mem_max = if s.mem_limit > 0 { s.mem_limit as f32 } else { 0.0 };
            let mem_text = if s.mem_limit > 0 {
                format!("{} of {}", format::size(s.mem_used), format::size(s.mem_limit))
            } else {
                format::size(s.mem_used)
            };
            blocks.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pb_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .when(ids.len() > 1, |d| {
                        d.child(div().text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(name.clone()))
                    })
                    .child(graph("CPU".into(), format!("{:.1}%", s.cpu), Some(&t.cpu), 0.0, theme.accent))
                    .child(graph("Memory".into(), mem_text, Some(&t.mem), mem_max, theme.success))
                    .child(graph(
                        "Network in".into(),
                        format!("{} · {} total", rate(t.rx_rate), format::size(s.net_rx)),
                        Some(&t.rx),
                        0.0,
                        theme.syntax_function,
                    ))
                    .child(graph(
                        "Network out".into(),
                        format!("{} · {} total", rate(t.tx_rate), format::size(s.net_tx)),
                        Some(&t.tx),
                        0.0,
                        theme.syntax_type,
                    ))
                    .child(div().text_size(px(11.)).text_color(theme.text_secondary).child(format!(
                        "Disk read {} · written {} · {} processes",
                        format::size(s.blk_read),
                        format::size(s.blk_write),
                        s.pids
                    )))
                    .into_any_element(),
            );
        }
        let top = match (&self.item, &self.top) {
            (Some(DockerItem::Container { .. }), Loaded::Ready(t)) => {
                Some(render_table(&t.titles, &t.processes, theme))
            }
            (Some(DockerItem::Container { .. }), Loaded::Failed(e)) => Some(message(&format!("Processes: {e}"), theme)),
            _ => None,
        };
        div()
            .id("docker-stats")
            .flex_1()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .children(blocks)
            .children(top)
            .into_any_element()
    }

    fn render_sections(&self, theme: &Theme) -> gpui::AnyElement {
        let sections = match &self.inspect {
            Loaded::Ready(s) => s,
            Loaded::Failed(e) => return message(e, theme),
            _ => return message("Loading…", theme),
        };
        div()
            .id("docker-inspect")
            .flex_1()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .children(sections.iter().map(|s| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(s.title.clone()))
                    .children(s.rows.iter().map(|(k, v)| {
                        div()
                            .flex()
                            .gap_2()
                            .text_size(px(11.))
                            .child(
                                div()
                                    .w(px(150.))
                                    .flex_shrink_0()
                                    .text_color(theme.text_secondary)
                                    .overflow_hidden()
                                    .ellipsis()
                                    .child(k.clone()),
                            )
                            .child(div().flex_1().min_w_0().font_family(MONO_FONT).child(v.clone()))
                    }))
            }))
            .into_any_element()
    }

    fn render_layers(&self, theme: &Theme) -> gpui::AnyElement {
        let layers = match &self.layers {
            Loaded::Ready(l) => l,
            Loaded::Failed(e) => return message(e, theme),
            _ => return message("Loading…", theme),
        };
        div()
            .id("docker-layers")
            .flex_1()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .children(layers.iter().map(|l| {
                div()
                    .flex()
                    .gap_2()
                    .text_size(px(11.))
                    .child(
                        div()
                            .w(px(70.))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .font_family(MONO_FONT)
                            .text_color(if l.size == 0 { theme.text_tertiary } else { theme.text })
                            .child(format::size(l.size)),
                    )
                    .child(div().w(px(90.)).flex_shrink_0().text_color(theme.text_tertiary).child(ago(l.created)))
                    .child(div().flex_1().min_w_0().font_family(MONO_FONT).child(l.created_by.clone()))
            }))
            .into_any_element()
    }

    fn render_compose(&self, theme: &Theme) -> gpui::AnyElement {
        match &self.compose {
            Loaded::Ready(text) => div()
                .id("docker-compose-file")
                .flex_1()
                .overflow_y_scroll()
                .p_3()
                .font_family(MONO_FONT)
                .text_size(px(11.))
                .children(text.lines().map(|l| div().whitespace_nowrap().child(l.to_string())))
                .into_any_element(),
            Loaded::Failed(e) => message(e, theme),
            _ => message("Loading…", theme),
        }
    }
}

fn short_time(rfc3339: &str) -> String {
    // 2026-12-12T16:40:01.123456789Z → 16:40:01
    rfc3339.split_once('T').map(|(_, t)| t.chars().take(8).collect()).unwrap_or_default()
}

fn message(text: &str, theme: &Theme) -> gpui::AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .text_size(px(12.))
        .text_color(theme.text_tertiary)
        .child(text.to_string())
        .into_any_element()
}

fn render_table(titles: &[String], rows: &[Vec<String>], theme: &Theme) -> gpui::AnyElement {
    let last = titles.len().saturating_sub(1);
    let cell = |i: usize, text: String, head: bool| {
        div()
            .when(i < last, |d| d.w(px(80.)).flex_shrink_0())
            .when(i == last, |d| d.flex_1().min_w_0())
            .overflow_hidden()
            .ellipsis()
            .when(head, |d| d.text_color(theme.text_secondary))
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .font_family(MONO_FONT)
        .text_size(px(11.))
        .child(div().flex().gap_2().children(titles.iter().enumerate().map(|(i, t)| cell(i, t.clone(), true))))
        .children(
            rows.iter()
                .map(|r| div().flex().gap_2().children(r.iter().enumerate().map(|(i, t)| cell(i, t.clone(), false)))),
        )
        .into_any_element()
}

impl Render for DockerDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let tabs = self.tabs();
        let title = self.item.as_ref().map(|i| i.title()).unwrap_or_default();
        let state = match &self.item {
            Some(DockerItem::Container { state, .. }) => Some(*state),
            _ => None,
        };
        let body = match self.tab {
            "Logs" => self.render_logs(&theme, cx),
            "Stats" => self.render_stats(&theme),
            "Inspect" => self.render_sections(&theme),
            "Layers" => self.render_layers(&theme),
            "Services" => match &self.item {
                Some(DockerItem::Stack { services, .. }) if !services.is_empty() => {
                    let titles = ["Service", "State", "Status", "Ports", "Container"].map(String::from);
                    div().p_3().child(render_table(&titles, services, &theme)).into_any_element()
                }
                _ => message("No containers in this stack.", &theme),
            },
            "Used by" => match &self.item {
                Some(DockerItem::Image { used_by, .. }) if !used_by.is_empty() => {
                    let titles = ["State", "Status", "Container"].map(String::from);
                    div().p_3().child(render_table(&titles, used_by, &theme)).into_any_element()
                }
                _ => message("No container uses this image.", &theme),
            },
            "Compose file" => self.render_compose(&theme),
            _ => message("", &theme),
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(div().text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                    .children(state.map(|s| div().text_size(px(11.)).text_color(theme.text_secondary).child(s.label())))
                    .child(div().flex_1())
                    // One sub-tab (volumes) needs no switcher.
                    .children(tabs.iter().filter(|_| tabs.len() > 1).map(|t| {
                        let active = *t == self.tab;
                        let t2 = *t;
                        div()
                            .id(SharedString::from(format!("docker-tab-{t}")))
                            .px_2()
                            .py(px(1.))
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .cursor_pointer()
                            .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                            .when(!active, |d| d.text_color(theme.text_secondary).hover(|h| h.bg(theme.hover_bg)))
                            .child(t.to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = t2;
                                this.load_tab(cx);
                                cx.notify();
                            }))
                    }))
                    // A fixed slot, so the sub-tabs don't move when it's empty (Stats, Inspect).
                    .child(
                        div()
                            .id("docker-follow")
                            .w(px(76.))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .text_size(px(11.))
                            .when(self.tab == "Logs", |d| {
                                d.cursor_pointer()
                                    .text_color(if self.follow { theme.accent } else { theme.text_tertiary })
                                    .child(if self.follow { "following" } else { "paused" })
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_follow(cx)))
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}

/// Whether a log line contains `needle` (already lower-case).
fn line_matches(l: &Line, needle: &str) -> bool {
    l.text.to_lowercase().contains(needle)
}

#[cfg(test)]
mod tests {
    #[test]
    fn strips_ansi() {
        assert_eq!(super::strip_ansi("\u{1b}[32mok\u{1b}[0m done\r"), "ok done");
        assert_eq!(super::strip_ansi("\u{1b}]0;title\u{7}x"), "x");
        assert_eq!(super::short_time("2026-12-12T16:40:01.123Z"), "16:40:01");
    }
}
