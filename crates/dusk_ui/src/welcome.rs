//! First Launch (SPEC §2.10): shown when there is no `config.toml` yet. Three steps — Full Disk
//! Access, keyboard profile, start locations and the command-line tool — each skippable.
//! Finishing (or skipping) writes `config.toml` from its commented template with the answers.

use dusk_config::KeymapProfile;
use dusk_core::{IoRuntime, launch};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Window, div, prelude::*, px,
};

use crate::actions::*;
use crate::folder_picker;
use crate::text_input::TextInput;
use crate::theme::Theme;

pub struct Answers {
    pub profile: KeymapProfile,
    pub start_left: String,
    pub start_right: String,
}

pub enum WelcomeEvent {
    Finished(Answers),
}

#[derive(Clone)]
enum Cli {
    Idle,
    Busy,
    Done,
    Failed(SharedString),
}

pub struct Welcome {
    focus_handle: FocusHandle,
    step: usize,
    profile: KeymapProfile,
    left: Entity<TextInput>,
    right: Entity<TextInput>,
    /// `None` until checked.
    full_disk_access: Option<bool>,
    cli: Cli,
}

impl EventEmitter<WelcomeEvent> for Welcome {}

impl Focusable for Welcome {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

const STEPS: usize = 3;

impl Welcome {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            step: 0,
            profile: KeymapProfile::DefaultMacos,
            left: cx.new(|cx| TextInput::new("~", 1..1, cx)),
            right: cx.new(|cx| TextInput::new("~", 1..1, cx)),
            full_disk_access: None,
            cli: Cli::Idle,
        };
        this.check_access(cx);
        this
    }

    /// Re-checks Full Disk Access, e.g. when Dusk Commander becomes active again after the user visited
    /// System Settings.
    pub fn check_access(&mut self, cx: &mut Context<Self>) {
        let job = IoRuntime::spawn_blocking(launch::has_full_disk_access);
        cx.spawn(async move |this, cx| {
            let granted = job.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.full_disk_access = Some(granted);
                cx.notify();
            });
        })
        .detach();
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step + 1 >= STEPS {
            self.finish(cx);
            return;
        }
        self.step += 1;
        if self.step == 2 {
            window.focus(&self.left.focus_handle(cx));
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    /// Skipping a step keeps its defaults.
    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            1 => self.profile = KeymapProfile::DefaultMacos,
            2 => {
                self.left.update(cx, |i, cx| i.set_text("~", cx));
                self.right.update(cx, |i, cx| i.set_text("~", cx));
            }
            _ => {}
        }
        self.next(window, cx);
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let clean = |s: &str| if s.trim().is_empty() { "~".to_string() } else { s.trim().to_string() };
        let answers = Answers {
            profile: self.profile,
            start_left: clean(self.left.read(cx).text()),
            start_right: clean(self.right.read(cx).text()),
        };
        cx.emit(WelcomeEvent::Finished(answers));
    }

    fn confirm(&mut self, _: &ModalConfirm, window: &mut Window, cx: &mut Context<Self>) {
        self.next(window, cx);
    }

    fn cancel(&mut self, _: &ModalCancel, window: &mut Window, cx: &mut Context<Self>) {
        self.skip(window, cx);
    }

    fn install_cli(&mut self, cx: &mut Context<Self>) {
        self.cli = Cli::Busy;
        cx.notify();
        let job = IoRuntime::spawn_blocking(|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            launch::install_command_line_tool(&exe)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.cli = match result {
                    Ok(()) => Cli::Done,
                    Err(e) => Cli::Failed(e.into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn render_step(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = |text: &'static str| {
            div().text_size(px(13.)).line_height(px(19.)).text_color(theme.text_secondary).child(text)
        };
        match self.step {
            0 => {
                let status = match self.full_disk_access {
                    None => ("Checking…", theme.text_secondary),
                    Some(true) => ("✓ Dusk Commander has Full Disk Access", theme.success),
                    Some(false) => ("Not granted yet", theme.text_secondary),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading("Full Disk Access"))
                    .child(p("macOS hides some folders (Mail, Messages, Safari, other apps' data, some of Library) from apps without Full Disk Access. Without it, those folders show a notice in the pane and everything else works."))
                    .child(p("Dusk Commander only reads what you open. It doesn't index in the background and sends nothing anywhere."))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                pill_button("fda-open", "Open Privacy Settings", theme)
                                    .on_click(|_, _, _| launch::open_full_disk_access_settings()),
                            )
                            .child(div().text_size(px(12.)).text_color(status.1).child(status.0)),
                    )
                    .child(p("After you switch Dusk Commander on there, come back: Dusk Commander checks again and reloads protected folders."))
                    .into_any_element()
            }
            1 => {
                let card = |profile: KeymapProfile, title: &'static str, samples: &'static str| {
                    let selected = self.profile == profile;
                    // `min_w_0` lets the descriptions wrap instead of pushing the cards wider than
                    // the dialog.
                    div()
                        .id(title)
                        .flex_1()
                        .min_w_0()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if selected { theme.accent } else { theme.border })
                        .when(selected, |d| d.bg(theme.marked_bg))
                        .hover(|s| s.bg(theme.hover_bg))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).child(title))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.text_secondary)
                                .child(samples),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.profile = profile;
                            cx.notify();
                        }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading("Keyboard"))
                    .child(p("Pick the shortcuts you're used to. You can change this any time in Settings, and add your own in keymap.toml."))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(card(KeymapProfile::DefaultMacos, "macOS", "Like Finder: ⌘C / ⌘V, ⌘⌫ to Trash, ↩ to open. Type to filter."))
                            .child(card(KeymapProfile::CommanderFn, "Commander", "F3 preview, F5 copy, F6 move, F7 folder, F8 delete. Type to filter."))
                            .child(card(KeymapProfile::VimModal, "Vim", "j / k to move, h / l to go out and in, gg / G, yy, p, dd. / filters.")),
                    )
                    .into_any_element()
            }
            _ => {
                let cli = match &self.cli {
                    Cli::Idle => None,
                    Cli::Busy => Some(("Waiting for macOS…".into(), theme.text_secondary)),
                    Cli::Done => Some(("✓ Installed: run `duskc .` in a terminal".into(), theme.success)),
                    Cli::Failed(e) => Some((format!("Not installed: {e}").into(), theme.danger)),
                };
                let field =
                    |id: &'static str, label: &'static str, input: Entity<TextInput>, cx: &mut Context<Self>| {
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(90.)).text_size(px(12.)).text_color(theme.text_secondary).child(label))
                            .child(div().flex_1().min_w_0().child(input.clone()))
                            .child(pill_button(id, "Choose…", theme).on_click(cx.listener(move |_, _, _, cx| {
                                let input = input.clone();
                                folder_picker::choose_folder(cx, move |_, path, cx| {
                                    input.update(cx, |i, cx| i.set_text(&path, cx));
                                });
                            })))
                    };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading("Where to start"))
                    .child(p("The folders the panes open at the first time. After that, Dusk Commander reopens your last tabs."))
                    .child(field("choose-left", "Left pane", self.left.clone(), cx))
                    .child(field("choose-right", "Right pane", self.right.clone(), cx))
                    .child(div().h(px(1.)).bg(theme.separator))
                    .child(p("The duskc command opens folders from a terminal (duskc . or duskc ~/a ~/b). Installing it adds a link in /usr/local/bin; macOS asks for your password."))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                pill_button("cli", "Install the duskc Command", theme)
                                    .on_click(cx.listener(|this, _, _, cx| this.install_cli(cx))),
                            )
                            .children(cli.map(|(text, color): (SharedString, gpui::Hsla)| {
                                div().text_size(px(12.)).text_color(color).child(text)
                            })),
                    )
                    .into_any_element()
            }
        }
    }
}

fn heading(text: &'static str) -> gpui::Div {
    div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(text)
}

fn pill_button(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.))
        .hover(|s| s.bg(theme.hover_bg))
        .child(label)
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let last = self.step + 1 == STEPS;
        div()
            .key_context("Modal")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .w(px(580.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome_bg)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_5()
                    .pt_4()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(theme.text_secondary)
                            .child(format!("Welcome to Dusk Commander · Step {} of {STEPS}", self.step + 1)),
                    )
                    .child(
                        div()
                            .id("skip-all")
                            .text_size(px(11.))
                            .text_color(theme.accent)
                            .child("Skip Setup")
                            .on_click(cx.listener(|this, _, _, cx| this.finish(cx))),
                    ),
            )
            .child(div().px_5().py_4().child(self.render_step(&theme, cx)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .px_5()
                    .pb_4()
                    .child(
                        pill_button("skip", "Skip", &theme)
                            .on_click(cx.listener(|this, _, window, cx| this.skip(window, cx))),
                    )
                    .child(
                        div()
                            .id("continue")
                            .px_3()
                            .py_1()
                            .rounded(px(6.))
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .text_size(px(12.))
                            .child(if last { "Start Using Dusk Commander" } else { "Continue" })
                            .on_click(cx.listener(|this, _, window, cx| this.next(window, cx))),
                    ),
            )
    }
}
