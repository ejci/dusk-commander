//! Local Ports & Dev Servers (SPEC §2.11, M13 part 4): the TCP and UDP ports processes on this
//! Mac listen on, with each process's name, folder and command line.
//!
//! Read with `/usr/sbin/lsof` and `/bin/ps` (argv arrays, no shell). Without admin rights only
//! this user's processes show their sockets, as in Activity Monitor. Stopping one sends a
//! signal with `kill(2)`, only after the UI has asked.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// One listening socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    pub udp: bool,
    /// `*`, `127.0.0.1`, `[::1]`, …
    pub address: String,
    pub pid: i32,
    pub process: String,
    pub user: String,
    /// The process's working folder.
    pub cwd: Option<PathBuf>,
    pub command: String,
}

impl Listener {
    /// Only reachable from this Mac.
    pub fn loopback(&self) -> bool {
        self.address.starts_with("127.") || self.address == "[::1]" || self.address == "localhost"
    }

    /// A container engine's port forwarder (Docker Desktop, OrbStack, Colima, Podman, Rancher).
    pub fn is_container_engine(&self) -> bool {
        let p = self.process.to_ascii_lowercase();
        ["com.docker", "docker", "vpnkit", "orbstack", "limactl", "gvproxy", "podman", "colima", "rancher"]
            .iter()
            .any(|n| p.contains(n))
    }
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    // lsof exits 1 when some sockets couldn't be read but still prints the rest.
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The listening sockets, sorted by port. Blocking (~50 ms).
pub fn listeners() -> Vec<Listener> {
    let Some(text) = run("/usr/sbin/lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-iUDP", "-F", "pcLPn"]) else {
        return Vec::new();
    };
    let mut out: Vec<Listener> = Vec::new();
    let (mut pid, mut process, mut user, mut udp) = (0, String::new(), String::new(), false);
    for line in text.lines() {
        let (tag, value) = line.split_at(line.len().min(1));
        match tag {
            "p" => pid = value.parse().unwrap_or(0),
            "c" => process = value.to_string(),
            "L" => user = value.to_string(),
            "P" => udp = value == "UDP",
            "n" => {
                // `addr:port`; UDP `*:*` and connected (`->`) sockets aren't listening.
                if value.contains("->") {
                    continue;
                }
                let Some((address, port)) = value.rsplit_once(':') else { continue };
                let Ok(port) = port.parse::<u16>() else { continue };
                let l = Listener {
                    port,
                    udp,
                    address: address.to_string(),
                    pid,
                    process: process.clone(),
                    user: user.clone(),
                    cwd: None,
                    command: String::new(),
                };
                if !out.iter().any(|o| o.port == l.port && o.udp == l.udp && o.pid == l.pid && o.address == l.address) {
                    out.push(l);
                }
            }
            _ => {}
        }
    }
    let pids: Vec<i32> = {
        let mut p: Vec<i32> = out.iter().map(|l| l.pid).collect();
        p.sort();
        p.dedup();
        p
    };
    let cwds = cwds(&pids);
    let procs = processes();
    for l in &mut out {
        l.cwd = cwds.get(&l.pid).cloned();
        if let Some(p) = procs.get(&l.pid) {
            l.command = p.command.clone();
        }
    }
    out.sort_by_key(|a| (a.port, a.udp, a.pid));
    out
}

fn cwds(pids: &[i32]) -> HashMap<i32, PathBuf> {
    let mut map = HashMap::new();
    if pids.is_empty() {
        return map;
    }
    let list = pids.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
    let Some(text) = run("/usr/sbin/lsof", &["-nP", "-a", "-d", "cwd", "-p", &list, "-F", "pn"]) else { return map };
    let mut pid = 0;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix('n') {
            map.insert(pid, PathBuf::from(n));
        }
    }
    map
}

/// A process from `ps`.
#[derive(Debug, Clone)]
pub struct Process {
    pub pid: i32,
    pub ppid: i32,
    pub command: String,
}

/// Every process, by pid.
pub fn processes() -> BTreeMap<i32, Process> {
    let Some(text) = run("/bin/ps", &["-axww", "-o", "pid=,ppid=,command="]) else { return BTreeMap::new() };
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let rest = l.trim_start();
            let rest = rest.split_once(char::is_whitespace)?.1.trim_start();
            let command = rest.split_once(char::is_whitespace).map_or("", |x| x.1).trim_start().to_string();
            Some((pid, Process { pid, ppid, command }))
        })
        .collect()
}

/// What the Detail tab shows: the command line, the parent chain up to launchd, and every
/// socket the process has open. Blocking.
pub fn details(pid: i32) -> (Vec<Process>, Vec<String>) {
    let procs = processes();
    let mut chain = Vec::new();
    let mut at = pid;
    while let Some(p) = procs.get(&at) {
        chain.push(p.clone());
        if p.ppid <= 0 || p.ppid == at || chain.len() > 64 {
            break;
        }
        at = p.ppid;
    }
    let sockets = run("/usr/sbin/lsof", &["-nP", "-a", "-p", &pid.to_string(), "-i", "-F", "Pn"])
        .map(|text| {
            let mut proto = String::new();
            let mut out = Vec::new();
            for line in text.lines() {
                if let Some(p) = line.strip_prefix('P') {
                    proto = p.to_string();
                } else if let Some(n) = line.strip_prefix('n') {
                    out.push(format!("{proto} {n}"));
                }
            }
            out.dedup();
            out
        })
        .unwrap_or_default();
    (chain, sockets)
}

/// Sends `SIGTERM` (or `SIGKILL` when `kill`) to `pid`. Refuses pid ≤ 1 and this app.
pub fn signal(pid: i32, kill: bool) -> Result<(), String> {
    if pid <= 1 || pid == std::process::id() as i32 {
        return Err("That process can't be stopped from here.".into());
    }
    let sig = if kill { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: kill(2) with a positive pid and a valid signal number.
    if unsafe { libc::kill(pid, sig) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
}

/// Whether `pid` is still running.
pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_port_this_test_listens_on() {
        let sock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let all = listeners();
        let me = all.iter().find(|l| l.port == port && !l.udp).expect("own listener listed");
        assert_eq!(me.pid, std::process::id() as i32);
        assert!(me.loopback());
        assert!(me.cwd.is_some());
        let (chain, sockets) = details(me.pid);
        assert_eq!(chain[0].pid, me.pid);
        assert!(sockets.iter().any(|s| s.contains(&format!(":{port}"))));
    }

    #[test]
    fn refuses_to_signal_launchd_or_itself() {
        assert!(signal(1, false).is_err());
        assert!(signal(std::process::id() as i32, false).is_err());
    }
}
