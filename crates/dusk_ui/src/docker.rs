//! The Docker view (`Cmd+K D`, SPEC §2.5): a lazydocker-style cockpit in a pane tab.
//!
//! One section at a time — Stacks, Containers, Images, Volumes — with live CPU / memory /
//! network columns for running containers. The focused row's details (logs, stats,
//! processes, inspect, layers) show in a Detail tab over the other pane (`docker_detail.rs`).
//! Enter opens a container's, image's or volume's files in the other pane.
//!
//! All Docker calls run on the I/O runtime through `dusk_docker`; this view only keeps state.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dusk_core::IoRuntime;
use dusk_docker::client::{Container, Snapshot, State};
use dusk_docker::compose::{self, Project, Verb};
use dusk_docker::live::{self, Action, Sample};
use dusk_docker::{Endpoint, Engines};
use dusk_vfs::{CancellationToken, DockerKind, VfsPath, VfsUri};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, ScrollStrategy, SharedString, Task,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::actions::*;
use crate::format;
use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

const POLL: Duration = Duration::from_secs(3);
const HISTORY: usize = 90;
/// Live stats streams at most this many running containers at once.
const MAX_STREAMS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Stacks,
    Containers,
    Images,
    Volumes,
}

impl Section {
    const ALL: [Section; 4] = [Section::Stacks, Section::Containers, Section::Images, Section::Volumes];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn label(self) -> &'static str {
        match self {
            Section::Stacks => "Stacks",
            Section::Containers => "Containers",
            Section::Images => "Images",
            Section::Volumes => "Volumes",
        }
    }
}

/// Live stats of one container, with recent history for the graphs.
#[derive(Clone, Debug, Default)]
pub struct StatsTrack {
    pub latest: Sample,
    pub cpu: VecDeque<f32>,
    pub mem: VecDeque<f32>,
    /// Bytes per second.
    pub rx_rate: f64,
    pub tx_rate: f64,
    pub rx: VecDeque<f32>,
    pub tx: VecDeque<f32>,
    prev: Option<(Instant, Sample)>,
}

impl StatsTrack {
    fn push(&mut self, s: Sample) {
        let now = Instant::now();
        if let Some((t, p)) = self.prev {
            let dt = now.duration_since(t).as_secs_f64().max(0.001);
            self.rx_rate = s.net_rx.saturating_sub(p.net_rx) as f64 / dt;
            self.tx_rate = s.net_tx.saturating_sub(p.net_tx) as f64 / dt;
        }
        self.prev = Some((now, s));
        self.latest = s;
        let push = |q: &mut VecDeque<f32>, v: f32| {
            q.push_back(v);
            while q.len() > HISTORY {
                q.pop_front();
            }
        };
        push(&mut self.cpu, s.cpu as f32);
        push(&mut self.mem, s.mem_used as f32);
        push(&mut self.rx, self.rx_rate as f32);
        push(&mut self.tx, self.tx_rate as f32);
    }
}

pub type StatsMap = Arc<Mutex<Arc<HashMap<String, StatsTrack>>>>;

/// What the Detail tab shows.
#[derive(Clone, Debug, PartialEq)]
pub enum DockerItem {
    Container {
        id: String,
        name: String,
        state: State,
    },
    Stack {
        project: String,
        containers: Vec<(String, String)>,
        config_file: Option<String>,
        /// The Services sub-tab: service, state, status, ports, container.
        services: Vec<Vec<String>>,
    },
    Image {
        id: String,
        label: String,
        /// The Used by sub-tab: state, status, container.
        used_by: Vec<Vec<String>>,
    },
    Volume(Box<dusk_docker::client::Volume>),
}

impl DockerItem {
    /// The same thing (its logs, stats and inspect stay); only shown details, such as a
    /// status, may differ.
    pub fn same_target(&self, other: &DockerItem) -> bool {
        match (self, other) {
            (DockerItem::Container { id: a, state: sa, .. }, DockerItem::Container { id: b, state: sb, .. }) => {
                a == b && sa == sb
            }
            (
                DockerItem::Stack { project: a, containers: ca, .. },
                DockerItem::Stack { project: b, containers: cb, .. },
            ) => a == b && ca == cb,
            (DockerItem::Image { id: a, .. }, DockerItem::Image { id: b, .. }) => a == b,
            (a, b) => a == b,
        }
    }

    pub fn title(&self) -> String {
        match self {
            DockerItem::Container { name, .. } => name.clone(),
            DockerItem::Stack { project, .. } => format!("stack {project}"),
            DockerItem::Image { label, .. } => label.clone(),
            DockerItem::Volume(v) => format!("volume {}", short_volume(&v.name)),
        }
    }
}

/// Everything the Detail tab needs to talk to the engine.
#[derive(Clone)]
pub struct DockerContext {
    pub engines: Arc<Engines>,
    pub engine: String,
    pub stats: StatsMap,
    pub log_lines: usize,
}

pub enum DockerEvent {
    /// The focused row changed (or was asked for) and the Detail tab should show it.
    Focus {
        item: DockerItem,
        tab: Option<&'static str>,
        open: bool,
    },
    OpenFiles {
        uri: VfsUri,
        new_tab: bool,
    },
    GoToFolder(VfsUri),
    ConfirmRemove {
        id: String,
        name: String,
    },
    /// Compose Down on this stack, after the workspace asks.
    ConfirmComposeDown {
        project: String,
    },
    /// `e`: a shell in the container, in a drawer terminal tab.
    Exec {
        engines: Arc<Engines>,
        engine: String,
        id: String,
        name: String,
    },
    Toast(String, bool),
    /// The Detail tab's follow toggle.
    FollowLogs,
    /// `/`: type in the logs filter of the Detail tab.
    FilterLogs,
    /// `Shift+T`: show or hide log times.
    LogTimes,
    NextTab(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Stack(usize),
    /// A stack's container: (stack, container index in the snapshot).
    StackChild(usize, usize),
    Container(usize),
    Image(usize),
    Volume(usize),
}

pub struct DockerView {
    focus: FocusHandle,
    engines: Arc<Engines>,
    endpoint: Option<Endpoint>,
    engine_name: String,
    project: Option<Project>,
    section: Section,
    snapshot: Arc<Snapshot>,
    loaded: bool,
    error: Option<String>,
    expanded: HashSet<String>,
    rows: [Vec<Row>; 4],
    cursors: [usize; 4],
    scrolls: [UniformListScrollHandle; 4],
    stats: StatsMap,
    streams: HashMap<String, CancellationToken>,
    volume_sizes: Option<HashMap<String, u64>>,
    sizes_loading: bool,
    note: Option<(String, bool)>,
    busy: Option<String>,
    log_lines: usize,
    last_focus: Option<DockerItem>,
    detail_open: bool,
    refreshing: bool,
    cancel: CancellationToken,
    _poll: Option<Task<()>>,
}

impl EventEmitter<DockerEvent> for DockerView {}

impl Focusable for DockerView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for DockerView {
    fn drop(&mut self) {
        self.cancel.cancel();
        for c in self.streams.values() {
            c.cancel();
        }
    }
}

impl DockerView {
    pub fn new(
        engines: Arc<Engines>,
        engine: String,
        project: Option<Project>,
        log_lines: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            engines,
            endpoint: None,
            engine_name: engine,
            section: if project.is_some() { Section::Stacks } else { Section::Containers },
            expanded: project.iter().map(|p| p.name.clone()).collect(),
            project,
            snapshot: Arc::default(),
            loaded: false,
            error: None,
            rows: Default::default(),
            cursors: [0; 4],
            scrolls: Default::default(),
            stats: StatsMap::default(),
            streams: HashMap::new(),
            volume_sizes: None,
            sizes_loading: false,
            note: None,
            busy: None,
            log_lines,
            last_focus: None,
            detail_open: true,
            refreshing: false,
            cancel: CancellationToken::new(),
            _poll: None,
        };
        this.start_polling(cx);
        this
    }

    /// The view is narrowed to a Compose project.
    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }

    pub fn engine(&self) -> &str {
        &self.engine_name
    }

    pub fn context(&self) -> DockerContext {
        DockerContext {
            engines: self.engines.clone(),
            engine: self.engine_name.clone(),
            stats: self.stats.clone(),
            log_lines: self.log_lines,
        }
    }

    /// Switches to another engine (the context switcher, `Cmd+Shift+D`).
    pub fn set_engine(&mut self, engine: String, cx: &mut Context<Self>) {
        if engine == self.engine_name {
            return;
        }
        self.engine_name = engine;
        self.endpoint = None;
        self.snapshot = Arc::default();
        self.loaded = false;
        self.error = None;
        self.volume_sizes = None;
        for c in self.streams.drain().map(|(_, c)| c) {
            c.cancel();
        }
        *self.stats.lock().unwrap() = Arc::default();
        self.cursors = [0; 4];
        self.last_focus = None;
        // The rows point into the old engine's snapshot: rebuild them from the empty one so
        // a key pressed while connecting (or after a failed connect) can't index past it.
        self.rebuild();
        self.refresh(cx);
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        self._poll = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                tick += 1;
                let alive = this.update(cx, |this, cx| {
                    if tick.is_multiple_of(POLL.as_secs() as u32) {
                        this.refresh(cx);
                    }
                    // Stats arrive about once a second: redraw for the live columns.
                    if !this.streams.is_empty() {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let (engines, name) = (self.engines.clone(), self.engine_name.clone());
        let job = IoRuntime::spawn(async move {
            let (endpoint, docker) = engines.named(&name).await?;
            let snap = dusk_docker::client::snapshot(&docker).await;
            if snap.is_err() {
                engines.forget(&name);
            }
            Ok::<_, dusk_docker::DockerError>((endpoint, snap?))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                match result {
                    Ok(Ok((endpoint, snap))) => {
                        this.endpoint = Some(endpoint);
                        this.error = None;
                        this.snapshot = Arc::new(snap);
                        this.loaded = true;
                        this.rebuild();
                        this.sync_streams();
                        if this.section == Section::Volumes {
                            this.load_volume_sizes(cx);
                        }
                        this.focus_changed(cx);
                    }
                    Ok(Err(e)) => {
                        this.error = Some(e.to_string());
                        this.loaded = true;
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts stats streams for running containers and stops those for the rest.
    fn sync_streams(&mut self) {
        let running: Vec<String> = self
            .snapshot
            .containers
            .iter()
            .filter(|c| c.state == State::Running)
            .filter(|c| self.project.as_ref().is_none_or(|p| c.project.as_deref() == Some(&p.name)))
            .take(MAX_STREAMS)
            .map(|c| c.id.clone())
            .collect();
        self.streams.retain(|id, cancel| {
            let keep = running.contains(id);
            if !keep {
                cancel.cancel();
            }
            keep
        });
        {
            let mut guard = self.stats.lock().unwrap();
            if guard.keys().any(|id| !running.contains(id)) {
                Arc::make_mut(&mut *guard).retain(|id, _| running.contains(id));
            }
        }
        for id in running {
            if self.streams.contains_key(&id) {
                continue;
            }
            let cancel = self.cancel.child_token();
            self.streams.insert(id.clone(), cancel.clone());
            let (engines, name, stats) = (self.engines.clone(), self.engine_name.clone(), self.stats.clone());
            IoRuntime::spawn(async move {
                use futures_util::StreamExt;
                let Ok((_, docker)) = engines.named(&name).await else { return };
                let mut s = std::pin::pin!(live::stats(&docker, &id));
                loop {
                    tokio::select! {
                        next = s.next() => match next {
                            Some(Ok(sample)) => {
                                Arc::make_mut(&mut *stats.lock().unwrap()).entry(id.clone()).or_default().push(sample)
                            }
                            _ => break,
                        },
                        _ = cancel.cancelled() => break,
                    }
                }
            });
        }
    }

    fn load_volume_sizes(&mut self, cx: &mut Context<Self>) {
        if self.volume_sizes.is_some() || self.sizes_loading {
            return;
        }
        self.sizes_loading = true;
        let (engines, name) = (self.engines.clone(), self.engine_name.clone());
        let job = IoRuntime::spawn(async move {
            let (_, docker) = engines.named(&name).await?;
            dusk_docker::client::volume_sizes(&docker).await
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sizes_loading = false;
                this.volume_sizes = Some(r.ok().and_then(|r| r.ok()).unwrap_or_default());
                cx.notify();
            });
        })
        .detach();
    }

    fn in_project(&self, c: &Container) -> bool {
        self.project.as_ref().is_none_or(|p| c.project.as_deref() == Some(&p.name))
    }

    fn rebuild(&mut self) {
        let snap = self.snapshot.clone();
        let index: HashMap<&str, usize> = snap.containers.iter().enumerate().map(|(i, c)| (c.id.as_str(), i)).collect();
        let mut stacks = Vec::new();
        for (si, s) in snap.stacks.iter().enumerate() {
            if self.project.as_ref().is_some_and(|p| p.name != s.project) {
                continue;
            }
            stacks.push(Row::Stack(si));
            if self.expanded.contains(&s.project) {
                stacks.extend(
                    s.containers.iter().filter_map(|id| index.get(id.as_str())).map(|&ci| Row::StackChild(si, ci)),
                );
            }
        }
        let mut containers: Vec<usize> =
            (0..snap.containers.len()).filter(|&i| self.in_project(&snap.containers[i])).collect();
        containers.sort_by(|&a, &b| {
            let (a, b) = (&snap.containers[a], &snap.containers[b]);
            (a.state != State::Running, &a.name).cmp(&(b.state != State::Running, &b.name))
        });
        let project_images: Option<HashSet<&str>> = self
            .project
            .as_ref()
            .map(|_| snap.containers.iter().filter(|c| self.in_project(c)).map(|c| c.image.as_str()).collect());
        let images: Vec<Row> = (0..snap.images.len())
            .filter(|&i| {
                project_images.as_ref().is_none_or(|set| {
                    set.iter().any(|img| dusk_docker::client::uses_image(img, &snap.images[i].id, &snap.images[i].tags))
                })
            })
            .map(Row::Image)
            .collect();
        let volumes: Vec<Row> = (0..snap.volumes.len())
            .filter(|&i| {
                let v = &snap.volumes[i];
                self.project.as_ref().is_none_or(|p| {
                    v.project() == Some(&p.name)
                        || v.used_by
                            .iter()
                            .any(|(n, _)| snap.containers.iter().any(|c| &c.name == n && self.in_project(c)))
                })
            })
            .map(Row::Volume)
            .collect();
        self.rows = [stacks, containers.into_iter().map(Row::Container).collect(), images, volumes];
        for (i, rows) in self.rows.iter().enumerate() {
            self.cursors[i] = self.cursors[i].min(rows.len().saturating_sub(1));
        }
    }

    fn rows(&self) -> &[Row] {
        &self.rows[self.section.index()]
    }

    fn cursor(&self) -> usize {
        self.cursors[self.section.index()]
    }

    fn current(&self) -> Option<Row> {
        self.rows().get(self.cursor()).copied()
    }

    fn item(&self, row: Row) -> DockerItem {
        let snap = &self.snapshot;
        let container =
            |c: &Container| DockerItem::Container { id: c.id.clone(), name: c.name.clone(), state: c.state };
        match row {
            Row::Stack(si) => {
                let s = &snap.stacks[si];
                let members: Vec<&Container> =
                    s.containers.iter().filter_map(|id| snap.containers.iter().find(|c| &c.id == id)).collect();
                let containers = members
                    .iter()
                    .map(|c| (c.id.clone(), c.service.clone().unwrap_or_else(|| c.name.clone())))
                    .collect();
                let services = members
                    .iter()
                    .map(|c| {
                        let ports = c
                            .ports
                            .iter()
                            .filter_map(|p| p.public.map(|pub_| format!("{pub_}→{}", p.private)))
                            .collect::<Vec<_>>()
                            .join(" ");
                        vec![
                            c.service.clone().unwrap_or_default(),
                            c.state.label().to_string(),
                            c.status.clone(),
                            ports,
                            c.name.clone(),
                        ]
                    })
                    .collect();
                let config_file = s.config_files.as_ref().and_then(|f| f.split(',').next()).map(str::to_string);
                DockerItem::Stack { project: s.project.clone(), containers, config_file, services }
            }
            Row::StackChild(_, ci) | Row::Container(ci) => container(&snap.containers[ci]),
            Row::Image(i) => {
                let img = &snap.images[i];
                let used_by = snap
                    .containers
                    .iter()
                    .filter(|c| dusk_docker::client::uses_image(&c.image, &img.id, &img.tags))
                    .map(|c| vec![c.state.label().to_string(), c.status.clone(), c.name.clone()])
                    .collect();
                DockerItem::Image { id: img.id.clone(), label: img.label(), used_by }
            }
            Row::Volume(i) => DockerItem::Volume(Box::new(snap.volumes[i].clone())),
        }
    }

    fn focus_changed(&mut self, cx: &mut Context<Self>) {
        let item = self.current().map(|r| self.item(r));
        // A refresh that changes nothing shown sends nothing; a changed status still updates
        // the Detail tab, which only reloads for another target (`same_target`).
        if item == self.last_focus {
            return;
        }
        self.last_focus = item.clone();
        if let Some(item) = item
            && self.detail_open
        {
            cx.emit(DockerEvent::Focus { item, tab: None, open: false });
        }
    }

    /// The workspace closed the Detail tab (or files opened over it).
    pub fn detail_closed(&mut self) {
        self.detail_open = false;
    }

    fn show_detail(&mut self, tab: Option<&'static str>, cx: &mut Context<Self>) {
        self.detail_open = true;
        if let Some(item) = self.current().map(|r| self.item(r)) {
            self.last_focus = Some(item.clone());
            cx.emit(DockerEvent::Focus { item, tab, open: true });
        }
    }

    fn move_to(&mut self, to: usize, cx: &mut Context<Self>) {
        let len = self.rows().len();
        if len == 0 {
            return;
        }
        let ix = self.section.index();
        self.cursors[ix] = to.min(len - 1);
        self.scrolls[ix].scroll_to_item(self.cursors[ix], ScrollStrategy::Center);
        self.focus_changed(cx);
        cx.notify();
    }

    fn set_section(&mut self, s: Section, cx: &mut Context<Self>) {
        self.section = s;
        if s == Section::Volumes {
            self.load_volume_sizes(cx);
        }
        self.focus_changed(cx);
        cx.notify();
    }

    // ---- actions ----------------------------------------------------------------------------

    fn up(&mut self, _: &DockerUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor().saturating_sub(1), cx);
    }
    fn down(&mut self, _: &DockerDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor() + 1, cx);
    }
    fn home(&mut self, _: &DockerHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }
    fn end(&mut self, _: &DockerEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(usize::MAX, cx);
    }
    fn page_up(&mut self, _: &DockerPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor().saturating_sub(15), cx);
    }
    fn page_down(&mut self, _: &DockerPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.cursor() + 15, cx);
    }
    fn section1(&mut self, _: &DockerSection1, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::Stacks, cx);
    }
    fn section2(&mut self, _: &DockerSection2, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::Containers, cx);
    }
    fn section3(&mut self, _: &DockerSection3, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::Images, cx);
    }
    fn section4(&mut self, _: &DockerSection4, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::Volumes, cx);
    }
    fn next_section(&mut self, _: &DockerNextSection, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::ALL[(self.section.index() + 1) % 4], cx);
    }
    fn prev_section(&mut self, _: &DockerPrevSection, _: &mut Window, cx: &mut Context<Self>) {
        self.set_section(Section::ALL[(self.section.index() + 3) % 4], cx);
    }
    fn next_tab(&mut self, _: &DockerNextTab, _: &mut Window, cx: &mut Context<Self>) {
        if !self.detail_open {
            self.show_detail(None, cx);
        }
        cx.emit(DockerEvent::NextTab(true));
    }
    fn prev_tab(&mut self, _: &DockerPrevTab, _: &mut Window, cx: &mut Context<Self>) {
        if !self.detail_open {
            self.show_detail(None, cx);
        }
        cx.emit(DockerEvent::NextTab(false));
    }
    fn logs(&mut self, _: &DockerLogs, _: &mut Window, cx: &mut Context<Self>) {
        self.show_detail(Some("Logs"), cx);
    }
    fn stats_tab(&mut self, _: &DockerStats, _: &mut Window, cx: &mut Context<Self>) {
        self.show_detail(Some("Stats"), cx);
    }
    fn inspect(&mut self, _: &DockerInspect, _: &mut Window, cx: &mut Context<Self>) {
        self.show_detail(Some("Inspect"), cx);
    }
    fn follow(&mut self, _: &DockerFollowLogs, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DockerEvent::FollowLogs);
    }

    fn filter_logs(&mut self, _: &DockerFilterLogs, _: &mut Window, cx: &mut Context<Self>) {
        // The filter lives in the Detail tab's Logs: open it there first.
        self.show_detail(Some("Logs"), cx);
        cx.emit(DockerEvent::FilterLogs);
    }

    fn log_times(&mut self, _: &DockerLogTimes, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DockerEvent::LogTimes);
    }

    fn expand(&mut self, _: &DockerExpand, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row::Stack(si)) = self.current() {
            self.expanded.insert(self.snapshot.stacks[si].project.clone());
            self.rebuild();
            cx.notify();
        }
    }

    fn collapse(&mut self, _: &DockerCollapse, _: &mut Window, cx: &mut Context<Self>) {
        let si = match self.current() {
            Some(Row::Stack(si) | Row::StackChild(si, _)) => si,
            _ => return,
        };
        let name = self.snapshot.stacks[si].project.clone();
        self.expanded.remove(&name);
        self.rebuild();
        if let Some(pos) = self.rows().iter().position(|r| *r == Row::Stack(si)) {
            self.move_to(pos, cx);
        }
        cx.notify();
    }

    fn files_uri(&self, row: Row) -> Option<VfsUri> {
        let snap = &self.snapshot;
        let (kind, object) = match row {
            Row::StackChild(_, ci) | Row::Container(ci) => (DockerKind::Container, snap.containers[ci].name.clone()),
            Row::Image(i) => (DockerKind::Image, snap.images[i].id.clone()),
            Row::Volume(i) => (DockerKind::Volume, snap.volumes[i].name.clone()),
            Row::Stack(_) => return None,
        };
        dusk_vfs::valid_docker_name(&object).then(|| VfsUri::docker(kind, &self.engine_name, object, VfsPath::root()))
    }

    fn open(&mut self, _: &DockerOpen, _: &mut Window, cx: &mut Context<Self>) {
        match self.current() {
            Some(Row::Stack(si)) => {
                let name = self.snapshot.stacks[si].project.clone();
                if !self.expanded.remove(&name) {
                    self.expanded.insert(name);
                }
                self.rebuild();
                cx.notify();
            }
            Some(row) => {
                if let Some(uri) = self.files_uri(row) {
                    self.detail_open = false;
                    cx.emit(DockerEvent::OpenFiles { uri, new_tab: false });
                }
            }
            None => {}
        }
    }

    fn open_in_tab(&mut self, _: &DockerOpenInTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(uri) = self.current().and_then(|r| self.files_uri(r)) {
            self.detail_open = false;
            cx.emit(DockerEvent::OpenFiles { uri, new_tab: true });
        }
    }

    fn go_to_folder(&mut self, _: &DockerGoToFolder, _: &mut Window, cx: &mut Context<Self>) {
        let dir = match self.current() {
            Some(Row::Stack(si) | Row::StackChild(si, _)) => self.snapshot.stacks[si].working_dir.clone(),
            Some(Row::Container(ci)) => self.snapshot.containers[ci].working_dir.clone(),
            _ => None,
        };
        match dir {
            Some(d) => cx.emit(DockerEvent::GoToFolder(VfsUri::local(VfsPath::from_bytes(d.into_bytes())))),
            None => cx.emit(DockerEvent::Toast("This isn't part of a Compose project.".into(), true)),
        }
    }

    fn clear_project(&mut self, _: &DockerClearProject, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_project_filter(cx);
    }

    pub(crate) fn clear_project_filter(&mut self, cx: &mut Context<Self>) {
        if self.project.take().is_some() {
            self.rebuild();
            self.sync_streams();
            self.focus_changed(cx);
            cx.notify();
        }
    }

    fn refresh_action(&mut self, _: &DockerRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.volume_sizes = None;
        self.refresh(cx);
    }

    /// The containers an action applies to: the cursor's, or every one in its stack.
    fn action_targets(&self) -> Vec<&Container> {
        let snap = &self.snapshot;
        match self.current() {
            Some(Row::Stack(si)) => snap.stacks[si]
                .containers
                .iter()
                .filter_map(|id| snap.containers.iter().find(|c| &c.id == id))
                .collect(),
            Some(Row::StackChild(_, ci) | Row::Container(ci)) => vec![&snap.containers[ci]],
            _ => Vec::new(),
        }
    }

    fn run_action(&mut self, pick: impl Fn(&Container) -> Option<Action>, cx: &mut Context<Self>) {
        let jobs: Vec<(String, String, Action)> =
            self.action_targets().iter().filter_map(|c| Some((c.id.clone(), c.name.clone(), pick(c)?))).collect();
        if jobs.is_empty() {
            return;
        }
        let what = if jobs.len() == 1 { jobs[0].1.clone() } else { format!("{} containers", jobs.len()) };
        let label = format!("{} {what}…", jobs[0].2.verb());
        self.busy = Some(label);
        cx.notify();
        let (engines, name) = (self.engines.clone(), self.engine_name.clone());
        let job = IoRuntime::spawn(async move {
            let (_, docker) = engines.named(&name).await?;
            let mut first_error = None;
            for (id, cname, action) in jobs {
                if let Err(e) = live::act(&docker, &id, action).await {
                    first_error.get_or_insert(format!("{cname}: {e}"));
                }
            }
            Ok::<_, dusk_docker::DockerError>(first_error)
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match r {
                    Ok(Ok(None)) => this.note = None,
                    Ok(Ok(Some(e))) => this.note = Some((e, true)),
                    Ok(Err(e)) => this.note = Some((e.to_string(), true)),
                    Err(e) => this.note = Some((e.to_string(), true)),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn toggle(&mut self, _: &DockerToggle, _: &mut Window, cx: &mut Context<Self>) {
        // On a stack: start everything if anything is stopped, else stop everything.
        let any_stopped = self.action_targets().iter().any(|c| !c.state.is_running() && c.state != State::Paused);
        let stack = matches!(self.current(), Some(Row::Stack(_)));
        self.run_action(
            |c| match (stack, any_stopped, c.state) {
                (true, true, s) if !s.is_running() && s != State::Paused => Some(Action::Start),
                (true, true, _) => None,
                (_, _, State::Running | State::Restarting | State::Paused) => Some(Action::Stop),
                _ => Some(Action::Start),
            },
            cx,
        );
    }

    fn restart(&mut self, _: &DockerRestart, _: &mut Window, cx: &mut Context<Self>) {
        self.run_action(|_| Some(Action::Restart), cx);
    }

    fn pause(&mut self, _: &DockerPause, _: &mut Window, cx: &mut Context<Self>) {
        self.run_action(
            |c| match c.state {
                State::Paused => Some(Action::Unpause),
                State::Running => Some(Action::Pause),
                _ => None,
            },
            cx,
        );
    }

    fn remove(&mut self, _: &DockerRemove, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Row::StackChild(_, ci) | Row::Container(ci)) = self.current() else { return };
        let c = &self.snapshot.containers[ci];
        if c.state.is_running() || c.state == State::Paused {
            self.note = Some((format!("Stop {} first (s), then remove it.", c.name), true));
            cx.notify();
            return;
        }
        cx.emit(DockerEvent::ConfirmRemove { id: c.id.clone(), name: c.name.clone() });
    }

    /// After the confirmation modal.
    pub fn remove_confirmed(&mut self, id: String, cx: &mut Context<Self>) {
        let (engines, name) = (self.engines.clone(), self.engine_name.clone());
        self.busy = Some("Removing…".into());
        cx.notify();
        let job = IoRuntime::spawn(async move {
            let (_, docker) = engines.named(&name).await?;
            live::act(&docker, &id, Action::Remove).await
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.note = match r {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some((e.to_string(), true)),
                    Err(e) => Some((e.to_string(), true)),
                };
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn exec(&mut self, _: &DockerExec, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Row::StackChild(_, ci) | Row::Container(ci)) = self.current() else { return };
        let c = &self.snapshot.containers[ci];
        if !c.state.is_running() {
            self.note = Some((format!("{} isn't running.", c.name), true));
            cx.notify();
            return;
        }
        let (id, name) = (c.id.clone(), c.name.clone());
        cx.emit(DockerEvent::Exec { engines: self.engines.clone(), engine: self.engine_name.clone(), id, name });
    }

    /// The compose project the cursor is in (or the view's), when its files are on this Mac.
    fn compose_project(&self) -> Option<Project> {
        let si = match self.current() {
            Some(Row::Stack(si) | Row::StackChild(si, _)) => Some(si),
            _ => None,
        };
        if let Some(s) = si.map(|si| &self.snapshot.stacks[si]) {
            let dir = s.working_dir.clone()?;
            let file = s.config_files.as_ref()?.split(',').next()?.to_string();
            return Some(Project {
                name: s.project.clone(),
                dir: VfsUri::local(VfsPath::from_bytes(dir.into_bytes())),
                file: VfsUri::local(VfsPath::from_bytes(file.into_bytes())),
            });
        }
        self.project.clone()
    }

    fn compose(&mut self, verb: Verb, cx: &mut Context<Self>) {
        let Some(project) = self.compose_project() else {
            self.note =
                Some(("Put the cursor on a stack, or open the view from a folder with a compose file.".into(), true));
            cx.notify();
            return;
        };
        let Some(endpoint) = self.endpoint.clone() else { return };
        let label = match verb {
            Verb::Up => format!("Compose Up {}…", project.name),
            Verb::Down => format!("Compose Down {}…", project.name),
        };
        self.busy = Some(label.clone());
        tracing::info!(project = %project.name, ?verb, "docker compose");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let cancel = self.cancel.child_token();
        let job = IoRuntime::spawn(async move { compose::run(&endpoint, &project, verb, tx, cancel).await });
        cx.spawn(async move |this, cx| {
            let mut last = String::new();
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let mut got = false;
                while let Ok(line) = rx.try_recv() {
                    last = line;
                    got = true;
                }
                if got {
                    let shown = last.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.note = Some((shown, false));
                        this.refresh(cx);
                        cx.notify();
                    });
                }
                if job.is_finished() {
                    break;
                }
            }
            let r = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match r {
                    Ok(Ok(Some(0))) => {
                        this.note = None;
                        cx.emit(DockerEvent::Toast(format!("{} done.", label.trim_end_matches('…')), false));
                    }
                    Ok(Ok(code)) => {
                        let why =
                            if last.is_empty() { format!("exit code {}", code.unwrap_or(-1)) } else { last.clone() };
                        this.note = Some((format!("{} failed: {why}", label.trim_end_matches('…')), true));
                    }
                    Ok(Err(e)) => this.note = Some((e, true)),
                    Err(e) => this.note = Some((e.to_string(), true)),
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn compose_up(&mut self, _: &DockerComposeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.compose(Verb::Up, cx);
    }

    fn compose_down(&mut self, _: &DockerComposeDown, _: &mut Window, cx: &mut Context<Self>) {
        match self.compose_project() {
            Some(project) if self.endpoint.is_some() => {
                cx.emit(DockerEvent::ConfirmComposeDown { project: project.name })
            }
            _ => self.compose(Verb::Down, cx),
        }
    }

    /// After the confirmation modal.
    pub fn compose_down_confirmed(&mut self, cx: &mut Context<Self>) {
        self.compose(Verb::Down, cx);
    }

    // ---- rendering --------------------------------------------------------------------------

    fn state_color(state: State, theme: &Theme) -> Hsla {
        match state {
            State::Running => theme.success,
            State::Paused | State::Restarting => theme.warning_text,
            State::Dead => theme.danger,
            _ => theme.text_tertiary,
        }
    }

    fn hints(&self) -> &'static str {
        match self.current() {
            Some(Row::Stack(_)) => "↩ expand · s start/stop · r restart · u up · d down · g folder · l logs · t stats",
            Some(Row::StackChild(..) | Row::Container(_)) => {
                "↩ files · s start/stop · r restart · p pause · e exec · F8 remove · l logs · t stats · i inspect"
            }
            Some(Row::Image(_)) => "↩ files · ⇧↩ files in a new tab · . layers / inspect",
            Some(Row::Volume(_)) => "↩ files · ⇧↩ files in a new tab · i inspect",
            None => "⌘R refresh",
        }
    }
}

/// A table column. `width` 0 is the name column, which takes the room left.
struct Col {
    title: &'static str,
    width: f32,
    right: bool,
    /// Gives way first when the pane is narrow.
    soft: bool,
}

const fn col(title: &'static str, width: f32, right: bool, soft: bool) -> Col {
    Col { title, width, right, soft }
}

/// The columns of each section; rows and the header use the same widths, so they line up.
fn columns(section: Section, ports: bool) -> Vec<Col> {
    match section {
        Section::Stacks => vec![
            col("Name", 0., false, false),
            col("Status", 165., false, true),
            col("Image / folder", 200., false, true),
            col("CPU", 52., true, false),
            col("", 44., false, false),
            col("Memory", 68., true, false),
        ],
        Section::Containers => {
            let mut v =
                vec![col("Name", 0., false, false), col("Image", 170., false, true), col("Status", 165., false, true)];
            if ports {
                v.push(col("Ports", 100., false, true));
            }
            v.extend([col("CPU", 52., true, false), col("", 44., false, false), col("Memory", 68., true, false)]);
            v
        }
        Section::Images => vec![
            col("Repository:tag", 0., false, false),
            col("ID", 100., false, false),
            col("Size", 72., true, false),
            col("Created", 100., false, true),
            col("Used by", 100., false, true),
        ],
        Section::Volumes => vec![
            col("Name", 0., false, false),
            col("Driver", 60., false, true),
            col("Size", 72., true, false),
            col("Used by", 220., false, true),
            col("Project", 110., false, true),
        ],
    }
}

fn table_row() -> gpui::Div {
    div().w_full().flex_shrink_0().px_3().flex().items_center().gap_3()
}

/// The narrow first column: stack arrow and state dot.
fn lead_cell() -> gpui::Div {
    div().w(px(24.)).flex_shrink_0().flex().items_center()
}

fn col_cell(c: &Col) -> gpui::Div {
    let d = div().overflow_hidden().ellipsis();
    let d = if c.width == 0. {
        d.flex_1().min_w(px(110.))
    } else if c.soft {
        d.w(px(c.width)).flex_shrink().min_w(px(56.))
    } else {
        d.w(px(c.width)).flex_shrink_0()
    };
    if c.right { d.flex().justify_end() } else { d }
}

/// Anonymous volumes are named by a 64-character hex id: show its first 12 like `docker ps`.
pub(crate) fn short_volume(name: &str) -> String {
    if name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("{}…", &name[..12])
    } else {
        name.to_string()
    }
}

pub(crate) fn ago(unix: i64) -> String {
    let now = crate::format::now().timestamp();
    let s = (now - unix).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        86400..2_592_000 => plural(s / 86400, "day"),
        2_592_000..31_536_000 => plural(s / 2_592_000, "month"),
        _ => plural(s / 31_536_000, "year"),
    }
}

/// `1 day ago`, `3 days ago`.
fn plural(n: i64, unit: &str) -> String {
    if n == 1 { format!("1 {unit} ago") } else { format!("{n} {unit}s ago") }
}

pub(crate) fn rate(bytes_per_sec: f64) -> String {
    format!("{}/s", format::size(bytes_per_sec.max(0.0) as u64))
}

/// A tiny bar graph of recent values.
pub(crate) fn sparkline(values: &VecDeque<f32>, max: f32, width: usize, color: Hsla, height: f32) -> gpui::Div {
    let start = values.len().saturating_sub(width);
    let max = if max > 0.0 { max } else { values.iter().copied().fold(0.0f32, f32::max).max(1e-6) };
    let bars: Vec<gpui::Div> = values
        .iter()
        .skip(start)
        .map(|v| {
            let h = ((*v / max).clamp(0.0, 1.0) * height).max(1.0);
            div().w(px(2.)).h(px(h)).bg(color)
        })
        .collect();
    div().h(px(height)).flex().items_end().gap(px(1.)).children(bars)
}

impl Render for DockerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.contains_focused(window, cx);
        let snap = self.snapshot.clone();
        let stats = Arc::clone(&*self.stats.lock().unwrap());
        let section = self.section;
        let counts = [
            self.rows[0].iter().filter(|r| matches!(r, Row::Stack(_))).count(),
            self.rows[1].len(),
            self.rows[2].len(),
            self.rows[3].len(),
        ];
        let header = div()
            .flex_shrink_0()
            .px_3()
            .pt_2()
            .pb_1()
            .flex()
            .flex_col()
            .gap_1()
            .border_b_1()
            .border_color(theme.separator)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .children(Section::ALL.iter().enumerate().map(|(i, s)| {
                        let active = *s == section;
                        let s = *s;
                        div()
                            .id(SharedString::from(format!("docker-section-{i}")))
                            .px_2()
                            .py(px(2.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(active, |d| d.bg(theme.accent).text_color(theme.on_accent))
                            .when(!active, |d| d.text_color(theme.text_secondary).hover(|h| h.bg(theme.hover_bg)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(s.label())
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .when(!active, |d| d.text_color(theme.text_tertiary))
                                    .when(active, |d| d.opacity(0.75))
                                    .child(counts[i].to_string()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.set_section(s, cx)))
                    }))
                    .child(div().flex_1())
                    .when_some(self.project.clone(), |d, p| {
                        d.child(
                            div()
                                .id("docker-project-chip")
                                .px_2()
                                .py(px(1.))
                                .rounded(px(9.))
                                .bg(theme.key_bg)
                                .text_size(px(11.))
                                .cursor_pointer()
                                .child(format!("Project: {} ✕", p.name))
                                .on_click(cx.listener(|this, _, _, cx| this.clear_project_filter(cx))),
                        )
                    })
                    .child({
                        // An engine marked `danger = true` (SPEC §2.9) says so in red.
                        let danger = crate::config::AppConfig::config(cx).docker.is_danger(&self.engine_name);
                        div()
                            .px_2()
                            .py(px(1.))
                            .rounded(px(9.))
                            .bg(if danger { theme.danger.opacity(0.15) } else { theme.key_bg })
                            .text_size(px(11.))
                            .text_color(if danger { theme.danger } else { theme.text_secondary })
                            .child(if danger {
                                format!("docker: {} · DANGER", self.engine_name)
                            } else {
                                format!("docker: {}", self.engine_name)
                            })
                    })
                    .child(
                        div()
                            .id("docker-close")
                            .px_1()
                            .rounded(px(4.))
                            .text_size(px(13.))
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(|h| h.bg(theme.hover_bg).text_color(theme.text))
                            .child("✕")
                            // Back, handled by the pane: the view closes and the folder returns.
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Back), cx)),
                    ),
            );

        let rows: Arc<Vec<Row>> = Arc::new(self.rows().to_vec());
        let cursor = self.cursor();
        let sizes = self.volume_sizes.clone();
        let sizes_loading = self.sizes_loading;
        let expanded = self.expanded.clone();
        let any_ports = snap.containers.iter().any(|c| c.ports.iter().any(|p| p.public.is_some()));
        let cols: Arc<Vec<Col>> = Arc::new(columns(section, any_ports));
        let table_header = (!self.rows().is_empty()).then(|| {
            table_row()
                .h(px(22.))
                .text_size(px(11.))
                .text_color(theme.text_tertiary)
                .border_b_1()
                .border_color(theme.separator)
                .child(lead_cell())
                .children(cols.iter().map(|c| col_cell(c).child(c.title)))
        });
        let list = uniform_list("docker-rows", rows.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    let row = *rows.get(ix)?;
                    let solid = ix == cursor && focused;
                    let secondary = if solid { theme.on_accent } else { theme.text_secondary };
                    let text = |s: String| div().child(s).into_any_element();
                    let dim = |s: String| div().text_color(secondary).child(s).into_any_element();
                    let mono = |s: String| div().font_family(MONO_FONT).text_size(px(11.)).child(s).into_any_element();
                    let dot = |state: State| {
                        div().size(px(8.)).flex_shrink_0().rounded(px(4.)).bg(Self::state_color(state, &theme))
                    };
                    let graph = |h: Option<VecDeque<f32>>| match h {
                        Some(h) => sparkline(&h, 100.0, 20, if solid { theme.on_accent } else { theme.accent }, 12.)
                            .into_any_element(),
                        None => div().into_any_element(),
                    };
                    let live = |ids: &[String]| -> (Option<f64>, Option<u64>, Option<VecDeque<f32>>) {
                        let mut found = false;
                        let (mut cpu, mut mem) = (0.0, 0u64);
                        let mut hist = None;
                        for id in ids {
                            if let Some(t) = stats.get(id) {
                                found = true;
                                cpu += t.latest.cpu;
                                mem += t.latest.mem_used;
                                if ids.len() == 1 {
                                    hist = Some(t.cpu.clone());
                                }
                            }
                        }
                        if found { (Some(cpu), Some(mem), hist) } else { (None, None, None) }
                    };
                    let cpu_text = |c: Option<f64>| mono(c.map(|c| format!("{c:.1}%")).unwrap_or_default());
                    let mem_text = |m: Option<u64>| mono(m.map(format::size).unwrap_or_default());
                    let ports_of = |c: &Container| {
                        c.ports
                            .iter()
                            .filter_map(|p| p.public.map(|pub_| format!("{pub_}→{}", p.private)))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let (lead, values): (gpui::AnyElement, Vec<gpui::AnyElement>) = match row {
                        Row::Stack(si) => {
                            let s = &snap.stacks[si];
                            let (cpu, mem, _) = live(&s.containers);
                            let open = expanded.contains(&s.project);
                            let state = if s.running == s.containers.len() && s.running > 0 {
                                State::Running
                            } else if s.running > 0 {
                                State::Restarting
                            } else {
                                State::Exited
                            };
                            let lead = div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().w(px(10.)).text_size(px(10.)).child(if open { "▾" } else { "▸" }))
                                .child(dot(state))
                                .into_any_element();
                            let folder = s.working_dir.clone().map(|d| crate::workspace::tilde(&d)).unwrap_or_default();
                            (
                                lead,
                                vec![
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(s.project.clone())
                                        .into_any_element(),
                                    dim(format!("{} of {} running", s.running, s.containers.len())),
                                    dim(folder),
                                    cpu_text(cpu),
                                    div().into_any_element(),
                                    mem_text(mem),
                                ],
                            )
                        }
                        Row::StackChild(_, ci) => {
                            let c = &snap.containers[ci];
                            let (cpu, mem, hist) = live(std::slice::from_ref(&c.id));
                            let name = c.service.clone().unwrap_or_else(|| c.name.clone());
                            let lead = div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .w_full()
                                .child(dot(c.state))
                                .into_any_element();
                            (
                                lead,
                                vec![
                                    div().pl(px(14.)).child(name).into_any_element(),
                                    dim(c.status.clone()),
                                    dim(c.image.clone()),
                                    cpu_text(cpu),
                                    graph(hist),
                                    mem_text(mem),
                                ],
                            )
                        }
                        Row::Container(ci) => {
                            let c = &snap.containers[ci];
                            let (cpu, mem, hist) = live(std::slice::from_ref(&c.id));
                            let mut v = vec![text(c.name.clone()), dim(c.image.clone()), dim(c.status.clone())];
                            if any_ports {
                                v.push(dim(ports_of(c)));
                            }
                            v.extend([cpu_text(cpu), graph(hist), mem_text(mem)]);
                            (div().flex().justify_end().w_full().child(dot(c.state)).into_any_element(), v)
                        }
                        Row::Image(i) => {
                            let img = &snap.images[i];
                            (
                                div().into_any_element(),
                                vec![
                                    div()
                                        .when(img.tags.is_empty(), |d| d.italic())
                                        .child(img.label())
                                        .into_any_element(),
                                    div()
                                        .font_family(MONO_FONT)
                                        .text_size(px(11.))
                                        .text_color(secondary)
                                        .child(img.short_id().to_string())
                                        .into_any_element(),
                                    dim(format::size(img.size)),
                                    dim(ago(img.created)),
                                    dim(match img.containers {
                                        0 => "unused".to_string(),
                                        1 => "1 container".to_string(),
                                        n => format!("{n} containers"),
                                    }),
                                ],
                            )
                        }
                        Row::Volume(i) => {
                            let v = &snap.volumes[i];
                            let size = sizes
                                .as_ref()
                                .and_then(|s| s.get(&v.name).copied())
                                .or(v.size)
                                .map(format::size)
                                .unwrap_or_else(|| if sizes_loading { "…".into() } else { String::new() });
                            let used = match v.used_by.len() {
                                0 => "unused".to_string(),
                                1 => format!("{} at {}", v.used_by[0].0, v.used_by[0].1),
                                n => format!("{n} containers"),
                            };
                            (
                                div().into_any_element(),
                                vec![
                                    text(short_volume(&v.name)),
                                    dim(v.driver.clone()),
                                    dim(size),
                                    dim(used),
                                    dim(v.project().unwrap_or("").to_string()),
                                ],
                            )
                        }
                    };
                    let el = table_row()
                        .h(px(24.))
                        .text_size(px(12.))
                        .when(solid, |d| d.bg(theme.accent).text_color(theme.on_accent))
                        .when(ix == cursor && !focused, |d| d.bg(theme.cursor_inactive_bg))
                        .child(lead_cell().child(lead))
                        .children(cols.iter().zip(values).map(|(c, v)| col_cell(c).child(v)));
                    Some(el.into_any_element())
                })
                .collect()
        })
        .track_scroll(self.scrolls[section.index()].clone())
        .flex_1()
        .w_full();

        let empty_text = if let Some(e) = &self.error {
            Some(if e.starts_with("Can't reach") { e.clone() } else { format!("Docker error: {e}") })
        } else if !self.loaded {
            Some(format!("Connecting to {}…", self.engine_name))
        } else if self.rows().is_empty() {
            Some(match (section, &self.project) {
                (Section::Stacks, Some(p)) => {
                    format!("Nothing from “{}” is on this engine yet. Press u for Compose Up.", p.name)
                }
                (Section::Stacks, None) => "No Compose stacks on this engine.".into(),
                (Section::Containers, _) => "No containers.".into(),
                (Section::Images, _) => "No images.".into(),
                (Section::Volumes, _) => "No volumes.".into(),
            })
        } else {
            None
        };
        let body = match empty_text {
            Some(t) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(px(12.))
                .text_color(if self.error.is_some() { theme.danger } else { theme.text_tertiary })
                // Long messages wrap inside the pane instead of running past its edges.
                .child(div().w_full().max_w(px(440.)).text_center().child(t))
                .into_any_element(),
            None => list.into_any_element(),
        };
        let status = self.busy.clone().map(|b| (b, false)).or_else(|| self.note.clone());
        div()
            .key_context("DockerView")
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
            .on_action(cx.listener(Self::section1))
            .on_action(cx.listener(Self::section2))
            .on_action(cx.listener(Self::section3))
            .on_action(cx.listener(Self::section4))
            .on_action(cx.listener(Self::next_section))
            .on_action(cx.listener(Self::prev_section))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::logs))
            .on_action(cx.listener(Self::stats_tab))
            .on_action(cx.listener(Self::inspect))
            .on_action(cx.listener(Self::follow))
            .on_action(cx.listener(Self::filter_logs))
            .on_action(cx.listener(Self::log_times))
            .on_action(cx.listener(Self::expand))
            .on_action(cx.listener(Self::collapse))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_in_tab))
            .on_action(cx.listener(Self::go_to_folder))
            .on_action(cx.listener(Self::clear_project))
            .on_action(cx.listener(Self::refresh_action))
            .on_action(cx.listener(Self::toggle))
            .on_action(cx.listener(Self::restart))
            .on_action(cx.listener(Self::pause))
            .on_action(cx.listener(Self::remove))
            .on_action(cx.listener(Self::exec))
            .on_action(cx.listener(Self::compose_up))
            .on_action(cx.listener(Self::compose_down))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .child(header)
            .children(table_header)
            .child(body)
            .children(status.map(|(text, error)| {
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.separator)
                    .text_size(px(11.))
                    .text_color(if error { theme.danger } else { theme.text_secondary })
                    .overflow_hidden()
                    .ellipsis()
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
                    .child(format!("esc close · ← → sections · {}", self.hints())),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn anonymous_volumes_shorten() {
        let id = "d5203a6de16af5252b795f2b74eb6ca033157a9717d8dbc8bb324b163a5729de";
        assert_eq!(super::short_volume(id), "d5203a6de16a…");
        assert_eq!(super::short_volume("airlock_sovereign_data"), "airlock_sovereign_data");
    }
}
