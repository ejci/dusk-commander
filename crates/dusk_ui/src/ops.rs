//! File operations in the window (SPEC §2.2, §2.8): F5–F8, rename, new folder, clipboard,
//! the background task queue with its drawer, conflict and confirmation dialogs, toasts, and
//! the recent-errors list. All work runs in `dusk_core::transfer` on the I/O runtime.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dusk_core::askpass::{AskKind, AskRequest};
use dusk_core::transfer::{
    self, Conflict, ConflictAnswer, ConflictChoice, FailedItem, Progress, Summary, TransferEvent, TransferHandle,
    TransferKind, TransferRequest,
};
use dusk_core::{IoRuntime, clipboard, launch};
use dusk_vfs::{DeletePolicy, FileSystem, VfsError, VfsPath, VfsUri};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, Hsla, SharedString, Task, Window, div,
    prelude::*, px, relative,
};
use tokio::sync::mpsc;

use crate::actions::*;
use crate::config::AppConfig;
use crate::format;
use crate::pane::{Pane, Target};
use crate::text_input::TextInput;
use crate::theme::Ellipsis;
use crate::theme::Theme;
use crate::workspace::Workspace;

const TOAST_SECS: u64 = 5;
const MAX_ERRORS: usize = 50;
/// The drawer's height until it's dragged.
pub(crate) const DRAWER_HEIGHT: f32 = 260.;

/// Dragging the drawer's top edge.
pub(crate) struct DrawerResize;

// ---- state ----------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskStatus {
    Running,
    Done,
    Cancelled,
    Failed,
}

/// How to run a task again for its failed items.
#[derive(Clone)]
enum Retry {
    Transfer { kind: TransferKind, src_fs: Arc<dyn FileSystem>, dest_fs: Arc<dyn FileSystem>, follow: bool },
    Delete { fs: Arc<dyn FileSystem>, policy: DeletePolicy },
}

pub(crate) struct TaskEntry {
    id: u64,
    title: SharedString,
    handle: TransferHandle,
    progress: Progress,
    status: TaskStatus,
    failed: Vec<FailedItem>,
    retry: Retry,
    /// Bytes per second, smoothed.
    rate: f64,
    last_sample: Option<(Instant, u64)>,
    _events: Task<()>,
}

pub(crate) struct Toast {
    id: u64,
    text: SharedString,
    error: bool,
}

pub(crate) struct ErrorEntry {
    when: SharedString,
    title: SharedString,
    detail: SharedString,
    full_disk_access: bool,
}

pub(crate) enum Modal {
    Transfer {
        kind: TransferKind,
        sources: Vec<Target>,
        src_fs: Arc<dyn FileSystem>,
        dest_fs: Arc<dyn FileSystem>,
        dest: VfsUri,
        follow: bool,
        guard: Option<DangerGuard>,
    },
    /// Directory Sync (SPEC §2.2): copies Directory Compare chose, replacing older items.
    Sync {
        items: Vec<dusk_core::dir_compare::SyncItem>,
        left_fs: Arc<dyn FileSystem>,
        right_fs: Arc<dyn FileSystem>,
        guard: Option<DangerGuard>,
    },
    Delete {
        targets: Vec<Target>,
        fs: Arc<dyn FileSystem>,
        /// The volume has no Trash, so this replaces a Move to Trash.
        no_trash: bool,
        guard: Option<DangerGuard>,
    },
    Conflict {
        conflict: Option<Conflict>,
        apply_to_all: bool,
    },
    Prompt {
        kind: PromptKind,
        input: Entity<TextInput>,
        error: Option<SharedString>,
        busy: bool,
        guard: Option<DangerGuard>,
    },
    /// Removing a stopped container from the Docker view (SPEC §2.5).
    /// Remove `com.apple.quarantine` (SPEC M8): Gatekeeper then skips its first-open check.
    RemoveQuarantine {
        paths: Vec<std::path::PathBuf>,
        what: String,
    },
    /// Replace a rule file with a link to the canonical one (AI Config Inspector, SPEC §2.6).
    LinkRules {
        view: gpui::WeakEntity<crate::ai_view::AiView>,
        fs: Arc<dyn FileSystem>,
        canonical: std::path::PathBuf,
        other: std::path::PathBuf,
    },
    RemoveContainer {
        view: gpui::WeakEntity<crate::docker::DockerView>,
        id: String,
        name: String,
        /// The engine is marked `danger = true`: its name must be typed first.
        guard: Option<DangerGuard>,
    },
    /// Compose Down removes the stack's containers and networks, so it asks first.
    ComposeDown {
        project: String,
        engine: String,
        then: ComposeDownFrom,
        /// The engine is marked `danger = true`: its name must be typed first.
        guard: Option<DangerGuard>,
    },
    /// A yes/no question before something that can't be taken back by Undo (M13: moving
    /// build folders to the Trash, stopping a process).
    Confirm {
        title: String,
        body: String,
        button: String,
        action: crate::tool_ws::Confirmed,
    },
    /// Help → Report a Bug…: what a new GitHub issue starts with.
    BugReport(Box<crate::bug_report::BugReport>),
    /// A password or other secret, never trimmed, checked or logged.
    Secret {
        kind: SecretKind,
        input: Entity<TextInput>,
        note: Option<SharedString>,
    },
}

#[cfg(test)]
impl Toast {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
impl Modal {
    /// The dialog's kind, for UI tests.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Modal::Transfer { .. } => "transfer",
            Modal::Sync { .. } => "sync",
            Modal::Delete { .. } => "delete",
            Modal::Conflict { .. } => "conflict",
            Modal::Prompt { .. } => "prompt",
            Modal::RemoveQuarantine { .. } => "remove-quarantine",
            Modal::LinkRules { .. } => "link-rules",
            Modal::RemoveContainer { .. } => "remove-container",
            Modal::ComposeDown { .. } => "compose-down",
            Modal::Confirm { .. } => "confirm",
            Modal::Secret { .. } => "secret",
            Modal::BugReport(_) => "bug-report",
        }
    }
}

/// A destructive action on a host marked `danger = true` (SPEC §2.9): the host name must be
/// typed before the action runs.
pub(crate) struct DangerGuard {
    pub host: String,
    pub input: Entity<TextInput>,
}

impl DangerGuard {
    fn new(host: &str, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| TextInput::new("", 0..0, cx).with_placeholder(host.to_string()));
        // Redraw the dialog as the name is typed, so its button lights up.
        cx.subscribe(&input, |_, _, _: &crate::text_input::InputEvent, cx| cx.notify()).detach();
        Self { host: host.to_string(), input }
    }

    /// For an action on `uri`, if its host (or Docker engine) is marked dangerous.
    fn for_uri(uri: &VfsUri, cx: &mut Context<Workspace>) -> Option<Self> {
        if let Some((_, engine, _)) = uri.docker_object() {
            return Self::for_engine(engine, cx);
        }
        let host = uri.ssh_host()?.to_string();
        AppConfig::config(cx).ssh.is_danger(&host).then(|| Self::new(&host, cx))
    }

    /// For an action in a Docker engine marked dangerous.
    pub(crate) fn for_engine(engine: &str, cx: &mut Context<Workspace>) -> Option<Self> {
        AppConfig::config(cx).is_danger_engine(engine).then(|| Self::new(engine, cx))
    }

    fn typed(&self, cx: &App) -> bool {
        self.input.read(cx).text().trim() == self.host
    }
}

/// Where a confirmed Compose Down runs.
pub(crate) enum ComposeDownFrom {
    /// The Docker view's stack: its output shows in the view.
    View(gpui::WeakEntity<crate::docker::DockerView>),
    /// A file pane's compose project: its output streams into a drawer run.
    Pane(dusk_docker::compose::Project),
}

pub(crate) enum SecretKind {
    /// An encrypted archive the pane couldn't open (SPEC §2.3).
    Archive { pane: Entity<Pane>, archive: VfsUri },
    /// A question from `ssh` through askpass (SPEC §2.3).
    Ssh { id: u64, request: Option<AskRequest> },
}

pub(crate) enum PromptKind {
    Rename {
        pane: Entity<Pane>,
        from: Target,
    },
    NewFolder {
        pane: Entity<Pane>,
        dir: VfsUri,
        fs: Arc<dyn FileSystem>,
    },
    /// Finder tags of local items, comma-separated (SPEC M8).
    Tags {
        pane: Entity<Pane>,
        paths: Vec<std::path::PathBuf>,
        /// The tags every item had when the dialog opened: the field starts with these.
        shared: Vec<String>,
        what: String,
    },
}

/// Everything the window keeps for file operations.
pub(crate) struct Ops {
    pub modal: Option<Modal>,
    pub modal_focus: FocusHandle,
    /// The pane to give focus back to when the dialog closes.
    return_focus: Option<Entity<Pane>>,
    conflicts: VecDeque<Conflict>,
    pub tasks: Vec<TaskEntry>,
    next_id: u64,
    pub drawer_open: bool,
    /// The drawer's height, dragged at its top edge.
    pub drawer_height: f32,
    pub toasts: Vec<Toast>,
    pub errors: Vec<ErrorEntry>,
    /// Questions from `ssh` waiting for the dialog, with their ids.
    asks: VecDeque<(u64, AskRequest)>,
    /// File operations Undo can reverse (SPEC §2.2, M7).
    undo: dusk_core::undo::UndoLog,
    /// An undo or redo is running; another waits for it.
    undo_busy: bool,
}

impl Ops {
    /// What ⌘Z would undo now (UI tests).
    #[cfg(test)]
    pub(crate) fn undo_label(&self) -> Option<&str> {
        self.undo.undo_label()
    }

    pub fn new(cx: &mut App) -> Self {
        Self {
            modal: None,
            modal_focus: cx.focus_handle(),
            return_focus: None,
            conflicts: VecDeque::new(),
            tasks: Vec::new(),
            next_id: 0,
            drawer_open: false,
            drawer_height: DRAWER_HEIGHT,
            toasts: Vec::new(),
            errors: Vec::new(),
            asks: VecDeque::new(),
            undo: Default::default(),
            undo_busy: false,
        }
    }

    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn items_label(targets: &[Target]) -> String {
    match targets {
        [one] => format!("“{}”", one.display),
        many => count(many.len(), "item"),
    }
}

fn folder_label(uri: &VfsUri) -> String {
    uri.path().file_name().map_or_else(|| "Macintosh HD".to_string(), |n| n.to_string_lossy().into_owned())
}

fn now_label() -> SharedString {
    chrono::Local::now().format("%H:%M:%S").to_string().into()
}

// ---- actions --------------------------------------------------------------------------------------

impl Workspace {
    fn source_and_target(&self, window: &Window, cx: &App) -> (Entity<Pane>, Entity<Pane>) {
        let active = self.active_pane(window, cx);
        let other = if active == self.left { self.right.clone() } else { self.left.clone() };
        (active, other)
    }

    pub(crate) fn copy_to_target(&mut self, _: &CopyToTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_transfer(TransferKind::Copy, window, cx);
    }

    pub(crate) fn move_to_target(&mut self, _: &MoveToTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_transfer(TransferKind::Move, window, cx);
    }

    fn ask_transfer(&mut self, kind: TransferKind, window: &mut Window, cx: &mut Context<Self>) {
        let (src, dst) = self.source_and_target(window, cx);
        let sources = src.read(cx).targets();
        if sources.is_empty() {
            return;
        }
        let dst_pane = dst.read(cx);
        if dst_pane.is_search() {
            self.toast("The other pane shows search results. Open a folder there to copy into it.", true, cx);
            return;
        }
        if !dst_pane.is_ready() {
            self.toast("The other pane isn't showing a folder it can copy into.", true, cx);
            return;
        }
        let dest = dst_pane.location().clone();
        let dest_fs = dst_pane.fs();
        if dest_fs.as_writable().is_none() {
            self.toast("The other pane's location is read-only.", true, cx);
            return;
        }
        let src_fs = src.read(cx).fs();
        if kind == TransferKind::Move && src_fs.as_writable().is_none() {
            self.toast("Items here are read-only, so they can't be moved. Copy them with F5 instead.", true, cx);
            return;
        }
        // Copying onto a dangerous host can overwrite there; moving off one deletes there.
        let guard = DangerGuard::for_uri(&dest, cx).or_else(|| {
            let from = src.read(cx).location().clone();
            if kind == TransferKind::Move { DangerGuard::for_uri(&from, cx) } else { None }
        });
        let settings = &AppConfig::config(cx).file_operations;
        let follow = settings.follow_symlinks;
        if !settings.confirm_transfers && guard.is_none() {
            let what = items_label(&sources);
            let title = match kind {
                TransferKind::Copy => format!("Copying {what} to {}", folder_label(&dest)),
                TransferKind::Move => format!("Moving {what} to {}", folder_label(&dest)),
            };
            let uris = sources.into_iter().map(|t| t.uri).collect();
            self.start_transfer(kind, src_fs, uris, dest_fs, dest, follow, title, window, cx);
            return;
        }
        self.open_modal(Modal::Transfer { kind, sources, src_fs, dest_fs, dest, follow, guard }, src, window, cx);
    }

    pub(crate) fn move_to_trash(&mut self, _: &MoveToTrash, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let (targets, fs, location, caps) = {
            let p = pane.read(cx);
            (p.targets(), p.fs(), p.location().clone(), p.capabilities())
        };
        if targets.is_empty() {
            return;
        }
        if fs.as_writable().is_none() {
            self.read_only(&pane, cx);
            return;
        }
        let guard = DangerGuard::for_uri(&location, cx);
        if caps.supports_trash && guard.is_none() {
            // Recoverable, so no question asked (SPEC §2.2); the log records where it went.
            let title = format!("Moving {} to the Trash", items_label(&targets));
            let uris = targets.iter().map(|t| t.uri.clone()).collect();
            self.start_delete(fs, uris, DeletePolicy::Trash, title, window, cx);
        } else {
            let no_trash = !caps.supports_trash;
            self.open_modal(Modal::Delete { targets, fs, no_trash, guard }, pane, window, cx);
        }
    }

    pub(crate) fn delete_permanently(&mut self, _: &DeletePermanently, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let (targets, fs, location) = {
            let p = pane.read(cx);
            (p.targets(), p.fs(), p.location().clone())
        };
        if targets.is_empty() {
            return;
        }
        if fs.as_writable().is_none() {
            self.read_only(&pane, cx);
            return;
        }
        let guard = DangerGuard::for_uri(&location, cx);
        self.open_modal(Modal::Delete { targets, fs, no_trash: false, guard }, pane, window, cx);
    }

    pub(crate) fn rename_item(&mut self, _: &RenameItem, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        // Rename acts on the cursor's item, not the selection.
        let Some(from) = pane.read(cx).cursor_target() else { return };
        if pane.read(cx).is_search() {
            self.toast("Rename the file from its folder: press ⌘↑ to leave the search results.", true, cx);
            return;
        }
        if pane.read(cx).fs().as_writable().is_none() {
            self.read_only(&pane, cx);
            return;
        }
        let guard = DangerGuard::for_uri(&from.uri, cx);
        let text = from.display.to_string();
        // Select the name without its extension, as Finder does.
        let stem_end = if from.is_dir { text.len() } else { text.rfind('.').filter(|&i| i > 0).unwrap_or(text.len()) };
        let input = cx.new(|cx| TextInput::new(&text, 0..stem_end, cx));
        let kind = PromptKind::Rename { pane: pane.clone(), from };
        self.open_modal(Modal::Prompt { kind, input, error: None, busy: false, guard }, pane, window, cx);
    }

    /// `Cmd+K Shift+T`: edit the Finder tags of the selection (local items).
    pub(crate) fn edit_tags(&mut self, _: &EditTags, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let targets = pane.read(cx).targets();
        if targets.is_empty() {
            return;
        }
        let paths: Option<Vec<std::path::PathBuf>> =
            targets.iter().map(|t| t.uri.local_path().map(|p| p.to_path_buf())).collect();
        let Some(paths) = paths else {
            self.toast("Finder tags are on files on this Mac only.", true, cx);
            return;
        };
        // Start from the tags every selected item has.
        let mut common: Option<Vec<String>> = None;
        for t in &targets {
            let names: Vec<String> = pane.read(cx).tags_of(&t.name).into_iter().map(|t| t.name).collect();
            common = Some(match common {
                None => names,
                Some(c) => c.into_iter().filter(|n| names.contains(n)).collect(),
            });
        }
        let shared = common.unwrap_or_default();
        let text = shared.join(", ");
        let what = if targets.len() == 1 {
            format!("“{}”", targets[0].display)
        } else {
            format!("{} items", targets.len())
        };
        let input = cx.new(|cx| TextInput::new(&text, text.len()..text.len(), cx));
        let kind = PromptKind::Tags { pane: pane.clone(), paths, shared, what };
        self.open_modal(Modal::Prompt { kind, input, error: None, busy: false, guard: None }, pane, window, cx);
    }

    fn save_tags(
        &mut self,
        pane: Entity<Pane>,
        paths: Vec<std::path::PathBuf>,
        shared: Vec<String>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let typed = dusk_core::tags::parse_names(&text);
        let job = IoRuntime::spawn_blocking(move || {
            paths
                .iter()
                .map(|p| {
                    let current: Vec<String> = dusk_core::tags::read(p).into_iter().map(|t| t.name).collect();
                    dusk_core::tags::write(p, &dusk_core::tags::merge(&current, &shared, &typed))
                })
                .find_map(|r| r.err())
        });
        cx.spawn(async move |this, cx| {
            let failed = job.await.ok().flatten();
            let _ = this.update(cx, |ws, cx| {
                if let Some(e) = failed {
                    ws.toast(format!("Couldn't save the tags: {e}"), true, cx);
                }
                pane.update(cx, |p, cx| p.refresh_tags(cx));
                let other = ws.other(&pane);
                other.update(cx, |p, cx| p.refresh_tags(cx));
            });
        })
        .detach();
    }

    pub(crate) fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane(window, cx);
        let (dir, fs) = {
            let p = pane.read(cx);
            (p.location().clone(), p.fs())
        };
        if pane.read(cx).is_search() {
            return;
        }
        if fs.as_writable().is_none() {
            self.read_only(&pane, cx);
            return;
        }
        let guard = DangerGuard::for_uri(&dir, cx);
        let text = "untitled folder";
        let input = cx.new(|cx| TextInput::new(text, 0..text.len(), cx));
        let kind = PromptKind::NewFolder { pane: pane.clone(), dir, fs };
        self.open_modal(Modal::Prompt { kind, input, error: None, busy: false, guard }, pane, window, cx);
    }

    pub(crate) fn copy_files(&mut self, _: &CopyFiles, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.active_pane(window, cx).read(cx).targets();
        if targets.is_empty() {
            return;
        }
        let uris: Vec<VfsUri> = targets.iter().map(|t| t.uri.clone()).collect();
        if uris.iter().any(|u| !u.is_local()) {
            self.toast("Items inside an archive can't go on the clipboard. Copy them out with F5.", true, cx);
        } else if clipboard::write_files(&uris) {
            self.toast(format!("Copied {}", items_label(&targets)), false, cx);
        }
    }

    /// The pane's file system can't be written: say which kind of place it is.
    fn read_only(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let what = match pane.read(cx).location().scheme() {
            "git-tree" => "Commits from Git history are read-only.",
            "docker-image" => "Docker images are read-only.",
            "docker-volume" => "Docker volumes open read-only.",
            "local" | "sftp" | "docker" => "This location is read-only.",
            _ => "Archives open read-only.",
        };
        self.toast(format!("{what} Copy items out with F5."), true, cx);
    }

    pub(crate) fn copy_paths(&mut self, _: &CopyPaths, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.active_pane(window, cx).read(cx).targets();
        let uris: Vec<VfsUri> = targets.iter().map(|t| t.uri.clone()).collect();
        if !uris.is_empty() && clipboard::write_paths(&uris) {
            let what = if uris.len() == 1 { "path".to_string() } else { count(uris.len(), "path") };
            self.toast(format!("Copied {what}"), false, cx);
        }
    }

    pub(crate) fn paste_files(&mut self, _: &PasteFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.paste(TransferKind::Copy, window, cx);
    }

    pub(crate) fn paste_move_files(&mut self, _: &PasteMoveFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.paste(TransferKind::Move, window, cx);
    }

    /// Pastes like Finder: no question, straight into the active pane's folder.
    fn paste(&mut self, kind: TransferKind, window: &mut Window, cx: &mut Context<Self>) {
        let sources = clipboard::read_files();
        if sources.is_empty() {
            self.toast("There are no files on the clipboard.", false, cx);
            return;
        }
        let pane = self.active_pane(window, cx);
        let (dest, fs, src_fs) = {
            let p = pane.read(cx);
            (p.location().clone(), p.fs(), p.vfs().backend(&sources[0]))
        };
        if pane.read(cx).is_search() {
            self.toast("This pane shows search results. Open a folder to paste into it.", true, cx);
            return;
        }
        if fs.as_writable().is_none() {
            self.read_only(&pane, cx);
            return;
        }
        let guard = DangerGuard::for_uri(&dest, cx)
            .or_else(|| (kind == TransferKind::Move).then(|| DangerGuard::for_uri(&sources[0], cx)).flatten());
        if guard.is_some() {
            let targets: Vec<Target> = sources
                .into_iter()
                .map(|uri| {
                    let name = uri.path().file_name().unwrap_or_default();
                    let display = name.to_string_lossy().into_owned().into();
                    Target { uri, name, display, is_dir: false }
                })
                .collect();
            self.open_modal(
                Modal::Transfer { kind, sources: targets, src_fs, dest_fs: fs, dest, follow: false, guard },
                pane,
                window,
                cx,
            );
            return;
        }
        let n = count(sources.len(), "item");
        let title = match kind {
            TransferKind::Copy => format!("Copying {n} to {}", folder_label(&dest)),
            TransferKind::Move => format!("Moving {n} to {}", folder_label(&dest)),
        };
        self.start_transfer(kind, src_fs, sources, fs, dest, false, title, window, cx);
    }

    // ---- dialogs ----------------------------------------------------------------------------

    pub(crate) fn open_modal(&mut self, modal: Modal, from: Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if let Modal::Prompt { input, .. } | Modal::Secret { input, .. } = &modal {
            window.focus(&input.focus_handle(cx));
        } else if let Modal::BugReport(r) = &modal {
            window.focus(&r.title.focus_handle(cx));
        } else if let Modal::Transfer { guard: Some(g), .. }
        | Modal::Delete { guard: Some(g), .. }
        | Modal::Sync { guard: Some(g), .. }
        | Modal::RemoveContainer { guard: Some(g), .. }
        | Modal::ComposeDown { guard: Some(g), .. } = &modal
        {
            window.focus(&g.input.focus_handle(cx));
        } else {
            window.focus(&self.ops.modal_focus);
        }
        self.ops.modal = Some(modal);
        if self.ops.return_focus.is_none() {
            self.ops.return_focus = Some(from);
        }
        cx.notify();
    }

    pub(crate) fn confirm_docker_remove(
        &mut self,
        view: gpui::WeakEntity<crate::docker::DockerView>,
        id: String,
        name: String,
        from: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = view.upgrade().map(|v| v.read(cx).engine().to_string()).unwrap_or_default();
        let guard = DangerGuard::for_engine(&engine, cx);
        self.open_modal(Modal::RemoveContainer { view, id, name, guard }, from, window, cx);
    }

    pub(crate) fn confirm_compose_down(
        &mut self,
        project: String,
        engine: String,
        then: ComposeDownFrom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let guard = DangerGuard::for_engine(&engine, cx);
        let from = self.active_pane(window, cx);
        self.open_modal(Modal::ComposeDown { project, engine, then, guard }, from, window, cx);
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ops.modal = None;
        if !self.show_next_conflict(window, cx) && !self.show_next_ask(window, cx) {
            let pane = self.ops.return_focus.take().unwrap_or_else(|| self.left.clone());
            window.focus(&pane.focus_handle(cx));
        }
        cx.notify();
    }

    fn show_next_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.ops.modal.is_some() {
            return false;
        }
        // Conflicts whose task was cancelled meanwhile no longer need an answer.
        while let Some(conflict) = self.ops.conflicts.pop_front() {
            if conflict.reply.is_closed() {
                continue;
            }
            let from = self.active_pane(window, cx);
            self.open_modal(Modal::Conflict { conflict: Some(conflict), apply_to_all: false }, from, window, cx);
            return true;
        }
        false
    }

    pub(crate) fn modal_confirm(&mut self, _: &ModalConfirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.ops.modal.take() else { return };
        match modal {
            Modal::Transfer { guard: Some(g), kind, sources, src_fs, dest_fs, dest, follow } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::Transfer { kind, sources, src_fs, dest_fs, dest, follow, guard: Some(g) });
            }
            Modal::Delete { guard: Some(g), targets, fs, no_trash } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::Delete { targets, fs, no_trash, guard: Some(g) });
            }
            Modal::Sync { guard: Some(g), items, left_fs, right_fs } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::Sync { items, left_fs, right_fs, guard: Some(g) });
            }
            Modal::Sync { items, left_fs, right_fs, .. } => {
                self.close_modal(window, cx);
                self.run_sync(items, left_fs, right_fs, window, cx);
            }
            Modal::Transfer { kind, sources, src_fs, dest_fs, dest, follow, .. } => {
                let what = items_label(&sources);
                let title = match kind {
                    TransferKind::Copy => format!("Copying {what} to {}", folder_label(&dest)),
                    TransferKind::Move => format!("Moving {what} to {}", folder_label(&dest)),
                };
                let uris = sources.into_iter().map(|t| t.uri).collect();
                self.close_modal(window, cx);
                self.start_transfer(kind, src_fs, uris, dest_fs, dest, follow, title, window, cx);
            }
            Modal::RemoveContainer { guard: Some(g), view, id, name } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::RemoveContainer { view, id, name, guard: Some(g) });
            }
            Modal::RemoveContainer { view, id, .. } => {
                self.close_modal(window, cx);
                self.docker_remove_confirmed(view, id, cx);
            }
            Modal::ComposeDown { guard: Some(g), project, engine, then } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::ComposeDown { project, engine, then, guard: Some(g) });
            }
            Modal::ComposeDown { engine, then, .. } => {
                self.close_modal(window, cx);
                match then {
                    ComposeDownFrom::View(view) => {
                        if let Some(view) = view.upgrade() {
                            view.update(cx, |v, cx| v.compose_down_confirmed(cx));
                        }
                    }
                    ComposeDownFrom::Pane(project) => {
                        self.run_compose(project, engine, dusk_docker::compose::Verb::Down, cx)
                    }
                }
            }
            Modal::LinkRules { view, fs, canonical, other } => {
                self.close_modal(window, cx);
                self.link_rules_confirmed(view, fs, canonical, other, cx);
            }
            Modal::RemoveQuarantine { paths, .. } => {
                self.close_modal(window, cx);
                self.quarantine_removal_confirmed(paths, cx);
            }
            Modal::Confirm { action, .. } => {
                self.close_modal(window, cx);
                self.tool_confirmed(action, window, cx);
            }
            Modal::Delete { targets, fs, .. } => {
                let title = format!("Deleting {}", items_label(&targets));
                let uris = targets.into_iter().map(|t| t.uri).collect();
                self.close_modal(window, cx);
                self.start_delete(fs, uris, DeletePolicy::Permanent, title, window, cx);
            }
            Modal::Conflict { conflict, apply_to_all } => {
                self.ops.modal = Some(Modal::Conflict { conflict, apply_to_all });
                self.answer_conflict(ConflictChoice::Rename, window, cx);
            }
            Modal::BugReport(report) => self.submit_bug_report(*report, window, cx),
            Modal::Prompt { guard: Some(g), kind, input, error, busy } if !g.typed(cx) => {
                self.ops.modal = Some(Modal::Prompt { kind, input, error, busy, guard: Some(g) });
            }
            Modal::Prompt { kind, input, busy, guard, .. } => {
                let name = input.read(cx).text().trim().to_string();
                self.ops.modal = Some(Modal::Prompt { kind, input, error: None, busy, guard });
                if !busy {
                    self.submit_prompt(name, window, cx);
                }
            }
            Modal::Secret { kind: SecretKind::Ssh { id, request }, input, note } => {
                let Some(req) = request else { return };
                match req.kind {
                    // Trusting a new host key takes a click on the button, never just Return.
                    AskKind::HostKey => {
                        let kind = SecretKind::Ssh { id, request: Some(req) };
                        self.ops.modal = Some(Modal::Secret { kind, input, note });
                    }
                    AskKind::Secret => {
                        let secret = zeroize::Zeroizing::new(input.read(cx).text().to_string());
                        input.update(cx, |i, cx| i.clear(cx));
                        let _ = req.reply.send(Some(secret));
                        self.close_modal(window, cx);
                    }
                    AskKind::Confirm => {
                        let _ = req.reply.send(Some(zeroize::Zeroizing::new("yes".into())));
                        self.close_modal(window, cx);
                    }
                    AskKind::Notice => self.close_modal(window, cx),
                }
            }
            Modal::Secret { kind: SecretKind::Archive { pane, archive }, input, note } => {
                let secret = input.read(cx).text().to_string();
                if secret.is_empty() {
                    self.ops.modal = Some(Modal::Secret { kind: SecretKind::Archive { pane, archive }, input, note });
                    return;
                }
                input.update(cx, |i, cx| i.clear(cx));
                self.close_modal(window, cx);
                pane.update(cx, |p, cx| {
                    p.vfs().archives().set_password(&archive, secret);
                    p.refresh(None, cx);
                });
            }
        }
    }

    /// Asks for the password of the encrypted archive `pane` is waiting on.
    pub(crate) fn ask_archive_password(
        &mut self,
        pane: Entity<Pane>,
        need: dusk_core::listing::PasswordNeed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ops.modal.is_some() {
            return; // the pane keeps its "Enter Password…" button
        }
        let input = cx.new(|cx| TextInput::new("", 0..0, cx).secret().with_placeholder("Password"));
        let note = need.wrong.then(|| SharedString::from("That password didn't work. Try again."));
        let kind = SecretKind::Archive { pane: pane.clone(), archive: need.archive };
        self.open_modal(Modal::Secret { kind, input, note }, pane, window, cx);
    }

    /// Shows a question from `ssh`, or queues it behind the open dialog. It goes away by
    /// itself if `ssh` stops waiting.
    pub(crate) fn ask_ssh(&mut self, request: AskRequest, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ops.next_id();
        let gone = request.gone.clone();
        cx.spawn_in(window, async move |this, cx| {
            gone.cancelled().await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.ops.asks.retain(|(i, _)| *i != id);
                if matches!(&ws.ops.modal, Some(Modal::Secret { kind: SecretKind::Ssh { id: open, .. }, .. }) if *open == id) {
                    ws.close_modal(window, cx);
                }
            });
        })
        .detach();
        self.ops.asks.push_back((id, request));
        self.show_next_ask(window, cx);
    }

    fn show_next_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.ops.modal.is_some() {
            return false;
        }
        let Some((id, request)) = self.ops.asks.pop_front() else { return false };
        let secret = request.kind == AskKind::Secret;
        let input = cx.new(|cx| {
            let i = TextInput::new("", 0..0, cx);
            if secret { i.secret().with_placeholder("Password") } else { i }
        });
        let from = self.active_pane(window, cx);
        let kind = SecretKind::Ssh { id, request: Some(request) };
        self.open_modal(Modal::Secret { kind, input, note: None }, from, window, cx);
        if !secret {
            window.focus(&self.ops.modal_focus);
        }
        true
    }

    /// The host-key dialog's "Trust and Connect" button.
    fn trust_host_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Secret { kind: SecretKind::Ssh { request, .. }, .. }) = &mut self.ops.modal
            && let Some(req) = request.take()
        {
            let _ = req.reply.send(Some(zeroize::Zeroizing::new("yes".into())));
        }
        self.close_modal(window, cx);
    }

    pub(crate) fn enter_archive_password(
        &mut self,
        _: &EnterArchivePassword,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.active_pane(window, cx);
        if let Some(need) = pane.read(cx).password_need() {
            self.ask_archive_password(pane, need, window, cx);
        }
    }

    pub(crate) fn modal_cancel(&mut self, _: &ModalCancel, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.ops.modal, Some(Modal::Conflict { .. })) {
            // Esc on a conflict skips that one item; "Stop" ends the whole transfer.
            self.answer_conflict(ConflictChoice::Skip, window, cx);
        } else {
            self.close_modal(window, cx);
        }
    }

    fn answer_conflict(&mut self, choice: ConflictChoice, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Conflict { conflict, apply_to_all }) = &mut self.ops.modal
            && let Some(c) = conflict.take()
        {
            let _ = c.reply.send(ConflictAnswer { choice, apply_to_all: *apply_to_all });
        }
        self.close_modal(window, cx);
    }

    fn submit_prompt(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Prompt { kind: PromptKind::Tags { pane, paths, shared, .. }, .. }) = &self.ops.modal {
            let (pane, paths, shared) = (pane.clone(), paths.clone(), shared.clone());
            self.close_modal(window, cx);
            self.save_tags(pane, paths, shared, name, cx);
            return;
        }
        let Some(Modal::Prompt { kind, error, busy, .. }) = &mut self.ops.modal else { return };
        if let Err(problem) = validate_name(&name) {
            *error = Some(problem.into());
            cx.notify();
            return;
        }
        let new_name = VfsPath::from_bytes(name.clone().into_bytes());
        let (pane, job): (Entity<Pane>, tokio::task::JoinHandle<Result<(), VfsError>>) = match kind {
            PromptKind::Rename { pane, from } => {
                if *from.display == *name {
                    self.close_modal(window, cx);
                    return;
                }
                let fs = pane.read(cx).fs();
                let (from_uri, to_uri) =
                    (from.uri.clone(), from.uri.parent().unwrap_or(from.uri.clone()).join(&new_name));
                let job = IoRuntime::spawn(async move {
                    let w = fs.as_writable().ok_or(VfsError::Unsupported)?;
                    w.rename(&from_uri, &to_uri, Default::default()).await
                });
                (pane.clone(), job)
            }
            PromptKind::NewFolder { pane, dir, fs } => {
                let (fs, uri) = (fs.clone(), dir.join(&new_name));
                let job = IoRuntime::spawn(async move {
                    let w = fs.as_writable().ok_or(VfsError::Unsupported)?;
                    w.create_dir(&uri, false, Default::default()).await
                });
                (pane.clone(), job)
            }
            // Handled at the top (no name to check).
            PromptKind::Tags { .. } => return,
        };
        let renamed_from = match kind {
            PromptKind::Rename { from, .. } => Some(from.name.clone()),
            PromptKind::NewFolder { .. } | PromptKind::Tags { .. } => None,
        };
        // What Undo needs, for locations on this Mac.
        let local = |u: &VfsUri| u.is_local().then(|| u.path().to_std_path().to_path_buf());
        let undo_step = match kind {
            PromptKind::Rename { from, .. } => {
                let to = from.uri.parent().unwrap_or(from.uri.clone()).join(&new_name);
                local(&from.uri).zip(local(&to)).map(|(from_path, to)| {
                    let label = format!("Rename “{}”", from.display);
                    (label, dusk_core::undo::Step::Moved { from: from_path, to })
                })
            }
            PromptKind::NewFolder { dir, .. } => local(&dir.join(&new_name))
                .map(|path| ("New Folder".to_string(), dusk_core::undo::Step::Created { path, trashed: None })),
            PromptKind::Tags { .. } => None,
        };
        *busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(VfsError::Other(Box::new(e))));
            let _ = this.update_in(cx, |ws, window, cx| match result {
                Ok(()) => {
                    if let Some((label, step)) = undo_step {
                        ws.ops.undo.push(dusk_core::undo::Action { label, steps: vec![step] });
                    }
                    ws.close_modal(window, cx);
                    pane.update(cx, |p, cx| {
                        if let Some(old) = &renamed_from {
                            p.rename_selected(old, &new_name);
                        }
                        p.refresh(Some(new_name), cx)
                    });
                }
                Err(e) => {
                    let message = match e {
                        VfsError::AlreadyExists => format!("“{name}” already exists here. Choose another name."),
                        VfsError::PermissionDenied { .. } => "You don't have permission to change this folder.".into(),
                        other => other.to_string(),
                    };
                    if let Some(Modal::Prompt { error, busy, .. }) = &mut ws.ops.modal {
                        *error = Some(message.into());
                        *busy = false;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- undo / redo (SPEC §2.2, M7) --------------------------------------------------------

    /// Adds an action other code finished (e.g. Batch Rename) to the undo log.
    pub(crate) fn record_undo(&mut self, label: String, steps: Vec<dusk_core::undo::Step>, _: &mut Context<Self>) {
        self.ops.undo.push(dusk_core::undo::Action { label, steps });
    }

    pub(crate) fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.run_undo(false, window, cx);
    }

    pub(crate) fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.run_undo(true, window, cx);
    }

    fn run_undo(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.ops.undo_busy || self.ops.modal.is_some() {
            return;
        }
        let taken = if redo { self.ops.undo.take_redo() } else { self.ops.undo.take_undo() };
        let Some(action) = taken else {
            let what = if redo { "redo" } else { "undo" };
            self.toast(format!("Nothing to {what}. Undo covers renames, moves, copies, new folders and the Trash on this Mac's disks."), false, cx);
            return;
        };
        self.ops.undo_busy = true;
        let label = action.label.clone();
        let job = IoRuntime::spawn(async move {
            if redo { dusk_core::undo::redo(action).await } else { dusk_core::undo::undo(action).await }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |ws, _, cx| {
                ws.ops.undo_busy = false;
                match result {
                    Ok(Ok(action)) => {
                        if redo {
                            ws.ops.undo.redone(action);
                        } else {
                            ws.ops.undo.undone(action);
                        }
                        let verb = if redo { "Redid" } else { "Undid" };
                        ws.toast(format!("{verb}: {label}"), false, cx);
                    }
                    Ok(Err(stopped)) => {
                        let what = if redo { "redo" } else { "undo" };
                        let name =
                            stopped.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let why = match stopped.error {
                            VfsError::NotFound => format!("“{name}” is no longer where Dusk Commander left it"),
                            VfsError::AlreadyExists => format!("something named “{name}” is in the way"),
                            e => format!("“{name}”: {e}"),
                        };
                        ws.toast(format!("Couldn't {what} {label}: {why}."), true, cx);
                    }
                    Err(_) => {}
                }
                for pane in [ws.left.clone(), ws.right.clone()] {
                    pane.update(cx, |p, cx| p.refresh(None, cx));
                }
            });
        })
        .detach();
    }

    // ---- tasks ------------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn start_transfer(
        &mut self,
        kind: TransferKind,
        src_fs: Arc<dyn FileSystem>,
        sources: Vec<VfsUri>,
        dest_fs: Arc<dyn FileSystem>,
        dest_dir: VfsUri,
        follow: bool,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_transfer_with(kind, src_fs, sources, dest_fs, dest_dir, follow, None, title, window, cx);
    }

    /// Directory Compare asks to sync: confirm first (it replaces items).
    pub(crate) fn confirm_sync(
        &mut self,
        items: Vec<dusk_core::dir_compare::SyncItem>,
        left_fs: Arc<dyn FileSystem>,
        right_fs: Arc<dyn FileSystem>,
        from: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut guard = None;
        for item in &items {
            if guard.is_none() {
                guard = DangerGuard::for_uri(&item.dest_dir, cx);
            }
        }
        self.open_modal(Modal::Sync { items, left_fs, right_fs, guard }, from, window, cx);
    }

    /// One copy task per direction and destination folder; existing items are replaced
    /// (to the Trash where the volume has one).
    fn run_sync(
        &mut self,
        items: Vec<dusk_core::dir_compare::SyncItem>,
        left_fs: Arc<dyn FileSystem>,
        right_fs: Arc<dyn FileSystem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut groups: Vec<(bool, VfsUri, Vec<VfsUri>)> = Vec::new();
        for item in items {
            match groups.iter_mut().find(|(d, dir, _)| *d == item.to_right && *dir == item.dest_dir) {
                Some(g) => g.2.push(item.source),
                None => groups.push((item.to_right, item.dest_dir, vec![item.source])),
            }
        }
        for (to_right, dest, sources) in groups {
            let (src_fs, dest_fs) =
                if to_right { (left_fs.clone(), right_fs.clone()) } else { (right_fs.clone(), left_fs.clone()) };
            let n = sources.len();
            let title = format!(
                "Syncing {} to {}",
                if n == 1 { "1 item".into() } else { format!("{n} items") },
                folder_label(&dest)
            );
            let overwrite = Some(ConflictChoice::Overwrite);
            self.start_transfer_with(
                TransferKind::Copy,
                src_fs,
                sources,
                dest_fs,
                dest,
                false,
                overwrite,
                title,
                window,
                cx,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_transfer_with(
        &mut self,
        kind: TransferKind,
        src_fs: Arc<dyn FileSystem>,
        sources: Vec<VfsUri>,
        dest_fs: Arc<dyn FileSystem>,
        dest_dir: VfsUri,
        follow: bool,
        on_conflict: Option<ConflictChoice>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let retry = Retry::Transfer { kind, src_fs: src_fs.clone(), dest_fs: dest_fs.clone(), follow };
        let f = &AppConfig::config(cx).file_operations;
        let options = transfer::TransferOptions {
            copy: dusk_vfs::CopyPolicy {
                follow_symlinks: follow,
                clone: f.clone_files,
                permissions: f.preserve_permissions,
                xattrs: f.preserve_xattrs,
                acls: f.preserve_acls,
                tags: f.preserve_tags,
            },
            atomic: f.atomic_writes,
            verify: f.verify_copies,
            on_conflict,
        };
        let req = TransferRequest { kind, src_fs, sources, dest_fs, dest_dir, follow_symlinks: follow, options };
        let (handle, rx) = transfer::start(req);
        self.track(title, handle, rx, retry, window, cx);
    }

    pub(crate) fn start_delete(
        &mut self,
        fs: Arc<dyn FileSystem>,
        uris: Vec<VfsUri>,
        policy: DeletePolicy,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let retry = Retry::Delete { fs: fs.clone(), policy };
        let (handle, rx) = transfer::start_delete(fs, uris, policy);
        self.track(title, handle, rx, retry, window, cx);
    }

    /// Adds a task to the queue and follows its events.
    fn track(
        &mut self,
        title: String,
        handle: TransferHandle,
        mut rx: mpsc::Receiver<TransferEvent>,
        retry: Retry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.ops.next_id();
        tracing::info!(task = id, %title, "task started");
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.recv().await {
                let alive = this.update_in(cx, |ws, window, cx| ws.on_task_event(id, event, window, cx));
                if alive.is_err() {
                    break;
                }
            }
        });
        self.ops.tasks.push(TaskEntry {
            id,
            title: title.into(),
            handle,
            progress: Progress::default(),
            status: TaskStatus::Running,
            failed: Vec::new(),
            retry,
            rate: 0.0,
            last_sample: None,
            _events: events,
        });
        // Finished tasks beyond the latest 20 leave the list.
        let finished = self.ops.tasks.iter().filter(|t| t.status != TaskStatus::Running).count();
        if finished > 20 {
            let mut drop = finished - 20;
            self.ops.tasks.retain(|t| {
                if drop > 0 && t.status != TaskStatus::Running {
                    drop -= 1;
                    false
                } else {
                    true
                }
            });
        }
        cx.notify();
    }

    fn on_task_event(&mut self, id: u64, event: TransferEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TransferEvent::Progress(p) => {
                if let Some(t) = self.ops.tasks.iter_mut().find(|t| t.id == id) {
                    let now = Instant::now();
                    if let Some((at, bytes)) = t.last_sample {
                        let dt = now.duration_since(at).as_secs_f64();
                        if dt > 0.05 && !t.handle.is_paused() {
                            let inst = p.bytes_done.saturating_sub(bytes) as f64 / dt;
                            t.rate = if t.rate == 0.0 { inst } else { t.rate * 0.7 + inst * 0.3 };
                        }
                    }
                    t.last_sample = Some((now, p.bytes_done));
                    t.progress = p;
                }
            }
            TransferEvent::Conflict(c) => {
                self.ops.conflicts.push_back(c);
                self.show_next_conflict(window, cx);
            }
            TransferEvent::Failed(item) => {
                let title = match self.ops.tasks.iter().find(|t| t.id == id) {
                    Some(t) => t.title.clone(),
                    None => "File operation".into(),
                };
                self.log_error(
                    format!("{title}: {}", item.source.path().to_string_lossy()),
                    item.error.clone(),
                    item.needs_full_disk_access,
                );
                if let Some(t) = self.ops.tasks.iter_mut().find(|t| t.id == id) {
                    t.failed.push(item);
                }
            }
            TransferEvent::Finished(summary) => self.on_task_finished(id, summary, cx),
        }
        cx.notify();
    }

    fn on_task_finished(&mut self, id: u64, summary: Summary, cx: &mut Context<Self>) {
        self.rescan_dir_compare(cx);
        let Some(t) = self.ops.tasks.iter_mut().find(|t| t.id == id) else { return };
        t.status = if summary.cancelled {
            TaskStatus::Cancelled
        } else if summary.failed.is_empty() {
            TaskStatus::Done
        } else {
            TaskStatus::Failed
        };
        let title = t.title.clone();
        tracing::info!(task = id, %title, failed = summary.failed.len(), cancelled = summary.cancelled, "task finished");
        self.ops.undo.push(dusk_core::undo::Action { label: undo_label(&title), steps: summary.undo.clone() });
        let (text, error) = match t.status {
            TaskStatus::Done => (format!("{title} — done"), false),
            TaskStatus::Cancelled => (format!("{title} — stopped"), false),
            _ => (format!("{title} — {} couldn't be done", count(summary.failed.len(), "item")), true),
        };
        self.toast(text, error, cx);
        // Panes refresh through their watchers; refreshing here too makes it immediate.
        for pane in [self.left.clone(), self.right.clone()] {
            pane.update(cx, |p, cx| p.refresh(None, cx));
        }
    }

    fn retry_items(&mut self, task_id: u64, only: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.ops.tasks.iter_mut().find(|t| t.id == task_id) else { return };
        let items: Vec<FailedItem> = match only {
            Some(i) if i < t.failed.len() => vec![t.failed.remove(i)],
            Some(_) => return,
            None => std::mem::take(&mut t.failed),
        };
        let retry = t.retry.clone();
        match retry {
            Retry::Transfer { kind, src_fs, dest_fs, follow } => {
                // One task per destination folder.
                let mut groups: Vec<(VfsUri, Vec<VfsUri>)> = Vec::new();
                for item in items {
                    let Some(dir) = item.dest_dir else { continue };
                    match groups.iter_mut().find(|(d, _)| *d == dir) {
                        Some((_, v)) => v.push(item.source),
                        None => groups.push((dir, vec![item.source])),
                    }
                }
                for (dir, sources) in groups {
                    let title = format!("Retrying {} into {}", count(sources.len(), "item"), folder_label(&dir));
                    self.start_transfer(kind, src_fs.clone(), sources, dest_fs.clone(), dir, follow, title, window, cx);
                }
            }
            Retry::Delete { fs, policy } => {
                let uris: Vec<VfsUri> = items.into_iter().map(|i| i.source).collect();
                let title = format!("Retrying {}", count(uris.len(), "item"));
                self.start_delete(fs, uris, policy, title, window, cx);
            }
        }
        cx.notify();
    }

    // ---- notifications ----------------------------------------------------------------------

    pub(crate) fn toast(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let id = self.ops.next_id();
        self.ops.toasts.push(Toast { id, text: text.into(), error });
        if self.ops.toasts.len() > 4 {
            self.ops.toasts.remove(0);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(TOAST_SECS)).await;
            let _ = this.update(cx, |ws, cx| {
                ws.ops.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn log_error(&mut self, title: String, detail: String, full_disk_access: bool) {
        self.ops.errors.push(ErrorEntry {
            when: now_label(),
            title: title.into(),
            detail: detail.into(),
            full_disk_access,
        });
        if self.ops.errors.len() > MAX_ERRORS {
            self.ops.errors.remove(0);
        }
    }
}

/// Names Dusk Commander refuses before asking the file system.
fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        Err("Enter a name.")
    } else if name.contains('/') {
        Err("Names can't contain “/”.")
    } else if name.contains('\0') || name.chars().any(|c| c.is_control()) {
        Err("Names can't contain control characters.")
    } else if name == "." || name == ".." {
        Err("That name is reserved.")
    } else if name.len() > 255 {
        Err("That name is too long.")
    } else {
        Ok(())
    }
}

// ---- rendering ------------------------------------------------------------------------------------

pub(crate) fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button_base(id, label, theme).hover(|s| s.bg(theme.hover_bg))
}

/// A button without its hover style (an element takes only one).
fn button_base(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    div()
        .id(gpui::ElementId::Name(id))
        .px(px(10.))
        .py(px(3.))
        .rounded(px(5.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.pane_bg)
        .text_size(px(12.))
        .cursor_pointer()
        .child(label.into())
}

pub(crate) fn primary(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    color: Hsla,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button_base(id, label, theme).bg(color).border_color(color).text_color(theme.on_accent).hover(|s| s.opacity(0.9))
}

pub(crate) fn checkbox(
    id: &'static str,
    checked: bool,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .text_size(px(12.))
        .child(
            div()
                .size(px(13.))
                .rounded(px(3.))
                .border_1()
                .border_color(if checked { theme.accent } else { theme.border })
                .bg(if checked { theme.accent } else { theme.pane_bg })
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.on_accent)
                .text_size(px(10.))
                .when(checked, |d| d.child("✓")),
        )
        .child(label)
}

fn progress_bar(fraction: f32, theme: &Theme, color: Hsla) -> impl IntoElement {
    div()
        .h(px(4.))
        .w_full()
        .rounded(px(2.))
        .bg(theme.key_bg)
        .child(div().h_full().rounded(px(2.)).bg(color).w(relative(fraction.clamp(0.0, 1.0))))
}

fn fraction(p: &Progress) -> f32 {
    if p.bytes_total > 0 {
        p.bytes_done as f32 / p.bytes_total as f32
    } else if p.items_total > 0 {
        p.items_done as f32 / p.items_total as f32
    } else {
        0.0
    }
}

impl Workspace {
    /// The dialog over the whole window, if one is open.
    pub(crate) fn render_modal(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.ops.modal.as_ref()?;
        let card = match modal {
            Modal::Transfer { kind, sources, dest, follow, guard, .. } => {
                let verb = if *kind == TransferKind::Copy { "Copy" } else { "Move" };
                // Undo covers this Mac's disks only (SPEC §2.2): say so before it runs.
                let remote =
                    !dest.is_local() || (*kind == TransferKind::Move && sources.iter().any(|t| !t.uri.is_local()));
                let guard_row = guard.as_ref().map(|g| danger_row(g, theme));
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                let follow = *follow;
                let names: Vec<AnyElement> = sources
                    .iter()
                    .take(5)
                    .map(|t| div().text_size(px(12.)).ellipsis().child(t.display.to_string()).into_any_element())
                    .collect();
                let more = sources.len().saturating_sub(5);
                div()
                    .child(title(format!("{verb} {} to “{}”?", items_label(sources), folder_label(dest))))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.text_secondary)
                            .ellipsis()
                            .child(dest.path().to_string_lossy().into_owned()),
                    )
                    .child(div().flex().flex_col().gap_0p5().py_1().children(names).when(more > 0, |d| {
                        d.child(
                            div().text_size(px(12.)).text_color(theme.text_secondary).child(format!("and {more} more")),
                        )
                    }))
                    .child(checkbox("follow", follow, "Copy what symlinks point to, not the links", theme).on_click(
                        cx.listener(|ws, _: &ClickEvent, _, cx| {
                            if let Some(Modal::Transfer { follow, .. }) = &mut ws.ops.modal {
                                *follow = !*follow;
                            }
                            cx.notify();
                        }),
                    ))
                    .when(remote, |d| d.child(no_undo_note(theme)))
                    .children(guard_row)
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", verb, if guard.is_some() { theme.danger } else { theme.accent }, theme)
                            .when(!ready, |b| b.opacity(0.5))
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::Sync { items, guard, .. } => {
                let guard_row = guard.as_ref().map(|g| danger_row(g, theme));
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                let right = items.iter().filter(|i| i.to_right).count();
                let left = items.len() - right;
                let replaces = items.iter().filter(|i| i.replaces).count();
                let mut lines = Vec::new();
                if right > 0 {
                    lines.push(format!("Copy {} to the right.", count_label(right)));
                }
                if left > 0 {
                    lines.push(format!("Copy {} to the left.", count_label(left)));
                }
                if replaces > 0 {
                    let remote = items.iter().any(|i| i.replaces && !i.dest_dir.is_local());
                    lines.push(format!(
                        "{} replace{} what's there now{}.",
                        if replaces == 1 { "1 of them".to_string() } else { format!("{replaces} of them") },
                        if replaces == 1 { "s" } else { "" },
                        if remote {
                            " (on a server, the old version is deleted for good)"
                        } else {
                            ", which goes to the Trash"
                        }
                    ));
                }
                div()
                    .child(title(format!("Sync {}?", count_label(items.len()))))
                    .children(
                        lines.into_iter().map(|l| div().text_size(px(12.)).text_color(theme.text_secondary).child(l)),
                    )
                    .children(guard_row)
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Sync", theme.accent, theme)
                            .when(!ready, |b| b.opacity(0.5))
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::Delete { targets, no_trash, guard, .. } => {
                let guard_row = guard.as_ref().map(|g| danger_row(g, theme));
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                let it = if targets.len() == 1 { "It" } else { "They" };
                let note = if *no_trash {
                    format!("This volume has no Trash. {it} will be deleted immediately, and you can't undo this.")
                } else {
                    format!("{it} will be deleted immediately. You can't undo this.")
                };
                div()
                    .child(title(format!("Delete {} permanently?", items_label(targets))))
                    .child(div().text_size(px(12.)).text_color(theme.text_secondary).child(note))
                    .children(guard_row)
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Delete", theme.danger, theme)
                            .when(!ready, |b| b.opacity(0.5))
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::RemoveQuarantine { what, .. } => div()
                .child(title(format!("Remove the quarantine from {what}?")))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text_secondary)
                        .whitespace_normal()
                        .child("macOS will open it without the Gatekeeper check it gives downloaded software. Only do this for software you trust and got from a source you trust."),
                )
                .child(buttons(vec![
                    button("cancel", "Cancel", theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                        .into_any_element(),
                    primary("ok", "Remove Quarantine", theme.danger, theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                        .into_any_element(),
                ])),
            Modal::Confirm { title: t, body, button: b, .. } => div()
                .child(title(t.clone()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text_secondary)
                        .whitespace_normal()
                        .child(body.clone()),
                )
                .child(buttons(vec![
                    button("cancel", "Cancel", theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                        .into_any_element(),
                    primary("ok", b.clone(), theme.danger, theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                        .into_any_element(),
                ])),
            Modal::LinkRules { canonical, other, .. } => {
                let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let (c, o) = (name(canonical), name(other));
                div()
                    .child(title(format!("Replace {o} with a link to {c}?")))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_secondary)
                            .whitespace_normal()
                            .child(format!("{o} goes to the Trash, and a symbolic link named {o} that points to {c} takes its place, so both tools read the same rules. Anything only {o} said is lost unless you put it back from the Trash.")),
                    )
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Replace with Link", theme.danger, theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::ComposeDown { project, engine, guard, .. } => {
                let guard_row = guard.as_ref().map(|g| danger_row(g, theme));
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                div()
                    .child(title(format!("Compose Down “{project}”?")))
                    .child(div().text_size(px(12.)).text_color(theme.text_secondary).child(format!(
                        "Stops and removes the stack's containers and networks on {engine}. Named volumes and \
                         images stay, and Compose Up creates the containers again."
                    )))
                    .children(guard_row)
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Compose Down", theme.danger, theme)
                            .when(!ready, |b| b.opacity(0.5))
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::RemoveContainer { name, guard, .. } => {
                let guard_row = guard.as_ref().map(|g| danger_row(g, theme));
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                div()
                    .child(title(format!("Remove container “{name}”?")))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_secondary)
                            .child("Its own files go with it; named volumes and the image stay. You can't undo this."),
                    )
                    .children(guard_row)
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Remove", theme.danger, theme)
                            .when(!ready, |b| b.opacity(0.5))
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
            Modal::Conflict { conflict, apply_to_all } => {
                let c = conflict.as_ref()?;
                let name = c.dest.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let folder = c.dest.parent().map(|p| folder_label(&p)).unwrap_or_default();
                let now = crate::format::now();
                let describe = |m: &dusk_vfs::EntryMeta| {
                    let size = if m.is_dir_like() { "Folder".to_string() } else { format::size(m.size.unwrap_or(0)) };
                    let date = m
                        .modified
                        .map(|t| format::date(t, now, AppConfig::config(cx).panes.date_format))
                        .unwrap_or_default();
                    format!("{size} · modified {date}")
                };
                let row = |label: &'static str, text: String| {
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(12.))
                        .child(div().w(px(80.)).text_color(theme.text_secondary).child(label))
                        .child(text)
                };
                let apply = *apply_to_all;
                let choice = |id: &'static str, label: &'static str, choice: ConflictChoice| {
                    button(id, label, theme)
                        .on_click(cx.listener(move |ws, _: &ClickEvent, w, cx| ws.answer_conflict(choice, w, cx)))
                        .into_any_element()
                };
                div()
                    .child(title(format!("“{name}” already exists in “{folder}”")))
                    .child(row("Existing", describe(&c.dest_meta)))
                    .child(row("Incoming", describe(&c.source_meta)))
                    .child(checkbox("apply-all", apply, "Do the same for every conflict in this task", theme).on_click(
                        cx.listener(|ws, _: &ClickEvent, _, cx| {
                            if let Some(Modal::Conflict { apply_to_all, .. }) = &mut ws.ops.modal {
                                *apply_to_all = !*apply_to_all;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pt_2()
                            .child(
                                div()
                                    .id("stop")
                                    .text_size(px(12.))
                                    .text_color(theme.danger)
                                    .cursor_pointer()
                                    .child("Stop transfer")
                                    .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| {
                                        ws.answer_conflict(ConflictChoice::Cancel, w, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(choice("skip", "Skip", ConflictChoice::Skip))
                            .child(choice("newer", "Replace if Newer", ConflictChoice::OverwriteIfNewer))
                            .child(choice("replace", "Replace", ConflictChoice::Overwrite))
                            .child(
                                primary("keep", "Keep Both", theme.accent, theme)
                                    .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| {
                                        ws.answer_conflict(ConflictChoice::Rename, w, cx)
                                    }))
                                    .into_any_element(),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.text_tertiary)
                            .child("Replaced items go to the Trash. Return keeps both, Esc skips."),
                    )
            }
            Modal::BugReport(r) => self.render_bug_report(r, theme, cx),
            Modal::Prompt { kind, input, error, busy, guard } => {
                let (heading, ok) = match kind {
                    PromptKind::Rename { from, .. } => (format!("Rename “{}”", from.display), "Rename"),
                    PromptKind::NewFolder { dir, .. } => (format!("New folder in “{}”", folder_label(dir)), "Create"),
                    PromptKind::Tags { what, .. } => (format!("Tags for {what}"), "Save"),
                };
                let remote = match kind {
                    PromptKind::Rename { from, .. } => !from.uri.is_local(),
                    PromptKind::NewFolder { dir, .. } => !dir.is_local(),
                    PromptKind::Tags { .. } => false,
                };
                let tags_hint = matches!(kind, PromptKind::Tags { .. });
                let ready = guard.as_ref().is_none_or(|g| g.typed(cx));
                div()
                    .child(title(heading))
                    .child(input.clone())
                    .when(tags_hint, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.text_tertiary)
                                .child("Separate tags with commas. Leave empty to remove them all."),
                        )
                    })
                    .when(remote, |d| d.child(no_undo_note(theme)))
                    .when_some(error.clone(), |d, e| {
                        d.child(div().text_size(px(12.)).text_color(theme.danger).child(e))
                    })
                    .children(guard.as_ref().map(|g| danger_row(g, theme)))
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary(
                            "ok",
                            if *busy { "Working…" } else { ok },
                            if guard.is_some() { theme.danger } else { theme.accent },
                            theme,
                        )
                        .when(!ready, |b| b.opacity(0.5))
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                        .into_any_element(),
                    ]))
            }
            Modal::Secret { kind: SecretKind::Ssh { request: Some(req), .. }, input, .. } => {
                let prompt = div()
                    .text_size(px(12.))
                    .text_color(theme.text_secondary)
                    .whitespace_normal()
                    .children(req.prompt.trim_end().lines().map(|l| div().child(l.to_string())));
                let cancel = |label: &'static str| {
                    button("cancel", label, theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                        .into_any_element()
                };
                let ok = |label: &'static str| {
                    primary("ok", label, theme.accent, theme)
                        .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                        .into_any_element()
                };
                match req.kind {
                    AskKind::Secret => div()
                        .child(title(format!("Sign in to {}", req.host)))
                        .child(prompt)
                        .child(input.clone())
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.text_tertiary)
                                .child("Dusk Commander passes this to ssh and doesn't keep it."),
                        )
                        .child(buttons(vec![cancel("Cancel"), ok("Sign In")])),
                    AskKind::HostKey => div()
                        .child(title(format!("New host key for {}", req.host)))
                        .child(prompt)
                        .child(div().text_size(px(12.)).text_color(theme.text_secondary).whitespace_normal().child(
                            "Continue only if this fingerprint is the one you expect for this server. \
                                 ssh then adds it to known_hosts, as in Terminal.",
                        ))
                        .child(buttons(vec![
                            cancel("Cancel"),
                            primary("trust", "Trust and Connect", theme.accent, theme)
                                .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.trust_host_key(w, cx)))
                                .into_any_element(),
                        ])),
                    AskKind::Confirm => div()
                        .child(title(format!("ssh asks about {}", req.host)))
                        .child(prompt)
                        .child(buttons(vec![cancel("No"), ok("Yes")])),
                    AskKind::Notice => {
                        div().child(title(format!("ssh: {}", req.host))).child(prompt).child(buttons(vec![ok("OK")]))
                    }
                }
            }
            Modal::Secret { kind: SecretKind::Ssh { request: None, .. }, .. } => div(),
            Modal::Secret { kind: SecretKind::Archive { archive, .. }, input, note } => {
                let name = archive.title().map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
                div()
                    .child(title(format!("Password for “{name}”")))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_secondary)
                            .child("Dusk Commander keeps it in memory while the archive is open and never saves it."),
                    )
                    .child(input.clone())
                    .when_some(note.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(theme.danger).child(e)))
                    .child(buttons(vec![
                        button("cancel", "Cancel", theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_cancel(&ModalCancel, w, cx)))
                            .into_any_element(),
                        primary("ok", "Open", theme.accent, theme)
                            .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.modal_confirm(&ModalConfirm, w, cx)))
                            .into_any_element(),
                    ]))
            }
        };
        let wide = matches!(modal, Modal::Conflict { .. } | Modal::BugReport(_));
        Some(
            div()
                .id("modal-backdrop")
                .key_context("Modal")
                .track_focus(&self.ops.modal_focus)
                .on_action(cx.listener(Self::modal_confirm))
                .on_action(cx.listener(Self::modal_cancel))
                // Pane-switching keys stay inside the dialog.
                .on_action(|_: &SwitchPane, _, _| {})
                .on_action(|_: &SwapPanes, _, _| {})
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme.overlay)
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .child(
                    card.w(px(if wide { 560. } else { 420. }))
                        .h_auto()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_4()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.chrome_bg)
                        .shadow_lg(),
                )
                .into_any_element(),
        )
    }

    /// The footer's task pill: running tasks with overall progress, or recent errors.
    pub(crate) fn render_task_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running: Vec<&TaskEntry> = self.ops.tasks.iter().filter(|t| t.status == TaskStatus::Running).collect();
        let errors = self.ops.errors.len();
        if running.is_empty() && errors == 0 && self.ops.tasks.is_empty() {
            return None;
        }
        let label = if !running.is_empty() {
            let (done, total) = running.iter().fold((0u64, 0u64), |(d, t), task| {
                (d + task.progress.bytes_done, t + task.progress.bytes_total.max(1))
            });
            let pct = (done as f64 / total.max(1) as f64 * 100.0).min(100.0);
            format!("{} · {pct:.0}%", count(running.len(), "task"))
        } else if errors > 0 {
            format!("⚠ {}", count(errors, "error"))
        } else {
            "Tasks".to_string()
        };
        Some(
            div()
                .id("task-pill")
                .px(px(8.))
                .rounded(px(9.))
                .bg(if running.is_empty() && errors > 0 { theme.warning_bg } else { theme.key_bg })
                .text_color(if running.is_empty() && errors > 0 { theme.warning_text } else { theme.text })
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(|ws, _: &ClickEvent, w, cx| ws.show_tasks(&ShowTasks, w, cx)))
                .into_any_element(),
        )
    }

    /// The bottom drawer: tasks with pause/resume/cancel and per-item retry, then recent errors.
    pub(crate) fn render_drawer(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.ops.drawer_open {
            return None;
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for task in self.ops.tasks.iter().rev() {
            rows.push(self.render_task(task, theme, cx));
        }
        if rows.is_empty() {
            rows.push(div().text_color(theme.text_tertiary).child("No tasks yet.").into_any_element());
        }
        let errors: Vec<AnyElement> = self
            .ops
            .errors
            .iter()
            .rev()
            .enumerate()
            .map(|(i, e)| {
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .py_0p5()
                    .child(div().w(px(56.)).text_color(theme.text_tertiary).child(e.when.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().ellipsis().child(e.title.clone()))
                            .child(div().text_color(theme.text_secondary).child(e.detail.clone())),
                    )
                    .when(e.full_disk_access, |d| {
                        d.child(
                            button(format!("fda-{i}"), "Open Privacy Settings", theme)
                                .on_click(|_, _, _| launch::open_full_disk_access_settings()),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let has_errors = !errors.is_empty();
        let tabs = self.render_drawer_tabs(theme, cx);
        let content = match self.render_terminal(theme, window, cx).or_else(|| self.render_run(theme, cx)) {
            Some(shown) => shown,
            None => self.render_tasks_and_errors(rows, errors, has_errors, theme, cx),
        };
        Some(
            div()
                .id("drawer")
                .relative()
                .h(px(self.ops.drawer_height))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.chrome_bg)
                .text_size(px(12.))
                .child(
                    // Drag the top edge to resize.
                    div()
                        .id("drawer-resize")
                        .absolute()
                        .top(px(-3.))
                        .left_0()
                        .right_0()
                        .h(px(6.))
                        .cursor_row_resize()
                        .on_drag(DrawerResize, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
                .children(tabs)
                .child(content)
                .into_any_element(),
        )
    }

    fn render_tasks_and_errors(
        &self,
        rows: Vec<AnyElement>,
        errors: Vec<AnyElement>,
        has_errors: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .id("drawer-tasks")
                        .flex_1()
                        .min_w_0()
                        .overflow_y_scroll()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(section_title("Tasks", theme))
                        .children(rows),
                )
                .child(div().w(px(1.)).h_full().bg(theme.border))
                .child(
                    div()
                        .id("drawer-errors")
                        .w(relative(0.38))
                        .overflow_y_scroll()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(section_title("Recent errors", theme))
                                .child(div().flex_1())
                                .when(has_errors, |d| {
                                    d.child(button("clear-errors", "Clear", theme).on_click(cx.listener(
                                        |ws, _: &ClickEvent, _, cx| {
                                            ws.ops.errors.clear();
                                            cx.notify();
                                        },
                                    )))
                                }),
                        )
                        .when(!has_errors, |d| d.child(div().text_color(theme.text_tertiary).child("None.")))
                        .children(errors),
                )
                .into_any_element()
        }
    }

    fn render_task(&self, task: &TaskEntry, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = task.id;
        let p = &task.progress;
        let running = task.status == TaskStatus::Running;
        let paused = running && task.handle.is_paused();
        let detail = match task.status {
            TaskStatus::Running if p.retrying.is_some() => {
                format!("Connection lost. Retrying ({} of {})…", p.retrying.unwrap_or(1), dusk_core::transfer::RETRIES)
            }
            TaskStatus::Running if p.bytes_total > 0 => {
                let rate = if paused { "paused".to_string() } else { format!("{}/s", format::size(task.rate as u64)) };
                format!("{} of {} · {rate}", format::size(p.bytes_done), format::size(p.bytes_total))
            }
            TaskStatus::Running => format!("{} of {} items", p.items_done, p.items_total),
            TaskStatus::Done => "Done".to_string(),
            TaskStatus::Cancelled => "Stopped".to_string(),
            TaskStatus::Failed => format!("{} couldn't be done", count(task.failed.len(), "item")),
        };
        let color = match task.status {
            TaskStatus::Failed => theme.danger,
            TaskStatus::Done => theme.success,
            _ => theme.accent,
        };
        let failed: Vec<AnyElement> = task
            .failed
            .iter()
            .enumerate()
            .take(20)
            .map(|(i, f)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .child(div().flex_1().min_w_0().ellipsis().text_color(theme.text_secondary).child(format!(
                        "{} — {}",
                        f.source.path().to_string_lossy(),
                        f.error
                    )))
                    .child(
                        button(format!("retry-{id}-{i}"), "Retry", theme)
                            .on_click(cx.listener(move |ws, _: &ClickEvent, w, cx| ws.retry_items(id, Some(i), w, cx))),
                    )
                    .into_any_element()
            })
            .collect();
        let more_failed = task.failed.len() > 1;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().ellipsis().child(task.title.clone()))
                    .child(div().text_color(theme.text_secondary).child(detail))
                    .when(running, |d| {
                        d.child(button(format!("pause-{id}"), if paused { "Resume" } else { "Pause" }, theme).on_click(
                            cx.listener(move |ws, _: &ClickEvent, _, cx| {
                                if let Some(t) = ws.ops.tasks.iter().find(|t| t.id == id) {
                                    t.handle.set_paused(!t.handle.is_paused());
                                }
                                cx.notify();
                            }),
                        ))
                        .child(button(format!("cancel-{id}"), "Cancel", theme).on_click(
                            cx.listener(move |ws, _: &ClickEvent, _, cx| {
                                if let Some(t) = ws.ops.tasks.iter().find(|t| t.id == id) {
                                    t.handle.cancel();
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .when(!running && more_failed, |d| {
                        d.child(
                            button(format!("retry-all-{id}"), "Retry All", theme).on_click(
                                cx.listener(move |ws, _: &ClickEvent, w, cx| ws.retry_items(id, None, w, cx)),
                            ),
                        )
                    }),
            )
            .when(running, |d| d.child(progress_bar(fraction(p), theme, color)))
            .children(failed)
            .into_any_element()
    }

    /// Toasts stacked above the footer, bottom right (SPEC §2.8).
    pub(crate) fn render_toasts(&self, theme: &Theme) -> Option<AnyElement> {
        if self.ops.toasts.is_empty() {
            return None;
        }
        let bottom = if self.ops.drawer_open { 24. + self.ops.drawer_height + 12. } else { 24. + 12. };
        Some(
            div()
                .absolute()
                .right(px(12.))
                .bottom(px(bottom))
                .flex()
                .flex_col()
                .gap_1p5()
                .items_end()
                .children(self.ops.toasts.iter().map(|t| {
                    div()
                        .max_w(px(420.))
                        .px_3()
                        .py_1p5()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if t.error { theme.danger } else { theme.border })
                        .bg(theme.chrome_bg)
                        .shadow_md()
                        .text_size(px(12.))
                        .text_color(if t.error { theme.danger } else { theme.text })
                        .child(t.text.clone())
                }))
                .into_any_element(),
        )
    }
}

pub(crate) fn title(text: String) -> gpui::Div {
    div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(text)
}

pub(crate) fn section_title(text: &'static str, theme: &Theme) -> gpui::Div {
    div().text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_secondary).child(text)
}

pub(crate) fn buttons(children: Vec<AnyElement>) -> gpui::Div {
    div().flex().justify_end().gap_2().pt_2().children(children)
}

fn count_label(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

/// For operations on another file system, which Undo can't reverse (SPEC §2.2).
fn no_undo_note(theme: &Theme) -> AnyElement {
    div()
        .text_size(px(11.))
        .text_color(theme.text_secondary)
        .child("This can't be undone with ⌘Z: Undo works on this Mac's disks only.")
        .into_any_element()
}

/// The "type the host name" row of a dialog on a dangerous host (SPEC §2.9).
fn danger_row(g: &DangerGuard, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .mt_1()
        .p_2()
        .rounded(px(6.))
        .bg(theme.danger.opacity(0.1))
        .border_1()
        .border_color(theme.danger)
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.danger)
                .whitespace_normal()
                .child(format!("{} is marked as a danger location. Type its name to continue.", g.host)),
        )
        .child(g.input.clone())
        .into_any_element()
}

/// "Copying 3 items to Docs" → "Copy 3 items to Docs": the task title as an undo label.
fn undo_label(title: &str) -> String {
    for (ing, verb) in [("Copying", "Copy"), ("Moving", "Move"), ("Deleting", "Delete"), ("Duplicating", "Duplicate")] {
        if let Some(rest) = title.strip_prefix(ing) {
            return format!("{verb}{rest}");
        }
    }
    title.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_validated() {
        assert!(validate_name("ok.txt").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\0b").is_err());
        assert!(validate_name("a\nb").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name(&"x".repeat(256)).is_err());
    }
}
