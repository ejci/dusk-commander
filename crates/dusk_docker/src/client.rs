//! Connections and listings (SPEC §2.5): one `bollard` client per engine, and the rows of the
//! Docker view's four sections — stacks, containers, images, volumes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use bollard::Docker;
use bollard::query_parameters::{ListContainersOptions, ListImagesOptions, ListVolumesOptions};

use crate::endpoint::Endpoint;

#[derive(Debug, Clone, thiserror::Error)]
pub enum DockerError {
    /// The engine's name and why, in words (see [`explain`]).
    #[error("Can't reach the Docker engine “{0}”. {1}")]
    Unreachable(String, String),
    #[error("{0}")]
    Api(String),
    #[error("not found: {0}")]
    NotFound(String),
}

impl From<bollard::errors::Error> for DockerError {
    fn from(e: bollard::errors::Error) -> Self {
        match &e {
            bollard::errors::Error::DockerResponseServerError { status_code: 404, message } => {
                DockerError::NotFound(message.clone())
            }
            bollard::errors::Error::DockerResponseServerError { message, .. } => DockerError::Api(message.clone()),
            _ => DockerError::Api(e.to_string()),
        }
    }
}

/// Clients by endpoint name, made on first use.
#[derive(Default)]
pub struct Engines {
    clients: Mutex<HashMap<String, (Endpoint, Docker)>>,
    /// Forwarded sockets of `ssh://` engines reached through [`crate::tunnel`], by name.
    tunnels: Mutex<HashMap<String, crate::tunnel::Tunnel>>,
}

impl Engines {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A client for `endpoint`, its API version agreed with the engine on first use.
    pub async fn client(&self, endpoint: &Endpoint) -> Result<Docker, DockerError> {
        if let Some((e, d)) = self.clients.lock().unwrap().get(&endpoint.name)
            && e == endpoint
        {
            return Ok(d.clone());
        }
        let docker = match connect(endpoint)?.negotiate_version().await {
            Ok(docker) => docker,
            // `docker system dial-stdio` failed on the server (often: no `docker` on the PATH of a
            // non-interactive SSH session): forward the server's socket instead.
            Err(first) if endpoint.is_ssh() => self.through_tunnel(endpoint).await.map_err(|second| {
                tracing::debug!(engine = %endpoint.name, %first, "docker dial-stdio over SSH failed");
                DockerError::Unreachable(endpoint.name.clone(), second)
            })?,
            Err(e) => return Err(DockerError::Unreachable(endpoint.name.clone(), explain(&e))),
        };
        self.clients.lock().unwrap().insert(endpoint.name.clone(), (endpoint.clone(), docker.clone()));
        Ok(docker)
    }

    async fn through_tunnel(&self, endpoint: &Endpoint) -> Result<Docker, String> {
        let tunnel = crate::tunnel::open(&endpoint.host).await?;
        let docker =
            Docker::connect_with_unix(&tunnel.local().to_string_lossy(), TIMEOUT_SECS, bollard::API_DEFAULT_VERSION)
                .map_err(|e| e.to_string())?
                .negotiate_version()
                .await
                .map_err(|e| explain(&e))?;
        self.tunnels.lock().unwrap().insert(endpoint.name.clone(), tunnel);
        Ok(docker)
    }

    /// The client for a name from `discover()`.
    pub async fn named(&self, name: &str) -> Result<(Endpoint, Docker), DockerError> {
        if let Some(found) = self.clients.lock().unwrap().get(name) {
            return Ok(found.clone());
        }
        let endpoint = crate::endpoint::discover()
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| DockerError::NotFound(format!("Docker engine “{name}”")))?;
        let docker = self.client(&endpoint).await?;
        Ok((endpoint, docker))
    }

    /// Every client made so far (for cleanup at quit).
    pub fn connected(&self) -> Vec<Docker> {
        self.clients.lock().unwrap().values().map(|(_, d)| d.clone()).collect()
    }

    /// Forget a client (after its engine restarted or went away).
    pub fn forget(&self, name: &str) {
        self.clients.lock().unwrap().remove(name);
        self.tunnels.lock().unwrap().remove(name);
    }
}

const TIMEOUT_SECS: u64 = 120;

fn connect(endpoint: &Endpoint) -> Result<Docker, DockerError> {
    let unreachable = |e: bollard::errors::Error| DockerError::Unreachable(endpoint.name.clone(), explain(&e));
    if let Some(socket) = endpoint.socket() {
        return Docker::connect_with_unix(&socket.to_string_lossy(), TIMEOUT_SECS, bollard::API_DEFAULT_VERSION)
            .map_err(unreachable);
    }
    if endpoint.is_ssh() {
        // Never weaken host-key checking: unknown or changed keys fail (endpoint.rs).
        let options = bollard::SshOptions::new().with_known_hosts_check(openssh::KnownHosts::Strict);
        return Docker::connect_with_ssh_options(&endpoint.host, TIMEOUT_SECS, bollard::API_DEFAULT_VERSION, options)
            .map_err(unreachable);
    }
    Err(DockerError::Unreachable(endpoint.name.clone(), format!("unsupported address {}", endpoint.host)))
}

/// Why an engine can't be reached, in words: a refused or missing socket usually means the
/// engine isn't running. Other errors keep their own text.
fn explain(e: &bollard::errors::Error) -> String {
    let text = e.to_string();
    if text.contains("client error (Connect)") || text.contains("No such file") || text.contains("Connection refused") {
        "Is it running? Start it, or pick another engine with ⇧⌘D.".into()
    } else {
        text
    }
}

// ---- rows -------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Running,
    Paused,
    Restarting,
    Created,
    Exited,
    Dead,
    Other,
}

impl State {
    fn from_api(s: Option<&bollard::models::ContainerSummaryStateEnum>) -> Self {
        use bollard::models::ContainerSummaryStateEnum as S;
        match s {
            Some(S::RUNNING) => State::Running,
            Some(S::PAUSED) => State::Paused,
            Some(S::RESTARTING) => State::Restarting,
            Some(S::CREATED) => State::Created,
            Some(S::EXITED) | Some(S::STOPPED) => State::Exited,
            Some(S::DEAD) => State::Dead,
            _ => State::Other,
        }
    }

    pub fn is_running(self) -> bool {
        matches!(self, State::Running | State::Restarting)
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Paused => "paused",
            State::Restarting => "restarting",
            State::Created => "created",
            State::Exited => "stopped",
            State::Dead => "dead",
            State::Other => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Port {
    pub private: u16,
    pub public: Option<u16>,
    pub ip: Option<String>,
    pub udp: bool,
}

#[derive(Debug, Clone)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: State,
    /// Docker's own text: "Up 3 hours", "Exited (0) 2 days ago".
    pub status: String,
    pub created: i64,
    pub ports: Vec<Port>,
    pub project: Option<String>,
    pub service: Option<String>,
    /// Compose's working folder for the project (`com.docker.compose.project.working_dir`).
    pub working_dir: Option<String>,
    pub config_files: Option<String>,
    /// Volume names mounted, with where.
    pub volumes: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct Stack {
    pub project: String,
    pub working_dir: Option<String>,
    pub config_files: Option<String>,
    /// Container ids, by service then name.
    pub containers: Vec<String>,
    pub running: usize,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub id: String,
    /// `repo:tag` names; empty for a dangling image.
    pub tags: Vec<String>,
    pub size: u64,
    pub created: i64,
    /// Containers using it (from the containers list).
    pub containers: usize,
}

impl Image {
    pub fn short_id(&self) -> &str {
        let id = self.id.strip_prefix("sha256:").unwrap_or(&self.id);
        &id[..id.len().min(12)]
    }

    pub fn label(&self) -> String {
        self.tags.first().cloned().unwrap_or_else(|| format!("<none> {}", self.short_id()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub created: Option<String>,
    pub labels: BTreeMap<String, String>,
    /// Filled by [`volume_sizes`] (slow on some engines).
    pub size: Option<u64>,
    /// Containers mounting it: (container name, mount path).
    pub used_by: Vec<(String, String)>,
}

impl Volume {
    pub fn project(&self) -> Option<&str> {
        self.labels.get("com.docker.compose.project").map(String::as_str)
    }
}

/// Everything the Docker view lists, fetched together.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub containers: Vec<Container>,
    pub stacks: Vec<Stack>,
    pub images: Vec<Image>,
    pub volumes: Vec<Volume>,
}

pub async fn snapshot(docker: &Docker) -> Result<Snapshot, DockerError> {
    let (containers, images, volumes) = tokio::try_join!(
        docker.list_containers(Some(ListContainersOptions { all: true, ..Default::default() })),
        docker.list_images(Some(ListImagesOptions { all: false, ..Default::default() })),
        docker.list_volumes(None::<ListVolumesOptions>),
    )?;
    let containers: Vec<Container> = containers.into_iter().map(container).collect();
    let mut stacks: BTreeMap<String, Stack> = BTreeMap::new();
    let mut sorted: Vec<&Container> = containers.iter().collect();
    sorted.sort_by(|a, b| (&a.service, &a.name).cmp(&(&b.service, &b.name)));
    for c in sorted {
        let Some(p) = &c.project else { continue };
        let s = stacks.entry(p.clone()).or_insert_with(|| Stack {
            project: p.clone(),
            working_dir: c.working_dir.clone(),
            config_files: c.config_files.clone(),
            containers: Vec::new(),
            running: 0,
        });
        s.containers.push(c.id.clone());
        s.running += usize::from(c.state.is_running());
    }
    let mut images: Vec<Image> = images
        .into_iter()
        .map(|i| Image {
            containers: containers.iter().filter(|c| uses_image(&c.image, &i.id, &i.repo_tags)).count(),
            id: i.id,
            tags: i.repo_tags.into_iter().filter(|t| t != "<none>:<none>").collect(),
            size: i.size.max(0) as u64,
            created: i.created,
        })
        .collect();
    images.sort_by_key(|i| std::cmp::Reverse(i.created));
    let mut volumes: Vec<Volume> = volumes
        .volumes
        .unwrap_or_default()
        .into_iter()
        .map(|v| Volume {
            used_by: containers
                .iter()
                .flat_map(|c| {
                    c.volumes.iter().filter(|(n, _)| n == &v.name).map(|(_, at)| (c.name.clone(), at.clone()))
                })
                .collect(),
            name: v.name,
            driver: v.driver,
            mountpoint: v.mountpoint,
            created: v.created_at.map(|d| d.to_string()),
            labels: v.labels.into_iter().collect(),
            size: v.usage_data.map(|u| u.size).filter(|s| *s >= 0).map(|s| s as u64),
        })
        .collect();
    volumes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Snapshot { containers, stacks: stacks.into_values().collect(), images, volumes })
}

fn container(c: bollard::models::ContainerSummary) -> Container {
    let labels = c.labels.unwrap_or_default();
    let name =
        c.names.as_ref().and_then(|n| n.first()).map(|n| n.trim_start_matches('/').to_string()).unwrap_or_default();
    let mut ports: Vec<Port> = c
        .ports
        .unwrap_or_default()
        .into_iter()
        .map(|p| Port {
            private: p.private_port,
            public: p.public_port,
            ip: p.ip,
            udp: matches!(p.typ, Some(bollard::models::PortSummaryTypeEnum::UDP)),
        })
        .collect();
    ports.sort_by_key(|p| (p.private, p.public));
    ports.dedup_by_key(|p| (p.private, p.public, p.udp));
    let volumes = c
        .mounts
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.typ.as_deref() == Some("volume"))
        .filter_map(|m| Some((m.name?, m.destination.unwrap_or_default())))
        .collect();
    Container {
        id: c.id.unwrap_or_default(),
        name,
        image: c.image.unwrap_or_default(),
        state: State::from_api(c.state.as_ref()),
        status: c.status.unwrap_or_default(),
        created: c.created.unwrap_or(0),
        ports,
        project: labels.get("com.docker.compose.project").cloned(),
        service: labels.get("com.docker.compose.service").cloned(),
        working_dir: labels.get("com.docker.compose.project.working_dir").cloned(),
        config_files: labels.get("com.docker.compose.project.config_files").cloned(),
        volumes,
    }
}

/// Whether a container's `image` (as `docker ps` shows it: `nginx`, `nginx:1.27`, an ID)
/// names this image.
pub fn uses_image(image: &str, id: &str, tags: &[String]) -> bool {
    let bare = id.strip_prefix("sha256:").unwrap_or(id);
    let short = image.strip_prefix("sha256:").unwrap_or(image);
    if !short.is_empty() && short.len() >= 12 && bare.starts_with(short) {
        return true;
    }
    let tagged = if image.rsplit('/').next().is_some_and(|last| last.contains(':')) || image.contains('@') {
        image.to_string()
    } else {
        format!("{image}:latest")
    };
    tags.iter().any(|t| {
        t == &tagged
            || t.strip_prefix("docker.io/library/") == Some(&tagged)
            || t.strip_prefix("docker.io/") == Some(&tagged)
    })
}

/// Volume sizes from `/system/df` (it walks every volume, so it's asked for on demand).
pub async fn volume_sizes(docker: &Docker) -> Result<HashMap<String, u64>, DockerError> {
    let df = docker.df(None).await?;
    let mut out = HashMap::new();
    let items: Vec<serde_json::Value> = df.volume_usage.and_then(|u| u.items).unwrap_or_default();
    for v in items {
        let name = v.get("Name").and_then(|n| n.as_str());
        let size = v.pointer("/UsageData/Size").and_then(|s| s.as_i64());
        if let (Some(n), Some(s)) = (name, size)
            && s >= 0
        {
            out.insert(n.to_string(), s as u64);
        }
    }
    Ok(out)
}
