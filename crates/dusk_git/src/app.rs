//! "Git: Open in Git App" (SPEC §2.4): hands the repository to the user's Git client, where
//! committing, pushing and every other change happens.

use std::path::Path;
use std::process::{Command, Stdio};

/// Clients tried, in order, when no `git.app` is configured.
pub const KNOWN_APPS: &[&str] = &["Fork", "Tower", "Sublime Merge", "GitHub Desktop", "GitKraken", "Sourcetree"];

/// Runs `template` (`{repo}` becomes the repository folder, as one argument) or, if it is
/// empty, opens the repository in the first known Git app that is installed. Blocking.
pub fn open(template: &[String], repo: &Path) -> Result<String, String> {
    // UI tests and snapshot runs (`DUSKC_NO_HANDOFF`, see `dusk_macos::handoffs_disabled`).
    if std::env::var_os("DUSKC_NO_HANDOFF").is_some() {
        return Ok("Git app".into());
    }
    if template.iter().all(|a| a.trim().is_empty()) {
        for app in KNOWN_APPS {
            let ok = Command::new("/usr/bin/open")
                .args(["-a", app])
                .arg(repo)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Ok(app.to_string());
            }
        }
        return Err(format!("No Git app found ({}). Choose one in Settings → Git.", KNOWN_APPS.join(", ")));
    }
    let argv: Vec<std::ffi::OsString> = template
        .iter()
        .map(|a| if a.contains("{repo}") { a.replace("{repo}", &repo.to_string_lossy()).into() } else { a.into() })
        .collect();
    let (program, args) = argv.split_first().ok_or("The Git app command is empty.")?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start {}: {e}", program.to_string_lossy()))?;
    // GUI launchers (`open`) return at once; reap the child in the background so it leaves no zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}
