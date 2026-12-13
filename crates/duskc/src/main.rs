//! `duskc` — opens the dual-pane window.
//!
//! ```text
//! duskc                 the last session, or the start folders from Settings
//! duskc .               left pane at the current folder
//! duskc <a> <b>         left pane at <a>, right pane at <b>
//! duskc local:///tmp    arguments may be Dusk Commander URIs
//! ```

mod logging;

use std::path::Path;
use std::process::ExitCode;

use dusk_core::IoRuntime;
use dusk_ui::PaneStart;
use dusk_vfs::{Vfs, VfsUri};

fn main() -> ExitCode {
    // `ssh` runs this binary as its SSH_ASKPASS helper: pass the prompt to the running app.
    if let Some(code) = dusk_core::askpass::helper_main() {
        return ExitCode::from(code as u8);
    }
    dusk_core::metrics::mark_process_start();
    if is_dev_build() {
        dusk_config::set_dev_build();
    } else {
        migrate_from_kova();
    }
    // The configuration and session are small files read once before the first window
    // exists; after launch every read goes through the I/O runtime.
    let config = dusk_config::load(&dusk_config::config_dir(), None);
    logging::init(dusk_config::Choice::as_str(config.config.advanced.log_level));

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "usage: duskc [<left> [<right>]]\n\nPaths or Dusk Commander URIs (local:///…). Without arguments, the last \
             session opens (or the start folders from Settings)."
        );
        return ExitCode::SUCCESS;
    }
    if args.len() > 2 {
        eprintln!("duskc: expected at most two locations, got {}", args.len());
        return ExitCode::from(2);
    }

    let home_dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into());
    let mut locations = Vec::new();
    for arg in &args {
        match resolve(arg) {
            Ok(uri) => locations.push(uri),
            Err(message) => {
                eprintln!("duskc: {}: {message}", Path::new(arg).display());
                return ExitCode::from(2);
            }
        }
    }
    // Locations on the command line win; otherwise the last session; otherwise the start
    // folders from config.toml (SPEC §2.1, §2.10).
    let general = &config.config.general;
    let session = (locations.is_empty() && general.restore_session).then(dusk_core::session::load).flatten();
    let restored = session
        .as_ref()
        .and_then(|s| Some((PaneStart::from_session(&s.left)?, PaneStart::from_session(&s.right)?, s.right_active)));
    let window = session.as_ref().and_then(|s| s.window);
    let (left, right, right_active) = match restored {
        Some(r) => r,
        None => {
            let left = locations.first().cloned().unwrap_or_else(|| start_location(&general.start_left, &home_dir));
            let right = locations.get(1).cloned().unwrap_or_else(|| start_location(&general.start_right, &home_dir));
            (PaneStart::at(left), PaneStart::at(right), false)
        }
    };

    dusk_core::frecency::init(dusk_core::frecency::load());
    IoRuntime::init();
    IoRuntime::spawn_blocking(dusk_core::launch::prune_opened_cache);
    tracing::info!(target: "duskc::perf", ms = dusk_core::metrics::ms(dusk_core::metrics::since_process_start()), "main reached, starting gpui");
    let scratch_limit = (config.config.archives.scratch_cache_mb.clamp(0, 65_536) as u64).saturating_mul(1 << 20);
    let ssh = dusk_vfs::SshOptions {
        program: config.config.ssh.program.clone().into(),
        askpass_pending: true,
        ..Default::default()
    };
    let vfs = Vfs::with_ssh(dusk_core::dirs::cache_dir().join("Archives"), scratch_limit, ssh);
    gpui::Application::new().run(move |cx| {
        let startup = dusk_ui::Startup { config, left, right, right_active, window };
        dusk_ui::open_main_window(vfs, startup, cx);
    });
    ExitCode::SUCCESS
}

/// A start folder from config.toml: `~`, `~/…`, an absolute path, or a Dusk Commander URI. Anything
/// else means the home folder. A folder that doesn't exist opens as an error in its pane.
fn start_location(setting: &str, home: &Path) -> VfsUri {
    let s = setting.trim();
    if s.is_empty() || s == "~" {
        return VfsUri::local(home);
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return VfsUri::local(home.join(rest));
    }
    VfsUri::parse(s.as_bytes()).unwrap_or_else(|_| VfsUri::local(home))
}

/// Accepts a Dusk Commander URI or a path relative to the current directory.
fn resolve(arg: &std::ffi::OsStr) -> Result<VfsUri, String> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = arg.as_bytes();
    if bytes.windows(3).any(|w| w == b"://") && !Path::new(arg).exists() {
        return VfsUri::parse(bytes).map_err(|e| e.to_string());
    }
    let path = std::fs::canonicalize(arg).map_err(|e| e.to_string())?;
    Ok(VfsUri::local(path))
}

/// A development build: `Dusk Commander Dev.app` (`cargo xtask bundle` without `--dist`), or a
/// bare `duskc` from Cargo's `target/` folder. It keeps its own settings and data (see
/// `dusk_config::set_dev_build`); its own bundle identifier keeps its macOS permissions apart.
/// The Homebrew `duskc` command is a link into the installed app, so it resolves to that.
fn is_dev_build() -> bool {
    let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else { return false };
    let plist = exe.parent().and_then(Path::parent).map(|contents| contents.join("Info.plist"));
    if let Some(plist) = plist.filter(|p| p.is_file()) {
        return std::fs::read_to_string(plist).is_ok_and(|t| t.contains("<string>ejci.app.duskcommander.dev</string>"));
    }
    exe.components().any(|c| c.as_os_str() == "target")
}

/// The app was called Kova until 2026-12-12: move its settings and session to the new
/// folders once, so nothing is lost. Runs before anything else reads them; does nothing when
/// the new folders exist or a test points `DUSKC_CONFIG_DIR` / `DUSKC_SUPPORT_DIR` elsewhere.
fn migrate_from_kova() {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
    let moves = [
        ("DUSKC_CONFIG_DIR", home.join(".config/kova"), dusk_config::config_dir()),
        ("DUSKC_SUPPORT_DIR", home.join("Library/Application Support/Kova"), dusk_core::dirs::support_dir()),
    ];
    for (env, old, new) in moves {
        if std::env::var_os(env).is_some() || new.exists() || !old.is_dir() {
            continue;
        }
        if let Some(parent) = new.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // A rename on the same volume: nothing is copied.
        if std::fs::rename(&old, &new).is_err() {
            continue;
        }
        let config = new.join("config.toml");
        if let Ok(text) = std::fs::read_to_string(&config) {
            let renamed = text.replace("\"Kova Light\"", "\"Dusk Light\"").replace("\"Kova Dark\"", "\"Dusk Dark\"");
            if renamed != text {
                let _ = std::fs::write(&config, renamed);
            }
        }
    }
}
