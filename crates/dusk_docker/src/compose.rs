//! Compose projects (SPEC §2.5): which project a folder belongs to, and `docker compose`
//! Up/Down — the one place Dusk Commander runs the Docker CLI, since Compose isn't part of the Engine
//! API. Always an argv array; output is streamed line by line.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use dusk_vfs::{FileSystem, VfsPath, VfsUri};
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use crate::Endpoint;

pub const FILES: [&str; 4] = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    /// The folder holding the compose file (Compose's working directory).
    pub dir: VfsUri,
    pub file: VfsUri,
}

/// Compose's project-name rule: lowercase, only `a-z 0-9 _ -`, starting with a letter or digit.
pub fn normalize(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .collect();
    s.trim_start_matches(['_', '-']).to_string()
}

/// The top-level `name:` of a compose file, without a YAML parser: a line at column 0.
fn name_in(yaml: &str) -> Option<String> {
    yaml.lines().find_map(|l| {
        let v = l.strip_prefix("name:")?.trim();
        let v = v.split(" #").next().unwrap_or(v).trim().trim_matches(['"', '\'']);
        (!v.is_empty() && !v.contains("${")).then(|| v.to_string())
    })
}

fn env_project(dotenv: &str) -> Option<String> {
    dotenv.lines().find_map(|l| {
        let l = l.trim().strip_prefix("export ").unwrap_or(l.trim());
        let v = l.strip_prefix("COMPOSE_PROJECT_NAME=")?.trim().trim_matches(['"', '\'']);
        (!v.is_empty()).then(|| v.to_string())
    })
}

async fn read_small(fs: &dyn FileSystem, uri: &VfsUri, cancel: &CancellationToken) -> Option<String> {
    if fs.metadata(uri, cancel.clone()).await.is_ok_and(|m| m.dataless) {
        return None;
    }
    let bytes = match fs.read_range(uri, 0..64 * 1024, cancel.clone()).await {
        Ok(b) => b.to_vec(),
        Err(dusk_vfs::VfsError::Unsupported) => {
            let mut r = fs.open_read(uri, cancel.clone()).await.ok()?.take(64 * 1024);
            let mut v = Vec::new();
            r.read_to_end(&mut v).await.ok()?;
            v
        }
        Err(_) => return None,
    };
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The compose project of `dir`: its own compose file, or the nearest one above it, up to the
/// repository root (a folder with `.git`) and at most eight levels.
pub async fn find_project(fs: &dyn FileSystem, dir: &VfsUri, cancel: &CancellationToken) -> Option<Project> {
    let mut at = Some(dir.clone());
    for _ in 0..8 {
        let here = at?;
        for name in FILES {
            let file = here.join(&VfsPath::from_bytes(name));
            if fs.metadata(&file, cancel.clone()).await.is_ok_and(|m| m.kind == dusk_vfs::EntryKind::File) {
                return Some(project_at(fs, here, file, cancel).await);
            }
        }
        if fs.metadata(&here.join(&VfsPath::from_bytes(".git")), cancel.clone()).await.is_ok() {
            return None;
        }
        at = here.parent();
    }
    None
}

/// Whether `name` is a compose file Compose finds by itself.
pub fn is_compose_file(name: &str) -> bool {
    FILES.contains(&name)
}

/// The project a given compose file defines (its folder is Compose's working directory).
pub async fn project_of_file(fs: &dyn FileSystem, file: &VfsUri, cancel: &CancellationToken) -> Option<Project> {
    let dir = file.parent()?;
    Some(project_at(fs, dir, file.clone(), cancel).await)
}

/// The project name: the file's `name:`, `COMPOSE_PROJECT_NAME` from the environment or the
/// folder's `.env`, else the folder's name.
async fn project_at(fs: &dyn FileSystem, here: VfsUri, file: VfsUri, cancel: &CancellationToken) -> Project {
    let yaml = read_small(fs, &file, cancel).await.unwrap_or_default();
    let dotenv = read_small(fs, &here.join(&VfsPath::from_bytes(".env")), cancel).await.unwrap_or_default();
    let folder = here.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = name_in(&yaml)
        .or_else(|| std::env::var("COMPOSE_PROJECT_NAME").ok().filter(|v| !v.is_empty()))
        .or_else(|| env_project(&dotenv))
        .unwrap_or(folder);
    Project { name: normalize(&name), dir: here, file }
}

/// The `docker` binary: GUI apps don't get the shell's PATH, so look where engines install it.
pub fn docker_binary() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("docker")).collect())
        .unwrap_or_default();
    candidates.extend([
        home.join(".orbstack/bin/docker"),
        PathBuf::from("/opt/homebrew/bin/docker"),
        PathBuf::from("/usr/local/bin/docker"),
        home.join(".docker/bin/docker"),
        PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker"),
        home.join(".rd/bin/docker"),
    ]);
    candidates.into_iter().find(|p| p.is_file())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Up,
    Down,
}

/// The argv for Compose Up (`up -d`) or Down on `file` as project `name`.
pub fn argv(docker: &Path, file: &Path, name: &str, verb: Verb) -> Vec<std::ffi::OsString> {
    let mut v: Vec<std::ffi::OsString> =
        vec![docker.into(), "compose".into(), "-f".into(), file.into(), "-p".into(), name.into()];
    match verb {
        Verb::Up => v.extend(["up".into(), "-d".into()]),
        Verb::Down => v.push("down".into()),
    }
    v
}

/// Runs Compose Up/Down against `endpoint` in the project's folder (local projects only),
/// sending each output line to `lines`. Returns the exit code.
pub async fn run(
    endpoint: &Endpoint,
    project: &Project,
    verb: Verb,
    lines: tokio::sync::mpsc::UnboundedSender<String>,
    cancel: CancellationToken,
) -> Result<Option<i32>, String> {
    let (Some(dir), Some(file)) = (project.dir.local_path(), project.file.local_path()) else {
        return Err("Compose runs on projects on this Mac only.".into());
    };
    let docker = docker_binary().ok_or("The docker command isn't installed where Dusk Commander can find it.")?;
    let argv = argv(&docker, file, &project.name, verb);
    let mut child = tokio::process::Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .env("DOCKER_HOST", &endpoint.host)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("couldn't start docker compose: {e}"))?;
    let pipe = |r: Box<dyn tokio::io::AsyncRead + Send + Unpin>, tx: tokio::sync::mpsc::UnboundedSender<String>| async move {
        let mut r = tokio::io::BufReader::new(r).split(b'\n');
        while let Ok(Some(line)) = r.next_segment().await {
            // Compose redraws progress with carriage returns: keep the last state of a line.
            let text = String::from_utf8_lossy(&line);
            let last = text.rsplit('\r').find(|s| !s.trim().is_empty()).unwrap_or("").to_string();
            if !last.is_empty() && tx.send(last).is_err() {
                break;
            }
        }
    };
    let out = tokio::spawn(pipe(Box::new(child.stdout.take().expect("piped")), lines.clone()));
    let err = tokio::spawn(pipe(Box::new(child.stderr.take().expect("piped")), lines));
    let status = tokio::select! {
        s = child.wait() => s.map_err(|e| e.to_string())?,
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err("cancelled".into());
        }
    };
    let _ = tokio::join!(out, err);
    Ok(status.code())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names() {
        assert_eq!(normalize("My Shop.v2"), "myshopv2");
        assert_eq!(normalize("_x-Y"), "x-y");
        assert_eq!(name_in("services:\n  name: no\nname: \"shop\" # comment\n"), Some("shop".into()));
        assert_eq!(name_in("name: ${PROJECT}\n"), None);
        assert_eq!(env_project("A=1\nexport COMPOSE_PROJECT_NAME='demo'\n"), Some("demo".into()));
        let a = argv(Path::new("/d"), Path::new("/p/a b/compose.yaml"), "shop", Verb::Up);
        assert_eq!(a, ["/d", "compose", "-f", "/p/a b/compose.yaml", "-p", "shop", "up", "-d"]);
    }

    #[tokio::test]
    async fn finds_the_nearest_compose_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Repo Name");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("svc/deep")).unwrap();
        std::fs::write(root.join("compose.yaml"), "services: {}\n").unwrap();
        let fs = dusk_vfs::LocalFs::new();
        let p = find_project(&fs, &VfsUri::local(root.join("svc/deep").as_path()), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(p.name, "reponame");
        assert_eq!(p.dir, VfsUri::local(root.as_path()));
        std::fs::write(root.join("svc/docker-compose.yml"), "name: api\n").unwrap();
        let p = find_project(&fs, &VfsUri::local(root.join("svc/deep").as_path()), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(p.name, "api");
        // Above the repository root nothing is looked at.
        let outside = tempfile::tempdir().unwrap();
        assert!(find_project(&fs, &VfsUri::local(outside.path()), &CancellationToken::new()).await.is_none());
    }
}
