//! The views over a folder: Git, Docker, AI Config, Scripts.

use super::{Fixture, Ui};

/// A pnpm project in a Git repository: two commits, a changed lockfile, an untracked file.
pub(super) fn web() -> Fixture {
    let lock = |react: &str, dep: &str| {
        format!(
            "lockfileVersion: '9.0'\n\npackages:\n\n  react@{react}:\n    resolution: {{integrity: sha512-a}}\n\n  {dep}:\n    resolution: {{integrity: sha512-c}}\n"
        )
    };
    let fx = Fixture::new()
        .file(
            "left/web/package.json",
            r#"{"name":"web","packageManager":"pnpm@9.12.0","scripts":{"hello":"echo hi","build":"echo build"},"dependencies":{"react":"^18.2.0","zod":"^3.23.0"},"devDependencies":{"vite":"^5.4.0"}}"#,
        )
        .file("left/web/.nvmrc", "22.11.0\n")
        .file("left/web/pnpm-lock.yaml", &lock("18.2.0", "loose-envify@1.4.0"))
        .file("left/web/node_modules/react/package.json", r#"{"name":"react","version":"18.2.0"}"#)
        .git("left/web", &["init", "-q"])
        .git("left/web", &["add", "-A"])
        .git("left/web", &["commit", "-qm", "first"]);
    let fx = fx.file("left/web/pnpm-lock.yaml", &lock("18.3.1", "zod@3.23.8"));
    let fx = fx.git("left/web", &["commit", "-qam", "bump react, add zod"]);
    fx.file("left/web/pnpm-lock.yaml", &lock("18.3.1", "zod@3.24.1")).file("left/web/notes.txt", "untracked\n")
}

#[test]
fn git_changes_and_history() {
    let mut ui = Ui::with(web(), "left/web", "right", |_| {});
    ui.keys("cmd-k g");
    ui.wait("git view", |p| p.left.view == Some("git"));
    ui.keys("down up 2");
    ui.keys("down up 1");
    ui.keys("escape");
    ui.wait("back to the folder", |p| p.left.view.is_none());
    ui.keys("cmd-k h");
    ui.wait("history", |p| p.left.view == Some("git"));
    ui.keys("escape");
}

#[test]
fn git_change_opens_the_lockfile_summary() {
    let mut ui = Ui::with(web(), "left/web", "right", |_| {});
    ui.keys("cmd-k g");
    ui.wait("git view", |p| p.left.view == Some("git"));
    ui.keys("home d");
    ui.wait("diff", |p| p.right.detail == Some("compare"));
    ui.keys("2 home d");
    ui.wait("commit", |p| p.right.detail == Some("commit"));
}

/// Regression: switching engines (or a failed connect) left rows pointing into the old
/// snapshot; a key then indexed past the empty one. The test engine's socket is dead.
#[test]
fn docker_view_with_a_dead_engine_takes_keys() {
    let mut ui = Ui::new(Fixture::new());
    ui.keys("cmd-k d");
    ui.wait("docker view", |p| p.left.view == Some("docker"));
    ui.keys("down up 1 2 3 4 ] [ . , home end pagedown pageup l t i");
    ui.keys("cmd-shift-d escape");
    ui.keys("escape");
    ui.wait("closed", |p| p.left.view.is_none());
}

#[test]
fn ai_config_view() {
    let fx = web()
        .file("left/web/CLAUDE.md", "# rules\n")
        .file("left/web/.mcp.json", r#"{"mcpServers":{"x":{"command":"node","env":{"TOKEN":"secret-value"}}}}"#);
    let mut ui = Ui::with(fx, "left/web", "right", |_| {});
    ui.keys("cmd-k i");
    ui.wait("ai view", |p| p.left.view == Some("ai"));
    ui.keys("down down up end home");
    ui.keys("escape");
    ui.wait("closed", |p| p.left.view.is_none());
}

#[test]
fn scripts_view_lists_and_shows_without_running() {
    let mut ui = Ui::with(web(), "left/web", "right", |_| {});
    ui.keys("cmd-k p");
    ui.wait("scripts view", |p| p.left.view == Some("scripts"));
    ui.keys("down space");
    ui.wait("shown", |p| p.right.detail.is_some());
    assert!(!ui.probe().drawer_open, "showing a script never runs it");
    ui.keys("escape");
    ui.wait("closed", |p| p.left.view.is_none());
}

#[test]
fn views_are_per_tab() {
    let mut ui = Ui::with(web(), "left/web", "right", |_| {});
    ui.keys("cmd-k g");
    ui.wait("git view", |p| p.left.view == Some("git"));
    ui.keys("cmd-t");
    ui.wait("new tab shows the folder", |p| p.left.tabs == 2 && p.left.view.is_none());
    // Regression: focus stayed on the hidden view, so tab keys went nowhere.
    ui.keys("cmd-1");
    ui.wait("first tab still has the view", |p| p.left.active_tab == 0 && p.left.view == Some("git"));
    ui.keys("2 1 cmd-2");
    ui.wait("second tab", |p| p.left.active_tab == 1 && p.left.view.is_none());
    ui.keys("down cmd-w");
    ui.wait("closed", |p| p.left.tabs == 1 && p.left.view == Some("git"));
    ui.keys("escape");
    ui.wait("the view takes keys again", |p| p.left.view.is_none());
}
