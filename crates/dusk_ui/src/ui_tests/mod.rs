//! Headless UI tests (layer 1 and 2 of the UI test suite; see `docs/testing.md`).
//!
//! Each test builds the real [`Workspace`] in gpui's test platform (no screen), over
//! fixture folders in a temporary directory, then drives it with real keystrokes through
//! the real keymap and checks what a user would see through [`Probe`]. After every step the
//! window is laid out and painted, so a panic while drawing fails the test like one in a key
//! handler would.
//!
//! The environment is hermetic: Application Support, the configuration and the Trash live in
//! a temp folder, Copy and Paste use a private pasteboard, and the only Docker engine is a
//! dead one from the test's own Docker config (engines on this Mac are never discovered), and
//! hand-offs to other apps (open, reveal, terminal, Get Info) do nothing
//! (`DUSKC_NO_HANDOFF`).

mod files;
mod monkey;
mod overlays;
mod projects;
mod views;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext, WindowHandle};

use crate::workspace::{Startup, Workspace};

/// What a test can see of one pane.
#[derive(Debug, Clone)]
pub(crate) struct PaneProbe {
    /// The folder's URI (`local:///…`).
    pub location: String,
    /// The item under the cursor; `None` on `..` or in an empty folder.
    pub cursor: Option<String>,
    pub on_parent: bool,
    /// Item names in display order, without `..`.
    pub rows: Vec<String>,
    pub selection: Vec<String>,
    pub loading: bool,
    /// Shown in the probe dump when a wait times out.
    #[allow(dead_code)]
    pub error: Option<String>,
    /// The view shown over the folder: `docker`, `git`, `ai`, `scripts`, `deps`, `brew`,
    /// `cleanup` or `ports`.
    pub view: Option<&'static str>,
    /// The Detail tab over this pane: `preview`, `info`, `compare`, `commit`, …
    pub detail: Option<&'static str>,
    pub tabs: usize,
    /// Index of the visible tab.
    pub active_tab: usize,
    /// Quick Select's query while it is open.
    pub filter: Option<String>,
}

impl PaneProbe {
    pub fn is_at(&self, path: &Path) -> bool {
        self.location.trim_end_matches('/').ends_with(path.to_str().unwrap().trim_end_matches('/'))
    }
}

/// What a test can see of the window.
#[derive(Debug, Clone)]
pub(crate) struct Probe {
    pub left: PaneProbe,
    pub right: PaneProbe,
    pub right_active: bool,
    /// The open dialog: `transfer`, `delete`, `confirm`, `prompt`, …
    pub modal: Option<String>,
    /// The open overlay: `palette`, `jump`, `welcome`, `search`, …
    pub overlay: Option<&'static str>,
    pub toasts: Vec<String>,
    /// What ⌘Z would undo now.
    pub undo: Option<String>,
    pub drawer_open: bool,
    /// Terminal tabs in the drawer.
    pub terminals: usize,
}

impl Probe {
    pub fn active(&self) -> &PaneProbe {
        if self.right_active { &self.right } else { &self.left }
    }
}

/// The process-wide test environment, set up once before any app runs.
fn test_env() -> &'static Path {
    static ENV: OnceLock<PathBuf> = OnceLock::new();
    ENV.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("duskc-ui-tests-{}", std::process::id()));
        for d in ["support", "docker", "trash"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        // SAFETY: set once, before any test starts the app or the I/O runtime that read them.
        unsafe {
            std::env::set_var("DUSKC_SUPPORT_DIR", root.join("support"));
            std::env::set_var("DOCKER_CONFIG", root.join("docker"));
            std::env::set_var("DUSKC_DOCKER_DISCOVERY", "config");
            std::env::set_var("DUSKC_TRASH_DIR", root.join("trash"));
            // Nothing a test presses may open another app (dusk_macos::handoffs_disabled).
            std::env::set_var("DUSKC_NO_HANDOFF", "1");
            std::env::set_var("DUSKC_PASTEBOARD", format!("duskc-ui-tests-{}", std::process::id()));
        }
        // One engine, "dead": its socket is a plain file, so connecting fails (the Docker
        // view's error path).
        let dead = root.join("docker/dead.sock");
        std::fs::write(&dead, "").unwrap();
        let meta = root.join("docker/contexts/meta/dead");
        std::fs::create_dir_all(&meta).unwrap();
        let json = format!(r#"{{"Name":"dead","Endpoints":{{"docker":{{"Host":"unix://{}"}}}}}}"#, dead.display());
        std::fs::write(meta.join("meta.json"), json).unwrap();
        dusk_core::IoRuntime::init();
        dusk_core::frecency::init(Default::default());
        root
    })
}

/// Fixture folders for one test, deleted when it ends.
pub(crate) struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        test_env();
        let dir = tempfile::Builder::new().prefix("duskc-ui-").tempdir().unwrap();
        // macOS hands out /var/… which is a link to /private/var/…: use the real path, as the
        // panes do.
        let fx = Self { dir };
        std::fs::create_dir_all(fx.root().join("left")).unwrap();
        std::fs::create_dir_all(fx.root().join("right")).unwrap();
        std::fs::create_dir_all(fx.root().join("cfg")).unwrap();
        fx
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    pub fn file(self, rel: &str, text: &str) -> Self {
        let p = self.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self
    }

    pub fn dir(self, rel: &str) -> Self {
        std::fs::create_dir_all(self.path(rel)).unwrap();
        self
    }

    /// Runs `git` in `rel` with a fixed identity (fixture setup only; the app never writes
    /// to a repository).
    pub fn git(self, rel: &str, args: &[&str]) -> Self {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.path(rel))
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        self
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.path(rel).exists()
    }
}

/// The app under test.
pub(crate) struct Ui {
    cx: TestAppContext,
    window: WindowHandle<Workspace>,
    pub fx: Fixture,
}

impl Ui {
    /// The left pane in `left/`, the right pane in `right/`, default settings.
    pub fn new(fx: Fixture) -> Self {
        Self::with(fx, "left", "right", |_| {})
    }

    /// Panes at `left` and `right` (relative to the fixture root), settings changed by
    /// `configure` before the app starts.
    pub fn with(fx: Fixture, left: &str, right: &str, configure: impl FnOnce(&mut dusk_config::Config)) -> Self {
        let mut cx = TestAppContext::single();
        // Our background work runs on the tokio I/O runtime, outside gpui's test scheduler.
        cx.executor().allow_parking();
        let mut config = dusk_config::Loaded::defaults(fx.path("cfg"));
        config.config_exists = true;
        configure(&mut config.config);
        let start = |rel: &str| crate::PaneStart::at(dusk_vfs::VfsUri::local(fx.path(rel).as_path()));
        let startup = Startup {
            config: config.clone(),
            left: start(left),
            right: start(right),
            right_active: false,
            window: None,
        };
        cx.update(|cx| crate::config::init(config, cx));
        let vfs = dusk_vfs::Vfs::with_ssh(fx.path("cfg/archives"), 64 << 20, Default::default());
        let window = cx.add_window(|window, cx| Workspace::new_for_test(vfs, startup, window, cx));
        let mut ui = Self { cx, window, fx };
        ui.settle();
        ui.wait("both panes listed", |p| !p.left.loading && !p.right.loading);
        ui
    }

    /// Presses keys: `"cmd-k g"`, `"down down space"`, `"cmd-shift-g"`.
    pub fn keys(&mut self, keys: &str) -> &mut Self {
        for key in keys.split_whitespace() {
            self.cx.simulate_keystrokes(self.window.into(), key);
            self.draw();
        }
        self.settle();
        self
    }

    /// Types text into whatever has focus.
    pub fn type_text(&mut self, text: &str) -> &mut Self {
        for ch in text.chars() {
            if ch == ' ' {
                self.cx.simulate_keystrokes(self.window.into(), "space");
            } else {
                self.cx.simulate_input(self.window.into(), &ch.to_string());
            }
            self.draw();
        }
        self.settle();
        self
    }

    /// Lets queued work run: gpui tasks, I/O results, and a little simulated time.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.cx.run_until_parked();
            self.cx.executor().advance_clock(Duration::from_millis(20));
            std::thread::sleep(Duration::from_millis(3));
        }
        self.cx.run_until_parked();
        self.draw();
    }

    /// Lays out and paints the window, as a frame on screen would.
    fn draw(&mut self) {
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            })
            .unwrap();
    }

    pub fn probe(&mut self) -> Probe {
        self.window.update(&mut self.cx, |ws, window, cx| ws.probe(window, cx)).unwrap()
    }

    /// Waits (up to 10 s of real time) until `ok` holds; fails with what the window showed.
    pub fn wait(&mut self, what: &str, ok: impl Fn(&Probe) -> bool) -> Probe {
        // Generous: the whole suite runs in parallel, and only a failing test waits this long.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.cx.run_until_parked();
            let probe = self.probe();
            if ok(&probe) {
                self.draw();
                return probe;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for: {what}\nwindow: {probe:#?}");
            }
            self.cx.executor().advance_clock(Duration::from_millis(16));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Presses ⌘Z once there is something to undo: a job's undo step is recorded when it
    /// finishes, a moment after the files have changed.
    pub fn undo(&mut self) -> &mut Self {
        self.wait("an undo step", |p| p.undo.is_some());
        self.keys("cmd-z")
    }

    /// Moves the active pane's cursor to `name` (by keys, as a user would).
    ///
    /// A listing that arrives meanwhile (a file watcher's refresh after the test changed the
    /// folder) can put the cursor back on the item it remembers, so it tries again a few times.
    pub fn cursor_to(&mut self, name: &str) -> &mut Self {
        let mut at = None;
        for _ in 0..5 {
            let rows = self.probe().active().rows.clone();
            let ix = rows.iter().position(|r| r == name).unwrap_or_else(|| panic!("{name} not in {rows:?}"));
            self.keys("home");
            // Row 0 is `..` in a subfolder.
            let parent = self.probe().active().on_parent;
            let steps = ix + usize::from(parent);
            for _ in 0..steps {
                self.keys("down");
            }
            self.settle();
            at = self.probe().active().cursor.clone();
            if at.as_deref() == Some(name) {
                return self;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(at.as_deref(), Some(name), "cursor_to({name})");
        self
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        // After a failure inside an update, quitting would panic again and abort the run.
        if std::thread::panicking() {
            return;
        }
        self.cx.executor().allow_parking();
        self.cx.quit();
    }
}
