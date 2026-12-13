//! Where Docker engines are (SPEC §2.5): Docker CLI contexts, the usual local sockets of
//! OrbStack, Docker Desktop, Colima, Rancher Desktop and Podman, and `ssh://` endpoints.
//!
//! **SSH transport decision (M12):** `bollard`'s `ssh` feature drives the system `ssh` binary
//! through the `openssh` crate (a ControlMaster per host), so Docker over SSH uses the same
//! `~/.ssh/config`, agent and known_hosts as SFTP. Its default host-key policy trusts unseen
//! hosts (`KnownHosts::Add`); Dusk Commander always passes `KnownHosts::Strict`, so an unknown or changed
//! host key fails the connection exactly as it does for SFTP (AGENTS.md safety rule).
//! When `docker system dial-stdio` can't run on the server, `crate::tunnel` forwards the
//! server's socket through the same `ssh` instead.

use std::path::{Path, PathBuf};

/// One engine Dusk Commander can talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// The name shown and used in `docker-ps://<name>`: the Docker context's name, or a
    /// short engine name for sockets without a context (`orbstack`, `colima`, …).
    pub name: String,
    /// `unix:///path/docker.sock` or `ssh://[user@]host[:port]`.
    pub host: String,
    pub description: String,
}

impl Endpoint {
    pub fn socket(&self) -> Option<&Path> {
        self.host.strip_prefix("unix://").map(Path::new)
    }

    pub fn is_ssh(&self) -> bool {
        self.host.starts_with("ssh://")
    }

    /// A local socket that exists (an engine that isn't running usually has none).
    pub fn available(&self) -> bool {
        self.socket().is_none_or(|p| p.exists())
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn docker_config_dir() -> PathBuf {
    std::env::var_os("DOCKER_CONFIG").map(PathBuf::from).unwrap_or_else(|| home().join(".docker"))
}

/// The Docker CLI's current context: `DOCKER_CONTEXT`, else `currentContext` in its config.
pub fn current_context() -> Option<String> {
    if let Some(c) = std::env::var("DOCKER_CONTEXT").ok().filter(|c| !c.is_empty()) {
        return Some(c);
    }
    let text = std::fs::read_to_string(docker_config_dir().join("config.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("currentContext")?.as_str().filter(|c| !c.is_empty()).map(str::to_string)
}

/// Every context in `~/.docker/contexts/meta/*/meta.json` with a Docker endpoint.
fn contexts(config: &Path) -> Vec<Endpoint> {
    let Ok(dirs) = std::fs::read_dir(config.join("contexts/meta")) else { return Vec::new() };
    let mut out: Vec<Endpoint> = dirs
        .flatten()
        .filter_map(|d| {
            let text = std::fs::read_to_string(d.path().join("meta.json")).ok()?;
            let json: serde_json::Value = serde_json::from_str(&text).ok()?;
            let name = json.get("Name")?.as_str()?.to_string();
            let host = json.pointer("/Endpoints/docker/Host")?.as_str()?.to_string();
            let description =
                json.pointer("/Metadata/Description").and_then(|d| d.as_str()).unwrap_or(&name).to_string();
            Some(Endpoint { name, host, description })
        })
        .filter(|e| e.host.starts_with("unix://") || e.host.starts_with("ssh://"))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Known engine sockets, for engines without a Docker context.
fn sockets(home: &Path, var_run: &Path) -> Vec<Endpoint> {
    let mut out = Vec::new();
    let mut add = |name: &str, description: &str, path: PathBuf| {
        out.push(Endpoint {
            name: name.into(),
            host: format!("unix://{}", path.display()),
            description: description.into(),
        });
    };
    add("orbstack", "OrbStack", home.join(".orbstack/run/docker.sock"));
    add("desktop-linux", "Docker Desktop", home.join(".docker/run/docker.sock"));
    add("rancher-desktop", "Rancher Desktop", home.join(".rd/docker.sock"));
    if let Ok(profiles) = std::fs::read_dir(home.join(".colima")) {
        for p in profiles.flatten() {
            let sock = p.path().join("docker.sock");
            if sock.exists() {
                let profile = p.file_name().to_string_lossy().into_owned();
                let name = if profile == "default" { "colima".to_string() } else { format!("colima-{profile}") };
                add(&name, &format!("Colima ({profile})"), sock);
            }
        }
    }
    if let Ok(machines) = std::fs::read_dir(home.join(".local/share/containers/podman/machine")) {
        for m in machines.flatten() {
            let sock = m.path().join("podman.sock");
            if sock.exists() {
                add("podman", "Podman machine", sock);
            }
        }
    }
    add("default", "Docker (/var/run/docker.sock)", var_run.join("docker.sock"));
    out
}

/// All engines: contexts first (they're what the Docker CLI uses), then sockets no context
/// points at. Sockets that don't exist are left out; `ssh://` contexts are kept.
pub fn discover() -> Vec<Endpoint> {
    // UI tests run hermetically: only the contexts in their own DOCKER_CONFIG, never an
    // engine socket on this Mac.
    let mut out = if std::env::var_os("DUSKC_DOCKER_DISCOVERY").is_some_and(|v| v == "config") {
        let mut out = contexts(&docker_config_dir());
        out.retain(Endpoint::available);
        out
    } else {
        discover_in(&docker_config_dir(), &home(), Path::new("/var/run"))
    };
    with_servers(&mut out);
    out
}

/// Engines on servers opened over SFTP this session (`for_ssh_host`), after the rest.
static SERVERS: std::sync::Mutex<Vec<Endpoint>> = std::sync::Mutex::new(Vec::new());

fn with_servers(out: &mut Vec<Endpoint>) {
    for e in SERVERS.lock().unwrap().iter() {
        if !out.iter().any(|o| o.name == e.name || o.host == e.host) {
            out.push(e.clone());
        }
    }
}

/// The Docker engine on the server an `sftp://<host>` location is on (`host` as in the
/// location: an `~/.ssh/config` alias or `user@host[:port]`): a Docker context that already
/// points there, else an `ssh://<host>` engine named after the host. It goes through the same
/// `ssh`, configuration and host keys as SFTP, and stays in `discover()` for the session.
pub fn for_ssh_host(host: &str) -> Endpoint {
    let all = discover();
    server_endpoint(host, &all)
}

fn server_endpoint(host: &str, all: &[Endpoint]) -> Endpoint {
    let target = format!("ssh://{host}");
    if let Some(e) = all.iter().find(|e| e.host == target) {
        return e.clone();
    }
    // A context (or socket) already uses the host's name for something else.
    let name = if all.iter().any(|e| e.name == host) { format!("ssh-{host}") } else { host.to_string() };
    let endpoint = Endpoint { name, host: target, description: format!("Docker on {host} over SSH") };
    let mut servers = SERVERS.lock().unwrap();
    if !servers.contains(&endpoint) {
        servers.push(endpoint.clone());
    }
    endpoint
}

fn discover_in(config: &Path, home: &Path, var_run: &Path) -> Vec<Endpoint> {
    let canonical = |e: &Endpoint| e.socket().and_then(|p| p.canonicalize().ok());
    let mut out = contexts(config);
    for s in sockets(home, var_run) {
        let taken = out.iter().any(|e| e.name == s.name || (canonical(e).is_some() && canonical(e) == canonical(&s)));
        if !taken {
            out.push(s);
        }
    }
    out.retain(Endpoint::available);
    out
}

/// The engine to use when none is chosen: the CLI's current context if present, else the
/// first one found.
pub fn preferred(all: &[Endpoint]) -> Option<&Endpoint> {
    current_context().and_then(|c| all.iter().find(|e| e.name == c)).or_else(|| all.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_and_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("docker");
        let home = dir.path().join("home");
        let sock = home.join(".orbstack/run/docker.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        for (id, json) in [
            (
                "a",
                format!(
                    r#"{{"Name":"orb","Metadata":{{"Description":"OrbStack"}},"Endpoints":{{"docker":{{"Host":"unix://{}"}}}}}}"#,
                    sock.display()
                ),
            ),
            ("b", r#"{"Name":"prod","Endpoints":{"docker":{"Host":"ssh://deploy@prod"}}}"#.to_string()),
            ("c", r#"{"Name":"gone","Endpoints":{"docker":{"Host":"unix:///nope/docker.sock"}}}"#.to_string()),
            ("d", r#"{"Name":"tcp","Endpoints":{"docker":{"Host":"tcp://1.2.3.4:2375"}}}"#.to_string()),
        ] {
            std::fs::create_dir_all(config.join("contexts/meta").join(id)).unwrap();
            std::fs::write(config.join("contexts/meta").join(id).join("meta.json"), json).unwrap();
        }
        let found = discover_in(&config, &home, dir.path());
        let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
        // The OrbStack socket already has a context; a missing socket and tcp:// are left out.
        assert_eq!(names, ["orb", "prod"]);
        assert!(found[1].is_ssh());
    }

    #[test]
    fn an_sftp_host_gets_its_own_ssh_engine_unless_a_context_points_there() {
        let context =
            Endpoint { name: "prod".into(), host: "ssh://deploy@prod.example.com".into(), description: "prod".into() };
        let local = Endpoint { name: "box".into(), host: "unix:///tmp/x.sock".into(), description: String::new() };
        let all = vec![context.clone(), local];

        assert_eq!(server_endpoint("deploy@prod.example.com", &all), context);

        let new = server_endpoint("miro@homeserver.lan", &all);
        assert_eq!(new.name, "miro@homeserver.lan");
        assert_eq!(new.host, "ssh://miro@homeserver.lan");
        let mut listed = all.clone();
        with_servers(&mut listed);
        assert!(listed.contains(&new));

        // A name taken by another engine gets a suffix.
        assert_eq!(server_endpoint("box", &all).name, "ssh-box");
    }
}
