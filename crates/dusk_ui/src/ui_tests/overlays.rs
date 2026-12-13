//! Overlays and dialogs over the panes: the palette, Go to Location, jump, search, batch
//! rename, folder comparison.

use super::{Fixture, Ui};

fn fixture() -> Fixture {
    Fixture::new()
        .file("left/a.txt", "alpha\n")
        .file("left/b.txt", "beta\n")
        .file("left/deep/er/inside.txt", "x\n")
        .file("right/a.txt", "alpha\n")
}

#[test]
fn palette_runs_a_command_and_escape_closes_it() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-shift-p");
    assert_eq!(ui.probe().overlay, Some("palette"));
    ui.keys("escape");
    assert_eq!(ui.probe().overlay, None);
    // Run "New Tab" from the palette.
    ui.keys("cmd-shift-p").type_text("new tab").keys("enter");
    let p = ui.wait("ran", |p| p.overlay.is_none());
    assert_eq!(p.left.tabs, 2);
}

/// Regression: typing a path quickly while matches were still coming in panicked while drawing
/// the list (an index into the old results).
#[test]
fn go_to_location_by_typing_a_path_quickly() {
    let mut ui = Ui::new(fixture());
    let target = ui.fx.path("left/deep/er");
    ui.keys("cmd-shift-g");
    assert_eq!(ui.probe().overlay, Some("jump"));
    ui.type_text(target.to_str().unwrap()).keys("enter");
    let p = ui.wait("arrived", |p| p.overlay.is_none() && p.left.rows == ["inside.txt"]);
    assert!(p.left.is_at(&target));
}

#[test]
fn go_to_location_survives_editing_back_and_forth() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-shift-g").type_text("/priv");
    for _ in 0..5 {
        ui.keys("backspace");
    }
    ui.type_text("/tmp").keys("backspace backspace backspace").type_text("usr");
    ui.keys("escape");
    assert_eq!(ui.probe().overlay, None);
}

#[test]
fn frecency_jump_opens_and_closes() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-p");
    assert!(ui.probe().overlay.is_some());
    ui.type_text("zz").keys("escape");
    assert_eq!(ui.probe().overlay, None);
}

#[test]
fn content_search_prompt_opens_a_results_tab() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-shift-f");
    assert_eq!(ui.probe().overlay, Some("search"));
    ui.type_text("alpha").keys("enter");
    let p = ui.wait("results", |p| p.overlay.is_none() && p.left.rows.iter().any(|r| r.ends_with("a.txt")));
    assert!(!p.left.rows.iter().any(|r| r.ends_with("b.txt")), "only matching files: {:?}", p.left.rows);
}

#[test]
fn batch_rename_opens_for_the_selection() {
    let mut ui = Ui::new(fixture());
    ui.cursor_to("a.txt").keys("space space cmd-k n");
    assert_eq!(ui.probe().overlay, Some("batch-rename"));
    ui.keys("escape");
    assert_eq!(ui.probe().overlay, None);
    assert!(ui.fx.exists("left/a.txt") && ui.fx.exists("left/b.txt"));
}

#[test]
fn compare_folders_opens_in_a_detail_tab() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-k c");
    let p = ui.wait("compared", |p| p.left.detail == Some("dir-compare") || p.right.detail == Some("dir-compare"));
    assert!(p.modal.is_none());
    ui.keys("down up h escape");
}

#[test]
fn get_info_shows_the_file_sheet() {
    let mut ui = Ui::new(fixture());
    ui.cursor_to("a.txt").keys("cmd-shift-v");
    ui.wait("preview", |p| p.right.detail == Some("preview"));
    ui.keys("tab i");
    ui.keys("tab escape");
    ui.wait("closed", |p| p.right.detail.is_none());
}

#[test]
fn report_a_bug_asks_then_opens_the_issue_page() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-shift-p").type_text("report a bug").keys("enter");
    ui.wait("the dialog", |p| p.modal.as_deref() == Some("bug-report"));
    ui.keys("escape");
    ui.wait("closed", |p| p.modal.is_none());
    // Hand-offs are off in tests, so the page "opens" without a browser.
    ui.keys("cmd-shift-p").type_text("report a bug").keys("enter");
    ui.wait("the dialog", |p| p.modal.as_deref() == Some("bug-report"));
    ui.type_text("Copy stops").keys("enter");
    ui.wait("opened", |p| p.modal.is_none() && p.toasts.iter().any(|t| t.contains("filled in on GitHub")));
}

/// "View: Show/Hide Tasks" (and the task pill) opens the drawer on its Tasks list, without
/// starting a shell; again closes it.
#[test]
fn show_tasks_opens_the_drawer_without_a_terminal() {
    let mut ui = Ui::new(fixture());
    ui.keys("cmd-shift-p").type_text("show/hide tasks").keys("enter");
    ui.wait("drawer open", |p| p.drawer_open && p.overlay.is_none());
    assert_eq!(ui.probe().terminals, 0, "showing tasks started a terminal");
    ui.keys("cmd-shift-p").type_text("show/hide tasks").keys("enter");
    ui.wait("drawer closed", |p| !p.drawer_open);
}
