//! Docker on a server over SSH when the server has no usable `docker` command.
//!
//! `bollard` connects to `ssh://` engines by running `docker system dial-stdio` on the
//! server. A non-interactive SSH session has a minimal `PATH` (on macOS `/usr/bin:/bin:…`), so
//! that fails where `docker` lives in `/usr/local/bin` or `~/.orbstack/bin` (OrbStack and Docker
//! Desktop on a Mac server). The fallback here forwards the server's Docker socket to a private
//! socket on this Mac through the system `ssh` (`ssh -L local.sock:remote.sock`, multiplexed
//! like SFTP), and `bollard` talks to that. Host keys are checked strictly, as everywhere.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use openssh::{ForwardType, KnownHosts, Session, SessionBuilder};

/// A forwarded socket. Dropping it closes the SSH connection and removes the local socket.
pub struct Tunnel {
    _session: Session,
    local: PathBuf,
}

impl Tunnel {
    /// The socket on this Mac that leads to the server's engine.
    pub fn local(&self) -> &std::path::Path {
        &self.local
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.local);
    }
}

/// Where engines put their socket, most common first. `home`, `uid` and `runtime`
/// (`XDG_RUNTIME_DIR`) are the server's, when known.
pub fn candidates(home: Option<&str>, uid: Option<&str>, runtime: Option<&str>) -> Vec<String> {
    let mut out = vec!["/var/run/docker.sock".to_string()];
    let runtime = runtime.map(str::to_string).or_else(|| uid.map(|u| format!("/run/user/{u}")));
    if let Some(r) = &runtime {
        out.push(format!("{r}/docker.sock"));
    }
    if let Some(h) = home {
        for rel in
            [".orbstack/run/docker.sock", ".docker/run/docker.sock", ".colima/default/docker.sock", ".rd/docker.sock"]
        {
            out.push(format!("{h}/{rel}"));
        }
    }
    if let Some(r) = &runtime {
        out.push(format!("{r}/podman/podman.sock"));
    }
    out.push("/run/podman/podman.sock".to_string());
    out
}

/// Connects to `host` (`ssh://[user@]host[:port]`), finds its engine's socket and forwards it.
pub async fn open(host: &str) -> Result<Tunnel, String> {
    let mut builder = SessionBuilder::default();
    builder.known_hosts_check(KnownHosts::Strict);
    let session = builder.connect(host).await.map_err(|e| e.to_string())?;

    let value = async |program: &str, arg: &str| -> Option<String> {
        let out = session.command(program).arg(arg).output().await.ok()?;
        let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    };
    let home = value("printenv", "HOME").await;
    let runtime = value("printenv", "XDG_RUNTIME_DIR").await;
    let uid = value("id", "-u").await;

    let mut remote = None;
    for path in candidates(home.as_deref(), uid.as_deref(), runtime.as_deref()) {
        let found = session.command("test").arg("-S").arg(&path).status().await.is_ok_and(|s| s.success());
        if found {
            remote = Some(path);
            break;
        }
    }
    let remote = remote
        .ok_or_else(|| "Is Docker installed and running there? No Docker socket found on the server.".to_string())?;

    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let local = std::env::temp_dir().join(format!(
        "duskc-docker-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&local);
    session
        .request_port_forward(ForwardType::Local, local.clone(), PathBuf::from(&remote))
        .await
        .map_err(|e| format!("Can't forward {remote}: {e}"))?;
    Ok(Tunnel { _session: session, local })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_for_linux_rootless_and_mac_engines() {
        let c = candidates(Some("/Users/miro"), Some("501"), None);
        assert_eq!(c[0], "/var/run/docker.sock");
        assert!(c.contains(&"/run/user/501/docker.sock".to_string()));
        assert!(c.contains(&"/Users/miro/.orbstack/run/docker.sock".to_string()));
        assert!(c.contains(&"/Users/miro/.docker/run/docker.sock".to_string()));
        assert!(c.contains(&"/run/user/501/podman/podman.sock".to_string()));
        let c = candidates(None, None, Some("/run/user/1000"));
        assert!(c.contains(&"/run/user/1000/docker.sock".to_string()));
    }
}
