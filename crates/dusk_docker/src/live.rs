//! What the Docker view's Detail tab shows (SPEC §2.5): logs, stats, processes, inspect
//! sections and image layers, and the container / stack actions.

use std::collections::HashMap;

use bollard::Docker;
use bollard::models::ContainerStatsResponse;
use bollard::query_parameters::{
    LogsOptions, RemoveContainerOptions, RestartContainerOptions, StartContainerOptions, StatsOptions,
    StopContainerOptions,
};
use futures_util::{Stream, StreamExt};

use crate::client::DockerError;

// ---- stats ------------------------------------------------------------------------------------

/// One stats reading, already turned into rates where Docker gives counters.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// Percent of one CPU (200% = two full cores), like `docker stats`.
    pub cpu: f64,
    pub mem_used: u64,
    pub mem_limit: u64,
    /// Totals since the container started.
    pub net_rx: u64,
    pub net_tx: u64,
    pub blk_read: u64,
    pub blk_write: u64,
    pub pids: u64,
}

impl Sample {
    pub fn from_api(s: &ContainerStatsResponse) -> Self {
        let cpu = (|| {
            let now = s.cpu_stats.as_ref()?;
            let pre = s.precpu_stats.as_ref()?;
            let total = now.cpu_usage.as_ref()?.total_usage? as f64;
            let pre_total = pre.cpu_usage.as_ref().and_then(|u| u.total_usage).unwrap_or(0) as f64;
            let system = now.system_cpu_usage? as f64;
            let pre_system = pre.system_cpu_usage.unwrap_or(0) as f64;
            let cpus = now
                .online_cpus
                .map(f64::from)
                .or_else(|| now.cpu_usage.as_ref()?.percpu_usage.as_ref().map(|p| p.len() as f64))
                .unwrap_or(1.0);
            let (d_cpu, d_sys) = (total - pre_total, system - pre_system);
            (d_cpu > 0.0 && d_sys > 0.0).then(|| d_cpu / d_sys * cpus * 100.0)
        })()
        .unwrap_or(0.0);
        let (mem_used, mem_limit) = s
            .memory_stats
            .as_ref()
            .map(|m| {
                let usage = m.usage.unwrap_or(0);
                // Like the Docker CLI: page cache doesn't count (cgroup v2 `inactive_file`, v1 `cache`).
                let cache = m
                    .stats
                    .as_ref()
                    .and_then(|st| {
                        st.get("inactive_file").or_else(|| st.get("total_inactive_file")).or_else(|| st.get("cache"))
                    })
                    .copied()
                    .unwrap_or(0);
                (usage.saturating_sub(cache), m.limit.unwrap_or(0))
            })
            .unwrap_or_default();
        let (net_rx, net_tx) = s
            .networks
            .as_ref()
            .map(|n| n.values().fold((0, 0), |(r, t), v| (r + v.rx_bytes.unwrap_or(0), t + v.tx_bytes.unwrap_or(0))))
            .unwrap_or_default();
        let (blk_read, blk_write) = s
            .blkio_stats
            .as_ref()
            .and_then(|b| b.io_service_bytes_recursive.as_ref())
            .map(|entries| {
                entries.iter().fold((0, 0), |(r, w), e| match e.op.as_deref().map(str::to_ascii_lowercase).as_deref() {
                    Some("read") => (r + e.value.unwrap_or(0), w),
                    Some("write") => (r, w + e.value.unwrap_or(0)),
                    _ => (r, w),
                })
            })
            .unwrap_or_default();
        let pids = s.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);
        Sample { cpu, mem_used, mem_limit, net_rx, net_tx, blk_read, blk_write, pids }
    }
}

/// Live samples, about one a second, until the stream is dropped or the container stops.
pub fn stats(docker: &Docker, id: &str) -> impl Stream<Item = Result<Sample, DockerError>> + Send + 'static {
    docker
        .stats(id, Some(StatsOptions { stream: true, one_shot: false }))
        .map(|r| r.map(|s| Sample::from_api(&s)).map_err(DockerError::from))
}

/// One sample (Docker waits about a second to measure CPU).
pub async fn sample(docker: &Docker, id: &str) -> Result<Sample, DockerError> {
    let mut s = std::pin::pin!(docker.stats(id, Some(StatsOptions { stream: false, one_shot: false })));
    match s.next().await {
        Some(r) => Ok(Sample::from_api(&r?)),
        None => Err(DockerError::Api("no stats".into())),
    }
}

// ---- logs -------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub stderr: bool,
    /// RFC 3339 time Docker put in front, when asked for timestamps.
    pub time: Option<String>,
    pub text: String,
}

const MAX_LOG_LINE: usize = 64 * 1024;

/// The last `tail` lines, then (with `follow`) new ones as they're written.
pub fn logs(
    docker: &Docker,
    id: &str,
    tail: usize,
    follow: bool,
) -> impl Stream<Item = Result<LogLine, DockerError>> + Send + 'static {
    let options = LogsOptions {
        follow,
        stdout: true,
        stderr: true,
        timestamps: true,
        tail: tail.to_string(),
        ..Default::default()
    };
    let mut partial: HashMap<bool, (Vec<u8>, bool)> = HashMap::new();
    docker
        .logs(id, Some(options))
        .map(move |chunk| -> Vec<Result<LogLine, DockerError>> {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => return vec![Err(e.into())],
            };
            let (stderr, bytes) = match chunk {
                bollard::container::LogOutput::StdErr { message } => (true, message),
                bollard::container::LogOutput::StdOut { message }
                | bollard::container::LogOutput::Console { message }
                | bollard::container::LogOutput::StdIn { message } => (false, message),
            };
            let (buf, skipping) = partial.entry(stderr).or_default();
            let mut out = Vec::new();
            let mut slice: &[u8] = &bytes;
            while !slice.is_empty() {
                if *skipping {
                    if let Some(nl) = slice.iter().position(|b| *b == b'\n') {
                        *skipping = false;
                        slice = &slice[nl + 1..];
                    } else {
                        break;
                    }
                } else if let Some(nl) = slice.iter().position(|b| *b == b'\n') {
                    let take = nl.min(MAX_LOG_LINE.saturating_sub(buf.len()));
                    buf.extend_from_slice(&slice[..take]);
                    if take < nl {
                        buf.extend_from_slice(b" ... [truncated]");
                    }
                    out.push(Ok(parse_line(stderr, buf)));
                    buf.clear();
                    slice = &slice[nl + 1..];
                } else {
                    let room = MAX_LOG_LINE.saturating_sub(buf.len());
                    if slice.len() > room {
                        buf.extend_from_slice(&slice[..room]);
                        buf.extend_from_slice(b" ... [truncated]");
                        out.push(Ok(parse_line(stderr, buf)));
                        buf.clear();
                        *skipping = true;
                    } else {
                        buf.extend_from_slice(slice);
                    }
                    break;
                }
            }
            out
        })
        .flat_map(futures_util::stream::iter)
}

fn parse_line(stderr: bool, line: &[u8]) -> LogLine {
    let text = String::from_utf8_lossy(line).trim_end_matches('\r').to_string();
    // "2026-12-12T16:40:01.123456789Z message"
    match text.split_once(' ') {
        Some((t, rest)) if t.len() >= 20 && t.as_bytes()[4] == b'-' && t.contains('T') => {
            LogLine { stderr, time: Some(t.to_string()), text: rest.to_string() }
        }
        _ => LogLine { stderr, time: None, text },
    }
}

// ---- actions ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    /// Only stopped containers; the UI confirms first.
    Remove,
}

impl Action {
    pub fn verb(self) -> &'static str {
        match self {
            Action::Start => "Starting",
            Action::Stop => "Stopping",
            Action::Restart => "Restarting",
            Action::Pause => "Pausing",
            Action::Unpause => "Resuming",
            Action::Remove => "Removing",
        }
    }
}

pub async fn act(docker: &Docker, id: &str, action: Action) -> Result<(), DockerError> {
    match action {
        Action::Start => {
            docker.start_container(id, None::<StartContainerOptions>).await?;
        }
        Action::Stop => {
            docker.stop_container(id, None::<StopContainerOptions>).await?;
        }
        Action::Restart => docker.restart_container(id, None::<RestartContainerOptions>).await?,
        Action::Pause => docker.pause_container(id).await?,
        Action::Unpause => docker.unpause_container(id).await?,
        Action::Remove => {
            docker.remove_container(id, Some(RemoveContainerOptions { force: false, v: false, link: false })).await?
        }
    }
    Ok(())
}

// ---- processes --------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Top {
    pub titles: Vec<String>,
    pub processes: Vec<Vec<String>>,
}

pub async fn top(docker: &Docker, id: &str) -> Result<Top, DockerError> {
    let t = docker.top_processes(id, None::<bollard::query_parameters::TopOptions>).await?;
    Ok(Top { titles: t.titles.unwrap_or_default(), processes: t.processes.unwrap_or_default() })
}

// ---- inspect ----------------------------------------------------------------------------------

/// A titled list of key/value rows, for the Inspect sub-tabs.
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

impl Section {
    fn new(title: &str) -> Self {
        Section { title: title.into(), rows: Vec::new() }
    }
    fn row(&mut self, k: impl Into<String>, v: impl Into<String>) {
        let v = v.into();
        if !v.is_empty() {
            self.rows.push((k.into(), v));
        }
    }
}

/// Whether an environment variable's value should be hidden: names that look like secrets.
pub fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "pass",
        "secret",
        "token",
        "key",
        "auth",
        "credential",
        "private",
        "cookie",
        "session",
        "dsn",
        "database_url",
        "salt",
    ]
    .iter()
    .any(|w| n.contains(w))
}

pub const MASK: &str = "••••••";

fn env_rows(section: &mut Section, env: &[String]) {
    for e in env {
        let (k, v) = e.split_once('=').unwrap_or((e, ""));
        section.rows.push((k.to_string(), if secret_name(k) && !v.is_empty() { MASK.into() } else { v.to_string() }));
    }
}

pub async fn inspect_container(docker: &Docker, id: &str) -> Result<Vec<Section>, DockerError> {
    let c = docker.inspect_container(id, None).await?;
    let mut general = Section::new("Container");
    general.row("Name", c.name.as_deref().unwrap_or("").trim_start_matches('/'));
    general.row("ID", c.id.clone().unwrap_or_default());
    if let Some(config) = &c.config {
        general.row("Image", config.image.clone().unwrap_or_default());
        general.row("Command", config.cmd.clone().unwrap_or_default().join(" "));
        general.row("Entrypoint", config.entrypoint.clone().unwrap_or_default().join(" "));
        general.row("Working dir", config.working_dir.clone().unwrap_or_default());
        general.row("User", config.user.clone().unwrap_or_default());
    }
    if let Some(state) = &c.state {
        general.row("Status", state.status.map(|s| s.to_string()).unwrap_or_default());
        general.row("Started", state.started_at.clone().unwrap_or_default());
        if let Some(code) = state.exit_code.filter(|_| !state.running.unwrap_or(false)) {
            general.row("Exit code", code.to_string());
        }
        if let Some(h) = &state.health {
            general.row("Health", h.status.map(|s| s.to_string()).unwrap_or_default());
        }
    }
    general.row("Restart count", c.restart_count.map(|n| n.to_string()).unwrap_or_default());
    let mut sections = vec![general];

    let mut ports = Section::new("Ports");
    if let Some(map) = c.network_settings.as_ref().and_then(|n| n.ports.as_ref()) {
        let mut keys: Vec<_> = map.keys().collect();
        keys.sort();
        for k in keys {
            let to = map[k]
                .as_ref()
                .map(|b| {
                    b.iter()
                        .map(|b| {
                            format!("{}:{}", b.host_ip.as_deref().unwrap_or(""), b.host_port.as_deref().unwrap_or(""))
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| "not published".into());
            ports.rows.push((k.clone(), to));
        }
    }
    sections.push(ports);

    let mut mounts = Section::new("Mounts");
    for m in c.mounts.clone().unwrap_or_default() {
        let from = m.name.clone().or(m.source.clone()).unwrap_or_default();
        let kind = m.typ.map(|t| t.to_string()).unwrap_or_default();
        let ro = if m.rw == Some(false) { " (read-only)" } else { "" };
        mounts.rows.push((m.destination.unwrap_or_default(), format!("{kind} {from}{ro}")));
    }
    sections.push(mounts);

    let mut env = Section::new("Environment");
    env_rows(&mut env, &c.config.as_ref().and_then(|c| c.env.clone()).unwrap_or_default());
    sections.push(env);

    if let Some(hc) = c.config.as_ref().and_then(|c| c.healthcheck.clone()) {
        let mut h = Section::new("Healthcheck");
        h.row("Test", hc.test.unwrap_or_default().join(" "));
        h.row("Interval", hc.interval.map(|n| format!("{}s", n / 1_000_000_000)).unwrap_or_default());
        sections.push(h);
    }

    let mut labels = Section::new("Labels");
    let mut l: Vec<_> = c.config.as_ref().and_then(|c| c.labels.clone()).unwrap_or_default().into_iter().collect();
    l.sort();
    labels.rows = l;
    sections.push(labels);
    sections.retain(|s| !s.rows.is_empty());
    Ok(sections)
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub created_by: String,
    pub size: u64,
    pub created: i64,
}

/// Image settings and its layers, newest first (like `docker history`).
pub async fn inspect_image(docker: &Docker, id: &str) -> Result<(Vec<Section>, Vec<Layer>), DockerError> {
    let (image, history) = tokio::try_join!(
        docker.inspect_image(id, None::<bollard::query_parameters::InspectImageOptions>),
        docker.image_history(id)
    )?;
    let mut general = Section::new("Image");
    general.row("ID", image.id.clone().unwrap_or_default());
    general.row("Tags", image.repo_tags.clone().unwrap_or_default().join(", "));
    general.row("Created", image.created.map(|d| d.to_string()).unwrap_or_default());
    general.row(
        "Platform",
        format!("{}/{}", image.os.clone().unwrap_or_default(), image.architecture.clone().unwrap_or_default()),
    );
    general.row("Size", image.size.map(|s| s.to_string()).unwrap_or_default());
    let mut sections = vec![general];
    if let Some(config) = &image.config {
        let mut run = Section::new("Runs");
        run.row("Entrypoint", config.entrypoint.clone().unwrap_or_default().join(" "));
        run.row("Command", config.cmd.clone().unwrap_or_default().join(" "));
        run.row("Working dir", config.working_dir.clone().unwrap_or_default());
        run.row("User", config.user.clone().unwrap_or_default());
        run.row("Exposed ports", config.exposed_ports.clone().unwrap_or_default().join(", "));
        run.row("Volumes", config.volumes.clone().unwrap_or_default().join(", "));
        sections.push(run);
        let mut env = Section::new("Environment");
        env_rows(&mut env, &config.env.clone().unwrap_or_default());
        sections.push(env);
        let mut labels = Section::new("Labels");
        let mut l: Vec<_> = config.labels.clone().unwrap_or_default().into_iter().collect();
        l.sort();
        labels.rows = l;
        sections.push(labels);
    }
    sections.retain(|s| !s.rows.is_empty());
    let layers = history
        .into_iter()
        .map(|h| Layer {
            created_by: h.created_by.trim_start_matches("/bin/sh -c #(nop) ").trim().to_string(),
            size: h.size.max(0) as u64,
            created: h.created,
        })
        .collect();
    Ok((sections, layers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_and_secret_names() {
        let l = parse_line(false, b"2026-12-12T16:40:01.123456789Z hello world\r");
        assert_eq!(l.time.as_deref(), Some("2026-12-12T16:40:01.123456789Z"));
        assert_eq!(l.text, "hello world");
        assert_eq!(parse_line(true, b"plain").time, None);
        assert!(secret_name("POSTGRES_PASSWORD") && secret_name("api_key") && secret_name("DATABASE_URL"));
        assert!(!secret_name("PATH") && !secret_name("NGINX_VERSION"));
        let mut s = Section::new("Env");
        env_rows(&mut s, &["A=1".into(), "DB_PASSWORD=hunter2".into(), "EMPTY_TOKEN=".into()]);
        assert_eq!(
            s.rows,
            [("A".into(), "1".into()), ("DB_PASSWORD".into(), MASK.into()), ("EMPTY_TOKEN".into(), "".into())]
        );
    }
}
