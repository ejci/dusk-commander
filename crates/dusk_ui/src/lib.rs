//! GPUI views for Dusk Commander: the workspace window, the two panes, and their file tables.

pub mod actions;
mod ai_view;
mod ai_ws;
mod app_icon;
mod batch_rename;
mod bug_report;
mod commands;
mod compose_ws;
pub mod config;
mod context_dialog;
mod detail;
mod dir_compare;
mod docker;
mod docker_detail;
mod docker_ws;
#[cfg(test)]
mod docs_reference;
mod file_icons;
mod folder_picker;
mod format;
mod git_detail;
mod git_view;
mod git_ws;
mod info_detail;
mod jump;
pub mod keymap;
mod mac_ws;
mod ops;
mod palette;
mod pane;
mod runner;
mod scenario;
mod scripts_view;
mod scripts_ws;
mod scroll_bench;
mod search_prompt;
mod settings;
mod terminal;
mod terminal_ws;
mod text_input;
pub mod theme;
mod tool_view;
mod tool_ws;
#[cfg(test)]
mod ui_tests;
mod welcome;
mod workspace;

pub use pane::{Pane, PaneStart, TabStart};
pub use workspace::{Startup, Workspace, open_main_window};
