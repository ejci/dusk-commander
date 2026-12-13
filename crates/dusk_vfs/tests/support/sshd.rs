//! A throwaway OpenSSH server for SFTP tests: macOS's own `/usr/sbin/sshd` on 127.0.0.1,
//! run as the current user with keys and configs in a temp folder. The client side uses an
//! `ssh -F` config with strict host-key checking against a known_hosts file written here,
//! so the tests never touch `~/.ssh`.
//!
//! `DUSKC_SFTP_TEST_HOST` (`user@host` or an alias from `~/.ssh/config`) points the suites at a
//! different server instead, e.g. an OpenSSH container. `DUSKC_SFTP_TEST_SSH_CONFIG` names an
//! extra ssh config read before `~/.ssh/config` (an alias with its port, key and known_hosts),
//! so a container needs no change to `~/.ssh`.

#![allow(dead_code)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dusk_vfs::SshOptions;

pub struct Sshd {
    pub dir: tempfile::TempDir,
    pub port: u16,
    child: Option<Child>,
    /// The alias in `ssh_config` that reaches this server with a trusted host key.
    pub host: String,
    pub options: SshOptions,
    /// A real server (`DUSKC_SFTP_TEST_HOST`): fixtures go through `ssh` into `remote_base`,
    /// a folder made for this run and removed afterwards.
    remote: Option<String>,
    remote_base: Option<PathBuf>,
    /// The ssh config remote-mode fixtures and Dusk Commander both use.
    remote_config: Option<PathBuf>,
}

/// Runs a fixed command on `host`; `args` are single-quoted. Returns stdout.
fn remote_sh(host: &str, config: &Path, script: &str, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    use std::io::Write;
    let quoted: Vec<String> = args.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
    let mut child = Command::new("/usr/bin/ssh")
        .arg("-F")
        .arg(config)
        .args(["-o", "BatchMode=yes", "--", host])
        .arg(format!("set -e; set -- {}; {script}", quoted.join(" ")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ssh");
    let mut input = child.stdin.take().unwrap();
    if let Some(data) = stdin {
        input.write_all(data).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "ssh {host} {script}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn run(cmd: &mut Command) {
    let out = cmd.output().expect("run");
    assert!(out.status.success(), "{cmd:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn keygen(path: &Path) {
    run(Command::new("/usr/bin/ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(path));
}

impl Sshd {
    /// The login (home) folder on the server, symlinks resolved.
    pub fn home(&self) -> String {
        match &self.remote {
            Some(host) => {
                let out = remote_sh(host, self.remote_config.as_deref().unwrap(), "cd && pwd -P", &[], None);
                String::from_utf8(out).unwrap().trim().to_string()
            }
            None => {
                let home = std::env::var("HOME").unwrap();
                Path::new(&home).canonicalize().unwrap().to_string_lossy().into_owned()
            }
        }
    }

    /// Starts a server, or returns `None` when `sshd` can't run here.
    pub fn start() -> Option<Self> {
        if let Ok(host) = std::env::var("DUSKC_SFTP_TEST_HOST") {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().canonicalize().unwrap();
            let home = std::env::var("HOME").unwrap();
            let extra =
                std::env::var("DUSKC_SFTP_TEST_SSH_CONFIG").map(|p| format!("Include {p}\n")).unwrap_or_default();
            // Everything comes from the extra config and the user's own; first resolve where
            // the host really is, for an alias that reaches it with no known host keys.
            let base_config = format!("{extra}Include {home}/.ssh/config\n");
            std::fs::write(d.join("resolve_config"), &base_config).unwrap();
            let resolved = Command::new("/usr/bin/ssh")
                .arg("-F")
                .arg(d.join("resolve_config"))
                .args(["-G", "--", &host])
                .output()
                .unwrap();
            let resolved = String::from_utf8_lossy(&resolved.stdout).into_owned();
            let field = |k: &str| {
                resolved.lines().find_map(|l| l.strip_prefix(&format!("{k} ")).map(str::to_string)).unwrap_or_default()
            };
            std::fs::write(d.join("empty_known_hosts"), "").unwrap();
            let config = format!(
                "Host duskc-test-unknown-key\n  HostName {}\n  Port {}\n  User {}\n  UserKnownHostsFile {d}/empty_known_hosts\n  \
                 StrictHostKeyChecking yes\n  BatchMode yes\n  ControlMaster no\n  ControlPath none\n\n\
                 Match all\n  {}",
                field("hostname"),
                field("port"),
                field("user"),
                base_config.replace('\n', "\n  ").trim_end(),
                d = d.display()
            );
            std::fs::write(d.join("ssh_config"), config + "\n").unwrap();
            let cfg = d.join("ssh_config");
            let base = remote_sh(&host, &cfg, "d=$(mktemp -d /tmp/duskc-test.XXXXXX); cd \"$d\"; pwd -P", &[], None);
            let base = PathBuf::from(String::from_utf8(base).unwrap().trim());
            assert!(base.to_string_lossy().contains("/tmp/duskc-test."), "{base:?}");
            let options = SshOptions { config_file: Some(d.join("ssh_config")), ..SshOptions::default() };
            return Some(Self {
                dir,
                port: 0,
                child: None,
                host: host.clone(),
                options,
                remote: Some(host),
                remote_base: Some(base),
                remote_config: Some(cfg),
            });
        }
        if !Path::new("/usr/sbin/sshd").exists() {
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().canonicalize().unwrap();
        keygen(&d.join("host_key"));
        keygen(&d.join("client_key"));
        std::fs::copy(d.join("client_key.pub"), d.join("authorized_keys")).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let user = std::env::var("USER").unwrap();
        let sshd_config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host_key\nPidFile {d}/sshd.pid\n\
             AuthorizedKeysFile {d}/authorized_keys\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\n\
             AllowUsers {user}\nSubsystem sftp /usr/libexec/sftp-server\n",
            d = d.display()
        );
        std::fs::write(d.join("sshd_config"), sshd_config).unwrap();
        let host_pub = std::fs::read_to_string(d.join("host_key.pub")).unwrap();
        std::fs::write(d.join("known_hosts"), format!("[127.0.0.1]:{port} {host_pub}")).unwrap();
        std::fs::write(d.join("empty_known_hosts"), "").unwrap();
        let common = format!(
            "  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {d}/client_key\n  IdentitiesOnly yes\n\
             \x20 BatchMode yes\n  ControlMaster no\n  ControlPath none\n  LogLevel ERROR\n",
            d = d.display()
        );
        let ssh_config = format!(
            "Host duskc-test\n{common}  UserKnownHostsFile {d}/known_hosts\n  StrictHostKeyChecking yes\n\n\
             Host duskc-test-unknown-key\n{common}  UserKnownHostsFile {d}/empty_known_hosts\n  StrictHostKeyChecking yes\n",
            d = d.display()
        );
        std::fs::write(d.join("ssh_config"), ssh_config).unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(d.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let options = SshOptions { config_file: Some(d.join("ssh_config")), ..SshOptions::default() };
        Some(Self {
            dir,
            port,
            child: Some(child),
            host: "duskc-test".into(),
            options,
            remote: None,
            remote_base: None,
            remote_config: None,
        })
    }

    /// A fresh folder for one test, as seen by the server (the same machine).
    pub fn root(&self, name: &str) -> PathBuf {
        if let (Some(host), Some(base)) = (&self.remote, &self.remote_base) {
            let root = base.join(name);
            remote_sh(
                host,
                self.remote_config.as_deref().unwrap(),
                "mkdir -p -- \"$1\"",
                &[root.to_str().unwrap()],
                None,
            );
            return root;
        }
        let root = self.dir.path().canonicalize().unwrap().join("roots").join(name);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// Writes a file on the server (a path under `root`).
    pub fn write(&self, path: &Path, data: &[u8]) {
        match &self.remote {
            Some(host) => {
                remote_sh(
                    host,
                    self.remote_config.as_deref().unwrap(),
                    "cat > \"$1\"",
                    &[path.to_str().unwrap()],
                    Some(data),
                );
            }
            None => std::fs::write(path, data).unwrap(),
        }
    }

    /// Reads a file on the server.
    pub fn read(&self, path: &Path) -> Vec<u8> {
        match &self.remote {
            Some(host) => remote_sh(
                host,
                self.remote_config.as_deref().unwrap(),
                "cat -- \"$1\"",
                &[path.to_str().unwrap()],
                None,
            ),
            None => std::fs::read(path).unwrap(),
        }
    }

    /// Makes a sparse file of `len` bytes on the server.
    pub fn sparse(&self, path: &Path, len: u64) {
        match &self.remote {
            Some(host) => {
                remote_sh(
                    host,
                    self.remote_config.as_deref().unwrap(),
                    "truncate -s \"$2\" \"$1\" 2>/dev/null || mkfile -n \"$2\"b \"$1\"",
                    &[path.to_str().unwrap(), &len.to_string()],
                    None,
                );
            }
            None => std::fs::File::create(path).unwrap().set_len(len).unwrap(),
        }
    }

    /// Kills the server side of every open connection; the listener stays up, so the next
    /// connection works again.
    /// With a real server, kills this process's `ssh` clients instead: the same drop, seen
    /// from the other end.
    pub fn drop_connections(&self) {
        if let Some(child) = &self.child {
            kill_sessions(child.id());
        } else if self.remote.is_some() {
            kill_clients();
        }
    }

    /// `drop_connections` as a function that can be called from anywhere (e.g. inside a
    /// stream wrapper in the middle of a transfer).
    pub fn dropper(&self) -> impl Fn() + Send + Sync + 'static {
        let pid = self.child.as_ref().map(|c| c.id());
        let remote = self.remote.is_some();
        move || {
            if let Some(pid) = pid {
                kill_sessions(pid);
            } else if remote {
                kill_clients();
            }
        }
    }

    pub fn ssh_config(&self) -> PathBuf {
        self.dir.path().join("ssh_config")
    }
}

/// The `ssh` processes this test process started.
fn kill_clients() {
    let me = std::process::id().to_string();
    let _ = Command::new("/usr/bin/pkill").args(["-KILL", "-x", "-P", &me, "ssh"]).status();
}

/// Each connection is a privileged session process with an unprivileged child that holds the
/// socket: kill the whole tree under the listener `pid`.
fn kill_sessions(pid: u32) {
    {
        let mut todo = vec![pid.to_string()];
        let mut all = Vec::new();
        while let Some(pid) = todo.pop() {
            let out = Command::new("/usr/bin/pgrep").args(["-P", &pid]).output().unwrap();
            for kid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
                todo.push(kid.to_string());
                all.push(kid.to_string());
            }
        }
        if !all.is_empty() {
            let _ = Command::new("/bin/kill").arg("-KILL").args(&all).status();
        }
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        if let (Some(host), Some(base)) = (&self.remote, &self.remote_base) {
            // Only the folder this run made.
            let base = base.to_str().unwrap();
            if base.starts_with("/private/tmp/duskc-test.") || base.starts_with("/tmp/duskc-test.") {
                remote_sh(host, self.remote_config.as_deref().unwrap(), "rm -rf -- \"$1\"", &[base], None);
            }
            return;
        }
        self.drop_connections();
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
