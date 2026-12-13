//! One SSH connection: the system `ssh` binary started as `ssh -s <host> sftp` with argv (no
//! shell), and the SFTP protocol spoken over its stdin/stdout. Host-key checking, agents,
//! `ProxyJump` and everything else in `~/.ssh/config` stay OpenSSH's job: Dusk Commander passes no
//! option that changes them (SPEC §2.3). Prompts (passwords, unknown host keys) go to
//! `SSH_ASKPASS`, which the app points at itself.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use openssh_sftp_client::{Sftp, SftpOptions};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::VfsError;

/// How Dusk Commander starts `ssh`.
#[derive(Debug, Clone)]
pub struct SshOptions {
    /// The `ssh` binary (default `/usr/bin/ssh`).
    pub program: PathBuf,
    /// An `ssh -F` config file instead of `~/.ssh/config` (tests only).
    pub config_file: Option<PathBuf>,
    /// Extra environment for `ssh`, e.g. the `SSH_ASKPASS` helper.
    pub env: Vec<(OsString, OsString)>,
    /// The app is still starting its askpass bridge: connections wait (briefly) for `env`.
    pub askpass_pending: bool,
}

impl Default for SshOptions {
    fn default() -> Self {
        Self { program: PathBuf::from("/usr/bin/ssh"), config_file: None, env: Vec::new(), askpass_pending: false }
    }
}

/// The argv for `ssh` (without the program). `host` is `[user@]alias[:port]`.
pub fn ssh_args(opts: &SshOptions, host: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if let Some(cfg) = &opts.config_file {
        args.push("-F".into());
        args.push(cfg.into());
    }
    let (dest, port) = split_port(host);
    if let Some(port) = port {
        args.push("-p".into());
        args.push(port.into());
    }
    // `--` ends the options, so the host can never be read as one.
    for a in ["-s", "--", dest.as_ref(), "sftp"] {
        args.push(a.into());
    }
    args
}

/// `host:2222` → (`host`, Some("2222")); `[::1]:2222` → (`::1`, Some("2222"));
/// `user@[::1]:2222` → (`user@::1`, Some("2222")); bare IPv6 literals and plain aliases pass through.
fn split_port(host: &str) -> (Cow<'_, str>, Option<&str>) {
    let addr = host.rsplit_once('@').map_or(host, |(_, h)| h);
    if addr.starts_with('[') {
        if let Some((before, after)) = host.rsplit_once("]:")
            && !after.is_empty()
            && after.bytes().all(|b| b.is_ascii_digit())
            && !before.ends_with('[')
        {
            if let Some(open) = before.rfind('[') {
                let mut unbracketed = String::with_capacity(before.len() - 1);
                unbracketed.push_str(&before[..open]);
                unbracketed.push_str(&before[open + 1..]);
                return (Cow::Owned(unbracketed), Some(after));
            }
            return (Cow::Borrowed(before), Some(after));
        }
        return (Cow::Borrowed(host), None);
    }
    if addr.matches(':').count() > 1 {
        return (Cow::Borrowed(host), None);
    }
    match host.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (Cow::Borrowed(h), Some(p))
        }
        _ => (Cow::Borrowed(host), None),
    }
}

pub(crate) struct Conn {
    pub sftp: Sftp,
    child: Mutex<Child>,
}

impl Conn {
    /// Starts `ssh` and the SFTP session. Waits as long as `ssh` does (it may be asking for a
    /// password through askpass), until it fails or `cancel` fires.
    pub async fn open(opts: &SshOptions, host: &str, cancel: &CancellationToken) -> Result<Self, VfsError> {
        let mut cmd = Command::new(&opts.program);
        cmd.args(ssh_args(opts, host))
            .envs(opts.env.iter().map(|(k, v)| (k, v)))
            // Lets the askpass dialog name the host.
            .env("DUSKC_ASKPASS_HOST", host)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A new session without a controlling terminal: `ssh` can't prompt on the terminal
        // Dusk Commander was started from, so every prompt goes through askpass.
        // SAFETY: `setsid` is async-signal-safe and touches no memory of this process.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| VfsError::Connection(format!("can't start ssh: {e}")))?;
        let (stdin, stdout, mut stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err(VfsError::Connection("can't talk to ssh".into()));
        };
        // ssh's own messages ("Permission denied", "Host key verification failed"), kept to
        // explain a failure. Not logged: they may name hosts and users.
        let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        if let Some(mut err) = stderr.take() {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().unwrap();
                    t.extend_from_slice(&buf[..n]);
                    let excess = t.len().saturating_sub(2048);
                    t.drain(..excess);
                }
            });
        }
        let started = Sftp::new(stdin, stdout, SftpOptions::new());
        let sftp = tokio::select! {
            r = started => r,
            _ = cancel.cancelled() => return Err(VfsError::Cancelled),
        };
        match sftp {
            Ok(sftp) => Ok(Self { sftp, child: Mutex::new(child) }),
            Err(_) => {
                // ssh has exited (or is about to); its last line says why.
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let text = String::from_utf8_lossy(&tail.lock().unwrap()).into_owned();
                let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                let why = if line.is_empty() { "ssh closed the connection".to_string() } else { line.to_string() };
                Err(VfsError::Connection(why))
            }
        }
    }

    /// Whether `ssh` is still running.
    pub fn alive(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    /// Ends the connection now.
    pub fn kill(&self) {
        let _ = self.child.lock().unwrap().start_kill();
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_keeps_the_host_one_argument_after_double_dash() {
        let opts = SshOptions::default();
        let args: Vec<String> = ssh_args(&opts, "me@prod:2222").iter().map(|a| a.to_string_lossy().into()).collect();
        assert_eq!(args, ["-p", "2222", "-s", "--", "me@prod", "sftp"]);
        let args: Vec<String> = ssh_args(&opts, "prod").iter().map(|a| a.to_string_lossy().into()).collect();
        assert_eq!(args, ["-s", "--", "prod", "sftp"]);
        let args: Vec<String> = ssh_args(&opts, "::1").iter().map(|a| a.to_string_lossy().into()).collect();
        assert_eq!(args, ["-s", "--", "::1", "sftp"]);
        let args: Vec<String> = ssh_args(&opts, "me@[::1]:2222").iter().map(|a| a.to_string_lossy().into()).collect();
        assert_eq!(args, ["-p", "2222", "-s", "--", "me@::1", "sftp"]);
        // Nothing that would change host-key checking or batch mode is ever passed.
        assert!(!args.iter().any(|a| a.contains("StrictHostKeyChecking") || a.contains("BatchMode")));
    }
}
