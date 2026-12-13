//! Project and package awareness (M13): Dependencies, Homebrew, Cleanup, Ports.

use super::{Fixture, Ui};

#[test]
fn dependencies_view_shows_the_first_package() {
    let mut ui = Ui::with(super::views::web(), "left/web", "right", |_| {});
    ui.keys("cmd-k e");
    ui.wait("deps", |p| p.left.view == Some("deps"));
    ui.wait("info", |p| p.right.detail == Some("info"));
    ui.keys("down down up end home");
    ui.keys("escape");
    ui.wait("closed", |p| p.left.view.is_none());
}

#[test]
fn cleanup_asks_then_trashes_and_undo_restores() {
    let fx = Fixture::new()
        .file("left/app/package.json", "{}")
        .file("left/app/node_modules/x/index.js", "x")
        .file("left/rs/Cargo.toml", "[package]\nname = \"rs\"\n")
        .file("left/rs/target/debug/big", &"0".repeat(4096));
    let mut ui = Ui::new(fx);
    ui.keys("cmd-k x");
    ui.wait("cleanup", |p| p.left.view == Some("cleanup"));
    ui.wait("found", |p| p.right.detail == Some("info"));
    ui.keys("home space cmd-backspace");
    assert_eq!(ui.probe().modal.as_deref(), Some("confirm"), "asks first");
    ui.keys("escape");
    assert!(ui.fx.exists("left/rs/target") && ui.fx.exists("left/app/node_modules"));
    ui.keys("cmd-backspace enter");
    ui.wait("trashed", |p| p.modal.is_none());
    let gone = |ui: &Ui| !ui.fx.exists("left/rs/target") || !ui.fx.exists("left/app/node_modules");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !gone(&ui) && std::time::Instant::now() < deadline {
        ui.settle();
    }
    assert!(gone(&ui), "one build folder moved to the (test) Trash");
    ui.undo();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while gone(&ui) && std::time::Instant::now() < deadline {
        ui.settle();
    }
    assert!(ui.fx.exists("left/rs/target") && ui.fx.exists("left/app/node_modules"), "Undo puts it back");
}

#[test]
fn homebrew_view_opens_and_closes() {
    // Reads Homebrew's own files on this Mac (nothing if it isn't installed); never runs brew.
    let mut ui = Ui::new(Fixture::new());
    ui.keys("cmd-k b");
    ui.wait("brew", |p| p.left.view == Some("brew"));
    ui.keys("down end home escape");
    ui.wait("closed", |p| p.left.view.is_none());
}

#[test]
fn ports_view_opens_and_closes() {
    // Lists this Mac's listening sockets (lsof); read-only.
    let mut ui = Ui::new(Fixture::new());
    ui.keys("cmd-k l");
    ui.wait("ports", |p| p.left.view == Some("ports"));
    ui.keys("down up escape");
    ui.wait("closed", |p| p.left.view.is_none());
}
