//! The workspace side of the AI Config Inspector (SPEC §2.6, M11): opening it (`Cmd+K I`, the
//! pane's `AI` badge) and routing its events — the file or rule-file diff under the cursor in
//! a Detail tab over the other pane, Show in Folder, and the confirmed "link to canonical".

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dusk_core::IoRuntime;
use dusk_core::compare::Side;
use dusk_vfs::{CancellationToken, DeletePolicy, FileSystem, VfsError, VfsPath, VfsUri};
use gpui::{AppContext as _, Context, Entity, Focusable, WeakEntity, Window};

use crate::actions::*;
use crate::ai_view::{AiEvent, AiTarget, AiView};
use crate::detail::DetailView;
use crate::pane::Pane;
use crate::workspace::Workspace;

#[derive(Default)]
pub(crate) struct AiState {
    view: Option<WeakEntity<AiView>>,
    detail: Option<WeakEntity<DetailView>>,
    had_detail: bool,
}

impl Workspace {
    pub(crate) fn open_ai_context(&mut self, _: &OpenAiContext, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open() {
            return;
        }
        let pane = self.active_pane(window, cx);
        if let Some(view) = pane.read(cx).ai_view().cloned() {
            view.update(cx, |v, cx| v.reload(cx));
            window.focus(&view.focus_handle(cx));
            return;
        }
        let Some(dir) = pane.read(cx).location().local_path().map(Path::to_path_buf) else {
            self.toast("The AI Config Inspector works in folders on this Mac.", true, cx);
            return;
        };
        let view = cx.new(|cx| AiView::new(dir, cx));
        cx.subscribe_in(&view, window, |ws, view, event: &AiEvent, window, cx| {
            ws.ai_event(view.clone(), event, window, cx);
        })
        .detach();
        self.close_details(window, cx);
        pane.update(cx, |p, cx| p.open_ai_view(view.clone(), cx));
        self.ai.view = Some(view.downgrade());
        self.ai.detail = None;
        self.ai.had_detail = false;
        window.focus(&view.focus_handle(cx));
        cx.notify();
    }

    fn ai_host(&self, view: &Entity<AiView>, cx: &Context<Self>) -> Option<Entity<Pane>> {
        [self.left.clone(), self.right.clone()].into_iter().find(|p| p.read(cx).ai_view() == Some(view))
    }

    /// The Detail tab over the other pane, made if needed; `None` when the user closed it
    /// (and `open` isn't set) or something else is shown there.
    fn ai_detail(&mut self, view: &Entity<AiView>, open: bool, cx: &mut Context<Self>) -> Option<Entity<DetailView>> {
        let host = self.ai_host(view, cx)?;
        let other = self.other(&host);
        let ours = self.ai.detail.as_ref().and_then(|d| d.upgrade());
        let shown = other.read(cx).detail().cloned();
        if let (Some(d), Some(s)) = (&ours, &shown)
            && d == s
        {
            return ours;
        }
        if !open && (shown.is_some() || self.ai.had_detail) {
            return None;
        }
        let fs = host.read(cx).fs();
        let detail = cx.new(|cx| DetailView::new(fs, cx));
        other.update(cx, |p, cx| p.set_detail(Some(detail.clone()), cx));
        self.ai.detail = Some(detail.downgrade());
        self.ai.had_detail = true;
        Some(detail)
    }

    fn ai_event(&mut self, view: Entity<AiView>, event: &AiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AiEvent::Show { target, open } => {
                let Some(detail) = self.ai_detail(&view, *open, cx) else { return };
                let fs = detail.read(cx).fs();
                match target {
                    AiTarget::File(path) => {
                        let uri = VfsUri::local(path.as_path());
                        if detail.read(cx).target() != Some(&uri) {
                            detail.update(cx, |d, cx| d.show(fs, Some(uri), cx));
                        }
                    }
                    AiTarget::Drift { canonical, other } => {
                        let side = |p: &PathBuf| Side { fs: fs.clone(), uri: VfsUri::local(p.as_path()) };
                        let (left, right) = (side(canonical), side(other));
                        detail.update(cx, |d, cx| d.show_compare(left, right, cx));
                    }
                }
            }
            AiEvent::Reveal(path) => {
                let Some(host) = self.ai_host(&view, cx) else { return };
                let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return };
                let folder = VfsUri::local(dir);
                let name = VfsPath::from(Path::new(name));
                self.close_details(window, cx);
                host.update(cx, |p, cx| {
                    p.close_ai_view(cx);
                    if p.location() == &folder {
                        p.refresh(Some(name), cx);
                    } else {
                        p.navigate(folder, Some(name), cx);
                    }
                });
                window.focus(&host.focus_handle(cx));
            }
            AiEvent::Link { canonical, other } => {
                if !dusk_ai::inspector::can_link(other) {
                    self.toast("Cursor .mdc rules need their own header, so they can't be a link.", true, cx);
                    return;
                }
                let Some(host) = self.ai_host(&view, cx) else { return };
                let fs = host.read(cx).fs();
                if fs.as_writable().is_none() {
                    self.toast("This location is read-only.", true, cx);
                    return;
                }
                let modal = crate::ops::Modal::LinkRules {
                    view: view.downgrade(),
                    fs,
                    canonical: canonical.clone(),
                    other: other.clone(),
                };
                self.open_modal(modal, host, window, cx);
            }
        }
    }

    /// After the user confirmed: `other` to the Trash, then a relative link in its place.
    pub(crate) fn link_rules_confirmed(
        &mut self,
        view: WeakEntity<AiView>,
        fs: Arc<dyn FileSystem>,
        canonical: PathBuf,
        other: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let name = other.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let link = VfsPath::from(dusk_ai::inspector::link_target(&other, &canonical).as_path());
        let uri = VfsUri::local(other.as_path());
        let job = IoRuntime::spawn(async move {
            let w = fs.as_writable().ok_or((false, VfsError::Unsupported))?;
            w.remove(&uri, DeletePolicy::Trash, CancellationToken::new()).await.map_err(|e| (false, e))?;
            w.create_symlink(&uri, &link, CancellationToken::new()).await.map_err(|e| (true, e))
        });
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(r) => r,
                Err(e) => Err((false, VfsError::Other(e.to_string().into()))),
            };
            let _ = this.update(cx, |ws, cx| {
                match result {
                    Ok(()) => ws.toast(format!("{name} is now a link. The old file is in the Trash."), false, cx),
                    Err((false, e)) => ws.toast(format!("Couldn't move {name} to the Trash: {e}"), true, cx),
                    Err((true, e)) => {
                        ws.toast(format!("{name} is in the Trash, but the link couldn't be made: {e}"), true, cx)
                    }
                }
                if let Some(view) = view.upgrade() {
                    view.update(cx, |v, cx| v.reload(cx));
                }
            });
        })
        .detach();
    }

    /// Closes the Inspector's Detail tab once its view isn't shown any more.
    pub(crate) fn ai_pane_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.ai.view.as_ref().and_then(|v| v.upgrade()) else {
            self.ai.view = None;
            return;
        };
        if self.ai_host(&view, cx).is_some() {
            return;
        }
        if ![&self.left, &self.right].iter().any(|p| p.read(cx).holds_ai_view(&view)) {
            self.ai.view = None;
        }
        let Some(detail) = self.ai.detail.take().and_then(|d| d.upgrade()) else { return };
        for pane in [self.left.clone(), self.right.clone()] {
            if pane.read(cx).detail() == Some(&detail) {
                pane.update(cx, |p, cx| p.set_detail(None, cx));
            }
        }
        self.ai.had_detail = false;
    }
}
