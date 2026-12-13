//! Custom commands (SPEC §2.6, M5): user commands from `config.toml` as argv templates.
//!
//! Each placeholder becomes its own argument (or one argument per selected item) and is never
//! pasted into a shell string, so a file named `x; rm -rf ~` stays one harmless argument. The
//! explicit `shell = true` mode runs `/bin/sh -c` for pipelines; every substituted value is then
//! single-quoted. Paths stay bytes (`OsString`) throughout.
//!
//! Placeholders: `{dir}` (the active pane's folder), `{target_dir}` (the other pane's folder),
//! `{selected_files}` (the selection, or the item under the cursor), `{file}` (the item under the
//! cursor), `{name}` (its file name).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::AsyncReadExt;

use crate::IoRuntime;

/// What the placeholders stand for. Only local paths: commands run on this Mac.
#[derive(Debug, Clone, Default)]
pub struct Placeholders {
    pub dir: Option<PathBuf>,
    pub target_dir: Option<PathBuf>,
    pub selected: Vec<PathBuf>,
    pub file: Option<PathBuf>,
}

const NAMES: &[&str] = &["dir", "target_dir", "selected_files", "file", "name"];

enum Part<'a> {
    Text(&'a str),
    Slot(&'a str),
}

/// Splits `{word}` placeholders from text. Unknown `{word}`s are errors so typos don't run.
fn parse(template: &str) -> Result<Vec<Part<'_>>, String> {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|c| open + c) else { break };
        let word = &rest[open + 1..close];
        if word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !word.is_empty() {
            if !NAMES.contains(&word) {
                return Err(format!(
                    "unknown placeholder {{{word}}}; use {}",
                    NAMES.iter().map(|n| format!("{{{n}}}")).collect::<Vec<_>>().join(", ")
                ));
            }
            parts.push(Part::Text(&rest[..open]));
            parts.push(Part::Slot(word));
            rest = &rest[close + 1..];
        } else {
            parts.push(Part::Text(&rest[..=open]));
            rest = &rest[open + 1..];
        }
    }
    parts.push(Part::Text(rest));
    Ok(parts)
}

impl Placeholders {
    /// The values of one placeholder: several for `{selected_files}`, one otherwise.
    fn values(&self, name: &str) -> Result<Vec<OsString>, String> {
        let one = |v: &Option<PathBuf>, what: &str| {
            v.as_ref().map(|p| vec![p.clone().into_os_string()]).ok_or_else(|| format!("{{{name}}} needs {what}"))
        };
        match name {
            "dir" => one(&self.dir, "a local folder in the active pane"),
            "target_dir" => one(&self.target_dir, "a local folder in the other pane"),
            "file" => one(&self.file, "an item under the cursor"),
            "name" => self
                .file
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| vec![n.to_os_string()])
                .ok_or_else(|| "{name} needs an item under the cursor".into()),
            "selected_files" if self.selected.is_empty() => Err("{selected_files} needs a selection".into()),
            "selected_files" => Ok(self.selected.iter().map(|p| p.clone().into_os_string()).collect()),
            _ => Err(format!("unknown placeholder {{{name}}}")),
        }
    }

    /// An argv template: every element is one or more arguments. An element with a
    /// multi-valued placeholder repeats once per value (`--file={selected_files}` gives
    /// `--file=a`, `--file=b`).
    pub fn expand_argv(&self, template: &[String]) -> Result<Vec<OsString>, String> {
        if template.is_empty() {
            return Err("argv is empty".into());
        }
        let mut out = Vec::new();
        for element in template {
            let parts = parse(element)?;
            // The values of each slot; the element repeats for the longest list.
            let mut slots = Vec::new();
            for p in &parts {
                if let Part::Slot(name) = p {
                    slots.push(self.values(name)?);
                }
            }
            let repeat = slots.iter().map(Vec::len).max().unwrap_or(1).max(1);
            for i in 0..repeat {
                let mut arg = Vec::new();
                let mut slot = 0;
                for p in &parts {
                    match p {
                        Part::Text(t) => arg.extend_from_slice(t.as_bytes()),
                        Part::Slot(_) => {
                            let values = &slots[slot];
                            arg.extend_from_slice(values[i.min(values.len() - 1)].as_bytes());
                            slot += 1;
                        }
                    }
                }
                out.push(OsString::from_vec(arg));
            }
        }
        Ok(out)
    }

    /// A `shell = true` command line: each value single-quoted, `{selected_files}` as several
    /// quoted words.
    pub fn expand_shell(&self, template: &str) -> Result<OsString, String> {
        let mut out = Vec::new();
        for p in parse(template)? {
            match p {
                Part::Text(t) => out.extend_from_slice(t.as_bytes()),
                Part::Slot(name) => {
                    let quoted: Vec<Vec<u8>> = self.values(name)?.iter().map(|v| shell_quote(v)).collect();
                    out.extend_from_slice(&quoted.join(&b' '));
                }
            }
        }
        Ok(OsString::from_vec(out))
    }
}

/// `'...'` with every `'` written as `'\''`: safe for any bytes in POSIX `sh`.
pub fn shell_quote(value: &OsStr) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in value.as_bytes() {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// `None` when killed by a signal.
    pub code: Option<i32>,
    /// The last non-empty line of stderr (or stdout), for the toast.
    pub last_line: Option<String>,
}

/// Output of a running command (SPEC §2.6, M9 Command Runner).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEvent {
    /// A complete line, ANSI escapes removed.
    Line {
        text: String,
        stderr: bool,
    },
    /// A partial line that has sat unfinished for a while: often a prompt (`Password:`,
    /// `Continue? [y/N]`) the command waits on. Stdin is closed, so it can't be answered here.
    Prompt {
        text: String,
        stderr: bool,
    },
    Exited(Finished),
}

/// A started command, to stop it.
#[derive(Debug, Clone)]
pub struct Running {
    pid: i32,
    /// For a run driven elsewhere (Compose in `dusk_docker`): cancelling it stops the run.
    cancel: Option<dusk_vfs::CancellationToken>,
}

impl Running {
    /// A run that stops when `cancel` is cancelled (no process of its own here).
    pub fn cancellable(cancel: dusk_vfs::CancellationToken) -> Self {
        Running { pid: 0, cancel: Some(cancel) }
    }

    /// Asks the command (and anything it started) to stop, and kills it 3 s later if it
    /// hasn't.
    pub fn stop(&self) {
        if let Some(c) = &self.cancel {
            c.cancel();
            return;
        }
        let pid = self.pid;
        // Never 0 or negative: killpg(0) would signal Dusk Commander's own group.
        if pid <= 0 {
            return;
        }
        // The whole group, even once the leader has exited: helpers a command started
        // (dev servers, watchers) outlive it. A group id can't be reused while any member
        // lives, and a group that has gone makes this a no-op (ESRCH).
        // SAFETY: plain signal syscall on a positive process group id.
        unsafe { libc::killpg(pid, libc::SIGTERM) };
        IoRuntime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            // SAFETY: as above.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        });
    }
}

/// How long a partial line waits before it is reported as a possible prompt.
const PROMPT_AFTER: std::time::Duration = std::time::Duration::from_millis(700);
const MAX_LINE_BYTES: usize = 64 * 1024;
const EVENT_CHANNEL_CAP: usize = 2048;

/// Starts `argv` in `cwd` with stdin closed, in its own process group, streaming its output.
/// The channel ends with [`RunEvent::Exited`]. Must run on `IoRuntime`.
pub async fn start(
    argv: Vec<OsString>,
    cwd: PathBuf,
) -> Result<(Running, tokio::sync::mpsc::Receiver<RunEvent>), String> {
    let (program, args) = argv.split_first().ok_or("nothing to run")?;
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(false)
        .spawn()
        .map_err(|e| format!("couldn't start {}: {e}", program.to_string_lossy()))?;
    let pid = child.id().ok_or("the command ended at once")? as i32;
    let (tx, rx) = tokio::sync::mpsc::channel(EVENT_CHANNEL_CAP);
    let last = std::sync::Arc::new(std::sync::Mutex::new((None::<String>, None::<String>)));
    let reader = |mut r: Box<dyn tokio::io::AsyncRead + Send + Unpin>, stderr: bool| {
        let (tx, last) = (tx.clone(), last.clone());
        async move {
            let mut pending: Vec<u8> = Vec::new();
            let mut prompted = false;
            let mut buf = [0u8; 8192];
            loop {
                let n = match tokio::time::timeout(PROMPT_AFTER, r.read(&mut buf)).await {
                    Ok(Ok(0)) | Ok(Err(_)) => break,
                    Ok(Ok(n)) => n,
                    Err(_) => {
                        // Quiet with a partial line: maybe a prompt.
                        if !pending.is_empty() && !prompted {
                            prompted = true;
                            let text = crate::ansi::strip_ansi(&String::from_utf8_lossy(&pending));
                            let _ = tx.try_send(RunEvent::Prompt { text, stderr });
                        }
                        continue;
                    }
                };
                prompted = false;
                pending.extend_from_slice(&buf[..n]);
                while let Some(nl) = pending.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=nl).collect();
                    let slice = &line[..line.len() - 1];
                    let capped = &slice[..slice.len().min(MAX_LINE_BYTES)];
                    let text = crate::ansi::strip_ansi(&String::from_utf8_lossy(capped));
                    if !text.trim().is_empty()
                        && let Ok(mut l) = last.lock()
                    {
                        let slot = if stderr { &mut l.1 } else { &mut l.0 };
                        *slot = Some(text.trim().to_string());
                    }
                    if tx.send(RunEvent::Line { text, stderr }).await.is_err() {
                        return;
                    }
                }
                // A line with no end in sight: show it in pieces rather than hold it forever.
                if pending.len() > MAX_LINE_BYTES {
                    let text = crate::ansi::strip_ansi(&String::from_utf8_lossy(&pending[..MAX_LINE_BYTES]));
                    pending.clear();
                    if tx.send(RunEvent::Line { text, stderr }).await.is_err() {
                        return;
                    }
                }
            }
            if !pending.is_empty() {
                let text =
                    crate::ansi::strip_ansi(&String::from_utf8_lossy(&pending[..pending.len().min(MAX_LINE_BYTES)]));
                let _ = tx.send(RunEvent::Line { text, stderr }).await;
            }
        }
    };
    let out = tokio::spawn(reader(Box::new(child.stdout.take().expect("piped")), false));
    let err = tokio::spawn(reader(Box::new(child.stderr.take().expect("piped")), true));
    tokio::spawn(async move {
        let status = child.wait().await;
        // Something the command started may keep the pipes open; don't wait on it forever.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let _ = out.await;
            let _ = err.await;
        })
        .await;
        let (stdout, stderr) = last.lock().map(|l| l.clone()).unwrap_or_default();
        let code = status.ok().and_then(|s| s.code());
        let _ = tx.send(RunEvent::Exited(Finished { code, last_line: stderr.or(stdout) })).await;
    });
    Ok((Running { pid, cancel: None }, rx))
}

/// Runs `argv` in `cwd` to the end and reports how it ended (the last line of stderr, or of
/// stdout). The returned future resolves when the process exits.
pub async fn run(argv: Vec<OsString>, cwd: PathBuf) -> Result<Finished, String> {
    let job = IoRuntime::spawn(async move {
        let (_, mut rx) = start(argv, cwd).await?;
        while let Some(event) = rx.recv().await {
            if let RunEvent::Exited(f) = event {
                return Ok(f);
            }
        }
        Err("the command's output ended without an exit status".to_string())
    });
    job.await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> Placeholders {
        Placeholders {
            dir: Some("/w/app".into()),
            target_dir: Some("/w/out dir".into()),
            selected: vec!["/w/app/a.rs".into(), "/w/app/it's; rm -rf ~".into()],
            file: Some("/w/app/a.rs".into()),
        }
    }

    fn strings(v: Vec<OsString>) -> Vec<String> {
        v.into_iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn argv_placeholders_become_whole_arguments() {
        let argv = ["cp".to_string(), "{selected_files}".into(), "{target_dir}".into()];
        assert_eq!(
            strings(p().expand_argv(&argv).unwrap()),
            ["cp", "/w/app/a.rs", "/w/app/it's; rm -rf ~", "/w/out dir"]
        );
        let argv = ["tool".to_string(), "--file={selected_files}".into(), "{name}.bak".into()];
        assert_eq!(
            strings(p().expand_argv(&argv).unwrap()),
            ["tool", "--file=/w/app/a.rs", "--file=/w/app/it's; rm -rf ~", "a.rs.bak"]
        );
    }

    #[test]
    fn shell_values_are_quoted() {
        let line = p().expand_shell("wc -l {selected_files} | sort > {target_dir}/n").unwrap();
        assert_eq!(line.to_string_lossy(), "wc -l '/w/app/a.rs' '/w/app/it'\\''s; rm -rf ~' | sort > '/w/out dir'/n");
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(
            p().expand_argv(&["echo".into(), "{selcted_files}".into()]).unwrap_err().contains("unknown placeholder")
        );
        let empty = Placeholders::default();
        assert!(empty.expand_argv(&["echo".into(), "{file}".into()]).is_err());
        // Braces that aren't placeholders pass through.
        assert_eq!(strings(p().expand_argv(&["awk".into(), "{ print $1 }".into()]).unwrap()), ["awk", "{ print $1 }"]);
    }
}
