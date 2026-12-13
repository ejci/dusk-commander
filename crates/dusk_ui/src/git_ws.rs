//! The workspace side of the Git view (SPEC §2.4): opening it (`Cmd+K G` Changes, `Cmd+K H`
//! History, a click on the branch badge) and routing its events — the focused change's diff
//! or commit in a Detail tab over the other pane, `Enter` jumping to a file.

use dusk_core::IoRuntime;
use dusk_core::compare::{self, Comparison};
use dusk_projects::lockfile::LockDiff;

/// How much of a lockfile is read for its package summary.
const LOCK_LIMIT: u64 = 32 << 20;
use dusk_git::{Change, Content};
use dusk_vfs::{CancellationToken, VfsPath, VfsUri};
use gpui::{AppContext as _, Context, Entity, Focusable, WeakEntity, Window};

use crate::actions::*;
use crate::config::AppConfig;
use crate::detail::DetailView;
use crate::git_detail::CommitView;
use crate::git_view::{GitEvent, GitView, Section};
use crate::pane::Pane;
use crate::workspace::Workspace;

#[derive(Default)]
pub(crate) struct GitState {
    /// The last Git view opened, and the Detail tab it fills.
    view: Option<WeakEntity<GitView>>,
    detail: Option<WeakEntity<DetailView>>,
    /// A Detail tab was opened for the view (so a missing one was closed by the user).
    had_detail: bool,
}

impl Workspace {
    pub(crate) fn open_git_changes(&mut self, _: &OpenGitChanges, window: &mut Window, cx: &mut Context<Self>) {
        self.open_git(Section::Changes, window, cx);
    }

    pub(crate) fn open_git_history(&mut self, _: &OpenGitHistory, window: &mut Window, cx: &mut Context<Self>) {
        self.open_git(Section::History, window, cx);
    }

    fn open_git(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        if let Some(view) = pane.read(cx).git_view().cloned() {
            view.update(cx, |v, cx| v.set_section(section, cx));
            window.focus(&view.focus_handle(cx));
            return;
        }
        let Some(dir) = pane.read(cx).location().local_path().map(|p| p.to_path_buf()) else {
            self.toast("Git works in folders on this Mac.", true, cx);
            return;
        };
        let job = IoRuntime::spawn_blocking(move || dusk_git::discover(&dir));
        let pane_weak = pane.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let repo = job.await.ok().flatten();
            let _ = this.update_in(cx, |ws, window, cx| {
                let Some(pane) = pane_weak.upgrade() else { return };
                match repo {
                    Some(repo) => ws.show_git_view(pane, repo, section, window, cx),
                    None => ws.toast("This folder isn't in a Git repository.", true, cx),
                }
            });
        })
        .detach();
    }

    fn show_git_view(
        &mut self,
        pane: Entity<Pane>,
        repo: dusk_git::Repo,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = AppConfig::config(cx).git.clone();
        let options = dusk_git::Options { max_files: config.status_limit.max(1) as usize, show_ignored: false };
        let fs = pane.read(cx).fs();
        let view = cx.new(|cx| GitView::new(repo, fs, options, section, cx));
        cx.subscribe_in(&view, window, |ws, view, event: &GitEvent, window, cx| {
            ws.git_event(view.clone(), event, window, cx);
        })
        .detach();
        self.close_details(window, cx);
        pane.update(cx, |p, cx| p.open_git_view(view.clone(), cx));
        self.git.view = Some(view.downgrade());
        self.git.detail = None;
        self.git.had_detail = false;
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    /// The pane showing `view`.
    fn git_host(&self, view: &Entity<GitView>, cx: &Context<Self>) -> Option<Entity<Pane>> {
        [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).git_view() == Some(view))
    }

    /// The Git Detail tab over the pane that doesn't show `view`, made if needed. `None` when
    /// the user closed it (and `open` isn't set) or something else is shown there.
    fn git_detail(&mut self, view: &Entity<GitView>, open: bool, cx: &mut Context<Self>) -> Option<Entity<DetailView>> {
        let host = self.git_host(view, cx)?;
        let other = self.other(&host);
        let ours = self.git.detail.as_ref().and_then(|d| d.upgrade());
        let shown = other.read(cx).detail().cloned();
        if let (Some(d), Some(s)) = (&ours, &shown)
            && d == s
        {
            return ours;
        }
        if !open && (shown.is_some() || self.git.had_detail) {
            return None;
        }
        let fs = host.read(cx).fs();
        let detail = cx.new(|cx| DetailView::new(fs, cx));
        other.update(cx, |p, cx| p.set_detail(Some(detail.clone()), cx));
        self.git.detail = Some(detail.downgrade());
        self.git.had_detail = true;
        Some(detail)
    }

    fn git_event(&mut self, view: Entity<GitView>, event: &GitEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            GitEvent::ShowChange { change, open } => {
                let Some(detail) = self.git_detail(&view, *open, cx) else {
                    view.update(cx, |v, _| v.detail_closed());
                    return;
                };
                let repo = view.read(cx).repo().clone();
                show_change(&detail, repo, change.clone(), cx);
            }
            GitEvent::ShowCommit { id, open } => {
                let Some(detail) = self.git_detail(&view, *open, cx) else {
                    view.update(cx, |v, _| v.detail_closed());
                    return;
                };
                if detail.read(cx).commit().is_some_and(|c| c.read(cx).id() == id) {
                    return;
                }
                let repo = view.read(cx).repo().clone();
                let id = id.clone();
                let commit = cx.new(|cx| CommitView::new(repo, id, cx));
                detail.update(cx, |d, cx| d.show_commit(commit, cx));
            }
            GitEvent::MountCommit { id, other_pane } => {
                let Some(host) = self.git_host(&view, cx) else { return };
                let root = view.read(cx).repo().root.clone();
                let uri = VfsUri::git_tree(root.as_path(), id.clone(), VfsPath::root());
                let target = if *other_pane { self.other(&host) } else { host };
                if *other_pane {
                    target.update(cx, |p, cx| p.set_detail(None, cx));
                    self.git.detail = None;
                    view.update(cx, |v, _| v.detail_closed());
                }
                // A new tab: closing it (⌘W) returns to the log.
                target.update(cx, |p, cx| p.open_new_tab(uri, cx));
                window.focus(&target.focus_handle(cx));
            }
            GitEvent::OpenFile(path) => {
                let Some(host) = self.git_host(&view, cx) else { return };
                let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return };
                let folder = VfsUri::local(dir);
                let name = VfsPath::from(std::path::Path::new(name));
                self.close_details(window, cx);
                host.update(cx, |p, cx| {
                    p.close_git_view(cx);
                    if p.location() == &folder {
                        p.refresh(Some(name), cx);
                    } else {
                        p.navigate(folder, Some(name), cx);
                    }
                });
                window.focus(&host.focus_handle(cx));
            }
        }
    }

    /// Closes the Git Detail tab once its view isn't shown any more (Back, another tab).
    pub(crate) fn git_pane_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.git.view.as_ref().and_then(|v| v.upgrade()) else {
            self.git.view = None;
            return;
        };
        if self.git_host(&view, cx).is_some() {
            return;
        }
        if ![&self.left, &self.right].iter().any(|p| p.read(cx).holds_git_view(&view)) {
            self.git.view = None;
        }
        let Some(detail) = self.git.detail.take().and_then(|d| d.upgrade()) else { return };
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail() == Some(&detail) {
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
        self.git.had_detail = false;
    }
}

/// A working-tree change's diff, side by side: `.env*` files as a key-only diff with values
/// hidden, binary or large files as "differ".
fn show_change(detail: &Entity<DetailView>, repo: dusk_git::Repo, change: Change, cx: &mut Context<Workspace>) {
    let (l, r) = change.group.sides();
    let name = change.path.to_string_lossy().into_owned();
    let left = match &change.from {
        Some(from) => format!("{} · {l}", from.display()),
        None => format!("{name} · {l}"),
    };
    let right = format!("{name} · {r}");
    // Lockfiles are read further (their package summary is short even when they are not);
    // the raw diff still has the usual limit.
    let file = name.rsplit('/').next().unwrap_or(&name).to_string();
    let lockfile = dusk_projects::lockfile::is_lockfile(&file);
    let job = IoRuntime::spawn_blocking(move || -> Result<(Comparison, Option<LockDiff>), String> {
        if change.is_dir {
            return Err("an untracked folder. Press ↩ to open it and see its files.".into());
        }
        let limit = if lockfile { LOCK_LIMIT } else { compare::TEXT_LIMIT };
        let v = dusk_git::versions(&repo, &change, limit)?;
        let bytes = |c: &Content| match c {
            Content::Bytes(b) => b.clone(),
            _ => Vec::new(),
        };
        let (old, new) = (bytes(&v.old), bytes(&v.new));
        let lock = lockfile
            .then(|| {
                let (o, n) = (std::str::from_utf8(&old).ok()?, std::str::from_utf8(&new).ok()?);
                dusk_projects::lockfile::summarize(&file, o, n)
            })
            .flatten();
        let too_large = |c: &Content| matches!(c, Content::TooLarge(_)) || c.size() > compare::TEXT_LIMIT;
        let comparison = if too_large(&v.old) || too_large(&v.new) {
            Comparison::Bytes { identical: false, sizes: (v.old.size(), v.new.size()) }
        } else {
            compare::compare_contents(&name, &old, &new)
        };
        Ok((comparison, lock))
    });
    let result = async move { job.await.map_err(|e| e.to_string()).and_then(|r| r) };
    detail.update(cx, |d, cx| {
        let fs = d.fs();
        d.show_comparison_with_lock(fs, left, right, CancellationToken::new(), result, cx);
    });
}

impl Workspace {
    /// The repository of the active pane: its Git view's, or the one its local folder is in.
    fn active_repo(&self, window: &Window, cx: &Context<Self>) -> Result<Option<dusk_git::Repo>, &'static str> {
        let pane = self.active_pane(window, cx);
        if let Some(v) = pane.read(cx).git_view() {
            return Ok(Some(v.read(cx).repo().clone()));
        }
        match pane.read(cx).location().local_path() {
            Some(_) => Ok(None),
            None => Err("Git works in folders on this Mac."),
        }
    }

    /// Palette: Git: Branches… — local and remote branches; picking one browses its tree
    /// (`git-tree://`, pinned to the commit it points at now).
    pub(crate) fn git_branches(&mut self, _: &GitBranches, window: &mut Window, cx: &mut Context<Self>) {
        self.git_list(true, window, cx);
    }

    /// Palette: Git: Worktrees… — picking one opens its folder.
    pub(crate) fn git_worktrees(&mut self, _: &GitWorktrees, window: &mut Window, cx: &mut Context<Self>) {
        self.git_list(false, window, cx);
    }

    fn git_list(&mut self, branches: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let known = match self.active_repo(window, cx) {
            Ok(r) => r,
            Err(why) => {
                self.toast(why, true, cx);
                return;
            }
        };
        let pane = self.active_pane(window, cx);
        let dir = pane.read(cx).location().local_path().map(|p| p.to_path_buf());
        let origin = window.focused(cx);
        enum Listed {
            Branches(dusk_git::Repo, Vec<dusk_git::refs::Branch>),
            Worktrees(Vec<dusk_git::refs::Worktree>),
        }
        let job = IoRuntime::spawn_blocking(move || -> Result<Listed, String> {
            let repo = match known {
                Some(r) => r,
                None => dir
                    .and_then(|d| dusk_git::discover(&d))
                    .ok_or_else(|| "This folder isn't in a Git repository.".to_string())?,
            };
            if branches {
                Ok(Listed::Branches(repo.clone(), dusk_git::refs::branches(&repo)?))
            } else {
                Ok(Listed::Worktrees(dusk_git::refs::worktrees(&repo)?))
            }
        });
        let pane_weak = pane.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update_in(cx, |ws, window, cx| {
                let listed = match result {
                    Ok(l) => l,
                    Err(e) => return ws.toast(e, true, cx),
                };
                let (placeholder, items): (&str, Vec<(String, Option<String>)>) = match &listed {
                    Listed::Branches(_, list) => (
                        "Browse a branch's files…",
                        list.iter()
                            .map(|b| {
                                let mut label = b.name.clone();
                                if let Some((_, ahead, behind)) = &b.upstream
                                    && (*ahead > 0 || *behind > 0)
                                {
                                    label.push_str(&format!("  ↑{ahead} ↓{behind}"));
                                }
                                label.push_str(&format!("  — {}", b.summary));
                                let note = if b.current { "current".to_string() } else { crate::docker::ago(b.time) };
                                (label, Some(note))
                            })
                            .collect(),
                    ),
                    Listed::Worktrees(list) => (
                        "Open a worktree…",
                        list.iter()
                            .map(|w| {
                                let branch = w.branch.clone().unwrap_or_else(|| "detached".into());
                                let label =
                                    format!("{}  — {branch}", crate::workspace::tilde(&w.path.to_string_lossy()));
                                let note = if w.missing {
                                    "missing"
                                } else if w.current {
                                    "current"
                                } else if w.main {
                                    "main"
                                } else {
                                    ""
                                };
                                (label, (!note.is_empty()).then(|| note.to_string()))
                            })
                            .collect(),
                    ),
                };
                if items.is_empty() {
                    return ws.toast("Nothing to list.", false, cx);
                }
                let palette = cx.new(|cx| crate::palette::Palette::chooser(placeholder, items, cx));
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
                        let Some(crate::palette::Choice::Item(i)) = choice else { return };
                        let Some(pane) = pane_weak.upgrade() else { return };
                        let uri = match &listed {
                            Listed::Branches(repo, list) => list
                                .get(*i)
                                .map(|b| VfsUri::git_tree(repo.root.as_path(), b.commit.clone(), VfsPath::root())),
                            Listed::Worktrees(list) => {
                                list.get(*i).filter(|w| !w.missing).map(|w| VfsUri::local(w.path.as_path()))
                            }
                        };
                        let Some(uri) = uri else { return };
                        // Over a Git or Docker view, a new tab keeps the view.
                        let overlaid = pane.read(cx).git_view().is_some() || pane.read(cx).docker().is_some();
                        pane.update(
                            cx,
                            |p, cx| {
                                if overlaid { p.open_new_tab(uri, cx) } else { p.navigate(uri, None, cx) }
                            },
                        );
                        window.focus(&pane.focus_handle(cx));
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
}
