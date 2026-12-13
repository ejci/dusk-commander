//! The drawer terminal (SPEC §2.6, M11): one shell per tab, drawn from `alacritty_terminal`'s
//! screen as a grid of cells on a canvas. The PTY lives in `dusk_core::pty`; this view sends it
//! keys and paste, keeps the selection, and reports the shell's folder and prompt state.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use dusk_core::pty::alacritty_terminal::grid::{Dimensions, Scroll};
use dusk_core::pty::alacritty_terminal::index::{Column, Line, Point as TermPoint, Side};
use dusk_core::pty::alacritty_terminal::selection::{Selection, SelectionType};
use dusk_core::pty::alacritty_terminal::term::TermMode;
use dusk_core::pty::alacritty_terminal::term::cell::Flags;
use dusk_core::pty::alacritty_terminal::vte::ansi::{Color as TermColor, CursorShape, NamedColor, Rgb};
use dusk_core::pty::{self, Size, TermEvent, Terminal};
use gpui::{
    App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla,
    KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollWheelEvent, ShapedLine, SharedString, Task, TextRun, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::actions::*;
use crate::config::AppConfig;
use crate::theme::{MONO_FONT, Theme};

/// Space around the grid.
const PAD: f32 = 6.;

pub(crate) enum TermViewEvent {
    /// The shell reported a different folder.
    Cwd(PathBuf),
    /// Prompt, title or exit changed (redraw the tab strip).
    Changed,
}

/// Where the grid was last drawn, for turning mouse positions into cells.
#[derive(Clone, Copy, Default)]
struct Layout {
    origin: Point<Pixels>,
    cell_w: f32,
    cell_h: f32,
    rows: usize,
    cols: usize,
}

type ShapedLineRuns = Vec<(usize, Rc<ShapedLine>)>;

#[derive(Default)]
struct LineCache {
    frame: u64,
    entries: HashMap<u64, (u64, ShapedLineRuns)>,
}

pub(crate) struct TerminalView {
    term: Option<Arc<Terminal>>,
    focus: FocusHandle,
    /// The tab's name when it isn't a shell (an agent).
    pub name: Option<SharedString>,
    /// The title a program set.
    pub title: Option<SharedString>,
    /// The shell's folder, as last reported.
    pub cwd: Option<PathBuf>,
    /// From OSC 133: at a prompt (`Some(true)`) or running a command. `None`: no marks seen.
    at_prompt: Option<bool>,
    /// Keys were typed since the last prompt (a `cd` then would mix with them).
    typed: bool,
    pub exited: Option<Option<u32>>,
    pub error: Option<SharedString>,
    layout: Rc<Cell<Layout>>,
    has_focus: Rc<Cell<bool>>,
    line_cache: Rc<RefCell<LineCache>>,
    poll_in_flight: bool,
    /// Scroll-wheel pixels not yet a whole line.
    scroll_rest: f32,
    selecting: bool,
    /// Text to type at the first prompt (never followed by Return).
    pending_input: Option<String>,
    _events: Option<Task<()>>,
}

impl EventEmitter<TermViewEvent> for TerminalView {}

/// A container shell as the terminal's remote program.
struct ContainerShell(Arc<dusk_docker::exec::Shell>);

impl pty::RemoteControl for ContainerShell {
    fn resize(&self, rows: u16, cols: u16) {
        self.0.resize(rows, cols);
    }

    fn hang_up(&self) {
        self.0.hang_up();
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    /// Starts a shell (or `argv`) in `cwd`.
    pub fn new(cwd: PathBuf, argv: Option<Vec<OsString>>, name: Option<String>, cx: &mut Context<Self>) -> Self {
        let config = &AppConfig::config(cx).terminal;
        let shell = Some(PathBuf::from(config.shell.trim())).filter(|p| !p.as_os_str().is_empty());
        let scrollback = config.scrollback.clamp(0, 1_000_000) as usize;
        let integration = config.shell_integration;
        let start = cwd.clone();
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            let integration = if integration {
                dusk_core::pty::install_shell_integration(&dusk_core::dirs::support_dir().join("shell-integration"))
                    .map_err(|e| tracing::warn!("shell integration not installed: {e}"))
                    .ok()
            } else {
                None
            };
            pty::spawn(pty::Spawn {
                cwd: start,
                size: Size { rows: 24, cols: 80, cell_w: 8, cell_h: 16 },
                shell,
                argv,
                integration,
                scrollback,
                env: Vec::new(),
            })
        });
        let job = async move { job.await.map_err(|e| e.to_string()).and_then(|r| r) };
        Self::starting(Some(cwd), name, job, cx)
    }

    /// A shell in a container (`e` in the Docker view), through `bollard` exec.
    pub fn new_container(
        engines: Arc<dusk_docker::Engines>,
        engine: String,
        container: String,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let scrollback = AppConfig::config(cx).terminal.scrollback.clamp(0, 1_000_000) as usize;
        let job = dusk_core::IoRuntime::spawn(async move {
            let size = Size { rows: 24, cols: 80, cell_w: 8, cell_h: 16 };
            let (_, docker) = engines.named(&engine).await.map_err(|e| e.to_string())?;
            let (shell, output) = dusk_docker::exec::Shell::start(&docker, &container, size.rows, size.cols)
                .await
                .map_err(|e| format!("Couldn't start a shell in {container}: {e}"))?;
            let shell = Arc::new(shell);
            let input = Box::new(pty::ChannelWriter(shell.input.clone()));
            let waiter = shell.clone();
            let remote = pty::Remote {
                output: Box::new(pty::ChannelReader::new(output)),
                input,
                control: Arc::new(ContainerShell(shell)),
                wait: Box::new(move || waiter.wait().and_then(|c| u32::try_from(c).ok())),
            };
            pty::attach(remote, size, scrollback)
        });
        let job = async move { job.await.map_err(|e| e.to_string()).and_then(|r| r) };
        Self::starting(None, Some(name), job, cx)
    }

    fn starting(
        cwd: Option<PathBuf>,
        name: Option<String>,
        job: impl std::future::Future<
            Output = Result<(Terminal, tokio::sync::mpsc::UnboundedReceiver<pty::TermEvent>), String>,
        > + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.spawn(async move |this, cx| {
            let (term, mut rx) = match job.await {
                Ok(t) => t,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| v.failed(e, cx));
                    return;
                }
            };
            let term = Arc::new(term);
            if this.update(cx, |v, cx| v.started(term.clone(), cx)).is_err() {
                return;
            }
            while let Some(event) = rx.recv().await {
                if this.update(cx, |v, cx| v.event(event, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            term: None,
            focus: cx.focus_handle(),
            name: name.map(Into::into),
            title: None,
            cwd,
            at_prompt: None,
            typed: false,
            exited: None,
            error: None,
            layout: Rc::default(),
            has_focus: Rc::default(),
            line_cache: Rc::default(),
            poll_in_flight: false,
            scroll_rest: 0.,
            selecting: false,
            pending_input: None,
            _events: Some(task),
        }
    }

    /// Types `text` at the shell's first prompt without pressing Return (a package change the
    /// user confirms themself, SPEC §2.11). Without shell integration, after two seconds.
    pub fn with_input(mut self, text: String, cx: &mut Context<Self>) -> Self {
        if text.contains(['\n', '\r']) {
            return self;
        }
        self.pending_input = Some(text);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            let _ = this.update(cx, |v, _| v.type_pending());
        })
        .detach();
        self
    }

    fn type_pending(&mut self) {
        let Some(term) = &self.term else { return };
        if let Some(text) = self.pending_input.take() {
            term.write(text.as_bytes());
            self.typed = true;
        }
    }

    fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.emit(TermViewEvent::Changed);
        cx.notify();
    }

    fn started(&mut self, term: Arc<Terminal>, cx: &mut Context<Self>) {
        // The grid may have been laid out before the shell existed.
        let l = self.layout.get();
        if l.rows > 0 {
            term.resize(Size {
                rows: l.rows as u16,
                cols: l.cols as u16,
                cell_w: l.cell_w as u16,
                cell_h: l.cell_h as u16,
            });
        }
        self.term = Some(term);
        self.refresh_status(false, cx);
        cx.notify();
    }

    fn event(&mut self, event: TermEvent, cx: &mut Context<Self>) {
        match event {
            TermEvent::Wakeup => {
                if let Some(t) = &self.term {
                    t.take_dirty();
                }
                cx.notify();
            }
            TermEvent::Title(t) => {
                self.title = t.filter(|t| !t.trim().is_empty()).map(Into::into);
                cx.emit(TermViewEvent::Changed);
            }
            TermEvent::Cwd(dir) => {
                // A container's folders aren't on this Mac: never follow them.
                if self.is_remote() {
                    return;
                }
                if self.cwd.as_ref() != Some(&dir) {
                    self.cwd = Some(dir.clone());
                    cx.emit(TermViewEvent::Cwd(dir));
                }
            }
            TermEvent::Prompt => {
                self.at_prompt = Some(true);
                self.typed = false;
                self.type_pending();
                self.refresh_status(false, cx);
                cx.emit(TermViewEvent::Changed);
            }
            TermEvent::CommandStarted => {
                self.at_prompt = Some(false);
                self.refresh_status(false, cx);
                cx.emit(TermViewEvent::Changed);
            }
            TermEvent::CommandFinished(_) => self.refresh_status(false, cx),
            TermEvent::Bell => {}
            TermEvent::Copy(text) => {
                if !self.is_remote() && self.has_focus.get() && !text.is_empty() && !text.contains('\0') {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            TermEvent::Exited(code) => {
                self.exited = Some(code);
                self.at_prompt = None;
                cx.emit(TermViewEvent::Changed);
                cx.notify();
            }
        }
    }

    /// The shell waits at a prompt with nothing typed: a `cd` now is safe.
    pub fn idle(&self) -> bool {
        let Some(term) = &self.term else { return false };
        if self.exited.is_some() || self.typed || self.name.is_some() {
            return false;
        }
        match self.at_prompt {
            Some(at) => at && term.cached_busy() != Some(true),
            None => term.cached_busy() == Some(false),
        }
    }

    /// Like [`Self::idle`], but asks the terminal now instead of using the last poll: for a
    /// `cd` about to be typed, which must never land in a program.
    pub fn idle_now(&self) -> bool {
        if let Some(term) = &self.term {
            term.busy();
        }
        self.idle()
    }

    /// Like [`Self::busy`], but asks the terminal now: for closing a tab, which must not
    /// end a program without asking.
    pub fn busy_now(&self) -> bool {
        if let Some(term) = &self.term {
            term.busy();
        }
        self.busy()
    }

    /// A program other than the shell runs (closing would end it).
    pub fn busy(&self) -> bool {
        self.exited.is_none()
            && self.term.as_ref().is_some_and(|t| t.cached_busy() == Some(true) || self.name.is_some())
    }

    /// A shell in a container (no local folder to follow).
    pub fn is_remote(&self) -> bool {
        self.term.as_ref().is_some_and(|t| t.is_remote())
    }

    pub fn running(&self) -> bool {
        self.term.is_some() && self.exited.is_none()
    }

    /// Changes the shell's folder (only call when [`Self::idle`]). Returns whether a safe `cd`
    /// could be sent.
    pub fn cd(&mut self, dir: &std::path::Path) -> bool {
        let (Some(t), Some(cmd)) = (&self.term, pty::cd_command(dir)) else {
            return false;
        };
        t.write(&cmd);
        // Until the next prompt, the line is ours.
        self.at_prompt = self.at_prompt.map(|_| false);
        self.cwd = Some(dir.to_path_buf());
        true
    }

    /// "Go to Pane Folder": clears what was typed (Ctrl+E, Ctrl+U), then `cd`s.
    pub fn cd_after_clearing(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        if pty::cd_command(dir).is_none() {
            return;
        }
        if let Some(t) = &self.term {
            t.write(&[0x05, 0x15]);
        }
        self.typed = false;
        self.cd(dir);
        cx.notify();
    }

    /// Refreshes busy state (and, for shells without OSC 7, the shell's cwd) off the UI thread.
    pub fn refresh_status(&mut self, check_cwd: bool, cx: &mut Context<Self>) {
        let Some(term) = self.term.clone() else { return };
        if self.exited.is_some() || self.is_remote() || self.poll_in_flight {
            return;
        }
        self.poll_in_flight = true;
        let prev_busy = term.cached_busy();
        let need_cwd = check_cwd && self.at_prompt.is_none() && !self.typed && self.name.is_none();
        let job = dusk_core::IoRuntime::spawn_blocking(move || {
            let busy = term.busy();
            let cwd = if need_cwd && busy == Some(false) { term.shell_cwd() } else { None };
            (busy, cwd)
        });
        cx.spawn(async move |this, cx| {
            let Ok((busy, cwd)) = job.await else {
                let _ = this.update(cx, |v, _| v.poll_in_flight = false);
                return;
            };
            let _ = this.update(cx, |v, cx| {
                v.poll_in_flight = false;
                if busy != prev_busy {
                    cx.emit(TermViewEvent::Changed);
                    cx.notify();
                }
                if let Some(dir) = cwd
                    && v.cwd.as_ref() != Some(&dir)
                {
                    v.cwd = Some(dir.clone());
                    cx.emit(TermViewEvent::Cwd(dir));
                }
            });
        })
        .detach();
    }

    pub fn label(&self) -> SharedString {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if let Some(t) = &self.title {
            return t.clone();
        }
        self.cwd
            .as_ref()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().into_owned().into())
            .unwrap_or_else(|| "Terminal".into())
    }

    fn send(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(t) = &self.term else { return };
        if self.exited.is_some() {
            return;
        }
        {
            let mut term = t.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        t.write(bytes);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.term else { return };
        let ks = &event.keystroke;
        let m = ks.modifiers;
        if m.shift && !m.control && !m.alt && !m.platform && matches!(ks.key.as_str(), "pageup" | "pagedown") {
            t.term.lock().scroll_display(if ks.key == "pageup" { Scroll::PageUp } else { Scroll::PageDown });
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let mode = *t.term.lock().mode();
        let Some(bytes) = key_bytes(ks, mode) else { return };
        cx.stop_propagation();
        // Return, Ctrl+C and Ctrl+U leave an empty line; other keys put text on it.
        self.typed = !(bytes == b"\r" || bytes == [0x03] || bytes == [0x15]);
        self.send(&bytes, cx);
    }

    fn copy(&mut self, _: &TerminalCopy, _: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.term else { return };
        if let Some(text) = t.term.lock().selection_to_string().filter(|s| !s.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &TerminalPaste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.term else { return };
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let bracketed = t.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.typed = true;
        self.send(&pty::paste_bytes(&text, bracketed), cx);
    }

    fn clear_scrollback(&mut self, _: &TerminalClear, _: &mut Window, cx: &mut Context<Self>) {
        // Ctrl+L redraws the prompt at the top; the scrollback above it is dropped.
        if let Some(t) = &self.term {
            t.term.lock().grid_mut().clear_history();
        }
        self.send(&[0x0c], cx);
    }

    fn cell_at(&self, pos: Point<Pixels>, term: &Terminal) -> (TermPoint, Side) {
        let l = self.layout.get();
        let x = (f32::from(pos.x - l.origin.x)).max(0.);
        let y = (f32::from(pos.y - l.origin.y)).max(0.);
        let col = ((x / l.cell_w.max(1.)) as usize).min(l.cols.saturating_sub(1));
        let row = ((y / l.cell_h.max(1.)) as usize).min(l.rows.saturating_sub(1));
        let side = if x - col as f32 * l.cell_w > l.cell_w / 2. { Side::Right } else { Side::Left };
        let offset = term.term.lock().grid().display_offset() as i32;
        (TermPoint::new(Line(row as i32 - offset), Column(col)), side)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(t) = self.term.clone() else { return };
        let (at, side) = self.cell_at(event.position, &t);
        let ty = match event.click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        t.term.lock().selection = Some(Selection::new(ty, at, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(t) = self.term.clone() else { return };
        let (at, side) = self.cell_at(event.position, &t);
        if let Some(sel) = t.term.lock().selection.as_mut() {
            sel.update(at, side);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        if let Some(t) = &self.term {
            let mut term = t.term.lock();
            if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                term.selection = None;
            }
        }
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.term.clone() else { return };
        let l = self.layout.get();
        let line = l.cell_h.max(1.);
        self.scroll_rest += f32::from(event.delta.pixel_delta(px(line)).y);
        let lines = (self.scroll_rest / line).trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_rest -= lines as f32 * line;
        let mode = *t.term.lock().mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs (less, vim) get arrow keys, as in Terminal.app.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..lines.unsigned_abs().min(20) {
                t.write(key);
            }
        } else {
            t.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let font_size = AppConfig::config(cx).terminal.font_size.clamp(8, 32) as f32;
        let focused = self.focus.is_focused(window);
        self.has_focus.set(focused);
        let base = div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .bg(theme.pane_bg)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::clear_scrollback))
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll_wheel(cx.listener(Self::scroll));
        let Some(term) = self.term.clone() else {
            let msg: SharedString = self.error.clone().unwrap_or_else(|| "Starting the shell…".into());
            return base
                .p_2()
                .text_color(if self.error.is_some() { theme.danger } else { theme.text_tertiary })
                .child(msg)
                .into_any_element();
        };
        let layout = self.layout.clone();
        let line_cache = self.line_cache.clone();
        base.child(
            canvas(
                |_, _, _| {},
                // A new size reaches the shell here; its redraw arrives as output.
                move |bounds, (), window, cx| {
                    paint_grid(bounds, &term, &layout, &line_cache, font_size, focused, &theme, window, cx)
                },
            )
            .size_full(),
        )
        .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_grid(
    bounds: Bounds<Pixels>,
    term: &Terminal,
    layout: &Cell<Layout>,
    line_cache: &RefCell<LineCache>,
    font_size: f32,
    focused: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let font = gpui::font(MONO_FONT);
    let size_px = px(font_size);
    let text = window.text_system();
    let font_id = text.resolve_font(&font);
    let cell_w = text.advance(font_id, size_px, 'm').map(|s| f32::from(s.width)).unwrap_or(font_size * 0.6);
    let cell_h = (font_size * 1.3).round();
    let origin = point(bounds.origin.x + px(PAD), bounds.origin.y + px(PAD / 2.));
    let cols = ((f32::from(bounds.size.width) - 2. * PAD) / cell_w).floor().max(2.) as usize;
    let rows = ((f32::from(bounds.size.height) - PAD) / cell_h).floor().max(1.) as usize;
    layout.set(Layout { origin, cell_w, cell_h, rows, cols });
    term.resize(Size { rows: rows as u16, cols: cols as u16, cell_w: cell_w as u16, cell_h: cell_h as u16 });

    let (row_cells, screen_rows, screen_cols, cursor, offset) = {
        let t = term.term.lock();
        let content = t.renderable_content();
        let offset = content.display_offset as i32;
        let selection = content.selection;
        let cursor = content.cursor;
        let palette = Palette { theme, colors: content.colors };
        let screen_rows = t.grid().screen_lines().min(rows);
        let screen_cols = t.grid().columns().min(cols);

        // Copy visible cells while holding the lock briefly, then drop before shaping/painting.
        let mut row_cells: Vec<Vec<GridCell>> = vec![Vec::new(); screen_rows];
        for indexed in content.display_iter {
            let row = (indexed.point.line.0 + offset) as usize;
            let col = indexed.point.column.0;
            if row >= screen_rows || col >= screen_cols {
                continue;
            }
            let cell = indexed.cell;
            let mut fg = palette.color(cell.fg, true, cell.flags);
            let mut bg = palette.bg(cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                let back = bg.unwrap_or(theme.pane_bg);
                bg = Some(fg);
                fg = back;
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg.unwrap_or(theme.pane_bg);
            }
            if selection.is_some_and(|s| s.contains(indexed.point)) {
                bg = Some(theme.terminal_selection);
            }
            let cells = &mut row_cells[row];
            while cells.len() < col {
                cells.push((' ', Flags::empty(), theme.text, None));
            }
            cells.push((cell.c, cell.flags, fg, bg));
        }
        (row_cells, screen_rows, screen_cols, cursor, offset)
    };

    let mut cache = line_cache.borrow_mut();
    cache.frame = cache.frame.wrapping_add(1);
    let frame = cache.frame;
    let font_bits = font_size.to_bits();

    for (row, cells) in row_cells.iter().enumerate() {
        let y = origin.y + px(row as f32 * cell_h);
        // Backgrounds, merged across equal neighbors.
        let mut col = 0;
        while col < cells.len() {
            let Some(bg) = cells[col].3 else {
                col += 1;
                continue;
            };
            let start = col;
            while col < cells.len() && cells[col].3 == Some(bg) {
                col += 1;
            }
            let x = origin.x + px(start as f32 * cell_w);
            window.paint_quad(fill(Bounds::new(point(x, y), size(px((col - start) as f32 * cell_w), px(cell_h))), bg));
        }

        let key = row_shape_key(cells, font_bits);
        if let Some((seen, shaped_runs)) = cache.entries.get_mut(&key) {
            *seen = frame;
            for (start, shaped) in shaped_runs {
                let x = origin.x + px(*start as f32 * cell_w);
                let _ = shaped.paint(point(x, y), px(cell_h), window, cx);
            }
            continue;
        }

        // Text: ASCII runs of one style shaped together; any other character on its own, at
        // its cell, so a font's wider glyphs never shift the columns after it.
        let mut built: Vec<(usize, Rc<ShapedLine>)> = Vec::new();
        let mut col = 0;
        while col < cells.len() {
            let (c, flags, fg, _) = cells[col];
            if flags.contains(Flags::WIDE_CHAR_SPACER) || c == ' ' || c == '\0' {
                col += 1;
                continue;
            }
            let start = col;
            let mut s = String::new();
            if c.is_ascii() {
                while col < cells.len() {
                    let (c2, f2, fg2, _) = cells[col];
                    if !c2.is_ascii() || fg2 != fg || style_flags(f2) != style_flags(flags) || c2 == '\0' {
                        break;
                    }
                    s.push(c2);
                    col += 1;
                }
                let trimmed = s.trim_end().len();
                s.truncate(trimmed);
            } else {
                s.push(c);
                col += 1;
            }
            if s.is_empty() {
                continue;
            }
            let run_font = Font {
                weight: if flags.contains(Flags::BOLD) { FontWeight::BOLD } else { FontWeight::NORMAL },
                style: if flags.contains(Flags::ITALIC) { FontStyle::Italic } else { FontStyle::Normal },
                ..font.clone()
            };
            let color = if flags.contains(Flags::DIM) { fg.opacity(0.66) } else { fg };
            let underline = flags.intersects(Flags::ALL_UNDERLINES).then(|| gpui::UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: flags.contains(Flags::UNDERCURL),
            });
            let strikethrough = flags
                .contains(Flags::STRIKEOUT)
                .then(|| gpui::StrikethroughStyle { thickness: px(1.), color: Some(color) });
            let run = TextRun { len: s.len(), font: run_font, color, background_color: None, underline, strikethrough };
            let shaped = Rc::new(window.text_system().shape_line(s.into(), size_px, &[run], None));
            let x = origin.x + px(start as f32 * cell_w);
            let _ = shaped.paint(point(x, y), px(cell_h), window, cx);
            built.push((start, shaped));
        }
        if cache.entries.len() >= screen_rows.max(1) * 4 {
            cache.entries.retain(|_, (last, _)| frame.saturating_sub(*last) <= 2);
            if cache.entries.len() >= screen_rows.max(1) * 6 {
                cache.entries.clear();
            }
        }
        cache.entries.insert(key, (frame, built));
    }

    // The cursor: a block when focused, an outline when not.
    if cursor.shape != CursorShape::Hidden && offset == 0 {
        let row = cursor.point.line.0;
        let col = cursor.point.column.0;
        if row >= 0 && (row as usize) < screen_rows && col < screen_cols {
            let x = origin.x + px(col as f32 * cell_w);
            let y = origin.y + px(row as f32 * cell_h);
            let wide = row_cells[row as usize].get(col).is_some_and(|c| c.1.contains(Flags::WIDE_CHAR));
            let w = px(cell_w * if wide { 2. } else { 1. });
            let h = px(cell_h);
            let color = theme.accent;
            let quad = match (cursor.shape, focused) {
                (CursorShape::Beam, _) => fill(Bounds::new(point(x, y), size(px(2.), h)), color),
                (CursorShape::Underline, _) => fill(Bounds::new(point(x, y + h - px(2.)), size(w, px(2.))), color),
                (_, true) => fill(Bounds::new(point(x, y), size(w, h)), color.opacity(0.55)),
                (_, false) => gpui::outline(Bounds::new(point(x, y), size(w, h)), color, gpui::BorderStyle::Solid),
            };
            window.paint_quad(quad);
        }
    }
}

/// A cell to draw: character, flags, text color, background (`None`: the pane's).
type GridCell = (char, Flags, Hsla, Option<Hsla>);

fn row_shape_key(cells: &[GridCell], font_bits: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    font_bits.hash(&mut h);
    cells.len().hash(&mut h);
    for (col, &(c, flags, fg, _)) in cells.iter().enumerate() {
        if flags.contains(Flags::WIDE_CHAR_SPACER) || c == ' ' || c == '\0' {
            continue;
        }
        col.hash(&mut h);
        c.hash(&mut h);
        style_flags(flags).bits().hash(&mut h);
        fg.h.to_bits().hash(&mut h);
        fg.s.to_bits().hash(&mut h);
        fg.l.to_bits().hash(&mut h);
        fg.a.to_bits().hash(&mut h);
    }
    h.finish()
}

fn style_flags(f: Flags) -> Flags {
    f & (Flags::BOLD | Flags::ITALIC | Flags::DIM | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

struct Palette<'a> {
    theme: &'a Theme,
    colors: &'a dusk_core::pty::alacritty_terminal::term::color::Colors,
}

impl Palette<'_> {
    fn ansi(&self, i: usize) -> Hsla {
        if let Some(rgb) = self.colors[i] {
            return rgb_color(rgb);
        }
        let t = self.theme;
        match i {
            0 => t.ansi_black,
            1 => t.ansi_red,
            2 => t.ansi_green,
            3 => t.ansi_yellow,
            4 => t.ansi_blue,
            5 => t.ansi_magenta,
            6 => t.ansi_cyan,
            7 => t.ansi_white,
            8 => t.ansi_bright_black,
            9 => t.ansi_bright_red,
            10 => t.ansi_bright_green,
            11 => t.ansi_bright_yellow,
            12 => t.ansi_bright_blue,
            13 => t.ansi_bright_magenta,
            14 => t.ansi_bright_cyan,
            15 => t.ansi_bright_white,
            16..=231 => {
                // The 6×6×6 color cube.
                let n = i - 16;
                let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                rgb_color(Rgb { r: step(n / 36), g: step((n / 6) % 6), b: step(n % 6) })
            }
            232..=255 => {
                let v = (8 + (i - 232) * 10) as u8;
                rgb_color(Rgb { r: v, g: v, b: v })
            }
            _ => t.text,
        }
    }

    fn color(&self, c: TermColor, fg: bool, flags: Flags) -> Hsla {
        match c {
            TermColor::Spec(rgb) => rgb_color(rgb),
            TermColor::Indexed(i) => {
                let i = i as usize;
                // Bold text in one of the first 8 colors shows the bright one, as most terminals do.
                if fg && flags.contains(Flags::BOLD) && i < 8 { self.ansi(i + 8) } else { self.ansi(i) }
            }
            TermColor::Named(n) => self.named(n, fg, flags),
        }
    }

    fn named(&self, n: NamedColor, fg: bool, flags: Flags) -> Hsla {
        let i = n as usize;
        match n {
            NamedColor::Foreground | NamedColor::BrightForeground => {
                self.colors[i].map(rgb_color).unwrap_or(self.theme.text)
            }
            NamedColor::DimForeground => self.colors[i].map(rgb_color).unwrap_or(self.theme.text).opacity(0.66),
            NamedColor::Background => self.colors[i].map(rgb_color).unwrap_or(self.theme.pane_bg),
            NamedColor::Cursor => self.theme.accent,
            _ if i < 8 && fg && flags.contains(Flags::BOLD) => self.ansi(i + 8),
            _ if i < 16 => self.ansi(i),
            // Dim colors: the normal one, faded.
            _ => self.ansi((i - NamedColor::DimBlack as usize).min(7)).opacity(0.66),
        }
    }

    /// `None` for the default background (the pane shows through).
    fn bg(&self, c: TermColor) -> Option<Hsla> {
        match c {
            TermColor::Named(NamedColor::Background) => self.colors[NamedColor::Background as usize].map(rgb_color),
            other => Some(self.color(other, false, Flags::empty())),
        }
    }
}

fn rgb_color(rgb: Rgb) -> Hsla {
    gpui::rgb(((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | rgb.b as u32).into()
}

/// The bytes a key sends (xterm conventions). `None`: not for the terminal (Cmd shortcuts).
pub(crate) fn key_bytes(ks: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = ks.modifiers;
    if m.platform || m.function && ks.key.len() == 1 {
        return None;
    }
    let param = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let cursor_key = |c: char| -> Vec<u8> {
        if param > 1 {
            format!("\x1b[1;{param}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if param > 1 { format!("\x1b[{n};{param}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
    };
    let alt = |mut b: Vec<u8>| -> Vec<u8> {
        if m.alt {
            b.insert(0, 0x1b);
        }
        b
    };
    let bytes = match ks.key.as_str() {
        "enter" => alt(b"\r".to_vec()),
        "backspace" => alt(if m.control { vec![0x08] } else { vec![0x7f] }),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "up" => cursor_key('A'),
        "down" => cursor_key('B'),
        "right" => cursor_key('C'),
        "left" => cursor_key('D'),
        "home" => cursor_key('H'),
        "end" => cursor_key('F'),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "delete" => tilde(3),
        "insert" => tilde(2),
        "f1" => cursor_f('P', param),
        "f2" => cursor_f('Q', param),
        "f3" => cursor_f('R', param),
        "f4" => cursor_f('S', param),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => vec![0],
        key if m.control => {
            let c = key.chars().next().filter(|_| key.chars().count() == 1)?;
            let b = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 & 0x1f,
                '@' | '2' | ' ' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '/' | '7' => 0x1f,
                '8' | '?' => 0x7f,
                _ => return None,
            };
            alt(vec![b])
        }
        "space" => alt(b" ".to_vec()),
        _ => {
            // Option produces macOS's characters (Option+e é), as in Terminal.app by default.
            let text = ks.key_char.as_ref()?;
            if text.is_empty() {
                return None;
            }
            text.as_bytes().to_vec()
        }
    };
    Some(bytes)
}

fn cursor_f(c: char, param: u8) -> Vec<u8> {
    if param > 1 { format!("\x1b[1;{param}{c}").into_bytes() } else { format!("\x1bO{c}").into_bytes() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Keystroke {
        let mut k = Keystroke::parse(s).unwrap();
        if k.key_char.is_none() && k.key.chars().count() == 1 && !k.modifiers.control && !k.modifiers.platform {
            k.key_char = Some(k.key.clone());
        }
        k
    }

    #[test]
    fn keys_to_bytes() {
        let normal = TermMode::empty();
        assert_eq!(key_bytes(&ks("a"), normal), Some(b"a".to_vec()));
        assert_eq!(key_bytes(&ks("ctrl-c"), normal), Some(vec![3]));
        assert_eq!(key_bytes(&ks("ctrl-["), normal), Some(vec![0x1b]));
        assert_eq!(key_bytes(&ks("enter"), normal), Some(b"\r".to_vec()));
        assert_eq!(key_bytes(&ks("backspace"), normal), Some(vec![0x7f]));
        assert_eq!(key_bytes(&ks("up"), normal), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes(&ks("up"), TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_bytes(&ks("shift-right"), normal), Some(b"\x1b[1;2C".to_vec()));
        assert_eq!(key_bytes(&ks("shift-tab"), normal), Some(b"\x1b[Z".to_vec()));
        assert_eq!(key_bytes(&ks("delete"), normal), Some(b"\x1b[3~".to_vec()));
        assert_eq!(key_bytes(&ks("f1"), normal), Some(b"\x1bOP".to_vec()));
        assert_eq!(key_bytes(&ks("f5"), normal), Some(b"\x1b[15~".to_vec()));
        assert_eq!(key_bytes(&ks("alt-enter"), normal), Some(b"\x1b\r".to_vec()));
        assert_eq!(key_bytes(&ks("cmd-c"), normal), None, "Cmd shortcuts stay with the app");
    }
}
