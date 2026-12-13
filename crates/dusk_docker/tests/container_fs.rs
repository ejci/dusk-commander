//! `DockerContainerFs` against a real engine (`DUSKC_DOCKER_TEST=<engine>`), on throwaway
//! containers from images already present: GNU (`nginx`), BusyBox (`node:*-alpine` or
//! `alpine`/`busybox`) and shell-less (`cloudflare/cloudflared`). Nothing is pulled.

use bollard::Docker;
use bollard::models::ContainerCreateBody;
use bollard::query_parameters::{CreateContainerOptions, RemoveContainerOptions, StartContainerOptions};
use dusk_docker::container_fs::ContainerFs;
use dusk_vfs::{DirEntry, DockerKind, EntryKind, FileSystem, VfsPath, VfsUri, WriteOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

fn engine() -> Option<String> {
    std::env::var("DUSKC_DOCKER_TEST").ok().filter(|e| !e.is_empty())
}

struct Throwaway {
    docker: Docker,
    id: String,
}

impl Drop for Throwaway {
    fn drop(&mut self) {
        let (docker, id) = (self.docker.clone(), self.id.clone());
        let _ = std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let _ = docker
                    .remove_container(&id, Some(RemoveContainerOptions { force: true, ..Default::default() }))
                    .await;
            })
        })
        .join();
    }
}

async fn start(docker: &Docker, image: &str, cmd: Option<Vec<&str>>, run: bool) -> Throwaway {
    let body = ContainerCreateBody {
        image: Some(image.into()),
        cmd: cmd.map(|c| c.into_iter().map(String::from).collect()),
        entrypoint: None,
        labels: Some([("ejci.app.duskcommander.test".to_string(), "1".to_string())].into()),
        ..Default::default()
    };
    let c = docker.create_container(None::<CreateContainerOptions>, body).await.expect("create");
    if run {
        docker.start_container(&c.id, None::<StartContainerOptions>).await.expect("start");
    }
    Throwaway { docker: docker.clone(), id: c.id }
}

async fn image(docker: &Docker, wanted: &[&str]) -> Option<String> {
    let images = dusk_docker::client::snapshot(docker).await.ok()?.images;
    wanted.iter().find_map(|w| images.iter().flat_map(|i| i.tags.iter()).find(|t| t.starts_with(w)).cloned())
}

async fn list(fs: &ContainerFs, uri: &VfsUri) -> Vec<DirEntry> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let c = CancellationToken::new();
    let task = async { fs.read_dir(uri, tx, c.clone()).await.expect("read_dir") };
    let collect = async {
        let mut all = Vec::new();
        while let Some(b) = rx.recv().await {
            all.extend(b);
        }
        all
    };
    let ((), all) = tokio::join!(task, collect);
    all
}

async fn read(fs: &ContainerFs, uri: &VfsUri) -> Vec<u8> {
    let mut r = fs.open_read(uri, CancellationToken::new()).await.expect("open_read");
    let mut v = Vec::new();
    r.read_to_end(&mut v).await.unwrap();
    v
}

async fn exercise(engine: &str, docker: &Docker, image: &str, label: &str) {
    let c = start(docker, image, Some(vec!["sleep", "300"]), true).await;
    let fs = ContainerFs::new(docker.clone(), engine, &c.id);
    let uri = |p: &str| VfsUri::docker(DockerKind::Container, engine, &c.id, VfsPath::from_bytes(p));
    let cancel = CancellationToken::new();
    let w = fs.as_writable().unwrap();
    // Awkward names, made through the file system itself.
    w.create_dir(&uri("/tmp/duskc t"), false, cancel.clone()).await.unwrap();
    for name in ["a b.txt", "new\nline", ".hidden"] {
        let mut f =
            w.open_write(&uri(&format!("/tmp/duskc t/{name}")), WriteOptions::default(), cancel.clone()).await.unwrap();
        f.write_all(name.as_bytes()).await.unwrap();
        f.shutdown().await.unwrap();
    }
    w.create_symlink(&uri("/tmp/duskc t/link"), &VfsPath::from_bytes("/etc"), cancel.clone()).await.unwrap();
    let mut names: Vec<_> = list(&fs, &uri("/tmp/duskc t"))
        .await
        .into_iter()
        .map(|e| (e.name.to_string_lossy().into_owned(), e.meta))
        .collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let shown: Vec<&str> = names.iter().map(|n| n.0.as_str()).collect();
    assert_eq!(shown, [".hidden", "a b.txt", "link", "new\nline"], "{label}");
    assert_eq!(names[1].1.size, Some(7), "{label}");
    assert!(names[2].1.is_dir_like(), "{label}: link to a folder");
    assert_eq!(read(&fs, &uri("/tmp/duskc t/new\nline")).await, b"new\nline");
    // Following a link when reading.
    let os = read(&fs, &uri("/tmp/duskc t/link/os-release")).await;
    assert!(String::from_utf8_lossy(&os).contains("ID="), "{label}");
    // Rename never replaces.
    let e = w.rename(&uri("/tmp/duskc t/a b.txt"), &uri("/tmp/duskc t/.hidden"), cancel.clone()).await;
    assert!(matches!(e, Err(dusk_vfs::VfsError::AlreadyExists)), "{label}: {e:?}");
    w.rename(&uri("/tmp/duskc t/a b.txt"), &uri("/tmp/duskc t/c.txt"), cancel.clone()).await.unwrap();
    assert_eq!(fs.metadata(&uri("/tmp/duskc t/c.txt"), cancel.clone()).await.unwrap().kind, EntryKind::File);
    assert!(matches!(fs.metadata(&uri("/tmp/duskc t/nope"), cancel.clone()).await, Err(dusk_vfs::VfsError::NotFound)));
    let etc = list(&fs, &uri("/etc")).await;
    eprintln!("{label}: /etc has {} entries", etc.len());
    assert!(etc.len() > 10);
    w.remove(&uri("/tmp/duskc t"), dusk_vfs::DeletePolicy::Permanent, cancel.clone()).await.unwrap();
    assert!(matches!(fs.metadata(&uri("/tmp/duskc t"), cancel.clone()).await, Err(dusk_vfs::VfsError::NotFound)));
}

#[tokio::test]
async fn gnu_busybox_and_shellless() {
    let Some(engine) = engine() else { return };
    let (_, docker) = dusk_docker::Engines::new().named(&engine).await.unwrap();
    let mut ran = 0;
    if let Some(img) = image(&docker, &["nginx:"]).await {
        exercise(&engine, &docker, &img, "gnu").await;
        ran += 1;
    }
    // Debian / Ubuntu userlands (GNU find, dash as sh), when one is present.
    if let Some(img) = image(&docker, &["debian:", "ubuntu:", "python:3.12.7-slim", "postgres:17.6-bookworm"]).await {
        exercise(&engine, &docker, &img, "debian").await;
        ran += 1;
    }
    if let Some(img) = image(&docker, &["busybox:", "alpine:", "node:22.14.0-alpine", "hashicorp/terraform"]).await {
        // terraform's entrypoint is terraform; run sleep through it only when it's a plain image.
        if !img.starts_with("hashicorp/") {
            exercise(&engine, &docker, &img, "busybox").await;
            ran += 1;
        }
    }
    if let Some(img) = image(&docker, &["cloudflare/cloudflared:"]).await {
        // Distroless and stopped: no listing probe, but stat, read and `docker diff` work.
        let c = start(&docker, &img, Some(vec!["version"]), true).await;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let fs = ContainerFs::new(docker.clone(), &engine, &c.id);
        let uri = |p: &str| VfsUri::docker(DockerKind::Container, &engine, &c.id, VfsPath::from_bytes(p));
        let meta = fs.metadata(&uri("/etc/passwd"), CancellationToken::new()).await.unwrap();
        assert_eq!(meta.kind, EntryKind::File);
        assert!(String::from_utf8_lossy(&read(&fs, &uri("/etc/passwd")).await).contains("root"));
        let root = list(&fs, &uri("/")).await;
        eprintln!("shell-less: / lists {} changed entries", root.len());
        ran += 1;
    }
    eprintln!("{ran} image kinds tested");
}

/// `e` in the Docker view: an interactive TTY shell through `bollard` exec.
#[tokio::test(flavor = "multi_thread")]
async fn interactive_shell_runs_and_reports_its_exit_code() {
    let Some(engine) = engine() else { return };
    let (_, docker) = dusk_docker::Engines::new().named(&engine).await.expect("engine");
    let Some(img) = image(&docker, &["alpine", "busybox", "node", "nginx"]).await else {
        eprintln!("no small image present; skipped");
        return;
    };
    let c = start(&docker, &img, Some(vec!["sleep", "300"]), true).await;
    let (shell, output) = dusk_docker::exec::Shell::start(&docker, &c.id, 30, 100).await.expect("shell");
    shell.resize(40, 120);
    // The resize is sent on its own; give it a moment before typing.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    shell.input.send(b"echo duskc-$((40+2)); stty size; exit 3\n".to_vec()).unwrap();
    let collected = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        while let Ok(chunk) = output.recv_timeout(std::time::Duration::from_secs(10)) {
            all.extend(chunk);
        }
        String::from_utf8_lossy(&all).into_owned()
    })
    .await
    .unwrap();
    assert!(collected.contains("duskc-42"), "{collected:?}");
    assert!(collected.contains("40 120"), "the resize reached the TTY: {collected:?}");
    let code = tokio::task::spawn_blocking(move || shell.wait()).await.unwrap();
    assert_eq!(code, Some(3));
}
