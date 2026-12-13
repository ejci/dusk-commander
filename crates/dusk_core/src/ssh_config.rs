//! Host aliases from `~/.ssh/config` (SPEC §2.3, §2.10), for "Connect: <host>" in the
//! Command Palette and the Connections settings. Only names are read: everything else
//! (users, ports, keys, ProxyJump) stays with `ssh`, which reads the file itself.

use std::path::{Path, PathBuf};

/// Concrete `Host` names (no wildcards or negations), in file order, without duplicates.
/// `Include` is followed (relative paths are under `~/.ssh`, `*` and `?` match in file
/// names), up to a few levels deep. Missing or unreadable files give no hosts.
pub fn hosts(home: &Path) -> Vec<String> {
    let ssh_dir = home.join(".ssh");
    let mut out = Vec::new();
    read(&ssh_dir.join("config"), &ssh_dir, home, 0, &mut out);
    out
}

fn read(file: &Path, ssh_dir: &Path, home: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, rest) = match line.find(|c: char| c.is_whitespace() || c == '=') {
            Some(i) => (&line[..i], line[i..].trim_start_matches(|c: char| c.is_whitespace() || c == '=')),
            None => (line, ""),
        };
        let args = words(rest);
        if keyword.eq_ignore_ascii_case("host") {
            for name in args {
                let concrete = !name.contains(['*', '?', '!']) && valid(&name);
                if concrete && !out.contains(&name) {
                    out.push(name);
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") {
            for pattern in args {
                for path in expand(&pattern, ssh_dir, home) {
                    read(&path, ssh_dir, home, depth + 1, out);
                }
            }
        }
    }
}

/// A host the `sftp://` URI accepts.
fn valid(name: &str) -> bool {
    dusk_vfs::valid_ssh_host(name)
}

/// Whitespace-separated arguments; double quotes group.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '#' if !quoted && cur.is_empty() => break,
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn expand(pattern: &str, ssh_dir: &Path, home: &Path) -> Vec<PathBuf> {
    let path = if let Some(rest) = pattern.strip_prefix("~/") {
        home.join(rest)
    } else if pattern.starts_with('/') {
        PathBuf::from(pattern)
    } else {
        ssh_dir.join(pattern)
    };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| wildcard(&name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    out.sort();
    out
}

fn wildcard(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut match_ni) = (None::<usize>, 0usize);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            match_ni = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            match_ni += 1;
            ni = match_ni;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hosts_and_includes() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::write(
            ssh.join("config"),
            "# mine\nInclude config.d/*.conf\nHost prod staging\n  HostName 10.0.0.1\nHost *.internal !bastion\nHost=\"box\" # note\nhost prod\nMatch host x\n",
        )
        .unwrap();
        std::fs::write(ssh.join("config.d/a.conf"), "Host work-a\n").unwrap();
        std::fs::write(ssh.join("config.d/b.txt"), "Host ignored\n").unwrap();
        assert_eq!(hosts(home.path()), ["work-a", "prod", "staging", "box"]);
    }

    #[test]
    fn missing_config_is_empty() {
        let home = tempfile::tempdir().unwrap();
        assert!(hosts(home.path()).is_empty());
    }

    #[test]
    fn wildcard_is_linear_on_pathological_patterns() {
        let pat = "a*a*a*a*a*a*a*a*a*a*a*a*a*a*b";
        let name = format!("{}c", "a".repeat(200));
        assert!(!wildcard(pat, &name));
        assert!(wildcard("*.conf", "work-a.conf"));
        assert!(wildcard("config-?.toml", "config-1.toml"));
    }
}
