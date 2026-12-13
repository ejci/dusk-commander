//! The main window: title bar, exactly two panes, and the footer hint bar (SPEC §3.1). It also
//! owns the window-wide pieces: the Detail tab's wiring, the Command Palette, First Launch,
//! the configuration banner, and session saving.

use std::sync::Arc;
use std::time::Duration;

use dusk_config::{Loaded, Severity, Value};
use dusk_core::search::SearchQuery;
use dusk_core::session::{self, Session};
use dusk_core::{IoRuntime, launch};
use dusk_vfs::{Vfs, VfsUri};
use gpui::{
    App, Bounds, Context, Entity, EntityId, FocusHandle, Focusable, Menu, MenuItem, SharedString, Subscription,
    SystemMenuType, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, size,
};

use crate::actions::*;
use crate::config::{self, AppConfig};
use crate::context_dialog::{ContextDialog, ContextEvent, FileDestination};
use crate::detail::DetailView;
use crate::jump::{self, Jump, JumpEvent, JumpMode};
use crate::keymap::display_chord;
use crate::ops::Ops;
use crate::palette::{Choice, Palette, PaletteEvent};
use crate::pane::{Pane, PaneStart};
use crate::search_prompt::{SearchPrompt, SearchPromptEvent, SearchRequest};
use crate::theme::Ellipsis;
use crate::theme::{Theme, UI_FONT};
use crate::welcome::{Welcome, WelcomeEvent};

/// How the window opens: configuration, starting tabs, and whether this is the first launch.
pub struct Startup {
    pub config: Loaded,
    pub left: PaneStart,
    pub right: PaneStart,
    pub right_active: bool,
    /// The saved window frame, if the session is being restored.
    pub window: Option<dusk_core::session::WindowFrame>,
}

pub struct Workspace {
    pub(crate) left: Entity<Pane>,
    pub(crate) right: Entity<Pane>,
    pub(crate) ops: Ops,
    /// The pane whose cursor the open Detail tab follows.
    detail_source: Option<EntityId>,
    pub(crate) palette: Option<(Entity<Palette>, Option<FocusHandle>, Subscription)>,
    /// Hosts from `~/.ssh/config`, read in the background whenever the palette opens; the
    /// palette shows what the last read found.
    ssh_hosts: Arc<Vec<String>>,
    welcome: Option<(Entity<Welcome>, Subscription)>,
    /// `Cmd+P` / `Cmd+Shift+G`, with the pane it acts on.
    jump: Option<(Entity<Jump>, Entity<Pane>, Subscription)>,
    /// `Cmd+Shift+F`, with the pane it searches.
    search_prompt: Option<(Entity<SearchPrompt>, Entity<Pane>, Subscription)>,
    batch_rename: Option<(Entity<crate::batch_rename::BatchRename>, Entity<Pane>, Subscription)>,
    /// The open Directory Compare, rescanned when a task finishes.
    dir_compare: Option<(gpui::WeakEntity<crate::dir_compare::DirCompareView>, Subscription)>,
    /// Copy as LLM Context (SPEC §2.6).
    context: Option<(Entity<ContextDialog>, Entity<Pane>, Subscription)>,
    last_search: Option<SearchRequest>,
    vfs: Arc<Vfs>,
    /// Docker (SPEC §2.5): the backends registered with `vfs`, and the open Docker view.
    pub(crate) docker: crate::docker_ws::DockerState,
    pub(crate) git: crate::git_ws::GitState,
    pub(crate) ai: crate::ai_ws::AiState,
    pub(crate) scripts: crate::scripts_ws::ScriptsState,
    pub(crate) tools: crate::tool_ws::ToolState,
    /// Terminal tabs in the drawer (SPEC §2.6, M11).
    pub(crate) term: crate::terminal_ws::TermState,
    /// `general.show_hidden` as last applied, so other config changes leave `⇧⌘.` alone.
    show_hidden: bool,
    /// What the Quick Look panel shows, while it's open (it follows the active pane).
    pub(crate) quick_look_shown: Option<(Vec<VfsUri>, usize)>,
    /// Custom commands streaming into the drawer (SPEC §2.6, M9).
    pub(crate) runner: crate::runner::Runner,
    /// The `[git]` settings last applied, to notice changes.
    git_config: dusk_config::Git,
    /// The configuration generation whose problems the user dismissed.
    banner_dismissed: u64,
    right_active: bool,
    full_disk_access: Option<bool>,
    save: Option<Task<()>>,
    /// The window's frame, kept for the session.
    frame: Option<dusk_core::session::WindowFrame>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    fn new(vfs: Arc<Vfs>, startup: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first_launch = !startup.config.config_exists;
        let left = cx.new(|cx| Pane::new(vfs.clone(), startup.left, cx));
        let right = cx.new(|cx| Pane::new(vfs.clone(), startup.right, cx));
        let subscriptions = vec![
            // Moving, resizing, zooming: saved with the session.
            cx.observe_window_bounds(window, |this, window, cx| {
                let frame = window_frame(window);
                if this.frame != frame {
                    this.frame = frame;
                    this.schedule_save(cx);
                }
            }),
            // Re-render when a pane changes (focus accent, Detail tab following, session save).
            cx.observe_in(&left, window, |this, pane, window, cx| this.pane_changed(pane, window, cx)),
            cx.observe_in(&right, window, |this, pane, window, cx| this.pane_changed(pane, window, cx)),
            cx.observe_window_appearance(window, |_, _, cx| {
                Theme::refresh(cx);
                crate::app_icon::apply(cx);
                cx.notify();
            }),
            cx.observe_global::<AppConfig>(|this: &mut Self, cx| {
                // A Tags column turned on reads the tags.
                for pane in [this.left.clone(), this.right.clone()] {
                    pane.update(cx, |p, cx| p.refresh_tags(cx));
                }
                // Git settings changed: read the status again (or drop it).
                let git = AppConfig::config(cx).git.clone();
                if this.git_config != git {
                    this.git_config = git;
                    for pane in [this.left.clone(), this.right.clone()] {
                        pane.update(cx, |p, cx| p.refresh_git(cx));
                    }
                }
                // Show hidden files: a change in Settings applies to the open tabs at once.
                let hidden = AppConfig::config(cx).general.show_hidden;
                if this.show_hidden != hidden {
                    this.show_hidden = hidden;
                    for pane in [this.left.clone(), this.right.clone()] {
                        pane.update(cx, |p, cx| p.set_show_hidden(hidden, cx));
                    }
                }
                let mb = AppConfig::config(cx).archives.scratch_cache_mb.max(0) as u64;
                this.vfs.archives().set_scratch_limit(mb << 20);
                this.docker.backends.set_scratch_limit(mb << 20);
                let program = std::path::PathBuf::from(&AppConfig::config(cx).ssh.program);
                let mut ssh = this.vfs.sftp().options();
                if ssh.program != program {
                    ssh.program = program;
                    this.vfs.sftp().set_options(ssh);
                }
                cx.notify();
            }),
            // Coming back from System Settings: check Full Disk Access again (SPEC §2.10).
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.check_full_disk_access(cx);
                }
            }),
        ];
        let focus = if startup.right_active { &right } else { &left };
        window.focus(&focus.focus_handle(cx));
        window.on_next_frame(|_, cx| {
            let t = dusk_core::metrics::since_process_start();
            tracing::info!(target: "duskc::perf", ms = dusk_core::metrics::ms(t), "first frame");
            // Building the menu bar takes about 9 ms (60 native items and the Services menu);
            // nobody can open a menu before the window shows, so it waits for the first frame.
            set_app_menus(cx);
        });
        cx.on_app_quit(|this, cx| {
            let session = this.session(cx);
            let docker = this.docker_quit_cleanup();
            async move {
                let _ = IoRuntime::spawn_blocking(move || session::save(&session)).await;
                docker.await;
            }
        })
        .detach();
        let scratch_mb = startup.config.config.archives.scratch_cache_mb.max(0) as u64;
        let mut this = Self {
            left,
            right,
            ops: Ops::new(cx),
            detail_source: None,
            palette: None,
            welcome: None,
            jump: None,
            search_prompt: None,
            batch_rename: None,
            dir_compare: None,
            context: None,
            last_search: None,
            docker: crate::docker_ws::DockerState::new(&vfs, scratch_mb << 20),
            git: Default::default(),
            ai: Default::default(),
            scripts: Default::default(),
            tools: Default::default(),
            term: Default::default(),
            show_hidden: startup.config.config.general.show_hidden,
            quick_look_shown: None,
            runner: Default::default(),
            git_config: AppConfig::config(cx).git.clone(),
            vfs,
            banner_dismissed: 0,
            right_active: startup.right_active,
            full_disk_access: None,
            ssh_hosts: Arc::default(),
            save: None,
            frame: window_frame(window),
            _subscriptions: subscriptions,
        };
        if first_launch {
            this.open_welcome(window, cx);
        } else {
            // Views the visible tabs showed at quit (Docker, Git, AI Config) open again.
            window.defer(cx, |window, cx| {
                if let Some(ws) = window.root::<Workspace>().flatten() {
                    ws.update(cx, |ws, cx| ws.restore_views(window, cx));
                }
            });
        }
        if crate::scenario::active() {
            crate::scenario::start(window, cx);
        }
        this.start_ssh_bridge(window, cx);
        this.refresh_ssh_hosts(cx);
        this.refresh_docker_engines(cx);
        this
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(vfs: Arc<Vfs>, startup: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(vfs, startup, window, cx)
    }

    /// Whether either pane is still listing its folder (UI snapshot scenarios).
    pub(crate) fn panes_loading(&self, cx: &App) -> bool {
        self.left.read(cx).is_loading() || self.right.read(cx).is_loading()
    }

    pub(crate) fn vfs_handle(&self) -> Arc<Vfs> {
        self.vfs.clone()
    }

    /// SSH plumbing (SPEC §2.3): the askpass bridge whose questions become dialogs, and
    /// redraws when a connection's state changes (pane badges).
    fn refresh_ssh_hosts(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
            let Ok(hosts) = IoRuntime::spawn_blocking(move || dusk_core::ssh_config::hosts(&home)).await else {
                return;
            };
            let _ = this.update(cx, |ws, cx| {
                if *ws.ssh_hosts != hosts {
                    ws.ssh_hosts = Arc::new(hosts);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_ssh_bridge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vfs = self.vfs.clone();
        cx.spawn_in(window, async move |this, cx| {
            let program = std::env::current_exe().unwrap_or_else(|_| "duskc".into());
            let started = IoRuntime::spawn(dusk_core::askpass::start(program)).await;
            let mut ssh = vfs.sftp().options();
            ssh.askpass_pending = false;
            let mut bridge = match started {
                Ok(Ok(b)) => b,
                other => {
                    if let Ok(Err(e)) = other {
                        tracing::warn!(error = %e, "askpass bridge unavailable; ssh prompts will fail");
                    }
                    vfs.sftp().set_options(ssh);
                    return;
                }
            };
            ssh.env = bridge.env.clone();
            vfs.sftp().set_options(ssh);
            while let Some(request) = bridge.requests.recv().await {
                if this.update_in(cx, |ws, window, cx| ws.ask_ssh(request, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut changes = self.vfs.sftp().subscribe();
        cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let alive = this.update(cx, |ws, cx| {
                    ws.left.update(cx, |_, cx| cx.notify());
                    ws.right.update(cx, |_, cx| cx.notify());
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The pane file operations act on. With focus in a Detail tab, that is the pane the
    /// preview belongs to, so `F5` still copies to the location underneath it.
    /// Reopens the views noted in the session over each pane's visible tab, then gives focus
    /// back to the pane that had it.
    fn restore_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = if self.right_active { self.right.clone() } else { self.left.clone() };
        for pane in [self.left.clone(), self.right.clone()] {
            let Some(view) = pane.update(cx, |p, _| p.take_restore_view()) else { continue };
            window.focus(&pane.focus_handle(cx));
            match view.as_str() {
                "git:changes" => self.open_git_changes(&OpenGitChanges, window, cx),
                "git:history" => self.open_git_history(&OpenGitHistory, window, cx),
                "ai" => self.open_ai_context(&OpenAiContext, window, cx),
                "scripts" => self.open_scripts(&OpenScripts, window, cx),
                "deps" | "brew" | "cleanup" | "ports" => {
                    if let Some(kind) = crate::tool_view::ToolKind::from_note(&view) {
                        self.open_tool(kind, window, cx);
                    }
                }
                v => {
                    if let Some(rest) = v.strip_prefix("docker:") {
                        let (engine, project) = match rest.strip_suffix(":project") {
                            Some(e) => (e, true),
                            None => (rest, false),
                        };
                        self.restore_docker_view(project, engine.to_string(), window, cx);
                    }
                }
            }
        }
        window.focus(&active.focus_handle(cx));
    }

    pub(crate) fn active_pane(&self, window: &Window, cx: &App) -> Entity<Pane> {
        if self.right.read(cx).detail_focused(window, cx) {
            return self.left.clone();
        }
        if self.left.read(cx).detail_focused(window, cx) {
            return self.right.clone();
        }
        if self.right.focus_handle(cx).contains_focused(window, cx) { self.right.clone() } else { self.left.clone() }
    }

    pub(crate) fn other(&self, pane: &Entity<Pane>) -> Entity<Pane> {
        if pane == &self.left { self.right.clone() } else { self.left.clone() }
    }

    /// `Tab`: to the other pane — into its Detail tab if it has one, and back out.
    fn switch_pane(&mut self, _: &SwitchPane, window: &mut Window, cx: &mut Context<Self>) {
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail_focused(window, cx) {
                let other = self.other(&pane);
                window.focus(&other.focus_handle(cx));
                cx.notify();
                return;
            }
        }
        let active = self.active_pane(window, cx);
        let target = self.other(&active);
        match target.read(cx).detail().cloned() {
            Some(detail) => window.focus(&detail.focus_handle(cx)),
            None => window.focus(&target.focus_handle(cx)),
        }
        cx.notify();
    }

    /// `Cmd+U`: the panes trade places; focus stays with the same pane.
    fn swap_panes(&mut self, _: &SwapPanes, _: &mut Window, cx: &mut Context<Self>) {
        std::mem::swap(&mut self.left, &mut self.right);
        cx.notify();
    }

    fn pane_changed(&mut self, pane: Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(need) = pane.update(cx, |p, _| p.take_password_request()) {
            self.ask_archive_password(pane.clone(), need, window, cx);
        }
        self.sync_detail(&pane, cx);
        self.docker_pane_changed(cx);
        self.git_pane_changed(cx);
        self.ai_pane_changed(cx);
        self.scripts_pane_changed(cx);
        self.tool_pane_changed(cx);
        self.terminal_pane_changed(&pane, window, cx);
        self.quick_look_follow(&pane, window, cx);
        self.services_follow(&pane, window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    // ---- Detail tab (SPEC §2.1) ---------------------------------------------------------

    /// `Cmd+Shift+V`: preview the active pane's cursor item in the other pane, or close it.
    fn toggle_preview(&mut self, _: &TogglePreview, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.active_pane(window, cx);
        let other = self.other(&source);
        if other.read(cx).detail().is_some() || source.read(cx).detail().is_some() {
            self.close_details(window, cx);
            return;
        }
        let fs = source.read(cx).fs();
        let detail = cx.new(|cx| DetailView::new(fs, cx));
        other.update(cx, |p, cx| p.set_detail(Some(detail), cx));
        self.detail_source = Some(source.entity_id());
        self.sync_detail(&source, cx);
        cx.notify();
    }

    fn close_detail(&mut self, _: &CloseDetail, window: &mut Window, cx: &mut Context<Self>) {
        self.close_details(window, cx);
    }

    /// Closes any Detail tab; focus goes back to the pane it belonged to.
    pub(crate) fn close_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut refocus = None;
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail().is_some() {
                if pane.read(cx).detail_focused(window, cx) || pane.focus_handle(cx).contains_focused(window, cx) {
                    refocus = Some(self.other(&pane));
                }
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
        self.detail_source = None;
        if let Some(pane) = refocus {
            window.focus(&pane.focus_handle(cx));
        }
        cx.notify();
    }

    /// Points the Detail tab at the source pane's cursor item.
    fn sync_detail(&mut self, changed: &Entity<Pane>, cx: &mut Context<Self>) {
        if self.detail_source != Some(changed.entity_id()) {
            return;
        }
        let other = self.other(changed);
        let Some(detail) = other.read(cx).detail().cloned() else {
            self.detail_source = None;
            return;
        };
        let (fs, target, line, breakdown) = {
            let p = changed.read(cx);
            (p.fs(), p.cursor_target().map(|t| t.uri), p.cursor_hit_line(), p.breakdown_items())
        };
        // `..` previews the current folder as a breakdown of its items' sizes (SPEC §2.2).
        match breakdown {
            Some((folder, items)) => detail.update(cx, |d, cx| d.show_breakdown(fs, folder, items, cx)),
            None => detail.update(cx, |d, cx| d.show_at(fs, target, line, cx)),
        }
    }

    // ---- Jump, Go to Location, Find in Files (M4) ----------------------------------------

    fn frecency_jump(&mut self, _: &FrecencyJump, window: &mut Window, cx: &mut Context<Self>) {
        self.open_jump(JumpMode::Jump, "", window, cx);
    }

    fn go_to_location(&mut self, _: &GoToLocation, window: &mut Window, cx: &mut Context<Self>) {
        self.open_jump(JumpMode::GoTo, "", window, cx);
    }

    /// Go to Location, starting from the active pane's folder (the "Open Path…" button of a
    /// stopped container: known paths open even where folders can't be listed).
    fn go_to_location_here(&mut self, _: &GoToLocationHere, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let mut text = crate::jump::pretty(pane.read(cx).location(), &crate::jump::home());
        if !text.ends_with('/') {
            text.push('/');
        }
        self.open_jump(JumpMode::GoTo, &text, window, cx);
    }

    /// Closes the active pane's SSH connection. Panes on that server go back to where they
    /// were before it (or the home folder); the next visit connects again.
    fn disconnect(&mut self, _: &Disconnect, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let Some(host) = pane.read(cx).location().ssh_host().map(str::to_string) else {
            self.toast("This pane isn't on a server.", false, cx);
            return;
        };
        for p in [self.left.clone(), self.right.clone()] {
            p.update(cx, |p, cx| p.leave_host(&host, cx));
        }
        let vfs = self.vfs.clone();
        let h = host.clone();
        IoRuntime::spawn(async move { vfs.sftp().disconnect(&h).await });
        self.toast(format!("Disconnected from {host}."), false, cx);
    }

    /// Go to Location, which takes `user@host[:path]` and `sftp://host/path` (SPEC §2.3).
    fn connect_to_server(&mut self, _: &ConnectToServer, window: &mut Window, cx: &mut Context<Self>) {
        self.open_jump(JumpMode::GoTo, "", window, cx);
    }

    pub(crate) fn overlay_open(&self) -> bool {
        self.palette.is_some()
            || self.welcome.is_some()
            || self.jump.is_some()
            || self.search_prompt.is_some()
            || self.batch_rename.is_some()
            || self.context.is_some()
    }

    fn open_jump(&mut self, mode: JumpMode, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let base = pane.read(cx).location().clone();
        let vfs = self.vfs.clone();
        let jump = cx.new(|cx| Jump::new(mode, vfs, base, initial, cx));
        let sub = cx.subscribe_in(&jump, window, |this, _, event: &JumpEvent, window, cx| {
            let Some((_, pane, _)) = this.jump.take() else { return };
            if let JumpEvent::Go { uri, focus } = event {
                let (uri, focus) = (uri.clone(), focus.clone());
                pane.update(cx, |p, cx| p.navigate(uri, focus, cx));
            }
            window.focus(&pane.focus_handle(cx));
            cx.notify();
        });
        window.focus(&jump.focus_handle(cx));
        self.jump = Some((jump, pane, sub));
        cx.notify();
    }

    fn copy_as_context(&mut self, _: &CopyAsContext, window: &mut Window, cx: &mut Context<Self>) {
        self.open_context(false, window, cx);
    }

    fn copy_as_context_last(&mut self, _: &CopyAsContextLast, window: &mut Window, cx: &mut Context<Self>) {
        self.open_context(true, window, cx);
    }

    /// Opens Copy as LLM Context for the active pane's selection, or the item under the cursor,
    /// or (on `..` or an empty folder) the whole folder.
    fn open_context(
        &mut self,
        quick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ContextDialog>> {
        if self.overlay_open() {
            return None;
        }
        let pane = self.active_pane(window, cx);
        let (base, mut targets, fs) = {
            let p = pane.read(cx);
            let targets: Vec<dusk_ai::Target> =
                p.targets().into_iter().map(|t| dusk_ai::Target { uri: t.uri, is_dir: t.is_dir }).collect();
            let fs: Arc<dyn dusk_vfs::FileSystem> = p.vfs();
            (p.location().clone(), targets, fs)
        };
        if targets.is_empty() {
            targets.push(dusk_ai::Target { uri: base.clone(), is_dir: true });
        }
        let other = self.other(&pane);
        let destination = {
            let o = other.read(cx);
            let fs = o.fs();
            fs.as_writable().is_some().then(|| FileDestination {
                fs,
                dir: o.location().clone(),
                // The folder's name keeps the button short; `~` for home.
                label: o
                    .location()
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| crate::jump::pretty(o.location(), &crate::jump::home()))
                    .into(),
            })
        };
        let dialog = cx.new(|cx| ContextDialog::new(fs, base, targets, destination, quick, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event: &ContextEvent, window, cx| {
            let Some((_, pane, _)) = this.context.take() else { return };
            window.focus(&pane.focus_handle(cx));
            if let ContextEvent::Done(message) = event {
                this.toast(message.clone(), false, cx);
            }
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx));
        self.context = Some((dialog.clone(), pane, sub));
        cx.notify();
        Some(dialog)
    }

    /// Palette: AI: Copy Context from Recipe…: pick one of the repository's Context Recipes
    /// (SPEC §2.6, M9), then the dialog opens on it.
    fn copy_context_recipe(&mut self, _: &CopyContextRecipe, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let Some(folder) = pane.read(cx).location().local_path().map(|p| p.to_path_buf()) else {
            self.toast("Context Recipes work in folders on this Mac.", true, cx);
            return;
        };
        let origin = window.focused(cx);
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            dusk_ai::recipes::load(&dusk_core::dirs::support_dir(), &folder)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(list) = job.await else { return };
            let _ = this.update_in(cx, |ws, window, cx| {
                if list.is_empty() {
                    ws.toast(
                        "No recipes in this repository yet: use “Save as Recipe…” in Copy as LLM Context.",
                        false,
                        cx,
                    );
                    return;
                }
                let items = list.iter().map(|r| (r.name.clone(), Some(r.paths.join(", ")))).collect();
                let palette = cx.new(|cx| crate::palette::Palette::chooser("Copy context from recipe…", items, cx));
                let sub = cx.subscribe_in(
                    &palette,
                    window,
                    move |this, _, event: &crate::palette::PaletteEvent, window, cx| {
                        let crate::palette::PaletteEvent::Dismissed(choice) = event;
                        let origin = this.palette.take().and_then(|(_, origin, _)| origin);
                        match &origin {
                            Some(f) => window.focus(f),
                            None => window.focus(&this.left.focus_handle(cx)),
                        }
                        if let Some(crate::palette::Choice::Item(i)) = choice
                            && let Some(recipe) = list.get(*i).cloned()
                            && let Some(dialog) = this.open_context(false, window, cx)
                        {
                            dialog.update(cx, |d, cx| d.apply_recipe(recipe, cx));
                        }
                        cx.notify();
                    },
                );
                window.focus(&palette.focus_handle(cx));
                ws.palette = Some((palette, origin, sub));
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Git hand-off (SPEC §2.4) ---------------------------------------------------------

    /// "Git: Open in Git App": the repository of the active pane's folder in the user's Git
    /// client, where every change happens (Dusk Commander only reads repositories).
    fn open_in_git_app(&mut self, _: &OpenInGitApp, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        // The status scan knows the repository; with Git status off, look for it here.
        let known = pane.read(cx).git_repo().map(|r| r.root);
        let folder = pane.read(cx).location().local_path().map(|p| p.to_path_buf());
        if known.is_none() && folder.is_none() {
            self.toast("This folder isn't in a Git repository.", true, cx);
            return;
        }
        let template = AppConfig::config(cx).git.app.clone();
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            let root = known
                .or_else(|| folder.as_deref().and_then(dusk_git::discover).map(|r| r.root))
                .ok_or_else(|| "This folder isn't in a Git repository.".to_string())?;
            dusk_git::app::open(&template, &root)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| match result {
                Ok(app) => this.toast(format!("Opened in {app}."), false, cx),
                Err(e) => this.toast(e, true, cx),
            });
        })
        .detach();
    }

    // ---- Terminal handoff and custom commands (SPEC §2.6) ------------------------------

    /// `Cmd+K T`: the configured terminal in the active pane's folder (inside an archive, the
    /// folder that holds it).
    fn open_in_terminal(&mut self, _: &OpenInTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let mut location = pane.read(cx).location().clone();
        while let dusk_vfs::VfsUri::Archive { container, .. } = location {
            location = container.up().map(|(dir, _)| dir).unwrap_or(*container);
        }
        let Some(dir) = location.local_path().map(|p| p.to_path_buf()) else {
            self.toast("Only local folders open in a terminal.", true, cx);
            return;
        };
        let app = dusk_config::Choice::as_str(AppConfig::config(cx).terminal.app);
        let job = dusk_core::IoRuntime::spawn_blocking(move || dusk_core::terminal::open(app, &dir));
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = job.await {
                let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
            }
        })
        .detach();
    }

    /// Runs `[[commands]]` entry `index` with the active pane's folder, selection and cursor.
    fn run_custom(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = AppConfig::config(cx).commands.get(index).cloned() else { return };
        let pane = self.active_pane(window, cx);
        let other = self.other(&pane);
        let local = |u: &dusk_vfs::VfsUri| u.local_path().map(|p| p.to_path_buf());
        let (dir, selected, file) = {
            let p = pane.read(cx);
            let targets = p.targets();
            let selected: Option<Vec<std::path::PathBuf>> = targets.iter().map(|t| local(&t.uri)).collect();
            (local(p.location()), selected, p.cursor_target().and_then(|t| local(&t.uri)))
        };
        let name = command.name.trim().to_string();
        let Some(selected) = selected else {
            self.toast(format!("“{name}” runs on local files only."), true, cx);
            return;
        };
        let values = dusk_core::custom_commands::Placeholders {
            dir: dir.clone(),
            target_dir: local(other.read(cx).location()),
            selected,
            file,
        };
        let argv = if command.shell {
            values.expand_shell(&command.run).map(|line| vec!["/bin/sh".into(), "-c".into(), line])
        } else {
            values.expand_argv(&command.argv)
        };
        let argv = match argv {
            Ok(a) => a,
            Err(e) => {
                self.toast(format!("“{name}”: {e}."), true, cx);
                return;
            }
        };
        let cwd = dir.unwrap_or_else(crate::jump::home);
        // The command line can hold paths the user selected; only the name is logged.
        tracing::info!(command = %name, "running custom command");
        // Output streams into a drawer tab (SPEC §2.6, M9 Command Runner).
        self.start_run(name, argv, cwd, cx);
    }

    /// File Compare (`Cmd+K F`, SPEC §2.2): the cursor file of the left pane against the
    /// right pane's, side by side in a Detail tab over the other pane.
    fn compare_files(&mut self, _: &CompareFiles, window: &mut Window, cx: &mut Context<Self>) {
        use dusk_core::compare::Side;
        if self.overlay_open() {
            return;
        }
        let side = |pane: &Entity<Pane>, cx: &App| {
            let p = pane.read(cx);
            p.cursor_target().filter(|t| !t.is_dir).map(|t| Side { fs: p.fs(), uri: t.uri })
        };
        let (Some(left), Some(right)) = (side(&self.left, cx), side(&self.right, cx)) else {
            self.toast("Put the cursor on a file in each pane to compare them.", true, cx);
            return;
        };
        let source = self.active_pane(window, cx);
        self.close_details(window, cx);
        let other = self.other(&source);
        let detail = cx.new(|cx| {
            let mut d = DetailView::new(left.fs.clone(), cx);
            d.show_compare(left, right, cx);
            d
        });
        other.update(cx, |p, cx| p.set_detail(Some(detail), cx));
        // A comparison stays put: it doesn't follow the cursor.
        self.detail_source = None;
        window.focus(&source.focus_handle(cx));
        cx.notify();
    }

    /// Directory Compare (`Cmd+K C`, SPEC §2.2): the folders of both panes, item by item, in a
    /// Detail tab over the other pane. Sync goes through a confirmation and the transfer queue.
    fn compare_directories(&mut self, _: &CompareDirectories, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dir_compare::{DirCompareEvent, DirCompareView};
        use dusk_core::compare::Side;
        if self.overlay_open() {
            return;
        }
        let side = |pane: &Entity<Pane>, cx: &App| {
            let p = pane.read(cx);
            (!p.is_search() && p.is_ready()).then(|| Side { fs: p.fs(), uri: p.location().clone() })
        };
        let (Some(left), Some(right)) = (side(&self.left, cx), side(&self.right, cx)) else {
            self.toast("Open a folder in each pane to compare them.", true, cx);
            return;
        };
        if left.uri == right.uri {
            self.toast("Both panes show the same folder.", true, cx);
            return;
        }
        let home = crate::jump::home();
        let labels = (display_location(&left.uri, &home), display_location(&right.uri, &home));
        let tolerance =
            std::time::Duration::from_secs(AppConfig::config(cx).file_operations.compare_mtime_tolerance.max(0) as u64);
        let source = self.active_pane(window, cx);
        self.close_details(window, cx);
        let other = self.other(&source);
        let (left_fs, right_fs) = (left.fs.clone(), right.fs.clone());
        let view = cx.new(|cx| DirCompareView::new(left, right, labels, tolerance, cx));
        let sub = cx.subscribe_in(&view, window, move |this, _, event: &DirCompareEvent, window, cx| {
            let DirCompareEvent::Sync(items) = event;
            let from = this.active_pane(window, cx);
            this.confirm_sync(items.clone(), left_fs.clone(), right_fs.clone(), from, window, cx);
        });
        let detail = cx.new(|cx| {
            let mut d = DetailView::new(source.read(cx).fs(), cx);
            d.show_dir_compare(view.clone(), cx);
            d
        });
        other.update(cx, |p, cx| p.set_detail(Some(detail), cx));
        self.detail_source = None;
        self.dir_compare = Some((view.downgrade(), sub));
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    /// After a task finishes: an open Directory Compare compares again.
    pub(crate) fn rescan_dir_compare(&mut self, cx: &mut Context<Self>) {
        match self.dir_compare.as_ref().and_then(|(v, _)| v.upgrade()) {
            Some(view) => view.update(cx, |v, cx| v.rescan(cx)),
            None => self.dir_compare = None,
        }
    }

    /// Batch Rename (`Cmd+K N`, SPEC §2.2) on the selection, or the item under the cursor.
    fn batch_rename_items(&mut self, _: &BatchRenameItems, window: &mut Window, cx: &mut Context<Self>) {
        use crate::batch_rename::{BatchRename, BatchRenameEvent};
        if self.overlay_open() || self.ops.modal.is_some() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let (fs, location, search, case_sensitive) = {
            let p = pane.read(cx);
            (p.fs(), p.location().clone(), p.is_search(), p.capabilities().case_sensitive)
        };
        if search || fs.as_writable().is_none() {
            self.toast("Items here can't be renamed.", true, cx);
            return;
        }
        let (items, existing) = pane.read(cx).rename_items();
        if items.is_empty() {
            return;
        }
        let parent = location.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let remote = !location.is_local();
        let danger_host = {
            let cfg = crate::config::AppConfig::config(cx);
            location
                .docker_object()
                .and_then(|(_, engine, _)| cfg.docker.is_danger(engine).then(|| engine.to_string()))
                .or_else(|| location.ssh_host().and_then(|h| cfg.ssh.is_danger(h).then(|| h.to_string())))
        };
        let dialog = cx.new(|cx| BatchRename::new(items, existing, parent, case_sensitive, remote, danger_host, cx));
        let sub = cx.subscribe_in(&dialog, window, move |this, _, event: &BatchRenameEvent, window, cx| {
            let Some((_, pane, _)) = this.batch_rename.take() else { return };
            window.focus(&pane.focus_handle(cx));
            if let BatchRenameEvent::Apply(plan) = event {
                let (plan, fs, dir) = (plan.clone(), fs.clone(), location.clone());
                let count = plan.iter().filter(|p| p.will_rename()).count();
                let job = IoRuntime::spawn(async move {
                    let w = fs.as_writable().expect("checked writable");
                    dusk_core::batch_rename::apply(w, &dir, &plan, Default::default()).await
                });
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(applied) = job.await else { return };
                    let _ = this.update_in(cx, |ws, _, cx| {
                        let label = format!("Rename {count} item{}", if count == 1 { "" } else { "s" });
                        ws.record_undo(label, applied.undo, cx);
                        match applied.failed.first() {
                            None => ws.toast(
                                format!(
                                    "Renamed {} item{}.",
                                    applied.renamed,
                                    if applied.renamed == 1 { "" } else { "s" }
                                ),
                                false,
                                cx,
                            ),
                            Some((name, e)) => ws.toast(
                                format!(
                                    "Renamed {}; {} couldn't be renamed (“{}”: {e}).",
                                    applied.renamed,
                                    applied.failed.len(),
                                    name.to_string_lossy()
                                ),
                                true,
                                cx,
                            ),
                        }
                        pane.update(cx, |p, cx| p.refresh(None, cx));
                    });
                })
                .detach();
            }
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx));
        self.batch_rename = Some((dialog, pane, sub));
        cx.notify();
    }

    fn content_search(&mut self, _: &ContentSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search_prompt(None, window, cx);
    }

    /// Spotlight name search (SPEC M8): the Find prompt with "Names" on.
    fn find_by_name(&mut self, _: &FindByName, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search_prompt(Some(true), window, cx);
    }

    fn open_search_prompt(&mut self, names: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        let folder: SharedString = crate::jump::pretty(pane.read(cx).location(), &crate::jump::home()).into();
        let last = self.last_search.as_ref();
        let prompt = cx.new(|cx| SearchPrompt::new(folder, last, names, cx));
        let sub = cx.subscribe_in(&prompt, window, |this, _, event: &SearchPromptEvent, window, cx| {
            let Some((_, pane, _)) = this.search_prompt.take() else { return };
            window.focus(&pane.focus_handle(cx));
            if let SearchPromptEvent::Start(request) = event {
                let config = &AppConfig::config(cx).search;
                let query = SearchQuery {
                    pattern: request.pattern.clone(),
                    regex: request.regex,
                    match_case: request.match_case,
                    include_hidden: pane.read(cx).shows_hidden(),
                    respect_ignore_files: config.respect_ignore_files,
                    max_file_size: (config.max_file_size_mb.max(0) as u64) << 20,
                    names: request.names,
                };
                this.last_search = Some(SearchRequest {
                    pattern: request.pattern.clone(),
                    regex: request.regex,
                    match_case: request.match_case,
                    names: request.names,
                });
                pane.update(cx, |p, cx| p.open_search(query, cx));
                // Search results preview in the other pane (SPEC §3.2), unless turned off.
                let other = this.other(&pane);
                let open = AppConfig::config(cx).panes.auto_detail;
                if open && other.read(cx).detail().is_none() && pane.read(cx).detail().is_none() {
                    let fs = pane.read(cx).fs();
                    let detail = cx.new(|cx| DetailView::new(fs, cx));
                    other.update(cx, |p, cx| p.set_detail(Some(detail), cx));
                }
                if other.read(cx).detail().is_some() {
                    this.detail_source = Some(pane.entity_id());
                    this.sync_detail(&pane, cx);
                }
            }
            cx.notify();
        });
        window.focus(&prompt.focus_handle(cx));
        self.search_prompt = Some((prompt, pane, sub));
        cx.notify();
    }

    // ---- Command Palette ----------------------------------------------------------------

    fn command_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette_with("", window, cx);
    }

    /// The Command Palette, starting with `query` typed.
    pub(crate) fn open_palette_with(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let origin = window.focused(cx);
        // Hosts from ~/.ssh/config, then servers visited before (most used first).
        let mut list: Vec<String> = self.ssh_hosts.to_vec();
        for (uri, _) in dusk_core::frecency::ranked() {
            if let VfsUri::Sftp { host, .. } = uri
                && !list.contains(&host)
            {
                list.push(host);
            }
        }
        let hosts = Arc::new(list);
        self.refresh_ssh_hosts(cx);
        let engines = self.docker.engines.clone();
        self.refresh_docker_engines(cx);
        let palette = cx.new(|cx| {
            let mut p = Palette::new(origin.as_ref(), &hosts, &engines, window, cx);
            if !query.is_empty() {
                p.set_query(query, cx);
            }
            p
        });
        let sub = cx.subscribe_in(&palette, window, move |this, _, event: &PaletteEvent, window, cx| {
            let PaletteEvent::Dismissed(command) = event;
            let command = *command;
            let origin = this.palette.take().and_then(|(_, origin, _)| origin);
            match &origin {
                Some(f) => window.focus(f),
                None => window.focus(&this.left.focus_handle(cx)),
            }
            match command {
                Some(Choice::Builtin(command)) => {
                    // Dispatch once focus is back where the palette was opened from.
                    let action = (command.action)();
                    window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
                }
                Some(Choice::Custom(index)) => {
                    let ws = cx.entity();
                    window.defer(cx, move |window, cx| ws.update(cx, |ws, cx| ws.run_custom(index, window, cx)));
                }
                // Only choosers (Open With) have items; they handle their own choice.
                Some(Choice::Item(_)) => {}
                Some(Choice::Engine(index)) => {
                    let ws = cx.entity();
                    window.defer(cx, move |window, cx| ws.update(cx, |ws, cx| ws.use_docker_engine(index, window, cx)));
                }
                Some(Choice::Connect(index)) => {
                    if let Some(host) = hosts.get(index) {
                        // No path: the pane resolves the login folder.
                        let uri = VfsUri::sftp(host.clone(), dusk_vfs::VfsPath::from_bytes(""));
                        let pane = this.active_pane(window, cx);
                        pane.update(cx, |p, cx| p.navigate(uri, None, cx));
                    }
                }
                None => {}
            }
            cx.notify();
        });
        window.focus(&palette.focus_handle(cx));
        self.palette = Some((palette, origin, sub));
        cx.notify();
    }

    // ---- First Launch -------------------------------------------------------------------

    fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let welcome = cx.new(Welcome::new);
        let sub = cx.subscribe_in(&welcome, window, |this, _, event: &WelcomeEvent, window, cx| {
            let WelcomeEvent::Finished(answers) = event;
            let changes = vec![
                ("keymap.profile", Value::Str(dusk_config::Choice::as_str(answers.profile).into())),
                ("general.start_left", Value::Str(answers.start_left.clone())),
                ("general.start_right", Value::Str(answers.start_right.clone())),
            ];
            let ws = cx.entity().downgrade();
            config::update_many(changes, cx, move |result, cx| {
                if let Err(e) = result {
                    let _ = ws.update(cx, |ws, cx| ws.ops_toast(format!("Couldn't save your settings: {e}"), true, cx));
                }
            });
            this.welcome = None;
            // The folders picked for the first time apply now, not at the next launch.
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into());
            for (pane, text) in [(this.left.clone(), &answers.start_left), (this.right.clone(), &answers.start_right)] {
                let text = text.trim();
                let path = match text.strip_prefix('~') {
                    Some(rest) => home.join(rest.trim_start_matches('/')),
                    None => std::path::PathBuf::from(text),
                };
                if !text.is_empty() && path.is_absolute() {
                    let uri = dusk_vfs::VfsUri::local(path.as_path());
                    if pane.read(cx).location() != &uri {
                        pane.update(cx, |p, cx| p.navigate(uri, None, cx));
                    }
                }
            }
            window.focus(&this.left.focus_handle(cx));
            cx.notify();
        });
        window.focus(&welcome.focus_handle(cx));
        self.welcome = Some((welcome, sub));
        cx.notify();
    }

    fn show_welcome(&mut self, _: &ShowWelcome, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.is_none() {
            self.open_welcome(window, cx);
        }
    }

    fn check_full_disk_access(&mut self, cx: &mut Context<Self>) {
        if let Some((welcome, _)) = &self.welcome {
            welcome.update(cx, |w, cx| w.check_access(cx));
        }
        let job = IoRuntime::spawn_blocking(launch::has_full_disk_access);
        cx.spawn(async move |this, cx| {
            let granted = job.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                let newly = granted && this.full_disk_access == Some(false);
                this.full_disk_access = Some(granted);
                if newly {
                    for pane in [this.left.clone(), this.right.clone()] {
                        pane.update(cx, |p, cx| p.reload_access_errors(cx));
                    }
                }
            });
        })
        .detach();
    }

    fn about(&mut self, _: &About, _: &mut Window, _: &mut Context<Self>) {
        dusk_core::launch::show_about(env!("CARGO_PKG_VERSION"));
    }

    fn install_command_line_tool(&mut self, _: &InstallCommandLineTool, _: &mut Window, cx: &mut Context<Self>) {
        let job = IoRuntime::spawn_blocking(|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            launch::install_command_line_tool(&exe)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.ops_toast("Installed: `duskc` now opens Dusk Commander from a terminal.".into(), false, cx)
                }
                Err(e) if e == "Cancelled" => {}
                Err(e) => this.ops_toast(format!("The command-line tool wasn't installed: {e}"), true, cx),
            });
        })
        .detach();
    }

    fn ops_toast(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        self.toast(text, error, cx);
    }

    // ---- session restore (SPEC §2.1) ----------------------------------------------------

    fn session(&self, cx: &App) -> Session {
        Session::new(self.left.read(cx).session(cx), self.right.read(cx).session(cx), self.right_active)
            .with_window(self.frame)
    }

    /// Saves the session half a second after the last change.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let Ok(session) = this.update(cx, |this, cx| this.session(cx)) else { return };
            let result = IoRuntime::spawn_blocking(move || session::save(&session)).await;
            if let Ok(Err(e)) = result {
                tracing::warn!(error = %e, "could not save the session");
            }
        }));
    }

    // ---- rendering ----------------------------------------------------------------------

    fn render_titlebar(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active_pane(window, cx);
        let uri = active.read(cx).location().clone();
        let location: SharedString = display_location(&uri, &jump::home()).into();
        div()
            .h(px(38.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .relative()
            .bg(theme.titlebar_bg)
            .border_b_1()
            .border_color(theme.border)
            .id("titlebar")
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .child(
                div().flex().items_baseline().gap_2().child(
                    // Click copies the path; double-click opens Go to Location with it, ready
                    // to edit or paste over.
                    div()
                        .id("titlebar-path")
                        .px_1p5()
                        .rounded(px(4.))
                        .py_0p5()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .hover(|s| s.bg(theme.hover_bg))
                        .cursor_pointer()
                        .child(location.clone())
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if event.click_count() >= 2 {
                                this.open_jump(JumpMode::GoTo, &location, window, cx);
                            } else if dusk_core::clipboard::write_paths(std::slice::from_ref(&uri)) {
                                this.toast("Path copied", false, cx);
                            }
                        })),
                ),
            )
    }

    /// Configuration problems (SPEC §2.10): the file with an error is not applied, and this
    /// says so with the line, until it is fixed or dismissed.
    fn render_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = AppConfig::get(cx);
        if state.generation == self.banner_dismissed {
            return None;
        }
        let problems: Vec<_> = state.loaded.problems.iter().filter(|p| p.severity != Severity::Notice).collect();
        let keymap = &state.keymap.warnings;
        if problems.is_empty() && keymap.is_empty() {
            return None;
        }
        let errors = problems.iter().any(|p| p.severity == Severity::Error);
        let headline = if errors {
            "A configuration file has an error. Dusk Commander keeps using the last valid settings until it's fixed."
        } else {
            "Some settings were ignored."
        };
        let mut lines: Vec<SharedString> = problems.iter().map(|p| p.summary().into()).collect();
        lines.extend(keymap.iter().map(|w| SharedString::from(format!("keymap.toml: {w}"))));
        let more = lines.len().saturating_sub(4);
        lines.truncate(4);
        let generation = state.generation;
        Some(
            div()
                .flex()
                .gap_3()
                .px_3()
                .py_2()
                .flex_shrink_0()
                .bg(theme.warning_bg)
                .border_b_1()
                .border_color(theme.warning_border)
                .text_color(theme.warning_text)
                .text_size(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(headline))
                        .children(lines.into_iter().map(|l| div().ellipsis().child(l)))
                        .when(more > 0, |d| d.child(format!("and {more} more (see Settings)"))),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(
                            banner_button("open-config", "Open config.toml", theme)
                                .on_click(|_, _, cx| config::open_config_file(cx)),
                        )
                        .child(banner_button("dismiss-banner", "Dismiss", theme).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.banner_dismissed = generation;
                                cx.notify();
                            },
                        ))),
                )
                .into_any_element(),
        )
    }

    /// The key bar: one equal-width button per common command, spanning the window. Each shows
    /// the active keymap profile's shortcut for it and runs the command when clicked.
    fn render_footer(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.active_pane(window, cx).focus_handle(cx);
        let commands: [(&'static str, MakeAction); 9] = [
            ("Other pane", || Box::new(SwitchPane)),
            ("Open", || Box::new(Open)),
            ("Select", || Box::new(ToggleSelect)),
            ("Preview", || Box::new(TogglePreview)),
            ("Copy", || Box::new(CopyToTarget)),
            ("Move", || Box::new(MoveToTarget)),
            ("New folder", || Box::new(NewFolder)),
            ("Trash", || Box::new(MoveToTrash)),
            ("Commands", || Box::new(CommandPalette)),
        ];
        let buttons = commands.into_iter().enumerate().map(|(i, (label, action))| {
            // The simplest chord bound to it (`↩` rather than `⌘↓` for Open); on a tie, the one
            // with the highest precedence.
            let key = window
                .bindings_for_action_in(action().as_ref(), &focus)
                .into_iter()
                .rev()
                .min_by_key(|b| {
                    let mods: usize = b
                        .keystrokes()
                        .iter()
                        .map(|k| {
                            let m = &k.inner().modifiers;
                            [m.control, m.alt, m.shift, m.platform, m.function].iter().filter(|on| **on).count()
                        })
                        .sum();
                    (b.keystrokes().len(), mods)
                })
                .map(|b| SharedString::from(display_chord(&b)));
            div()
                .id(("key-bar", i))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .gap_1p5()
                .px_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .bg(theme.titlebar_bg)
                .hover(|s| s.bg(theme.hover_bg))
                .active(|s| s.bg(theme.key_bg))
                .cursor_pointer()
                .children(key.map(|k| {
                    div().flex_shrink_0().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.accent).child(k)
                }))
                .child(div().min_w_0().overflow_hidden().ellipsis().child(label))
                .on_click(move |_, window, cx| window.dispatch_action(action(), cx))
        });
        div()
            .h(px(26.))
            .flex_shrink_0()
            .flex()
            .gap(px(1.))
            .bg(theme.border)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.5))
            .text_color(theme.text_secondary)
            .children(buttons)
            .children(
                self.render_task_pill(theme, cx)
                    .map(|pill| div().flex_shrink_0().flex().items_center().px_2().bg(theme.titlebar_bg).child(pill)),
            )
    }

    fn render_overlay(&self, child: impl IntoElement, theme: &Theme) -> impl IntoElement {
        div().absolute().inset_0().flex().flex_col().items_center().pt(px(90.)).bg(theme.overlay).occlude().child(child)
    }
}

/// A local path with the home folder as `~`.
pub(crate) fn tilde(path: &str) -> String {
    let home = crate::jump::home();
    let home = home.to_string_lossy();
    match path.strip_prefix(home.as_ref()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// A location as people read it: `~/src/duskc`, or `~/a.zip › docs` inside an archive.
fn display_location(uri: &VfsUri, home: &std::path::Path) -> String {
    match uri {
        VfsUri::Archive { container, path, .. } => {
            let inner = path.to_string_lossy();
            let inner = inner.trim_matches('/');
            if inner.is_empty() {
                display_location(container, home)
            } else {
                format!("{} › {}", display_location(container, home), inner.replace('/', " › "))
            }
        }
        _ => jump::pretty(uri, home),
    }
}

/// Builds a fresh action each time it is needed (actions are boxed and consumed).
type MakeAction = fn() -> Box<dyn gpui::Action>;

fn banner_button(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_color(theme.warning_border)
        .hover(|s| s.bg(theme.hover_bg))
        .child(label)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        self.right_active = self.active_pane(window, cx) == self.right;
        let modal = self.render_modal(&theme, cx);
        let drawer = self.render_drawer(&theme, window, cx);
        let toasts = self.render_toasts(&theme);
        let banner = self.render_banner(&theme, cx);
        let palette = self.palette.as_ref().map(|(p, _, _)| p.clone());
        let welcome = self.welcome.as_ref().map(|(w, _)| w.clone());
        let jump = self.jump.as_ref().map(|(j, _, _)| j.clone());
        let search_prompt = self.search_prompt.as_ref().map(|(s, _, _)| s.clone());
        let context = self.context.as_ref().map(|(c, _, _)| c.clone());
        let batch_rename = self.batch_rename.as_ref().map(|(b, _, _)| b.clone());
        div()
            .key_context("Workspace")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .bg(theme.window_bg)
            .text_color(theme.text)
            .on_action(cx.listener(Self::switch_pane))
            .on_action(cx.listener(Self::swap_panes))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(cx.listener(Self::copy_to_target))
            .on_action(cx.listener(Self::move_to_target))
            .on_action(cx.listener(Self::rename_item))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::move_to_trash))
            .on_action(cx.listener(Self::delete_permanently))
            .on_action(cx.listener(Self::copy_files))
            .on_action(cx.listener(Self::copy_paths))
            .on_action(cx.listener(Self::paste_files))
            .on_action(cx.listener(Self::paste_move_files))
            .on_action(cx.listener(Self::toggle_drawer))
            .on_action(cx.listener(Self::show_tasks))
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::close_terminal_tab))
            .on_drag_move(cx.listener(|ws, e: &gpui::DragMoveEvent<crate::ops::DrawerResize>, _, cx| {
                // Above the 24 px footer; at least a few lines, and the panes keep 160 px.
                let height = f32::from(e.bounds.bottom() - e.event.position.y) - 24.;
                let max = f32::from(e.bounds.size.height) - 24. - 160.;
                ws.ops.drawer_height = height.clamp(120., max.max(120.));
                cx.notify();
            }))
            .on_action(cx.listener(Self::stop_run))
            .on_action(cx.listener(Self::copy_context_recipe))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::close_detail))
            .on_action(cx.listener(Self::command_palette))
            .on_action(cx.listener(Self::frecency_jump))
            .on_action(cx.listener(Self::go_to_location))
            .on_action(cx.listener(Self::connect_to_server))
            .on_action(cx.listener(Self::disconnect))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::batch_rename_items))
            .on_action(cx.listener(Self::compare_files))
            .on_action(cx.listener(Self::compare_directories))
            .on_action(cx.listener(Self::open_docker))
            .on_action(cx.listener(Self::quick_look))
            .on_action(cx.listener(Self::reveal_in_finder))
            .on_action(cx.listener(Self::open_with))
            .on_action(cx.listener(Self::change_default_app))
            .on_action(cx.listener(Self::edit_tags))
            .on_action(cx.listener(Self::filter_by_tag))
            .on_action(cx.listener(Self::download_now))
            .on_action(cx.listener(Self::free_up_space))
            .on_action(cx.listener(Self::remove_quarantine))
            .on_action(cx.listener(Self::get_info))
            .on_action(cx.listener(Self::share_items))
            .on_action(cx.listener(Self::docker_show_all))
            .on_action(cx.listener(Self::docker_switch_engine))
            .on_action(cx.listener(|ws, _: &ToggleChangedFiles, window, cx| {
                let pane = ws.active_pane(window, cx);
                match pane.update(cx, |p, cx| p.toggle_changed_only(cx)) {
                    Ok(true) => ws.toast("Showing changed files only.", false, cx),
                    Ok(false) => ws.toast("Showing all files.", false, cx),
                    Err(why) => ws.toast(why, true, cx),
                }
            }))
            .on_action(cx.listener(Self::open_in_git_app))
            .on_action(cx.listener(Self::open_git_changes))
            .on_action(cx.listener(Self::open_ai_context))
            .on_action(cx.listener(Self::open_scripts))
            .on_action(
                cx.listener(|ws, _: &OpenDependencies, w, cx| ws.open_tool(crate::tool_view::ToolKind::Deps, w, cx)),
            )
            .on_action(cx.listener(|ws, _: &OpenHomebrew, w, cx| ws.open_tool(crate::tool_view::ToolKind::Brew, w, cx)))
            .on_action(
                cx.listener(|ws, _: &OpenCleanup, w, cx| ws.open_tool(crate::tool_view::ToolKind::Cleanup, w, cx)),
            )
            .on_action(cx.listener(|ws, _: &OpenPorts, w, cx| ws.open_tool(crate::tool_view::ToolKind::Ports, w, cx)))
            .on_action(cx.listener(Self::go_to_location_here))
            .on_action(cx.listener(Self::compose_up_here))
            .on_action(cx.listener(Self::compose_down_here))
            .on_action(cx.listener(Self::git_branches))
            .on_action(cx.listener(Self::git_worktrees))
            .on_action(cx.listener(|ws, _: &TogglePreviewInfo, _, cx| {
                // The open preview (either pane's Detail tab) flips between content and info.
                for pane in [ws.left.clone(), ws.right.clone()] {
                    if let Some(d) = pane.read(cx).detail().cloned() {
                        d.update(cx, |d, cx| d.toggle_info(cx));
                    }
                }
            }))
            .on_action(cx.listener(Self::open_git_history))
            .on_action(cx.listener(|ws, _: &ToggleFolderSizes, window, cx| {
                let pane = ws.active_pane(window, cx);
                pane.update(cx, |p, cx| p.toggle_folder_sizes(cx));
                let on = pane.read(cx).shows_folder_sizes();
                ws.toast(if on { "Folder sizes on for this tab." } else { "Folder sizes off." }, false, cx);
            }))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::content_search))
            .on_action(cx.listener(Self::find_by_name))
            .on_action(cx.listener(Self::copy_as_context))
            .on_action(cx.listener(Self::copy_as_context_last))
            .on_action(cx.listener(Self::open_in_terminal))
            .on_action(cx.listener(Self::enter_archive_password))
            .on_action(cx.listener(Self::show_welcome))
            .on_action(cx.listener(Self::report_bug))
            .on_action(cx.listener(Self::install_command_line_tool))
            .on_action(cx.listener(Self::about))
            .child(self.render_titlebar(&theme, window, cx))
            .children(banner)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().child(self.left.clone()))
                    .child(div().w(px(1.)).h_full().bg(theme.border))
                    .child(div().flex_1().min_w_0().h_full().child(self.right.clone())),
            )
            .children(drawer)
            .child(self.render_footer(&theme, window, cx))
            .children(toasts)
            .children(modal)
            .children(palette.map(|p| self.render_overlay(p, &theme)))
            .children(welcome.map(|w| self.render_overlay(w, &theme)))
            .children(jump.map(|j| self.render_overlay(j, &theme)))
            .children(search_prompt.map(|s| self.render_overlay(s, &theme)))
            .children(context.map(|c| self.render_overlay(c, &theme)))
            .children(batch_rename.map(|b| self.render_overlay(b, &theme)))
    }
}

/// The app-wide actions behind the menu bar; the menus themselves come with the first frame.
fn register_app_actions(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &OpenSettings, cx| crate::settings::open(cx));
    cx.on_action(|_: &OpenConfigFile, cx| config::open_config_file(cx));
    cx.on_action(|_: &OpenKeymapFile, cx| config::open_keymap_file(cx));
    cx.on_action(|_: &OpenThemesFolder, cx| config::open_themes_folder(cx));
    cx.on_action(|_: &ReloadConfig, cx| config::reload(cx));
}

/// Installs the menu bar once, whichever window draws first.
fn set_app_menus(cx: &mut App) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    cx.set_menus(app_menus());
    // GPUI's Services menu needs fixing up, and the view must offer the selection (SPEC M8).
    dusk_core::launch::install_services();
}

/// The menu bar. Every palette command has an item here (SPEC M8, M9 exit); the
/// `every_command_is_in_the_menu_bar` test checks it.
pub(crate) fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Dusk Commander".into(),
            items: vec![
                MenuItem::action("About Dusk Commander", About),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Install Command Line Tool…", InstallCommandLineTool),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Dusk Commander", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Dusk Commander", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
                MenuItem::separator(),
                MenuItem::action("New Folder", NewFolder),
                MenuItem::action("Open", Open),
                MenuItem::action("Open With…", OpenWith),
                MenuItem::action("Change Default App…", ChangeDefaultApp),
                MenuItem::action("Open in Terminal", OpenInTerminal),
                MenuItem::action("Quick Look", QuickLook),
                MenuItem::action("Reveal in Finder", RevealInFinder),
                MenuItem::action("Get Info", GetInfo),
                MenuItem::action("Share…", ShareItems),
                MenuItem::action("Edit Tags…", EditTags),
                MenuItem::submenu(Menu {
                    name: "iCloud".into(),
                    items: vec![
                        MenuItem::action("Download Now", DownloadNow),
                        MenuItem::action("Free Up Space", FreeUpSpace),
                    ],
                }),
                MenuItem::action("Remove Quarantine…", RemoveQuarantine),
                MenuItem::separator(),
                MenuItem::action("Copy to Other Pane", CopyToTarget),
                MenuItem::action("Move to Other Pane", MoveToTarget),
                MenuItem::action("Rename…", RenameItem),
                MenuItem::action("Batch Rename…", BatchRenameItems),
                MenuItem::action("Compare Files", CompareFiles),
                MenuItem::action("Compare Folders", CompareDirectories),
                MenuItem::separator(),
                MenuItem::submenu(Menu {
                    name: "Docker".into(),
                    items: vec![
                        MenuItem::action("Docker View", OpenDocker),
                        MenuItem::action("Show All Containers", DockerShowAll),
                        MenuItem::action("Switch Engine…", DockerSwitchEngine),
                        MenuItem::separator(),
                        MenuItem::action("Compose Up", ComposeUpHere),
                        MenuItem::action("Compose Down", ComposeDownHere),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action("Move to Trash", MoveToTrash),
                MenuItem::action("Delete Immediately…", DeletePermanently),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Copy", CopyFiles),
                MenuItem::action("Copy Path", CopyPaths),
                MenuItem::action("Copy as LLM Context…", CopyAsContext),
                MenuItem::action("Copy as LLM Context Again", CopyAsContextLast),
                MenuItem::action("Copy Context from Recipe…", CopyContextRecipe),
                MenuItem::action("Paste", PasteFiles),
                MenuItem::action("Move Item Here", PasteMoveFiles),
                MenuItem::separator(),
                MenuItem::action("Select All", SelectAll),
                MenuItem::action("Filter…", OpenQuickSelect),
                MenuItem::action("Find in Files…", ContentSearch),
                MenuItem::action("Find by Name…", FindByName),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Command Palette…", CommandPalette),
                MenuItem::separator(),
                MenuItem::action("Preview in Other Pane", TogglePreview),
                MenuItem::action("Preview Content or Info", TogglePreviewInfo),
                MenuItem::action("Close Preview", CloseDetail),
                MenuItem::action("Filter by Tag…", FilterByTag),
                MenuItem::action("Show Hidden Files", ToggleHidden),
                MenuItem::action("Folder Sizes", ToggleFolderSizes),
                MenuItem::action("Reload", Reload),
                MenuItem::separator(),
                MenuItem::action("Swap Panes", SwapPanes),
                MenuItem::action("Show Terminal", ToggleDrawer),
                MenuItem::action("Show Tasks", ShowTasks),
                MenuItem::action("New Terminal", NewTerminal),
                MenuItem::action("Clear Terminal", TerminalClear),
                MenuItem::action("Stop Command", StopRun),
            ],
        },
        Menu {
            name: "Go".into(),
            items: vec![
                MenuItem::action("Jump to Folder or File…", FrecencyJump),
                MenuItem::action("Go to Location…", GoToLocation),
                MenuItem::action("Open Path in This Location…", GoToLocationHere),
                MenuItem::separator(),
                MenuItem::action("Back", Back),
                MenuItem::action("Forward", Forward),
                MenuItem::action("Enclosing Folder", Parent),
                MenuItem::action("Open Folder or Preview File", OpenOrPreview),
                MenuItem::action("First Item", CursorHome),
                MenuItem::action("Last Item", CursorEnd),
                MenuItem::separator(),
                MenuItem::action("Other Pane", SwitchPane),
                MenuItem::separator(),
                MenuItem::action("Connect to Server…", ConnectToServer),
                MenuItem::action("Disconnect", Disconnect),
            ],
        },
        Menu {
            name: "Git".into(),
            items: vec![
                MenuItem::action("Changes", OpenGitChanges),
                MenuItem::action("History", OpenGitHistory),
                MenuItem::action("Branches…", GitBranches),
                MenuItem::action("Worktrees…", GitWorktrees),
                MenuItem::separator(),
                MenuItem::action("Show Changed Files Only", ToggleChangedFiles),
                MenuItem::separator(),
                MenuItem::action("Open in Git App", OpenInGitApp),
                MenuItem::separator(),
                MenuItem::action("AI Config Inspector", OpenAiContext),
                MenuItem::action("Project Scripts", OpenScripts),
                MenuItem::action("Dependencies", OpenDependencies),
                MenuItem::action("Homebrew", OpenHomebrew),
                MenuItem::action("Build-Folder Cleanup", OpenCleanup),
                MenuItem::action("Local Ports", OpenPorts),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                MenuItem::separator(),
                MenuItem::action("Show Next Tab", NextTab),
                MenuItem::action("Show Previous Tab", PreviousTab),
            ],
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Welcome to Dusk Commander", ShowWelcome),
                MenuItem::action("Open config.toml", OpenConfigFile),
                MenuItem::action("Open keymap.toml", OpenKeymapFile),
                MenuItem::action("Open Themes Folder", OpenThemesFolder),
                MenuItem::action("Reload Configuration", ReloadConfig),
                MenuItem::separator(),
                MenuItem::action("Report a Bug…", ReportBug),
            ],
        },
    ]
}

/// Opens the main window.
pub fn open_main_window(vfs: Arc<Vfs>, mut startup: Startup, cx: &mut App) {
    tracing::info!(target: "duskc::perf", ms = dusk_core::metrics::ms(dusk_core::metrics::since_process_start()), "app launched");
    let loaded = std::mem::replace(&mut startup.config, Loaded::defaults(Default::default()));
    let first_launch = !loaded.config_exists;
    config::init(loaded, cx);
    // Keep `config_exists` for the window: it decides whether First Launch shows.
    startup.config.config_exists = !first_launch;
    register_app_actions(cx);
    // The app quits when its main window closes; the Settings window may close on its own.
    cx.on_window_closed(|cx| {
        if !cx.windows().iter().any(|w| w.downcast::<Workspace>().is_some()) {
            cx.quit();
        }
    })
    .detach();

    let window_bounds = match crate::scenario::window_size() {
        // UI snapshots: a fixed size and place, so pictures compare.
        Some((w, h)) => WindowBounds::Windowed(Bounds { origin: point(px(40.), px(60.)), size: size(px(w), px(h)) }),
        None => startup
            .window
            .and_then(|f| restored_bounds(f, cx))
            .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Dusk Commander".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(12.))),
        }),
        window_min_size: Some(size(px(720.), px(420.))),
        app_id: Some("ejci.app.duskcommander".into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| cx.new(|cx| Workspace::new(vfs, startup, window, cx)))
        .expect("failed to open the main window");
    tracing::info!(target: "duskc::perf", ms = dusk_core::metrics::ms(dusk_core::metrics::since_process_start()), "window opened");
    // A scenario plays by itself: it doesn't take the keyboard from the app in use.
    if !crate::scenario::active() {
        cx.activate(true);
    }
}

/// The window's frame for the session; `None` before it has a size.
fn window_frame(window: &Window) -> Option<dusk_core::session::WindowFrame> {
    let (b, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => (b, false),
        WindowBounds::Maximized(b) => (b, true),
    };
    let width = f32::from(b.size.width);
    let height = f32::from(b.size.height);
    (width >= 1. && height >= 1.).then(|| dusk_core::session::WindowFrame {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width,
        height,
        maximized,
    })
}

/// A saved frame, if enough of it is on a connected display (a display may be gone since).
fn restored_bounds(f: dusk_core::session::WindowFrame, cx: &App) -> Option<WindowBounds> {
    let width = f.width.max(720.);
    let height = f.height.max(420.);
    let bounds = Bounds { origin: point(px(f.x), px(f.y)), size: size(px(width), px(height)) };
    let visible = cx.displays().iter().any(|d| {
        let s = d.bounds();
        let w = (f.x + width).min(f32::from(s.origin.x + s.size.width)) - f.x.max(f32::from(s.origin.x));
        let h = (f.y + height).min(f32::from(s.origin.y + s.size.height)) - f.y.max(f32::from(s.origin.y));
        w >= 200. && h >= 100.
    });
    visible.then_some(if f.maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) })
}

#[cfg(test)]
impl Workspace {
    /// What a UI test can see of the window (`ui_tests`).
    pub(crate) fn probe(&self, window: &Window, cx: &App) -> crate::ui_tests::Probe {
        let overlay = if self.welcome.is_some() {
            Some("welcome")
        } else if self.palette.is_some() {
            Some("palette")
        } else if self.jump.is_some() {
            Some("jump")
        } else if self.search_prompt.is_some() {
            Some("search")
        } else if self.batch_rename.is_some() {
            Some("batch-rename")
        } else if self.context.is_some() {
            Some("context")
        } else {
            None
        };
        let active = self.active_pane(window, cx);
        crate::ui_tests::Probe {
            left: self.left.read(cx).probe(cx),
            right: self.right.read(cx).probe(cx),
            right_active: active == self.right,
            modal: self.ops.modal.as_ref().map(|m| m.name().to_string()),
            overlay,
            toasts: self.ops.toasts.iter().map(|t| t.text().to_string()).collect(),
            undo: self.ops.undo_label().map(str::to_string),
            drawer_open: self.ops.drawer_open,
            terminals: self.term.tabs.len(),
        }
    }
}

#[cfg(test)]
mod menu_tests {
    use gpui::{Menu, MenuItem};

    fn collect(menus: &[Menu], out: &mut Vec<String>) {
        for m in menus {
            for item in &m.items {
                match item {
                    MenuItem::Action { action, .. } => out.push(action.name().to_string()),
                    MenuItem::Submenu(sub) => collect(std::slice::from_ref(sub), out),
                    _ => {}
                }
            }
        }
    }

    /// SPEC M8: every action is reachable from the menu bar (everything the palette lists).
    #[test]
    fn every_command_is_in_the_menu_bar() {
        let mut in_menus = Vec::new();
        collect(&super::app_menus(), &mut in_menus);
        let missing: Vec<&str> = crate::commands::all()
            .iter()
            .filter(|c| c.label.is_some())
            .filter(|c| !in_menus.contains(&(c.action)().name().to_string()))
            .map(|c| c.name)
            .collect();
        assert!(missing.is_empty(), "palette commands missing from the menu bar: {missing:?}");
    }
}
