//! `DockerVolumeFs` (`docker-volume://<engine>/<volume>/path`, SPEC §2.5), read-only.
//!
//! Docker has no API to read a volume, so:
//! * where the engine shows volumes on the Mac (OrbStack's `~/OrbStack/docker/volumes/<name>`),
//!   the folder is read directly;
//! * otherwise a helper container mounts the volume read-only at `/duskc-volume` (no network,
//!   read-only root, labelled `ejci.app.duskcommander.helper=1`) and the container file system lists it with
//!   exec probes. The helper uses an image that is already present (`busybox`, `alpine`, or one
//!   with `-alpine` in its tag); Dusk Commander never pulls one. It is removed after two idle minutes,
//!   when Dusk Commander quits, or — if Dusk Commander crashed — the next time Dusk Commander needs a helper on that engine.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bollard::Docker;
use bollard::models::{ContainerCreateBody, HostConfig, Mount, MountType};
use bollard::query_parameters::{
    CreateContainerOptions, ListContainersOptions, RemoveContainerOptions, StartContainerOptions,
};
use bytes::Bytes;
use dusk_vfs::{DirBatchSender, EntryMeta, FileSystem, LocalFs, VfsCapabilities, VfsError, VfsPath, VfsUri};
use tokio::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use crate::client::{DockerError, Engines};
use crate::container_fs::ContainerFs;

pub const HELPER_LABEL: &str = "ejci.app.duskcommander.helper";
const PID_LABEL: &str = "ejci.app.duskcommander.pid";
const MOUNT: &str = "/duskc-volume";
const IDLE: Duration = Duration::from_secs(120);

enum Backing {
    Local(PathBuf),
    Helper { id: String, fs: Arc<ContainerFs> },
}

pub struct VolumeFs {
    engines: Arc<Engines>,
    engine: String,
    volume: String,
    key: String,
    backing: tokio::sync::Mutex<Option<Arc<Backing>>>,
    last_used: Mutex<Instant>,
    local: LocalFs,
}

impl VolumeFs {
    pub fn new(engines: Arc<Engines>, engine: &str, volume: &str) -> Arc<Self> {
        Arc::new(Self {
            engines,
            engine: engine.into(),
            volume: volume.into(),
            key: format!("docker-volume://{engine}/{volume}"),
            backing: tokio::sync::Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            local: LocalFs::new(),
        })
    }

    async fn backing(self: &Arc<Self>) -> Result<Arc<Backing>, VfsError> {
        *self.last_used.lock().unwrap() = Instant::now();
        let mut slot = self.backing.lock().await;
        if let Some(b) = slot.as_ref() {
            return Ok(b.clone());
        }
        let conn = |e: DockerError| VfsError::Connection(e.to_string());
        let (endpoint, docker) = self.engines.named(&self.engine).await.map_err(conn)?;
        let backing = match local_folder(&endpoint, &self.volume) {
            Some(dir) => Backing::Local(dir),
            None => {
                let id = start_helper(&docker, &self.volume, !endpoint.is_ssh()).await.map_err(conn)?;
                let fs = ContainerFs::mounted(docker.clone(), self.key.clone(), &id, MOUNT);
                self.reap_when_idle(docker, id.clone());
                Backing::Helper { id, fs }
            }
        };
        let b = Arc::new(backing);
        *slot = Some(b.clone());
        Ok(b)
    }

    fn reap_when_idle(self: &Arc<Self>, docker: Docker, id: String) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(20)).await;
                let Some(me) = me.upgrade() else { break };
                if me.last_used.lock().unwrap().elapsed() < IDLE {
                    continue;
                }
                let mut slot = me.backing.lock().await;
                if matches!(slot.as_deref(), Some(Backing::Helper { id: h, .. }) if *h == id) {
                    *slot = None;
                }
                break;
            }
            remove_helper(&docker, &id).await;
        });
    }

    fn local_uri(dir: &std::path::Path, uri: &VfsUri) -> VfsUri {
        let mut p = dir.as_os_str().as_encoded_bytes().to_vec();
        let clean = crate::container_fs::normalize_abs_bytes(uri.path().as_bytes());
        if clean != b"/" {
            p.extend_from_slice(&clean);
        }
        VfsUri::local(VfsPath::from_bytes(p))
    }
}

/// OrbStack's own folder for a volume, when this engine is OrbStack.
fn local_folder(endpoint: &crate::Endpoint, volume: &str) -> Option<PathBuf> {
    if volume.is_empty() || volume == "." || volume == ".." || volume.contains(['/', '\0', ':']) {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let socket = endpoint.socket()?.canonicalize().ok()?;
    let orb = home.join(".orbstack/run/docker.sock").canonicalize().ok()?;
    if socket != orb {
        return None;
    }
    let dir = home.join("OrbStack/docker/volumes").join(volume);
    dir.is_dir().then_some(dir)
}

/// An image already present that has a shell and `sleep`.
async fn helper_image(docker: &Docker) -> Result<String, DockerError> {
    let images = docker.list_images(None::<bollard::query_parameters::ListImagesOptions>).await?;
    let tags: Vec<String> = images.into_iter().flat_map(|i| i.repo_tags).filter(|t| t != "<none>:<none>").collect();
    for want in ["busybox:", "alpine:", "docker.io/library/busybox:", "docker.io/library/alpine:"] {
        if let Some(t) = tags.iter().find(|t| t.starts_with(want)) {
            return Ok(t.clone());
        }
    }
    if let Some(t) = tags.iter().find(|t| t.contains("-alpine") || t.contains(":alpine")) {
        return Ok(t.clone());
    }
    Err(DockerError::Api(
        "Reading a volume on this engine needs a small image Dusk Commander can borrow (busybox or alpine), and none is present. \
         Pull one yourself (docker pull busybox) and try again."
            .into(),
    ))
}

/// Removes helpers left by local Dusk Commander processes that are gone.
async fn remove_stale_helpers(docker: &Docker) {
    let Ok(list) = docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some([("label".to_string(), vec![HELPER_LABEL.to_string()])].into()),
            ..Default::default()
        }))
        .await
    else {
        return;
    };
    for c in list {
        let pid: Option<i32> = c.labels.as_ref().and_then(|l| l.get(PID_LABEL)).and_then(|p| p.parse().ok());
        // SAFETY: `p > 0` targets only a single process PID, signal 0 only checks existence.
        let alive = pid.is_some_and(|p| p > 0 && unsafe { libc::kill(p, 0) } == 0);
        if !alive && let Some(id) = c.id {
            remove_helper(docker, &id).await;
        }
    }
}

async fn start_helper(docker: &Docker, volume: &str, local_engine: bool) -> Result<String, DockerError> {
    if local_engine {
        remove_stale_helpers(docker).await;
    }
    let image = helper_image(docker).await?;
    let body = ContainerCreateBody {
        image: Some(image),
        entrypoint: Some(vec!["sh".into()]),
        cmd: Some(vec!["-c".into(), "trap 'exit 0' TERM INT; while :; do sleep 3600 & wait $!; done".into()]),
        labels: Some(
            [(HELPER_LABEL.to_string(), "1".to_string()), (PID_LABEL.to_string(), std::process::id().to_string())]
                .into(),
        ),
        network_disabled: Some(true),
        host_config: Some(HostConfig {
            mounts: Some(vec![Mount {
                target: Some(MOUNT.into()),
                source: Some(volume.into()),
                typ: Some(MountType::VOLUME),
                read_only: Some(true),
                ..Default::default()
            }]),
            network_mode: Some("none".into()),
            readonly_rootfs: Some(true),
            auto_remove: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let c = docker.create_container(None::<CreateContainerOptions>, body).await?;
    if let Err(e) = docker.start_container(&c.id, None::<StartContainerOptions>).await {
        remove_helper(docker, &c.id).await;
        return Err(e.into());
    }
    Ok(c.id)
}

async fn remove_helper(docker: &Docker, id: &str) {
    let _ = docker.remove_container(id, Some(RemoveContainerOptions { force: true, ..Default::default() })).await;
}

/// Removes this process's helpers (at quit).
pub async fn remove_own_helpers(docker: &Docker) {
    let Ok(list) = docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some([("label".to_string(), vec![format!("{PID_LABEL}={}", std::process::id())])].into()),
            ..Default::default()
        }))
        .await
    else {
        return;
    };
    for c in list {
        if let Some(id) = c.id {
            remove_helper(docker, &id).await;
        }
    }
}

/// `FileSystem` needs `&self`; the backing needs `Arc<Self>` (for the idle reaper).
pub struct VolumeHandle(pub Arc<VolumeFs>);

#[async_trait::async_trait]
impl FileSystem for VolumeHandle {
    fn capabilities(&self, _: &VfsUri) -> VfsCapabilities {
        VfsCapabilities {
            seekable_read: false,
            atomic_rename: false,
            case_sensitive: true,
            symlinks: true,
            posix_permissions: true,
            supports_trash: false,
            mtime_precision: Duration::from_secs(1),
        }
    }

    fn instance_key(&self) -> &str {
        &self.0.key
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        match &*self.0.backing().await? {
            Backing::Local(dir) => self.0.local.metadata(&VolumeFs::local_uri(dir, uri), cancel).await,
            Backing::Helper { fs, .. } => fs.metadata(uri, cancel).await,
        }
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        match &*self.0.backing().await? {
            Backing::Local(dir) => self.0.local.read_dir(&VolumeFs::local_uri(dir, uri), tx, cancel).await,
            Backing::Helper { fs, .. } => fs.read_dir(uri, tx, cancel).await,
        }
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        match &*self.0.backing().await? {
            Backing::Local(dir) => self.0.local.open_read(&VolumeFs::local_uri(dir, uri), cancel).await,
            Backing::Helper { fs, .. } => fs.open_read(uri, cancel).await,
        }
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        match &*self.0.backing().await? {
            Backing::Local(dir) => self.0.local.read_range(&VolumeFs::local_uri(dir, uri), range, cancel).await,
            Backing::Helper { .. } => Err(VfsError::Unsupported),
        }
    }
}

/// Forces the helper path even where a local folder exists (tests).
#[doc(hidden)]
pub async fn helper_for_test(
    engines: &Arc<Engines>,
    engine: &str,
    volume: &str,
) -> Result<(String, Arc<ContainerFs>), DockerError> {
    let (endpoint, docker) = engines.named(engine).await?;
    let id = start_helper(&docker, volume, !endpoint.is_ssh()).await?;
    Ok((id.clone(), ContainerFs::mounted(docker, format!("docker-volume://{engine}/{volume}"), &id, MOUNT)))
}

#[doc(hidden)]
pub async fn remove_helper_for_test(engines: &Arc<Engines>, engine: &str, id: &str) {
    if let Ok((_, docker)) = engines.named(engine).await {
        remove_helper(&docker, id).await;
    }
}
