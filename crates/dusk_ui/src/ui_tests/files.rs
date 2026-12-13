//! The file panes: navigation, selection, tabs, file operations, Undo, the Detail tab.

use super::{Fixture, Ui};

fn basic() -> Fixture {
    Fixture::new()
        .file("left/a.txt", "alpha\n")
        .file("left/b.txt", "beta\n")
        .file("left/sub/c.txt", "gamma\n")
        .file("left/.hidden", "h\n")
        .file("right/a.txt", "alpha changed\n")
}

#[test]
fn lists_folders_first_and_hides_dotfiles() {
    let mut ui = Ui::new(basic());
    let p = ui.probe();
    assert_eq!(p.left.rows, ["sub", "a.txt", "b.txt"]);
    assert!(!p.right_active);
    ui.keys("cmd-shift-.");
    assert!(ui.probe().left.rows.contains(&".hidden".to_string()));
}

#[test]
fn opens_a_folder_and_returns_to_it() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("sub").keys("enter");
    let p = ui.wait("in sub", |p| p.left.rows == ["c.txt"]);
    assert!(p.left.is_at(&ui.fx.path("left/sub")));
    ui.keys("backspace");
    let p = ui.wait("back in left", |p| p.left.rows.len() == 3);
    assert_eq!(p.left.cursor.as_deref(), Some("sub"), "the cursor comes back to the folder we left");
    ui.keys("cmd-[");
    ui.wait("history back into sub", |p| p.left.rows == ["c.txt"]);
}

#[test]
fn tab_switches_panes() {
    let mut ui = Ui::new(basic());
    ui.keys("tab");
    assert!(ui.probe().right_active);
    ui.keys("tab");
    assert!(!ui.probe().right_active);
}

#[test]
fn selection_with_space_shift_and_select_all() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("a.txt").keys("space");
    assert_eq!(ui.probe().left.selection, ["a.txt"]);
    assert_eq!(ui.probe().left.cursor.as_deref(), Some("b.txt"), "space moves on");
    ui.keys("cmd-a");
    assert_eq!(ui.probe().left.selection.len(), 3);
}

#[test]
fn quick_select_filters_and_closes() {
    let mut ui = Ui::new(basic());
    ui.keys("cmd-f").type_text("b");
    // Fuzzy: "b" also matches "su*b*".
    let p = ui.wait("filtered", |p| p.left.rows == ["sub", "b.txt"]);
    assert_eq!(p.left.filter.as_deref(), Some("b"));
    ui.keys("escape");
    ui.wait("unfiltered", |p| p.left.filter.is_none() && p.left.rows.len() == 3);
}

#[test]
fn tabs_open_close_and_reopen() {
    let mut ui = Ui::new(basic());
    ui.keys("cmd-t");
    assert_eq!(ui.probe().left.tabs, 2);
    ui.keys("cmd-w");
    assert_eq!(ui.probe().left.tabs, 1);
    ui.keys("cmd-shift-t");
    assert_eq!(ui.probe().left.tabs, 2);
}

#[test]
fn copy_asks_then_copies_and_undo_removes_it() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("b.txt").keys("f5");
    assert_eq!(ui.probe().modal.as_deref(), Some("transfer"));
    ui.keys("enter");
    ui.wait("copied", |p| p.modal.is_none() && p.right.rows.contains(&"b.txt".to_string()));
    assert!(ui.fx.exists("right/b.txt") && ui.fx.exists("left/b.txt"));
    ui.undo();
    ui.wait("undone", |p| !p.right.rows.contains(&"b.txt".to_string()));
    assert!(!ui.fx.exists("right/b.txt"));
}

#[test]
fn move_asks_then_moves() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("b.txt").keys("f6");
    assert_eq!(ui.probe().modal.as_deref(), Some("transfer"));
    ui.keys("enter");
    ui.wait("moved", |p| !p.left.rows.contains(&"b.txt".to_string()) && p.right.rows.contains(&"b.txt".to_string()));
    assert!(!ui.fx.exists("left/b.txt"));
}

#[test]
fn copying_onto_an_existing_file_asks_what_to_do() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("a.txt").keys("f5 enter");
    ui.wait("conflict", |p| p.modal.as_deref() == Some("conflict"));
    ui.keys("escape");
    ui.wait("closed", |p| p.modal.is_none());
    assert_eq!(std::fs::read_to_string(ui.fx.path("right/a.txt")).unwrap(), "alpha changed\n", "kept");
}

#[test]
fn new_folder_and_rename() {
    let mut ui = Ui::new(basic());
    ui.keys("cmd-shift-n");
    assert_eq!(ui.probe().modal.as_deref(), Some("prompt"));
    ui.type_text("made").keys("enter");
    ui.wait("created", |p| p.left.rows.contains(&"made".to_string()));
    assert!(ui.fx.path("left/made").is_dir());

    ui.cursor_to("b.txt").keys("f2");
    assert_eq!(ui.probe().modal.as_deref(), Some("prompt"));
    ui.keys("cmd-a").type_text("renamed.txt").keys("enter");
    ui.wait("renamed", |p| p.left.rows.contains(&"renamed.txt".to_string()));
    assert!(ui.fx.exists("left/renamed.txt") && !ui.fx.exists("left/b.txt"));
}

#[test]
fn trash_needs_no_question_and_undo_puts_it_back() {
    let mut ui = Ui::new(basic());
    // Recoverable, so no question (SPEC §2.2). The Trash is a temp folder in tests.
    ui.cursor_to("b.txt").keys("cmd-backspace");
    ui.wait("trashed", |p| !p.left.rows.contains(&"b.txt".to_string()));
    assert!(!ui.fx.exists("left/b.txt"));
    ui.undo();
    ui.wait("restored", |p| p.left.rows.contains(&"b.txt".to_string()));
    assert_eq!(std::fs::read_to_string(ui.fx.path("left/b.txt")).unwrap(), "beta\n");
}

#[test]
fn deleting_permanently_asks_first() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("b.txt").keys("cmd-alt-backspace");
    assert_eq!(ui.probe().modal.as_deref(), Some("delete"));
    ui.keys("escape");
    assert!(ui.probe().modal.is_none());
    assert!(ui.fx.exists("left/b.txt"), "cancel keeps it");
    ui.keys("cmd-alt-backspace");
    assert_eq!(ui.probe().modal.as_deref(), Some("delete"));
    ui.keys("enter");
    ui.wait("deleted", |p| !p.left.rows.contains(&"b.txt".to_string()));
    assert!(!ui.fx.exists("left/b.txt"));
}

#[test]
fn preview_opens_over_the_other_pane_and_escape_closes_it() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("a.txt").keys("cmd-shift-v");
    ui.wait("preview", |p| p.right.detail == Some("preview"));
    ui.keys("down");
    ui.wait("follows the cursor", |p| p.left.cursor.as_deref() == Some("b.txt") && p.right.detail == Some("preview"));
    ui.keys("escape");
    ui.wait("closed", |p| p.right.detail.is_none());
}

#[test]
fn compare_files_across_panes() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("a.txt").keys("tab");
    ui.cursor_to("a.txt").keys("cmd-k f");
    let p = ui.wait("compare", |p| p.left.detail == Some("compare") || p.right.detail == Some("compare"));
    assert!(p.modal.is_none());
    ui.keys("escape");
}

#[test]
fn folder_sizes_toggle() {
    let mut ui = Ui::new(basic());
    ui.keys("cmd-k s");
    ui.wait("sizes", |p| !p.left.loading);
    ui.keys("cmd-k s");
}

#[test]
fn copy_and_paste_through_the_pasteboard() {
    let mut ui = Ui::new(basic());
    ui.cursor_to("b.txt").keys("cmd-c tab cmd-v");
    ui.wait("pasted", |p| p.right.rows.contains(&"b.txt".to_string()));
    assert!(ui.fx.exists("left/b.txt") && ui.fx.exists("right/b.txt"));
}

#[test]
fn undo_with_nothing_to_undo_says_so() {
    let mut ui = Ui::new(basic());
    ui.keys("cmd-z");
    ui.wait("a note", |p| p.toasts.iter().any(|t| t.starts_with("Nothing to undo")));
}

#[test]
fn an_empty_folder_lists_nothing_and_backspace_leaves_it() {
    let mut ui = Ui::new(basic().dir("left/empty"));
    let (empty, left) = (ui.fx.path("left/empty"), ui.fx.path("left"));
    ui.cursor_to("empty").keys("enter");
    ui.wait("inside", |p| p.left.is_at(&empty) && !p.left.loading);
    assert!(ui.probe().left.rows.is_empty());
    ui.keys("backspace");
    ui.wait("back", |p| p.left.is_at(&left) && p.left.cursor.as_deref() == Some("empty"));
}
