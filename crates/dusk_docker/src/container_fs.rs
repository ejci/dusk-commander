//! `DockerContainerFs` (`docker://<engine>/<container>/path`, SPEC §2.5).
//!
//! * Listing and stat of a running container: one `sh` probe per folder over `bollard` exec.
//!   GNU `find -printf` when the container has it (one process, every field), else a BusyBox
//!   path: a shell glob (any name, newlines included) and `stat -c` per entry. Records are
//!   NUL-separated, so names with spaces and newlines survive.
//! * Files: Docker's Archive API, for the one file asked for — never a folder.
//! * Stopped containers: the Archive API still stats and reads known paths; folders list the
//!   entries `docker diff` reports (what changed since the image), with a note saying so.
//! * Shell-less (distroless) containers: like stopped ones.
//!
//! Writes (running containers with a shell): `mkdir`, `mv`, `rm`, `ln`, `chmod`, `touch` over
//! exec with argv arrays; file contents are uploaded as a one-entry tar.
//!
//! The same code serves volumes (`DockerVolumeFs`): a helper container mounts the volume at
//! `/duskc-volume`, and `prefix` maps location paths onto it.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::ops::Range;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bollard::Docker;
use bollard::query_parameters::{ContainerArchiveInfoOptions, DownloadFromContainerOptions, UploadToContainerOptions};
use bytes::Bytes;
use dusk_vfs::{
    CopyPolicy, CopyProgress, DeletePolicy, DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, MetadataUpdate,
    RemoveOutcome, TransferOutcome, VfsCapabilities, VfsError, VfsPath, VfsUri, WritableFs, WriteOptions,
};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::client::{DockerError, Engines};
use crate::exec;

const PROBE: &str = r#"m=$1; d=$2
if find / -maxdepth 0 -printf "" >/dev/null 2>&1; then
  if [ "$m" = list ]; then exec find "$d" -mindepth 1 -maxdepth 1 -printf 'G%y\0%s\0%T@\0%m\0%Y\0%f\0%l\0'
  else exec find "$d" -maxdepth 0 -printf 'G%y\0%s\0%T@\0%m\0%Y\0%f\0%l\0'; fi
fi
one() {
  s=$(stat -c '%f %s %Y' -- "$1" 2>/dev/null) || return 0
  t=; k=
  if [ -L "$1" ]; then t=$(readlink -- "$1"); if [ -d "$1" ]; then k=d; elif [ -e "$1" ]; then k=f; else k=N; fi; fi
  printf 'B%s\0%s\0%s\0%s\0' "$s" "$2" "$t" "$k"
}
if [ "$m" = list ]; then
  [ -e "$d" ] || { echo "$d: No such file or directory" >&2; exit 2; }
  [ -d "$d" ] || { echo "$d: Not a directory" >&2; exit 2; }
  cd -- "$d" 2>/dev/null || { echo "$d: Permission denied" >&2; exit 2; }
  for f in .[!.]* ..?* *; do if [ -e "$f" ] || [ -L "$f" ]; then one "$f" "$f"; fi; done
else
  if [ -e "$d" ] || [ -L "$d" ]; then one "$d" x; else echo "$d: No such file or directory" >&2; exit 2; fi
fi
"#;

/// How listing works in this container, learnt on first use.
const UNKNOWN: u8 = 0;
const SHELL: u8 = 1;
/// No shell, or not running: Archive API and `docker diff` only.
const NO_SHELL: u8 = 2;

pub struct ContainerFs {
    docker: tokio::sync::OnceCell<Docker>,
    /// Where to get the client from, when not given one.
    engines: Option<(Arc<Engines>, String)>,
    container: String,
    /// Prepended to location paths (`/duskc-volume` for volumes); empty for containers.
    prefix: Vec<u8>,
    writable: bool,
    mode: AtomicU8,
    key: String,
}

impl ContainerFs {
    pub fn new(docker: Docker, engine: &str, container: &str) -> Arc<Self> {
        Arc::new(Self {
            docker: tokio::sync::OnceCell::new_with(Some(docker)),
            engines: None,
            container: container.into(),
            prefix: Vec::new(),
            writable: true,
            mode: AtomicU8::new(UNKNOWN),
            key: format!("docker://{engine}/{container}"),
        })
    }

    /// A read-only view of `mount` inside `container` (the volume helper).
    pub fn mounted(docker: Docker, key: String, container: &str, mount: &str) -> Arc<Self> {
        Arc::new(Self {
            docker: tokio::sync::OnceCell::new_with(Some(docker)),
            engines: None,
            container: container.into(),
            prefix: mount.as_bytes().to_vec(),
            writable: false,
            mode: AtomicU8::new(UNKNOWN),
            key,
        })
    }

    /// A container on `engine`, connected on first use.
    pub fn lazy(engines: Arc<Engines>, engine: &str, container: &str) -> Arc<Self> {
        Arc::new(Self {
            docker: tokio::sync::OnceCell::new(),
            engines: Some((engines, engine.to_string())),
            container: container.into(),
            prefix: Vec::new(),
            writable: true,
            mode: AtomicU8::new(UNKNOWN),
            key: format!("docker://{engine}/{container}"),
        })
    }

    async fn docker(&self) -> Result<&Docker, VfsError> {
        self.docker
            .get_or_try_init(|| async {
                let (engines, name) = self.engines.as_ref().ok_or(VfsError::Unsupported)?;
                engines.named(name).await.map(|(_, d)| d).map_err(|e| VfsError::Connection(e.to_string()))
            })
            .await
    }

    /// The path inside the container, as exec and the Archive API want it (UTF-8),
    /// lexically normalized so `..` never climbs above `/` (or above `self.prefix`).
    fn inner(&self, uri: &VfsUri) -> Result<String, VfsError> {
        let raw = uri.path().as_bytes();
        if raw.contains(&0) {
            return Err(VfsError::PermissionDenied { hint: None });
        }
        let clean = normalize_abs_bytes(raw);
        let mut p = self.prefix.clone();
        // Under a prefix (a mounted volume), the root is the prefix itself.
        if self.prefix.is_empty() || clean != b"/" {
            p.extend_from_slice(&clean);
        }
        if p.is_empty() {
            p.push(b'/');
        }
        String::from_utf8(p).map_err(|_| VfsError::Other("this path isn't valid UTF-8, which Docker requires".into()))
    }

    async fn probe(&self, mode: &str, path: &str, cancel: &CancellationToken) -> Result<Option<Vec<u8>>, VfsError> {
        if self.mode.load(Ordering::Relaxed) == NO_SHELL {
            return Ok(None);
        }
        let out =
            exec::run(self.docker().await?, &self.container, &["sh", "-c", PROBE, "duskc", mode, path], cancel).await;
        let out = match out {
            Ok(o) => o,
            Err(DockerError::Api(m)) if m == "cancelled" => return Err(VfsError::Cancelled),
            Err(e @ DockerError::NotFound(_)) => return Err(VfsError::Connection(e.to_string())),
            Err(DockerError::Api(m)) if m.contains("is not running") || m.contains("is paused") => {
                return Ok(None);
            }
            Err(e) => return Err(VfsError::Connection(e.to_string())),
        };
        // 126/127: no `sh` (distroless) — the engine reports the failed exec this way.
        if matches!(out.code, Some(126 | 127)) || (out.code.is_none() && out.stdout.is_empty()) {
            self.mode.store(NO_SHELL, Ordering::Relaxed);
            return Ok(None);
        }
        self.mode.store(SHELL, Ordering::Relaxed);
        if !out.ok() && out.stdout.is_empty() {
            return Err(error_from(&out.stderr_text()));
        }
        Ok(Some(out.stdout))
    }

    async fn archive_stat(&self, path: &str) -> Result<bollard::container::PathStatResponse, VfsError> {
        self.docker()
            .await?
            .get_container_archive_info(&self.container, Some(ContainerArchiveInfoOptions { path: path.into() }))
            .await
            .map_err(|e| match DockerError::from(e) {
                DockerError::NotFound(_) => VfsError::NotFound,
                e => VfsError::Connection(e.to_string()),
            })
    }

    /// Children of `dir` from `docker diff` (for containers we can't exec in).
    async fn diff_children(&self, dir: &str, cancel: &CancellationToken) -> Result<Vec<DirEntry>, VfsError> {
        let changes = self
            .docker()
            .await?
            .container_changes(&self.container)
            .await
            .map_err(|e| VfsError::Connection(DockerError::from(e).to_string()))?
            .unwrap_or_default();
        let base = if dir.ends_with('/') { dir.to_string() } else { format!("{dir}/") };
        let mut names: BTreeMap<String, ()> = BTreeMap::new();
        for c in changes {
            if matches!(c.kind, bollard::models::ChangeType::_2) {
                continue; // deleted
            }
            if let Some(rest) = c.path.strip_prefix(&base)
                && let Some(first) = rest.split('/').next().filter(|f| !f.is_empty())
            {
                names.insert(first.to_string(), ());
            }
        }
        let mut out = Vec::new();
        for name in names.into_keys().take(2000) {
            if cancel.is_cancelled() {
                return Err(VfsError::Cancelled);
            }
            if let Ok(st) = self.archive_stat(&format!("{base}{name}")).await {
                out.push(DirEntry {
                    name: VfsPath::from_bytes(name.as_bytes()),
                    meta: meta_from_stat(&st, name.as_bytes()),
                });
            }
        }
        Ok(out)
    }

    /// Runs a write command; maps the usual failures.
    async fn write_cmd(&self, argv: &[&str], cancel: &CancellationToken) -> Result<(), VfsError> {
        if !self.writable {
            return Err(VfsError::Unsupported);
        }
        let out = exec::run(self.docker().await?, &self.container, argv, cancel)
            .await
            .map_err(|e| VfsError::Connection(e.to_string()))?;
        if out.ok() { Ok(()) } else { Err(error_from(&out.stderr_text())) }
    }

    /// Reads `path`, following symlinks (the Archive API returns a link itself).
    async fn download(&self, mut path: String) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        for _ in 0..16 {
            let st = self.archive_stat(&path).await?;
            if st.file_mode & (1 << 31) != 0 {
                return Err(VfsError::IsADirectory);
            }
            if st.file_mode & (1 << 27) != 0 && !st.link_target.is_empty() {
                path = resolve_link(&path, &st.link_target);
                if !self.prefix.is_empty() {
                    let prefix = std::str::from_utf8(&self.prefix).unwrap_or("");
                    if !prefix.is_empty() && path != prefix && !path.starts_with(&format!("{prefix}/")) {
                        return Err(VfsError::PermissionDenied { hint: None });
                    }
                }
                continue;
            }
            let stream = self
                .docker()
                .await?
                .download_from_container(&self.container, Some(DownloadFromContainerOptions { path: path.clone() }));
            return Ok(Box::new(single_file_reader(stream)));
        }
        Err(VfsError::Other("too many symbolic links".into()))
    }
}

fn resolve_link(path: &str, target: &str) -> String {
    if target.starts_with('/') {
        return target.to_string();
    }
    let parent = path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    let mut parts: Vec<&str> = parent.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

fn error_from(stderr: &str) -> VfsError {
    let s = stderr.to_ascii_lowercase();
    if s.contains("no such file") {
        VfsError::NotFound
    } else if s.contains("permission denied") || s.contains("read-only file system") {
        VfsError::PermissionDenied { hint: None }
    } else if s.contains("file exists") || s.contains("already exists") {
        VfsError::AlreadyExists
    } else if s.contains("not a directory") {
        VfsError::NotADirectory
    } else if s.contains("is a directory") {
        VfsError::IsADirectory
    } else {
        VfsError::Other(stderr.to_string().into())
    }
}

fn time(secs: f64) -> Option<SystemTime> {
    (secs.is_finite() && secs >= 0.0).then(|| UNIX_EPOCH + Duration::from_secs_f64(secs))
}

/// Parses the probe's NUL-separated records.
pub(crate) fn parse_probe(out: &[u8]) -> Vec<DirEntry> {
    let mut fields = out.split(|b| *b == 0);
    let mut entries = Vec::new();
    while let Some(first) = fields.next() {
        match first.first() {
            Some(b'G') if first.len() == 2 => {
                let ty = first[1];
                let mut next = || fields.next().unwrap_or_default();
                let (size, mtime, mode, target_ty, name, link) = (next(), next(), next(), next(), next(), next());
                let num = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|s| s.parse::<f64>().ok());
                let kind = match ty {
                    b'f' => EntryKind::File,
                    b'd' => EntryKind::Dir,
                    b'l' => EntryKind::Symlink {
                        target: VfsPath::from_bytes(link),
                        target_is_dir: match target_ty {
                            b"d" => Some(true),
                            b"N" | b"L" => None,
                            _ => Some(false),
                        },
                    },
                    _ => EntryKind::Other,
                };
                entries.push(DirEntry {
                    name: VfsPath::from_bytes(name),
                    meta: EntryMeta {
                        size: (kind == EntryKind::File).then(|| num(size).unwrap_or(0.0) as u64),
                        kind,
                        modified: num(mtime).and_then(time),
                        created: None,
                        permissions: std::str::from_utf8(mode).ok().and_then(|m| u32::from_str_radix(m, 8).ok()),
                        hidden: name.first() == Some(&b'.'),
                        dataless: false,
                    },
                });
            }
            Some(b'B') => {
                let stat = std::str::from_utf8(&first[1..]).unwrap_or_default().to_string();
                let mut next = || fields.next().unwrap_or_default();
                let (name, link, link_kind) = (next(), next(), next());
                let mut it = stat.split(' ');
                let raw = it.next().and_then(|m| u32::from_str_radix(m, 16).ok()).unwrap_or(0);
                let size = it.next().and_then(|s| s.parse::<u64>().ok());
                let mtime = it.next().and_then(|s| s.parse::<f64>().ok()).and_then(time);
                let kind = match raw & 0o170000 {
                    0o100000 => EntryKind::File,
                    0o040000 => EntryKind::Dir,
                    0o120000 => EntryKind::Symlink {
                        target: VfsPath::from_bytes(link),
                        target_is_dir: match link_kind {
                            b"d" => Some(true),
                            b"N" => None,
                            _ => Some(false),
                        },
                    },
                    _ => EntryKind::Other,
                };
                entries.push(DirEntry {
                    name: VfsPath::from_bytes(name),
                    meta: EntryMeta {
                        size: if kind == EntryKind::File { size } else { None },
                        kind,
                        modified: mtime,
                        created: None,
                        permissions: Some(raw & 0o7777),
                        hidden: name.first() == Some(&b'.'),
                        dataless: false,
                    },
                });
            }
            _ => {}
        }
    }
    entries
}

fn meta_from_stat(st: &bollard::container::PathStatResponse, name: &[u8]) -> EntryMeta {
    let mode = st.file_mode;
    let kind = if mode & (1 << 31) != 0 {
        EntryKind::Dir
    } else if mode & (1 << 27) != 0 {
        EntryKind::Symlink { target: VfsPath::from_bytes(st.link_target.as_bytes()), target_is_dir: None }
    } else if mode & (0b1111 << 23) != 0 || mode & (1 << 21) != 0 {
        EntryKind::Other
    } else {
        EntryKind::File
    };
    EntryMeta {
        size: (kind == EntryKind::File).then_some(st.size.max(0) as u64),
        kind,
        modified: st.modification_time.as_deref().and_then(chrono_like),
        created: None,
        permissions: Some(mode & 0o777),
        hidden: name.first() == Some(&b'.'),
        dataless: false,
    }
}

/// `2026-12-12T16:40:01.123456789Z` (or with a `+hh:mm` offset) to a time.
fn chrono_like(t: &str) -> Option<SystemTime> {
    let (date, rest) = t.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let (clock, offset) = match rest.find(['Z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "Z"),
    };
    let mut c = clock.split(':');
    let (h, mi) = (c.next()?.parse::<i64>().ok()?, c.next()?.parse::<i64>().ok()?);
    let sec: f64 = c.next()?.parse().ok()?;
    let off = if offset == "Z" || offset.is_empty() {
        0
    } else {
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let mut o = offset[1..].split(':');
        sign * (o.next()?.parse::<i64>().ok()? * 3600 + o.next().and_then(|m| m.parse::<i64>().ok()).unwrap_or(0) * 60)
    };
    // Days from civil (Howard Hinnant).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 - off;
    time(secs as f64 + sec)
}

/// The content of the one file in a Docker archive stream.
fn single_file_reader(
    stream: impl futures_util::Stream<Item = Result<Bytes, bollard::errors::Error>> + Send + 'static,
) -> impl AsyncRead + Send + Unpin {
    let (mut tx, rx) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let mut stream = Box::pin(stream);
        let mut buf: Vec<u8> = Vec::new();
        let mut remaining: Option<u64> = None;
        let mut long_skip: u64 = 0;
        'outer: while let Some(chunk) = stream.next().await {
            let Ok(chunk) = chunk else { break };
            buf.extend_from_slice(&chunk);
            loop {
                if let Some(rem) = remaining {
                    let take = (rem as usize).min(buf.len());
                    if take > 0 && tx.write_all(&buf[..take]).await.is_err() {
                        break 'outer;
                    }
                    buf.drain(..take);
                    let rem = rem - take as u64;
                    remaining = Some(rem);
                    if rem == 0 {
                        break 'outer;
                    }
                    break;
                }
                if long_skip > 0 {
                    let take = (long_skip as usize).min(buf.len());
                    buf.drain(..take);
                    long_skip -= take as u64;
                    if long_skip > 0 {
                        break;
                    }
                }
                if buf.len() < 512 {
                    break;
                }
                let header: Vec<u8> = buf.drain(..512).collect();
                if header.iter().all(|b| *b == 0) {
                    break 'outer;
                }
                let size = octal(&header[124..136]);
                match header[156] {
                    // PAX / GNU long-name headers: skip their data (padded to 512).
                    b'x' | b'g' | b'L' | b'K' => long_skip = size.div_ceil(512) * 512,
                    _ => remaining = Some(size),
                }
                if remaining == Some(0) {
                    break 'outer;
                }
            }
        }
        let _ = tx.shutdown().await;
    });
    rx
}

fn octal(field: &[u8]) -> u64 {
    // Large sizes use base-256 (high bit set).
    if field[0] & 0x80 != 0 {
        return field[1..].iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
    }
    field
        .iter()
        .take_while(|b| **b != 0)
        .filter(|b| (b'0'..=b'7').contains(*b))
        .fold(0u64, |acc, b| acc * 8 + u64::from(b - b'0'))
}

/// Tar headers (with GNU `@LongLink` when `name` is long) for one regular file of `size` bytes.
fn one_file_tar_header(name: &str, size: u64, mode: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(1024);
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    if name_bytes.len() > 99 {
        // GNU long name.
        let mut long = [0u8; 512];
        long[..13].copy_from_slice(b"././@LongLink");
        write_octal(&mut long[100..108], 0o644);
        write_octal(&mut long[108..116], 0);
        write_octal(&mut long[116..124], 0);
        write_octal(&mut long[124..136], name_bytes.len() as u64 + 1);
        write_octal(&mut long[136..148], 0);
        long[156] = b'L';
        long[257..263].copy_from_slice(b"ustar ");
        long[263..265].copy_from_slice(b" \0");
        checksum(&mut long);
        out.extend_from_slice(&long);
        out.extend_from_slice(name_bytes);
        out.push(0);
        out.resize(out.len().div_ceil(512) * 512, 0);
        header[..99].copy_from_slice(&name_bytes[..99]);
    } else {
        header[..name_bytes.len()].copy_from_slice(name_bytes);
    }
    write_octal(&mut header[100..108], u64::from(mode));
    write_octal(&mut header[108..116], 0);
    write_octal(&mut header[116..124], 0);
    write_octal(&mut header[124..136], size);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    write_octal(&mut header[136..148], now);
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar ");
    header[263..265].copy_from_slice(b" \0");
    checksum(&mut header);
    out.extend_from_slice(&header);
    out
}

/// A tar holding one regular file `name` with `data` (used in tests).
#[cfg(test)]
fn one_file_tar(name: &str, data: &[u8], mode: u32) -> Vec<u8> {
    let mut out = one_file_tar_header(name, data.len() as u64, mode);
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out.extend_from_slice(&[0u8; 1024]);
    out
}

fn write_octal(field: &mut [u8], value: u64) {
    let max_octal = (1u64 << ((field.len() - 1) * 3)) - 1;
    if value <= max_octal {
        let s = format!("{:0width$o}\0", value, width = field.len() - 1);
        field.copy_from_slice(&s.as_bytes()[s.len() - field.len()..]);
    } else {
        field.fill(0);
        field[0] = 0x80;
        let be = value.to_be_bytes();
        let start = field.len() - be.len();
        field[start..].copy_from_slice(&be);
    }
}

fn checksum(header: &mut [u8; 512]) {
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
    let s = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(s.as_bytes());
}

const INLINE_UPLOAD_LIMIT: usize = 256 * 1024;
static NEXT_UPLOAD_TMP: AtomicU64 = AtomicU64::new(0);

struct TempSpool {
    file: std::fs::File,
    path: PathBuf,
}

impl Drop for TempSpool {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

enum UploadSink {
    Inline(Vec<u8>),
    Spool { spool: TempSpool, len: u64 },
}

enum UploadStreamState {
    Header { header: Option<Bytes>, inline: Option<Bytes>, file: Option<(tokio::fs::File, PathBuf)>, trailer: usize },
    Inline { data: Option<Bytes>, trailer: usize },
    File { file: tokio::fs::File, _path: SpoolPathGuard, trailer: usize },
    Trailer(usize),
    Done,
}

struct SpoolPathGuard(PathBuf);

impl Drop for SpoolPathGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Streams a file into a one-entry tar without holding huge files twice in memory.
struct Upload {
    sink: Option<UploadSink>,
    docker: Docker,
    container: String,
    dir: String,
    name: String,
    mode: u32,
    pending: Option<std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<()>> + Send>>>,
}

impl AsyncWrite for Upload {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let Some(sink) = self.sink.as_mut() else {
            return std::task::Poll::Ready(Err(std::io::Error::other("upload already finalized")));
        };
        match sink {
            UploadSink::Inline(data) if data.len().saturating_add(buf.len()) <= INLINE_UPLOAD_LIMIT => {
                data.extend_from_slice(buf);
                std::task::Poll::Ready(Ok(buf.len()))
            }
            UploadSink::Inline(data) => {
                let path = std::env::temp_dir().join(format!(
                    "duskc-up-{}-{}.tmp",
                    std::process::id(),
                    NEXT_UPLOAD_TMP.fetch_add(1, Ordering::Relaxed)
                ));
                let mut file =
                    match std::fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&path) {
                        Ok(f) => f,
                        Err(e) => return std::task::Poll::Ready(Err(e)),
                    };
                if let Err(e) = file.write_all(data).and_then(|_| file.write_all(buf)) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return std::task::Poll::Ready(Err(e));
                }
                let len = (data.len() + buf.len()) as u64;
                *sink = UploadSink::Spool { spool: TempSpool { file, path }, len };
                std::task::Poll::Ready(Ok(buf.len()))
            }
            UploadSink::Spool { spool, len } => {
                if let Err(e) = spool.file.write_all(buf) {
                    return std::task::Poll::Ready(Err(e));
                }
                *len = len.saturating_add(buf.len() as u64);
                std::task::Poll::Ready(Ok(buf.len()))
            }
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if let Some(UploadSink::Spool { spool, .. }) = self.sink.as_mut() {
            return std::task::Poll::Ready(spool.file.flush());
        }
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pending.is_none() {
            let sink = self.sink.take().unwrap_or_else(|| UploadSink::Inline(Vec::new()));
            let state = match sink {
                UploadSink::Inline(data) => {
                    let size = data.len() as u64;
                    let header = Bytes::from(one_file_tar_header(&self.name, size, self.mode));
                    let pad = ((512 - (size % 512)) % 512) as usize;
                    UploadStreamState::Header {
                        header: Some(header),
                        inline: Some(Bytes::from(data)),
                        file: None,
                        trailer: pad + 1024,
                    }
                }
                UploadSink::Spool { mut spool, len } => {
                    use std::io::Seek as _;
                    if let Err(e) = spool.file.flush().and_then(|_| spool.file.seek(std::io::SeekFrom::Start(0))) {
                        return std::task::Poll::Ready(Err(e));
                    }
                    // Duplicate into async file and disarm TempSpool drop by moving path into SpoolPathGuard.
                    let Ok(std_file) = spool.file.try_clone() else {
                        return std::task::Poll::Ready(Err(std::io::Error::other("clone temp upload failed")));
                    };
                    let path = std::mem::take(&mut spool.path);
                    let header = Bytes::from(one_file_tar_header(&self.name, len, self.mode));
                    let pad = ((512 - (len % 512)) % 512) as usize;
                    UploadStreamState::Header {
                        header: Some(header),
                        inline: None,
                        file: Some((tokio::fs::File::from_std(std_file), path)),
                        trailer: pad + 1024,
                    }
                }
            };
            let stream = futures_util::stream::try_unfold(state, |st| async move {
                match st {
                    UploadStreamState::Header { mut header, inline, file, trailer } => {
                        let bytes = header.take().unwrap_or_default();
                        let next = if let Some(data) = inline {
                            UploadStreamState::Inline { data: Some(data), trailer }
                        } else if let Some((file, path)) = file {
                            UploadStreamState::File { file, _path: SpoolPathGuard(path), trailer }
                        } else {
                            UploadStreamState::Trailer(trailer)
                        };
                        Ok::<_, std::io::Error>(Some((bytes, next)))
                    }
                    UploadStreamState::Inline { mut data, trailer } => {
                        let bytes = data.take().unwrap_or_default();
                        let next =
                            if trailer > 0 { UploadStreamState::Trailer(trailer) } else { UploadStreamState::Done };
                        Ok(Some((bytes, next)))
                    }
                    UploadStreamState::File { mut file, _path, trailer } => {
                        let mut buf = vec![0u8; 64 * 1024];
                        let n = file.read(&mut buf).await?;
                        if n == 0 {
                            let zeros = Bytes::from(vec![0u8; trailer]);
                            Ok(Some((zeros, UploadStreamState::Done)))
                        } else {
                            buf.truncate(n);
                            Ok(Some((Bytes::from(buf), UploadStreamState::File { file, _path, trailer })))
                        }
                    }
                    UploadStreamState::Trailer(rem) => {
                        if rem == 0 {
                            Ok(None)
                        } else {
                            Ok(Some((Bytes::from(vec![0u8; rem]), UploadStreamState::Done)))
                        }
                    }
                    UploadStreamState::Done => Ok(None),
                }
            });
            let (docker, container, dir) = (self.docker.clone(), self.container.clone(), self.dir.clone());
            self.pending = Some(Box::pin(async move {
                docker
                    .upload_to_container(
                        &container,
                        Some(UploadToContainerOptions { path: dir, ..Default::default() }),
                        bollard::body_try_stream(stream),
                    )
                    .await
                    .map_err(|e| std::io::Error::other(DockerError::from(e).to_string()))
            }));
        }
        self.pending.as_mut().unwrap().as_mut().poll(cx)
    }
}

#[async_trait::async_trait]
impl FileSystem for ContainerFs {
    fn listing_note(&self, _: &VfsUri) -> Option<String> {
        (self.mode.load(Ordering::Relaxed) == NO_SHELL && self.prefix.is_empty()).then(|| {
            "This container isn't running or has no shell, so folders show only what changed since its image. Known paths still open: use Open Path…".to_string()
        })
    }

    fn capabilities(&self, _: &VfsUri) -> VfsCapabilities {
        VfsCapabilities {
            seekable_read: false,
            atomic_rename: true,
            case_sensitive: true,
            symlinks: true,
            posix_permissions: true,
            supports_trash: false,
            mtime_precision: Duration::from_secs(1),
        }
    }

    fn instance_key(&self) -> &str {
        &self.key
    }

    async fn metadata(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<EntryMeta, VfsError> {
        let path = self.inner(uri)?;
        if let Some(out) = self.probe("one", &path, &cancel).await? {
            return parse_probe(&out).pop().map(|e| e.meta).ok_or(VfsError::NotFound);
        }
        let st = self.archive_stat(&path).await?;
        let mut meta = meta_from_stat(&st, uri.path().file_name().unwrap_or_default().as_bytes());
        if let EntryKind::Symlink { target_is_dir, .. } = &mut meta.kind {
            *target_is_dir = self
                .archive_stat(&resolve_link(&path, &st.link_target))
                .await
                .ok()
                .map(|t| t.file_mode & (1 << 31) != 0);
        }
        Ok(meta)
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = self.inner(uri)?;
        let entries = match self.probe("list", &path, &cancel).await? {
            Some(out) => parse_probe(&out),
            None => self.diff_children(&path, &cancel).await?,
        };
        for batch in entries.chunks(500) {
            if tx.send(batch.to_vec()).await.is_err() {
                break;
            }
        }
        Ok(())
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        _cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        self.download(self.inner(uri)?).await
    }

    async fn read_range(&self, _: &VfsUri, _: Range<u64>, _: CancellationToken) -> Result<Bytes, VfsError> {
        Err(VfsError::Unsupported)
    }

    fn as_writable(&self) -> Option<&dyn WritableFs> {
        self.writable.then_some(self as &dyn WritableFs)
    }
}

#[async_trait::async_trait]
impl WritableFs for ContainerFs {
    async fn open_write(
        &self,
        uri: &VfsUri,
        opts: WriteOptions,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncWrite + Send + Unpin>, VfsError> {
        let path = self.inner(uri)?;
        let (dir, name) = path.rsplit_once('/').ok_or(VfsError::Unsupported)?;
        let dir = if dir.is_empty() { "/".to_string() } else { dir.to_string() };
        let existing = self.metadata(uri, cancel.clone()).await;
        let mode = match &existing {
            Ok(_) if opts.create_new => return Err(VfsError::AlreadyExists),
            Ok(m) if m.kind == EntryKind::Dir => return Err(VfsError::IsADirectory),
            Ok(m) => m.permissions.unwrap_or(0o644),
            Err(VfsError::NotFound) => 0o644,
            Err(e) => return Err(e.clone_kind()),
        };
        Ok(Box::new(Upload {
            sink: Some(UploadSink::Inline(Vec::new())),
            docker: self.docker().await?.clone(),
            container: self.container.clone(),
            dir,
            name: name.to_string(),
            mode,
            pending: None,
        }))
    }

    async fn create_dir(&self, uri: &VfsUri, recursive: bool, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = self.inner(uri)?;
        if recursive {
            self.write_cmd(&["mkdir", "-p", "--", &path], &cancel).await
        } else {
            self.write_cmd(&["mkdir", "--", &path], &cancel).await
        }
    }

    async fn create_symlink(&self, uri: &VfsUri, target: &VfsPath, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = self.inner(uri)?;
        let target = std::str::from_utf8(target.as_bytes()).map_err(|_| VfsError::Unsupported)?;
        self.write_cmd(&["ln", "-s", "--", target, &path], &cancel).await
    }

    async fn rename(&self, from: &VfsUri, to: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        let (a, b) = (self.inner(from)?, self.inner(to)?);
        // Never replace (a case-only rename can't happen: Linux file systems are case-sensitive).
        self.write_cmd(
            &[
                "sh",
                "-c",
                r#"if [ -e "$2" ] || [ -L "$2" ]; then echo "$2: File exists" >&2; exit 1; fi; exec mv -- "$1" "$2""#,
                "duskc",
                &a,
                &b,
            ],
            &cancel,
        )
        .await
    }

    async fn remove(
        &self,
        uri: &VfsUri,
        policy: DeletePolicy,
        cancel: CancellationToken,
    ) -> Result<RemoveOutcome, VfsError> {
        if policy == DeletePolicy::Trash {
            return Err(VfsError::Unsupported);
        }
        let path = self.inner(uri)?;
        let prefix = std::str::from_utf8(&self.prefix).unwrap_or("");
        if path == "/" || path.is_empty() || (!prefix.is_empty() && path == prefix) {
            return Err(VfsError::PermissionDenied { hint: None });
        }
        self.write_cmd(&["rm", "-rf", "--", &path], &cancel).await?;
        Ok(RemoveOutcome::default())
    }

    async fn remove_empty_dir(&self, uri: &VfsUri, cancel: CancellationToken) -> Result<(), VfsError> {
        let path = self.inner(uri)?;
        let prefix = std::str::from_utf8(&self.prefix).unwrap_or("");
        if path == "/" || path.is_empty() || (!prefix.is_empty() && path == prefix) {
            return Err(VfsError::PermissionDenied { hint: None });
        }
        self.write_cmd(&["rmdir", "--", &path], &cancel).await
    }

    async fn set_metadata(
        &self,
        uri: &VfsUri,
        meta: &MetadataUpdate,
        cancel: CancellationToken,
    ) -> Result<(), VfsError> {
        let path = self.inner(uri)?;
        if let Some(p) = meta.permissions {
            self.write_cmd(&["chmod", &format!("{:o}", p & 0o7777), "--", &path], &cancel).await?;
        }
        if let Some(m) = meta.modified {
            let secs = m.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            // `touch -d @secs` works on GNU and BusyBox.
            self.write_cmd(&["touch", "-h", "-d", &format!("@{secs}"), "--", &path], &cancel).await?;
        }
        Ok(())
    }

    async fn copy_within(
        &self,
        _: &VfsUri,
        _: &VfsUri,
        _: CopyPolicy,
        _: Arc<CopyProgress>,
        _: CancellationToken,
    ) -> Result<TransferOutcome, VfsError> {
        Err(VfsError::Unsupported)
    }
}

pub(crate) fn normalize_abs_bytes(raw: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for seg in raw.split(|b| *b == b'/') {
        match seg {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::with_capacity(raw.len() + 1);
    for p in parts {
        out.push(b'/');
        out.extend_from_slice(p);
    }
    out
}

trait CloneKind {
    fn clone_kind(&self) -> VfsError;
}

impl CloneKind for VfsError {
    fn clone_kind(&self) -> VfsError {
        match self {
            VfsError::NotFound => VfsError::NotFound,
            VfsError::PermissionDenied { .. } => VfsError::PermissionDenied { hint: None },
            VfsError::Cancelled => VfsError::Cancelled,
            VfsError::Connection(m) => VfsError::Connection(m.clone()),
            other => VfsError::Other(other.to_string().into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_probe_forms() {
        let mut gnu = Vec::new();
        gnu.extend_from_slice(b"Gf\x00120\x001700000000.5\x00644\x00f\x00a b\nc\x00\x00");
        gnu.extend_from_slice(b"Gl\x000\x001700000000\x00777\x00d\x00lib\x00usr/lib\x00");
        let e = parse_probe(&gnu);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].name.as_bytes(), b"a b\nc");
        assert_eq!(e[0].meta.size, Some(120));
        assert_eq!(e[0].meta.permissions, Some(0o644));
        assert!(e[1].meta.is_dir_like());
        let busy = b"B81a4 5 1700000000\x00.env\x00\x00\x00Ba1ff 7 1700000000\x00x\x00/gone\x00N\x00";
        let e = parse_probe(busy);
        assert_eq!(e.len(), 2);
        assert!(e[0].meta.hidden && e[0].meta.size == Some(5) && e[0].meta.kind == EntryKind::File);
        assert!(matches!(&e[1].meta.kind, EntryKind::Symlink { target_is_dir: None, .. }));
    }

    #[test]
    fn links_tar_and_times() {
        assert_eq!(resolve_link("/usr/bin/x", "../lib/y"), "/usr/lib/y");
        assert_eq!(resolve_link("/a", "/etc/z"), "/etc/z");
        let tar = one_file_tar("hello.txt", b"hi", 0o600);
        let mut a = tar::Archive::new(&tar[..]);
        let mut entries = a.entries().unwrap();
        let mut e = entries.next().unwrap().unwrap();
        assert_eq!(e.path().unwrap().to_str(), Some("hello.txt"));
        let mut s = String::new();
        std::io::Read::read_to_string(&mut e, &mut s).unwrap();
        assert_eq!(s, "hi");
        let long = "n".repeat(150);
        let tar = one_file_tar(&long, b"x", 0o644);
        let mut a = tar::Archive::new(&tar[..]);
        assert_eq!(a.entries().unwrap().next().unwrap().unwrap().path().unwrap().to_str(), Some(long.as_str()));
        let t = chrono_like("1970-01-02T00:00:01.5Z").unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs_f64(), 86401.5);
        let t = chrono_like("2024-03-01T01:00:00+01:00").unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1709251200);
    }
}
