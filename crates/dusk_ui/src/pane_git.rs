//! Git telemetry in file panes (SPEC §2.4, M10): the branch badge in the path bar, a letter on
//! changed items and a dot on folders with changes inside, the Git Status column, and the
//! changed-files filter (`Cmd+K M`). Status is read on the I/O runtime through `dusk_git`,
//! which never writes to the repository.
//!
//! A scan runs after each listing (sharing a result younger than two seconds with the other
//! pane), and again when the repository's own `.git` folder changes (a commit, a checkout, a
//! stage in the user's Git app) — which, unlike other changes, never reloads the folder.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dusk_git::{Kind, Mark, RepoStatus};
use gpui::{AnyElement, Context, Hsla, SharedString, Task, div, prelude::*, px};

use super::{Pane, Rows, Tab};
use crate::config::AppConfig;
use crate::theme::Theme;
use dusk_core::IoRuntime;
use dusk_vfs::{CancellationToken, VfsUri};

/// Scans this close together share one result.
const SHARE_FOR: Duration = Duration::from_secs(2);

pub(super) struct GitScan {
    location: VfsUri,
    /// `None` while the first scan runs, and outside repositories.
    pub status: Option<Arc<RepoStatus>>,
    /// Marks of the folder's items, by name.
    marks: Arc<HashMap<OsString, Mark>>,
    /// The folder is inside an untracked or ignored folder: every item shares its mark.
    all: Option<Mark>,
    cancel: Arc<AtomicBool>,
    _task: Option<Task<()>>,
    watch: Option<GitWatch>,
}

impl Drop for GitScan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Watches a repository's `.git` folder, so the badge and letters follow the user's Git app.
struct GitWatch {
    git_dir: PathBuf,
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for GitWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) fn kind_color(kind: Kind, theme: &Theme) -> Hsla {
    match kind {
        Kind::Modified | Kind::TypeChange => theme.warning_text,
        Kind::Added => theme.success,
        Kind::Deleted | Kind::Conflicted => theme.danger,
        Kind::Renamed | Kind::Untracked => theme.accent,
        Kind::Ignored => theme.text_tertiary,
    }
}

impl Tab {
    /// The Git scan of the folder shown, once one has finished.
    pub(super) fn git_here(&self) -> Option<&GitScan> {
        self.git.as_ref().filter(|g| g.location == self.location && g.status.is_some())
    }

    /// The mark of item `name` in the folder shown.
    pub(super) fn git_mark(&self, name: &std::ffi::OsStr) -> Option<Mark> {
        let g = self.git_here()?;
        g.all.or_else(|| g.marks.get(name).copied())
    }

    /// With the changed-files filter on (in a repository): only changed items and folders with
    /// changes inside.
    pub(super) fn by_changed(&self, rows: Rows, focus: Option<usize>) -> (Rows, Option<usize>) {
        if !self.changed_only || self.git_here().is_none() {
            return (rows, focus);
        }
        let focused = focus.and_then(|i| rows.get(i)).map(|r| r.name.clone());
        let kept: Vec<_> = rows
            .iter()
            .filter(|r| self.git_mark(r.name.as_os_str()).is_some_and(|m| m.kind.is_change()))
            .cloned()
            .collect();
        let focus = focused.and_then(|n| kept.iter().position(|r| r.name == n));
        (Arc::new(kept), focus)
    }
}

impl Pane {
    /// Reads Git status for tab `ix`'s folder (local folders in a repository), then redraws.
    /// `fresh`: don't reuse a recent result (the repository changed).
    pub(super) fn scan_git(&mut self, ix: usize, fresh: bool, cx: &mut Context<Self>) {
        let config = AppConfig::config(cx).git.clone();
        let Some(tab) = self.tabs.get_mut(ix) else { return };
        let dir = tab.location.local_path().map(|p| p.to_path_buf());
        let Some(dir) = dir.filter(|_| config.status && tab.search.is_none() && tab.error.is_none()) else {
            tab.git = None;
            return;
        };
        let options =
            dusk_git::Options { max_files: config.status_limit.max(0) as usize, show_ignored: config.show_ignored };
        let cancel = Arc::new(AtomicBool::new(false));
        let (id, location) = (tab.id, tab.location.clone());
        let c2 = cancel.clone();
        let max_age = if fresh { Duration::ZERO } else { SHARE_FOR };
        let wanted = location.clone();
        let job = IoRuntime::spawn_blocking(move || {
            let repo = dusk_git::discover(&dir)?;
            let status = dusk_git::scan_shared(&repo, options, c2, max_age)
                .inspect_err(|e| tracing::debug!(error = %e, "git status"))
                .ok()?;
            let mut marks = status.folder(&dir);
            let all = marks.remove(&OsString::new());
            Some((status, marks, all))
        });
        let task = cx.spawn(async move |this, cx| {
            let Ok(result) = job.await else { return };
            let _ = this.update(cx, |pane, cx| {
                let Some(ix) = pane.tabs.iter().position(|t| t.id == id) else { return };
                let tab = &mut pane.tabs[ix];
                if tab.location != wanted {
                    return;
                }
                let Some(git) = tab.git.as_mut() else { return };
                let old_status = git.status.clone();
                match result {
                    Some((status, marks, all)) => {
                        git.marks = Arc::new(marks);
                        git.all = all;
                        git.status = Some(status);
                    }
                    None => {
                        git.marks = Arc::default();
                        git.all = None;
                        git.status = None;
                    }
                }
                git._task = None;
                let git_dir = git.status.as_ref().map(|s| s.repo.git_dir.clone());
                let rewatch = git.watch.as_ref().map(|w| &w.git_dir) != git_dir.as_ref();
                let changed = old_status.is_none() != git.status.is_none() || tab.changed_only;
                if rewatch {
                    let watch = git_dir.and_then(|d| pane.watch_git(id, d, cx));
                    if let Some(git) = pane.tabs[ix].git.as_mut() {
                        git.watch = watch;
                    }
                }
                if changed {
                    pane.reshow(ix);
                }
                cx.notify();
            });
        });
        // Keep showing the last marks of this folder until the new ones arrive.
        let old = tab.git.take();
        let (status, marks, all, watch) = match old {
            Some(mut g) if g.location == tab.location => (g.status.take(), g.marks.clone(), g.all, g.watch.take()),
            // Another folder of the same repository: the badge stays while its marks load.
            Some(mut g)
                if g.status
                    .as_ref()
                    .is_some_and(|st| tab.location.local_path().is_some_and(|p| p.starts_with(&st.repo.root))) =>
            {
                (g.status.take(), Arc::default(), None, g.watch.take())
            }
            Some(mut g) => (None, Arc::default(), None, g.watch.take()),
            None => (None, Arc::default(), None, None),
        };
        tab.git = Some(GitScan { location, status, marks, all, cancel, _task: Some(task), watch });
    }

    fn watch_git(&self, tab_id: u64, git_dir: PathBuf, cx: &mut Context<Self>) -> Option<GitWatch> {
        let uri = VfsUri::local(git_dir.as_path());
        let cancel = CancellationToken::new();
        let mut rx = dusk_core::watch::watch_debounced(self.vfs.backend(&uri), uri, cancel.clone())?;
        let task = cx.spawn(async move |this, cx| {
            while rx.recv().await.is_some() {
                let alive = this.update(cx, |pane, cx| {
                    if let Some(ix) = pane.tabs.iter().position(|t| t.id == tab_id) {
                        pane.scan_git(ix, true, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Some(GitWatch { git_dir, cancel, _task: task })
    }

    /// Reads Git status again in every tab (Settings changed).
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            self.scan_git(ix, true, cx);
            self.reshow(ix);
        }
        cx.notify();
    }

    /// `Cmd+K M`: only changed items in the active tab, or everything again.
    pub fn toggle_changed_only(&mut self, cx: &mut Context<Self>) -> Result<bool, &'static str> {
        let ix = self.active;
        let tab = &mut self.tabs[ix];
        if !tab.changed_only && tab.git_here().is_none() {
            return Err(if AppConfig::config(cx).git.status {
                "This folder isn't in a Git repository."
            } else {
                "Git status is off (Settings → Git)."
            });
        }
        tab.changed_only = !tab.changed_only;
        let on = tab.changed_only;
        self.reshow(ix);
        cx.notify();
        Ok(on)
    }

    /// The repository of the active tab's folder, as last scanned.
    pub fn git_repo(&self) -> Option<dusk_git::Repo> {
        self.tab().git_here().and_then(|g| g.status.as_ref()).map(|s| s.repo.clone())
    }

    /// Path bar badge: `main ↑2 ↓1 *`, "Merging", "HEAD 3f2a1c9" when detached.
    /// `AI 3`: how many AI tool settings (`.claude/`, `AGENTS.md`, `.mcp.json`, …) this folder
    /// has, counted from its listing. A click opens the AI Config Inspector (SPEC §2.6).
    pub(super) fn render_ai_badge(&self, theme: &Theme) -> Option<AnyElement> {
        let tab = self.tab();
        if tab.search.is_some() || tab.location.local_path().is_none() {
            return None;
        }
        let n = tab.raw.iter().filter(|r| dusk_ai::inspector::is_marker(&r.display)).count();
        (n > 0).then(|| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .ml_2()
                .px_1p5()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.text_secondary)
                .id("ai-badge")
                .cursor_pointer()
                .hover(|h| h.bg(theme.hover_bg))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::actions::OpenAiContext), cx))
                .child(div().text_color(theme.text_tertiary).child("AI"))
                .child(n.to_string())
                .into_any_element()
        })
    }

    pub(super) fn render_git_badge(&self, theme: &Theme) -> Option<AnyElement> {
        let status = self.tab().git_here()?.status.clone()?;
        let head = &status.head;
        let mut parts: Vec<AnyElement> = Vec::new();
        let name: SharedString = match (&head.branch, &head.commit) {
            (Some(b), _) => b.clone().into(),
            (None, Some(c)) => format!("HEAD {c}").into(),
            (None, None) => "no commits".into(),
        };
        parts.push(div().child(name).into_any_element());
        if head.ahead > 0 {
            parts.push(div().child(format!("↑{}", head.ahead)).into_any_element());
        }
        if head.behind > 0 {
            parts.push(div().child(format!("↓{}", head.behind)).into_any_element());
        }
        if status.dirty() {
            parts.push(div().text_color(theme.warning_text).child("*").into_any_element());
        }
        if let Some(state) = status.state {
            parts.push(div().text_color(theme.danger).child(state).into_any_element());
        }
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .ml_2()
                .px_1p5()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.text_secondary)
                // A click opens the Git view: changes, then History.
                .id("git-badge")
                .cursor_pointer()
                .hover(|h| h.bg(theme.hover_bg))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::actions::OpenGitChanges), cx))
                .child(div().text_color(theme.text_tertiary).child("⎇"))
                .children(parts)
                .into_any_element(),
        )
    }

    /// Status bar: the changed-files filter, ahead/behind "as of" the last fetch, skipped scans.
    pub(super) fn git_status_text(&self) -> Option<String> {
        let tab = self.tab();
        let status = tab.git_here()?.status.clone()?;
        let mut out = Vec::new();
        if tab.changed_only {
            out.push("Changed files only".to_string());
        }
        if let Some(why) = &status.skipped {
            out.push(format!("Git status off: {why}"));
        }
        if status.head.upstream.is_some() && (status.head.ahead > 0 || status.head.behind > 0) {
            let when = match status.last_fetch.and_then(|t| t.elapsed().ok()) {
                Some(d) => format!("fetched {} ago", ago(d)),
                None => "never fetched".to_string(),
            };
            out.push(format!("{} ({when})", status.head.upstream.as_deref().unwrap_or_default()));
        }
        (!out.is_empty()).then(|| out.join(" · "))
    }
}

fn ago(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => "moments".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86_400 => format!("{} h", s / 3600),
        86_400..172_800 => "1 day".into(),
        _ => format!("{} days", s / 86_400),
    }
}
