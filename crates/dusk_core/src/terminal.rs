//! Open in External Terminal (`Cmd+K T`, SPEC §2.6): the configured terminal app, in a folder.
//! Launched through `/usr/bin/open` with an argv array; the folder is one argument.

use std::path::Path;
use std::process::Command;

/// `open` arguments for each supported terminal (`terminal.app` in `config.toml`).
fn args(app: &str, dir: &Path) -> Option<Vec<std::ffi::OsString>> {
    let d = dir.as_os_str().to_os_string();
    let v = |parts: &[&str]| parts.iter().map(|s| std::ffi::OsString::from(*s)).collect::<Vec<_>>();
    let with = |mut a: Vec<std::ffi::OsString>, last: Vec<std::ffi::OsString>| {
        a.extend(last);
        a
    };
    Some(match app {
        "terminal" => with(v(&["-a", "Terminal"]), vec![d]),
        "iterm2" => with(v(&["-a", "iTerm"]), vec![d]),
        "ghostty" => {
            let mut flag = std::ffi::OsString::from("--working-directory=");
            flag.push(&d);
            with(v(&["-na", "Ghostty", "--args"]), vec![flag])
        }
        "wezterm" => with(v(&["-na", "WezTerm", "--args", "start", "--cwd"]), vec![d]),
        "alacritty" => with(v(&["-na", "Alacritty", "--args", "--working-directory"]), vec![d]),
        "kitty" => with(v(&["-na", "kitty", "--args", "--directory"]), vec![d]),
        _ => return None,
    })
}

/// The app name for messages.
pub fn display_name(app: &str) -> &'static str {
    match app {
        "iterm2" => "iTerm2",
        "ghostty" => "Ghostty",
        "wezterm" => "WezTerm",
        "alacritty" => "Alacritty",
        "kitty" => "kitty",
        _ => "Terminal",
    }
}

/// Opens `app` in `dir`. Blocking (waits for `open`): call on `IoRuntime`.
pub fn open(app: &str, dir: &Path) -> Result<(), String> {
    let args = args(app, dir).ok_or_else(|| format!("unknown terminal \"{app}\""))?;
    if dusk_macos::handoffs_disabled() {
        return Ok(());
    }
    let status = Command::new("/usr/bin/open").args(&args).status().map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("Couldn't open {}. Is it installed?", display_name(app))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_one_argument() {
        let dir = Path::new("/w/a b; echo hi");
        let a = args("ghostty", dir).unwrap();
        assert_eq!(a.last().unwrap(), "--working-directory=/w/a b; echo hi");
        let a = args("terminal", dir).unwrap();
        assert_eq!(a, ["-a", "Terminal", "/w/a b; echo hi"]);
        assert!(args("nope", dir).is_none());
    }
}
