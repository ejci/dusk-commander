//! Copy as LLM Context (`Cmd+Shift+C`, SPEC §2.6): a sheet over the main window with a budget
//! bar, format / options / destination, the included files with their token estimates, the
//! skipped files with their reasons, and the secret guard's result. `Cmd+Return` copies.
//!
//! Context Recipes (M9): the repository's saved sets of paths and globs, applied with a click;
//! "Save as Recipe…" names what the dialog was opened on.
//!
//! All reading, tokenizing, scanning and writing runs on `IoRuntime` through `dusk_ai`.

use std::collections::HashSet;
use std::sync::Arc;

use dusk_ai::pack::{self, Format, PackOptions, PackPlan, SkipReason, Skipped};
use dusk_ai::prefs::{Destination, Prefs};
use dusk_ai::recipes::{self, Recipe};
use dusk_ai::{Target, TokenLimits};
use dusk_config::ContextFormat;
use dusk_core::IoRuntime;
use dusk_vfs::{CancellationToken, FileSystem, VfsUri};
use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, SharedString, Task, Window, div, prelude::*, px};

use crate::actions::*;
use crate::config::{self, AppConfig};
use crate::format;
use crate::text_input::TextInput;
use crate::theme::{MONO_FONT, Theme};

/// Rows shown per list; the rest are summarized.
const LIST_LIMIT: usize = 300;

pub enum ContextEvent {
    /// Copied or saved; the message is for a toast.
    Done(SharedString),
    Dismissed,
}

/// Where the pack can be written besides the clipboard: the other pane's folder.
pub struct FileDestination {
    pub fs: Arc<dyn FileSystem>,
    pub dir: VfsUri,
    pub label: SharedString,
}

enum State {
    Reading,
    Ready(PackPlan),
    Copying(PackPlan),
}

pub struct ContextDialog {
    focus_handle: FocusHandle,
    fs: Arc<dyn FileSystem>,
    base: VfsUri,
    root_name: String,
    destination_dir: Option<FileDestination>,
    state: State,
    markdown: bool,
    tree_header: bool,
    respect_ignore: bool,
    destination: Destination,
    /// What the dialog was opened on, for reading again when an option changes.
    targets: Vec<Target>,
    /// The running read; a new one cancels it.
    planning: Option<(CancellationToken, Task<()>)>,
    /// Files unticked in the included list (by relative path).
    excluded: HashSet<String>,
    /// Redact the secret guard's findings (on by default when there are any).
    redact: bool,
    /// A secret file waiting for its "Include once" confirmation.
    confirm_secret: Option<String>,
    /// Skipped files being read for an explicit include.
    including: HashSet<String>,
    /// Copy without showing choices if the pack fits and nothing needs a decision.
    quick: bool,
    error: Option<SharedString>,
    /// Context Recipes of the repository around `base` (local folders only).
    recipes: Vec<Recipe>,
    repo: Option<std::path::PathBuf>,
    /// The recipe the dialog shows, and a note about its missing entries.
    applied: Option<String>,
    recipe_note: Option<SharedString>,
    /// "Save as Recipe…": the name being typed.
    naming: Option<gpui::Entity<TextInput>>,
    /// The applied recipe waiting for its delete confirmation.
    confirm_delete: bool,
    cancel: CancellationToken,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<ContextEvent> for ContextDialog {}

impl Focusable for ContextDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for ContextDialog {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn limits(cx: &App) -> TokenLimits {
    let ai = &AppConfig::config(cx).ai;
    let mb = |v: i64| (v.max(0) as u64) << 20;
    TokenLimits { file_cap: mb(ai.file_cap_mb), total_cap: mb(ai.total_cap_mb) }
}

impl ContextDialog {
    pub fn new(
        fs: Arc<dyn FileSystem>,
        base: VfsUri,
        targets: Vec<Target>,
        destination_dir: Option<FileDestination>,
        quick: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let ai = AppConfig::config(cx).ai.clone();
        let root_name =
            base.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "context".into());
        let cancel = CancellationToken::new();
        let mut tasks = Vec::new();

        // The last choices in this repository win over the configured defaults.
        if let Some(folder) = base.local_path().map(|p| p.to_path_buf()) {
            let job = IoRuntime::spawn_blocking(move || dusk_ai::prefs::load(&dusk_core::dirs::support_dir(), &folder));
            tasks.push(cx.spawn(async move |this, cx| {
                let Ok(Some(prefs)) = job.await else { return };
                let _ = this.update(cx, |this, cx| {
                    this.markdown = prefs.markdown;
                    this.tree_header = prefs.tree_header;
                    if this.respect_ignore != prefs.respect_ignore {
                        this.respect_ignore = prefs.respect_ignore;
                        this.start_plan(cx);
                    }
                    if this.destination_dir.is_some() {
                        this.destination = prefs.destination;
                    }
                    cx.notify();
                });
            }));
        }

        if let Some(base_path) = base.local_path().map(|p| p.to_path_buf()) {
            let job = IoRuntime::spawn_blocking(move || {
                let repo = dusk_ai::prefs::repo_root(&base_path);
                let list = recipes::load(&dusk_core::dirs::support_dir(), &repo);
                (repo, list)
            });
            tasks.push(cx.spawn(async move |this, cx| {
                let Ok((repo, list)) = job.await else { return };
                let _ = this.update(cx, |this, cx| {
                    this.repo = Some(repo);
                    this.recipes = list;
                    cx.notify();
                });
            }));
        }

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            fs,
            base,
            root_name,
            destination_dir,
            state: State::Reading,
            markdown: ai.format == ContextFormat::Markdown,
            tree_header: ai.tree_header,
            respect_ignore: true,
            destination: Destination::Clipboard,
            targets,
            planning: None,
            excluded: HashSet::new(),
            redact: true,
            confirm_secret: None,
            including: HashSet::new(),
            quick,
            error: None,
            recipes: Vec::new(),
            repo: None,
            applied: None,
            recipe_note: None,
            naming: None,
            confirm_delete: false,
            cancel,
            _tasks: tasks,
        };
        this.start_plan(cx);
        this
    }

    /// Reads (again) everything the dialog was opened on with the current options.
    fn start_plan(&mut self, cx: &mut Context<Self>) {
        if let Some((cancel, _)) = self.planning.take() {
            cancel.cancel();
        }
        self.state = State::Reading;
        self.including.clear();
        self.confirm_secret = None;
        let ai = &AppConfig::config(cx).ai;
        let options =
            PackOptions { skip_generated: ai.skip_generated, respect_ignore: self.respect_ignore, limits: limits(cx) };
        let cancel = self.cancel.child_token();
        let (fs, base, targets, c2) = (self.fs.clone(), self.base.clone(), self.targets.clone(), cancel.clone());
        let job = IoRuntime::spawn(async move { pack::plan(fs, base, targets, options, c2).await });
        let task = cx.spawn(async move |this, cx| {
            let Ok(Some(plan)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.planning = None;
                this.planned(plan, cx);
            });
        });
        self.planning = Some((cancel, task));
        cx.notify();
    }

    fn guard_on(cx: &App) -> bool {
        AppConfig::config(cx).ai.secret_guard
    }

    fn budget(cx: &App) -> u64 {
        AppConfig::config(cx).ai.budget_tokens.max(1) as u64
    }

    fn planned(&mut self, plan: PackPlan, cx: &mut Context<Self>) {
        let fits = plan.tokens() <= Self::budget(cx);
        let warns = Self::guard_on(cx) && plan.findings() > 0;
        let empty = plan.included.is_empty();
        self.state = State::Ready(plan);
        if self.quick && fits && !warns && !empty {
            self.copy(cx);
        }
        cx.notify();
    }

    fn plan(&self) -> Option<&PackPlan> {
        match &self.state {
            State::Ready(p) | State::Copying(p) => Some(p),
            State::Reading => None,
        }
    }

    fn selected_tokens(&self) -> u64 {
        self.plan()
            .map(|p| p.included.iter().filter(|f| !self.excluded.contains(&f.rel)).map(|f| f.tokens).sum())
            .unwrap_or(0)
    }

    fn selected_findings(&self) -> Vec<(String, usize, &'static str)> {
        let Some(p) = self.plan() else { return Vec::new() };
        p.included
            .iter()
            .filter(|f| !self.excluded.contains(&f.rel))
            .flat_map(|f| f.findings.iter().map(move |x| (f.rel.clone(), x.line, x.kind.label())))
            .collect()
    }

    // ---- Context Recipes (M9) ---------------------------------------------------------------

    /// Packs what `recipe` stands for, relative to the repository root.
    pub fn apply_recipe(&mut self, recipe: Recipe, cx: &mut Context<Self>) {
        let Some(root) = self.repo.clone() else { return };
        let respect = self.respect_ignore;
        let r = recipe.clone();
        let job = IoRuntime::spawn_blocking(move || {
            let (found, missing) = recipes::resolve(&root, &r, respect);
            (root, found, missing)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok((root, found, missing)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.confirm_delete = false;
                this.recipe_note = (!missing.is_empty())
                    .then(|| SharedString::from(format!("Not found here: {}", missing.join(", "))));
                if found.is_empty() {
                    this.error = Some(format!("Nothing in “{}” exists in this repository.", recipe.name).into());
                    cx.notify();
                    return;
                }
                this.error = None;
                this.applied = Some(recipe.name.clone());
                this.base = VfsUri::local(root.as_path());
                this.root_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                this.targets =
                    found.into_iter().map(|(p, is_dir)| Target { uri: VfsUri::local(p.as_path()), is_dir }).collect();
                this.excluded.clear();
                this.quick = false;
                this.start_plan(cx);
                cx.notify();
            });
        }));
    }

    fn start_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.applied.clone().unwrap_or_default();
        let input = cx.new(|cx| TextInput::new(&name, 0..name.len(), cx).with_placeholder("Recipe name"));
        window.focus(&input.focus_handle(cx));
        self.naming = Some(input);
        self.confirm_delete = false;
        cx.notify();
    }

    /// Return in the name field: saves what the dialog packs as a recipe.
    fn confirm_action(&mut self, _: &PaletteConfirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.naming.clone() else { return };
        let name = input.read(cx).text().trim().to_string();
        let Some(root) = self.repo.clone() else { return };
        if name.is_empty() {
            return;
        }
        let paths: Vec<(std::path::PathBuf, bool)> =
            self.targets.iter().filter_map(|t| t.uri.local_path().map(|p| (p.to_path_buf(), t.is_dir))).collect();
        let entries = recipes::entries_for(&root, &paths);
        if entries.is_empty() {
            self.error = Some("Only items inside this repository can go into a recipe.".into());
            cx.notify();
            return;
        }
        self.naming = None;
        window.focus(&self.focus_handle);
        let recipe = Recipe { name: name.clone(), paths: entries };
        let job = IoRuntime::spawn_blocking(move || {
            let support = dusk_core::dirs::support_dir();
            recipes::save(&support, &root, recipe).map(|_| recipes::load(&support, &root))
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(list)) => {
                        this.recipes = list;
                        this.applied = Some(name);
                    }
                    Ok(Err(e)) => this.error = Some(format!("Couldn't save the recipe: {e}").into()),
                    Err(e) => this.error = Some(e.to_string().into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn delete_applied(&mut self, cx: &mut Context<Self>) {
        let (Some(name), Some(root)) = (self.applied.take(), self.repo.clone()) else { return };
        self.confirm_delete = false;
        let job = IoRuntime::spawn_blocking(move || {
            let support = dusk_core::dirs::support_dir();
            recipes::delete(&support, &root, &name).map(|_| recipes::load(&support, &root))
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok(list)) = job.await {
                let _ = this.update(cx, |this, cx| {
                    this.recipes = list;
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn render_recipes(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.repo.as_ref()?;
        let label = div().text_size(px(11.)).text_color(theme.text_secondary).child("Recipe");
        if let Some(input) = &self.naming {
            return Some(
                div()
                    .px_4()
                    .pb_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(label)
                    .child(
                        div()
                            .flex_1()
                            .px_2()
                            .py_0p5()
                            .rounded(px(5.))
                            .border_1()
                            .border_color(theme.accent)
                            .text_size(px(12.))
                            .child(input.clone()),
                    )
                    .child(
                        chip("recipe-save", "Save ↩", true, theme)
                            .on_click(cx.listener(|this, _, w, cx| this.confirm_action(&PaletteConfirm, w, cx))),
                    )
                    .child(chip("recipe-cancel", "Cancel", false, theme).on_click(cx.listener(|this, _, w, cx| {
                        this.naming = None;
                        w.focus(&this.focus_handle);
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        let applied = self.applied.clone();
        let mut row = div().px_4().pb_3().flex().flex_wrap().items_center().gap_2().child(label);
        for (i, r) in self.recipes.iter().enumerate() {
            let recipe = r.clone();
            let on = applied.as_deref() == Some(r.name.as_str());
            row = row.child(
                chip(("recipe", i), r.name.clone(), on, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_recipe(recipe.clone(), cx))),
            );
        }
        row = row.child(
            chip("recipe-new", "Save as Recipe…", false, theme)
                .on_click(cx.listener(|this, _, w, cx| this.start_naming(w, cx))),
        );
        if let Some(name) = applied.filter(|n| self.recipes.iter().any(|r| &r.name == n)) {
            row = if self.confirm_delete {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.danger)
                        .child(SharedString::from(format!("Delete “{name}”?"))),
                )
                .child(
                    chip("recipe-delete-yes", "Delete", false, theme)
                        .text_color(theme.danger)
                        .on_click(cx.listener(|this, _, _, cx| this.delete_applied(cx))),
                )
                .child(chip("recipe-delete-no", "Keep", false, theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.confirm_delete = false;
                        cx.notify();
                    },
                )))
            } else {
                row.child(chip("recipe-delete", "Delete…", false, theme).on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete = true;
                    cx.notify();
                })))
            };
        }
        if let Some(note) = &self.recipe_note {
            row = row.child(div().w_full().text_size(px(11.)).text_color(theme.warning_text).child(note.clone()));
        }
        Some(row.into_any_element())
    }

    fn cancel_action(&mut self, _: &PaletteCancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.naming.take().is_some() || std::mem::take(&mut self.confirm_delete) {
            window.focus(&self.focus_handle);
            cx.notify();
            return;
        }
        if self.confirm_secret.take().is_some() {
            cx.notify();
            return;
        }
        cx.emit(ContextEvent::Dismissed);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let State::Ready(plan) = std::mem::replace(&mut self.state, State::Reading) else { return };
        let files: Vec<pack::PackFile> =
            plan.included.iter().filter(|f| !self.excluded.contains(&f.rel)).cloned().collect();
        if files.is_empty() {
            self.state = State::Ready(plan);
            self.error = Some("Nothing to copy: every file is left out.".into());
            cx.notify();
            return;
        }
        let tokens: u64 = files.iter().map(|f| f.tokens).sum();
        let summary = skipped_summary(&plan.skipped);
        let format = if self.markdown { Format::Markdown } else { Format::Xml };
        let (tree, redact) = (self.tree_header, self.redact && Self::guard_on(cx));
        let root = self.root_name.clone();
        let n = files.len();
        let destination = if self.destination_dir.is_some() { self.destination } else { Destination::Clipboard };
        let target = self.destination_dir.as_ref().map(|d| (d.fs.clone(), d.dir.clone(), d.label.clone()));
        let cancel = self.cancel.clone();
        let prefs = Prefs {
            markdown: self.markdown,
            tree_header: self.tree_header,
            destination,
            respect_ignore: self.respect_ignore,
        };
        let folder = self.base.local_path().map(|p| p.to_path_buf());
        self.state = State::Copying(plan);
        self.error = None;
        cx.notify();

        let text_job = IoRuntime::spawn_blocking(move || pack::render(&root, &files, format, tree, redact));
        let stem = format!("{}-context", self.root_name);
        let task = cx.spawn(async move |this, cx| {
            let Ok(text) = text_job.await else { return };
            let files_label = if n == 1 { "1 file".to_string() } else { format!("{n} files") };
            let result: Result<String, String> = match (destination, target) {
                (Destination::File, Some((fs, dir, label))) => {
                    let ext = if format == Format::Markdown { "md" } else { "xml" };
                    let saved =
                        IoRuntime::spawn(async move { pack::save(fs, dir, &stem, ext, text, cancel).await }).await;
                    match saved {
                        Ok(Ok(uri)) => {
                            let name =
                                uri.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            Ok(format!("Saved {files_label} (~{} tokens) as {name} in {label}", format::tokens(tokens)))
                        }
                        Ok(Err(e)) => Err(e),
                        Err(e) => Err(e.to_string()),
                    }
                }
                _ => {
                    let ok = cx.update(|_| dusk_core::clipboard::write_text(&text)).unwrap_or(false);
                    if ok {
                        Ok(format!("Copied {files_label} (~{} tokens)", format::tokens(tokens)))
                    } else {
                        Err("Couldn't write to the clipboard.".into())
                    }
                }
            };
            if result.is_ok()
                && let Some(folder) = folder
            {
                IoRuntime::spawn_blocking(move || {
                    if let Err(e) = dusk_ai::prefs::save(&dusk_core::dirs::support_dir(), &folder, prefs) {
                        tracing::debug!(error = %e, "could not remember context settings");
                    }
                });
            }
            let _ = this.update(cx, |this, cx| match result {
                Ok(message) => cx.emit(ContextEvent::Done(format!("{message}{summary}").into())),
                Err(e) => {
                    if let State::Copying(plan) = std::mem::replace(&mut this.state, State::Reading) {
                        this.state = State::Ready(plan);
                    }
                    this.error = Some(e.into());
                    this.quick = false;
                    cx.notify();
                }
            });
        });
        self._tasks.push(task);
    }

    /// Reads a skipped file into the pack (one click, or "Include once" for secrets).
    fn include(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(skipped) = self.plan().and_then(|p| p.skipped.iter().find(|s| s.rel == rel)).cloned() else { return };
        self.confirm_secret = None;
        self.including.insert(rel.clone());
        let fs = self.fs.clone();
        let cap = limits(cx).total_cap.max(limits(cx).file_cap);
        let cancel = self.cancel.clone();
        let job = IoRuntime::spawn(async move { pack::load(fs, &skipped, cap, cancel).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok(result) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.including.remove(&rel);
                let State::Ready(plan) = &mut this.state else { return };
                match result {
                    Ok(file) => {
                        plan.skipped.retain(|s| s.rel != rel);
                        plan.included.push(file);
                        plan.included.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.rel.cmp(&b.rel)));
                    }
                    Err(reason) => {
                        if let Some(s) = plan.skipped.iter_mut().find(|s| s.rel == rel) {
                            s.reason = reason;
                        }
                        this.error = Some(format!("{rel} can't be included: {}.", reason.label()).into());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// `.` then up to three skipped files with reasons, for the toast.
fn skipped_summary(skipped: &[Skipped]) -> String {
    if skipped.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = skipped.iter().take(3).map(|s| format!("{} ({})", s.rel, s.reason.label())).collect();
    let more = skipped.len().saturating_sub(3);
    let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!(". Skipped {}: {}{tail}", skipped.len(), shown.join(", "))
}

fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded(px(5.))
        .border_1()
        .text_size(px(11.))
        .border_color(if on { theme.accent } else { theme.border })
        .when(on, |d| d.bg(theme.marked_bg).text_color(theme.marked_text))
        .hover(|s| s.bg(theme.hover_bg))
        .cursor_pointer()
        .child(label.into())
}

fn button(id: &'static str, label: impl Into<SharedString>, primary: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .when(primary, |d| d.bg(theme.accent).text_color(theme.on_accent))
        .when(!primary, |d| d.border_1().border_color(theme.border).hover(|s| s.bg(theme.hover_bg)))
        .child(label.into())
}

fn section_title(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .px_4()
        .pt_2()
        .pb_1()
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_secondary)
        .child(text.into())
}

impl Render for ContextDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let ai = AppConfig::config(cx).ai.clone();
        let budget = Self::budget(cx);
        let tokens = self.selected_tokens();
        let warn_at = budget * ai.warn_percent.clamp(1, 100) as u64 / 100;
        let bar_color = if tokens > budget {
            theme.danger
        } else if tokens >= warn_at {
            theme.warning_text
        } else {
            theme.accent
        };
        let fill = (tokens as f32 / budget as f32).min(1.0);
        let findings = if ai.secret_guard { self.selected_findings() } else { Vec::new() };
        let copying = matches!(self.state, State::Copying(_));
        let primary_label = match (copying, !findings.is_empty() && self.redact, self.destination) {
            (true, _, _) => "Copying…",
            (_, true, Destination::File) if self.destination_dir.is_some() => "Redact and Save",
            (_, true, _) => "Redact and Copy",
            (_, false, Destination::File) if self.destination_dir.is_some() => "Save",
            _ => "Copy",
        };

        let recipes_row = self.render_recipes(&theme, cx);
        let header =
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(theme.separator)
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Copy as LLM Context"))
                .child(div().text_size(px(12.)).text_color(theme.text_secondary).child(SharedString::from(format!(
                    "from {}",
                    crate::jump::pretty(&self.base, &crate::jump::home())
                ))));

        // Budget bar and presets.
        let presets: Vec<(String, u64)> =
            ai.budget_presets.iter().filter_map(|p| dusk_config::parse_tokens(p).map(|n| (p.clone(), n))).collect();
        let budget_row = div()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_size(px(12.)).child(SharedString::from(match &self.state {
                        State::Reading => "Reading files…".to_string(),
                        _ => format!("~{} / {} tokens", format::tokens(tokens), format::tokens(budget)),
                    })))
                    .children(presets.into_iter().enumerate().map(|(i, (label, n))| {
                        chip(("budget", i), label, n == budget, &theme).on_click(cx.listener(move |_, _, _, cx| {
                            config::update("ai.budget_tokens", dusk_config::Value::Int(n as i64), cx);
                        }))
                    })),
            )
            .child(
                div()
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(theme.cursor_inactive_bg)
                    .overflow_hidden()
                    .child(div().h_full().w(gpui::relative(fill)).bg(bar_color)),
            );

        // Format, options, destination.
        let dest_label: Option<SharedString> =
            self.destination_dir.as_ref().map(|d| format!("File in {}", d.label).into());
        let options = div()
            .px_4()
            .pb_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_size(px(11.)).text_color(theme.text_secondary).child("Format"))
            .child(chip("fmt-xml", "XML", !self.markdown, &theme).on_click(cx.listener(|this, _, _, cx| {
                this.markdown = false;
                cx.notify();
            })))
            .child(chip("fmt-md", "Markdown", self.markdown, &theme).on_click(cx.listener(|this, _, _, cx| {
                this.markdown = true;
                cx.notify();
            })))
            .child(div().w(px(10.)))
            .child(chip("tree", "Tree header", self.tree_header, &theme).on_click(cx.listener(|this, _, _, cx| {
                this.tree_header = !this.tree_header;
                cx.notify();
            })))
            .child(chip("ignore", "Respect .gitignore", self.respect_ignore, &theme).on_click(cx.listener(
                |this, _, _, cx| {
                    this.respect_ignore = !this.respect_ignore;
                    this.start_plan(cx);
                },
            )))
            .child(div().w(px(10.)))
            .child(div().text_size(px(11.)).text_color(theme.text_secondary).child("To"))
            .child(chip("dest-clip", "Clipboard", self.destination == Destination::Clipboard, &theme).on_click(
                cx.listener(|this, _, _, cx| {
                    this.destination = Destination::Clipboard;
                    cx.notify();
                }),
            ))
            .children(dest_label.map(|label| {
                chip("dest-file", label, self.destination == Destination::File, &theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.destination = Destination::File;
                        cx.notify();
                    },
                ))
            }));

        // Secret guard result.
        let guard = (!findings.is_empty()).then(|| {
            let first: Vec<String> =
                findings.iter().take(4).map(|(rel, line, kind)| format!("{kind} in {rel}:{line}")).collect();
            let more = findings.len().saturating_sub(4);
            div()
                .mx_4()
                .mb_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.warning_border)
                .bg(theme.warning_bg)
                .text_color(theme.warning_text)
                .text_size(px(12.))
                .flex()
                .flex_col()
                .gap_1()
                .child(SharedString::from(format!(
                    "{} possible secret{} found: {}{}",
                    findings.len(),
                    if findings.len() == 1 { "" } else { "s" },
                    first.join(", "),
                    if more > 0 { format!(" and {more} more") } else { String::new() }
                )))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(chip("redact-on", "Redact them", self.redact, &theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.redact = true;
                                cx.notify();
                            },
                        )))
                        .child(chip("redact-off", "Copy as is", !self.redact, &theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.redact = false;
                                cx.notify();
                            },
                        ))),
                )
        });

        // Included and skipped lists.
        let (included_len, skipped_len, truncated, included_count, included_rows, skipped_rows) = match self.plan() {
            Some(p) => {
                let included_count = p.included.iter().filter(|f| !self.excluded.contains(&f.rel)).count();
                let included_rows: Vec<_> = p
                    .included
                    .iter()
                    .take(LIST_LIMIT)
                    .enumerate()
                    .map(|(i, f)| {
                        let on = !self.excluded.contains(&f.rel);
                        let rel = f.rel.clone();
                        div()
                            .id(("inc", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .h(px(22.))
                            .text_size(px(12.))
                            .hover(|s| s.bg(theme.hover_bg))
                            .cursor_pointer()
                            .child(
                                div()
                                    .w(px(14.))
                                    .text_color(if on { theme.accent } else { theme.text_tertiary })
                                    .child(if on { "☑" } else { "☐" }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_family(MONO_FONT)
                                    .text_size(px(11.))
                                    .when(!on, |d| d.text_color(theme.text_tertiary))
                                    .child(SharedString::from(f.rel.clone())),
                            )
                            .when(!f.findings.is_empty() && ai.secret_guard, |d| {
                                d.child(div().text_color(theme.warning_text).child("⚠"))
                            })
                            .child(
                                div()
                                    .text_color(theme.text_secondary)
                                    .child(SharedString::from(format!("~{}", format::tokens(f.tokens)))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.excluded.remove(&rel) {
                                    this.excluded.insert(rel.clone());
                                }
                                cx.notify();
                            }))
                    })
                    .collect();
                let skipped_rows: Vec<_> = p
                    .skipped
                    .iter()
                    .take(LIST_LIMIT)
                    .enumerate()
                    .map(|(i, s)| {
                        let rel = s.rel.clone();
                        let busy = self.including.contains(&s.rel);
                        let confirming = self.confirm_secret.as_deref() == Some(s.rel.as_str());
                        let action: Option<gpui::AnyElement> = if busy {
                            Some(div().text_color(theme.text_secondary).child("Reading…").into_any_element())
                        } else if s.reason == SkipReason::Secret && confirming {
                            let r = rel.clone();
                            Some(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_color(theme.danger).child("Its contents go into this pack."))
                                    .child(
                                        button("confirm-secret", "Include", false, &theme)
                                            .text_color(theme.danger)
                                            .on_click(cx.listener(move |this, _, _, cx| this.include(r.clone(), cx))),
                                    )
                                    .into_any_element(),
                            )
                        } else if s.reason == SkipReason::Secret {
                            let r = rel.clone();
                            Some(
                                chip(("once", i), "Include once…", false, &theme)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_secret = Some(r.clone());
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            )
                        } else if s.reason.can_include() {
                            let r = rel.clone();
                            Some(
                                chip(("incl", i), "Include", false, &theme)
                                    .on_click(cx.listener(move |this, _, _, cx| this.include(r.clone(), cx)))
                                    .into_any_element(),
                            )
                        } else {
                            None
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .h(px(24.))
                            .text_size(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_family(MONO_FONT)
                                    .text_size(px(11.))
                                    .child(SharedString::from(s.rel.clone())),
                            )
                            .child(
                                div()
                                    .text_color(if s.reason == SkipReason::Secret {
                                        theme.danger
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(s.reason.label()),
                            )
                            .children(action)
                    })
                    .collect();
                (included_count, p.included.len(), p.skipped.len(), p.truncated, included_rows, skipped_rows)
            }
            None => (0, 0, 0, false, Vec::new(), Vec::new()),
        };
        let (included_count, included_len, skipped_len, truncated, included_rows, skipped_rows) =
            (included_len, skipped_len, truncated, included_count, included_rows, skipped_rows);
        let more = |n: usize| {
            (n > LIST_LIMIT).then(|| {
                div()
                    .px_4()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(theme.text_tertiary)
                    .child(SharedString::from(format!("and {} more", n - LIST_LIMIT)))
            })
        };
        let lists = div()
            .id("context-lists")
            .flex_1()
            .min_h_0()
            .max_h(px(330.))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(theme.separator)
            .pb_2()
            .child(section_title(format!("Included · {included_count}"), &theme))
            .children(included_rows)
            .children(more(included_len))
            .when(included_len == 0 && !matches!(self.state, State::Reading), |d| {
                d.child(div().px_4().text_size(px(12.)).text_color(theme.text_secondary).child("No files to include."))
            })
            .when(skipped_len > 0, |d| {
                d.child(section_title(format!("Skipped · {skipped_len}"), &theme))
                    .children(skipped_rows)
                    .children(more(skipped_len))
            })
            .when(truncated, |d| {
                d.child(
                    div()
                        .px_4()
                        .pt_1()
                        .text_size(px(11.))
                        .text_color(theme.warning_text)
                        .child("The selection has more than 200,000 files; only the first ones were read."),
                )
            });

        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.separator)
            .child(div().flex_1().text_size(px(11.)).text_color(theme.danger).children(self.error.clone()))
            .child(
                button("cancel", "Cancel", false, &theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ContextEvent::Dismissed))),
            )
            .child(
                button("copy", SharedString::from(format!("{primary_label}  ⌘↩")), true, &theme)
                    .when(matches!(self.state, State::Reading) || copying, |d| d.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            );

        div()
            .key_context("Palette")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel_action))
            .on_action(cx.listener(Self::confirm_action))
            .on_action(cx.listener(|this, _: &ContextCopy, _, cx| this.copy(cx)))
            .w(px(680.))
            .max_h(px(640.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome_bg)
            .shadow_lg()
            .overflow_hidden()
            .child(header)
            .child(budget_row)
            .child(options)
            .children(recipes_row)
            .children(guard)
            .child(lists)
            .child(footer)
    }
}
