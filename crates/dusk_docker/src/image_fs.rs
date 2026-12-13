//! `DockerImageFs` (`docker-image://<engine>/<image-id>/path`, SPEC §2.5), read-only.
//!
//! The image is read without creating or starting anything: `GET /images/{id}/get` streams
//! the image tarball, whose layer blobs are written (decompressed when the engine stores them
//! gzip- or zstd-compressed) to the scratch cache. The layers are then indexed and merged in
//! order, applying OCI whiteouts (`.wh.<name>` deletes, `.wh..wh..opq` hides lower content).
//! File data is read straight from the cached layer tars, so reads are seekable.
//!
//! The cache is bounded by `archives.scratch_cache_mb`, shared with archives: least recently
//! used images go first. A finished export is marked `complete` and reused on later opens
//! (and after restarts), so an image is written to disk once.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use dusk_vfs::{
    DirBatchSender, DirEntry, EntryKind, EntryMeta, FileSystem, IndexProgress, VfsCapabilities, VfsError, VfsPath,
    VfsUri,
};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use crate::client::{DockerError, Engines};

#[derive(Debug, Clone)]
struct Node {
    meta: EntryMeta,
    /// (layer, offset, size) for regular files.
    data: Option<(usize, u64, u64)>,
}

pub struct ImageIndex {
    layers: Vec<PathBuf>,
    nodes: BTreeMap<Vec<u8>, Node>,
    children: HashMap<Vec<u8>, Vec<Vec<u8>>>,
}

impl ImageIndex {
    fn node(&self, path: &[u8]) -> Option<&Node> {
        self.nodes.get(path)
    }

    /// Follows symlinks (relative or absolute, inside the image) to the final node.
    fn resolve(&self, path: &[u8]) -> Option<(Vec<u8>, &Node)> {
        let mut path = normalize(path);
        for _ in 0..32 {
            // Resolve links in parent folders too, one component at a time.
            let mut done = Vec::new();
            let mut redirected = None;
            for comp in path.split(|b| *b == b'/').filter(|c| !c.is_empty()) {
                done.push(b'/');
                done.extend_from_slice(comp);
                if let Some(Node { meta: EntryMeta { kind: EntryKind::Symlink { target, .. }, .. }, .. }) =
                    self.nodes.get(&done)
                {
                    let base = parent(&done);
                    let mut next = join_link(&base, target.as_bytes());
                    let rest = &path[done.len()..];
                    next.extend_from_slice(rest);
                    redirected = Some(normalize(&next));
                    break;
                }
            }
            match redirected {
                Some(p) => path = p,
                None => {
                    return self
                        .nodes
                        .get(&path)
                        .map(|n| (path.clone(), n))
                        .or_else(|| (path == b"/").then(|| (path.clone(), self.nodes.get(b"/".as_slice()).unwrap())));
                }
            }
        }
        None
    }
}

fn parent(path: &[u8]) -> Vec<u8> {
    match path.iter().rposition(|b| *b == b'/') {
        Some(0) | None => b"/".to_vec(),
        Some(i) => path[..i].to_vec(),
    }
}

fn join_link(base: &[u8], target: &[u8]) -> Vec<u8> {
    if target.first() == Some(&b'/') {
        return target.to_vec();
    }
    let mut out = base.to_vec();
    if out.last() != Some(&b'/') {
        out.push(b'/');
    }
    out.extend_from_slice(target);
    out
}

/// `/a/./b/../c/` → `/a/c`; always absolute, no trailing slash (except the root).
fn normalize(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for c in path.split(|b| *b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::new();
    for p in parts {
        out.push(b'/');
        out.extend_from_slice(p);
    }
    out
}

fn dir_meta() -> EntryMeta {
    EntryMeta {
        kind: EntryKind::Dir,
        size: None,
        modified: None,
        created: None,
        permissions: Some(0o755),
        hidden: false,
        dataless: false,
    }
}

/// Merges `layers` (bottom first) into one tree.
fn build_index(layers: Vec<PathBuf>, cancel: &CancellationToken) -> Result<ImageIndex, VfsError> {
    let mut nodes: BTreeMap<Vec<u8>, Node> = BTreeMap::new();
    nodes.insert(b"/".to_vec(), Node { meta: dir_meta(), data: None });
    let remove_tree = |nodes: &mut BTreeMap<Vec<u8>, Node>, path: &[u8]| {
        nodes.remove(path);
        let mut prefix = path.to_vec();
        prefix.push(b'/');
        let doomed: Vec<Vec<u8>> =
            nodes.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).map(|(k, _)| k.clone()).collect();
        for k in doomed {
            nodes.remove(&k);
        }
    };
    for (li, layer) in layers.iter().enumerate() {
        let file = std::fs::File::open(layer).map_err(|e| VfsError::from_io(e, layer))?;
        let mut archive = tar::Archive::new(std::io::BufReader::with_capacity(1 << 16, file));
        let mut added: Vec<(Vec<u8>, Node)> = Vec::new();
        let mut opaque: Vec<Vec<u8>> = Vec::new();
        let mut deleted: Vec<Vec<u8>> = Vec::new();
        let mut links: Vec<(Vec<u8>, Vec<u8>, EntryMeta)> = Vec::new();
        for entry in archive.entries().map_err(|e| VfsError::Other(e.to_string().into()))? {
            if cancel.is_cancelled() {
                return Err(VfsError::Cancelled);
            }
            let entry = entry.map_err(|e| VfsError::Other(e.to_string().into()))?;
            let path = normalize(&entry.path_bytes());
            if path == b"/" {
                continue;
            }
            let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default().to_vec();
            if name == b".wh..wh..opq" {
                opaque.push(parent(&path));
                continue;
            }
            if let Some(gone) = name.strip_prefix(b".wh.") {
                let mut p = parent(&path);
                if p != b"/" {
                    p.push(b'/');
                } else {
                    p.clear();
                    p.push(b'/');
                }
                p.extend_from_slice(gone);
                deleted.push(normalize(&p));
                continue;
            }
            let header = entry.header();
            let size = header.size().unwrap_or(0);
            let modified = header.mtime().ok().map(|t| UNIX_EPOCH + Duration::from_secs(t));
            let permissions = header.mode().ok().map(|m| m & 0o7777);
            let hidden = name.first() == Some(&b'.');
            let meta =
                |kind| EntryMeta { kind, size: None, modified, created: None, permissions, hidden, dataless: false };
            match header.entry_type() {
                tar::EntryType::Directory => added.push((path, Node { meta: meta(EntryKind::Dir), data: None })),
                tar::EntryType::Symlink => {
                    let target = entry.link_name_bytes().map(|t| t.to_vec()).unwrap_or_default();
                    added.push((
                        path,
                        Node {
                            meta: meta(EntryKind::Symlink { target: VfsPath::from_bytes(target), target_is_dir: None }),
                            data: None,
                        },
                    ));
                }
                tar::EntryType::Link => {
                    let target = normalize(&entry.link_name_bytes().map(|t| t.to_vec()).unwrap_or_default());
                    links.push((path, target, meta(EntryKind::File)));
                }
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    let mut m = meta(EntryKind::File);
                    m.size = Some(size);
                    added.push((path, Node { meta: m, data: Some((li, entry.raw_file_position(), size)) }));
                }
                _ => added.push((path, Node { meta: meta(EntryKind::Other), data: None })),
            }
        }
        // Lower layers first lose what this one hides, then this layer's entries go on top.
        for dir in opaque {
            let keep = nodes.get(&dir).cloned();
            remove_tree(&mut nodes, &dir);
            if let Some(k) = keep {
                nodes.insert(dir, k);
            }
        }
        for gone in deleted {
            remove_tree(&mut nodes, &gone);
        }
        for (path, node) in added {
            if node.meta.kind != EntryKind::Dir {
                remove_tree(&mut nodes, &path);
            }
            nodes.insert(path, node);
        }
        for (path, target, mut meta) in links {
            if let Some(t) = nodes.get(&target).cloned() {
                meta.size = t.meta.size;
                nodes.insert(path, Node { meta, data: t.data });
            }
        }
    }
    // Folders a layer implies without listing them.
    let missing: Vec<Vec<u8>> = nodes
        .keys()
        .flat_map(|k| {
            let mut out = Vec::new();
            let mut p = parent(k);
            while p != b"/" {
                out.push(p.clone());
                p = parent(&p);
            }
            out
        })
        .filter(|p| !nodes.contains_key(p))
        .collect();
    for m in missing {
        nodes.entry(m).or_insert(Node { meta: dir_meta(), data: None });
    }
    let mut children: HashMap<Vec<u8>, Vec<Vec<u8>>> = HashMap::new();
    for k in nodes.keys().filter(|k| k.as_slice() != b"/") {
        children.entry(parent(k)).or_default().push(k.clone());
    }
    let mut index = ImageIndex { layers, nodes, children };
    // Where symlinks lead (for folder-like links).
    let links: Vec<Vec<u8>> = index
        .nodes
        .iter()
        .filter(|(_, n)| matches!(n.meta.kind, EntryKind::Symlink { .. }))
        .map(|(k, _)| k.clone())
        .collect();
    for k in links {
        let is_dir = index.resolve(&k).map(|(_, n)| n.meta.kind == EntryKind::Dir);
        if let Some(Node { meta: EntryMeta { kind: EntryKind::Symlink { target_is_dir, .. }, .. }, .. }) =
            index.nodes.get_mut(&k)
        {
            *target_is_dir = is_dir;
        }
    }
    Ok(index)
}

// ---- export into the scratch cache ------------------------------------------------------------

/// A sync reader over the export stream (the tar parser runs on a blocking thread).
struct ChannelReader {
    rx: tokio::sync::mpsc::Receiver<Result<Bytes, String>>,
    cur: Bytes,
    received: Arc<AtomicU64>,
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.cur.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(b)) => {
                    self.received.fetch_add(b.len() as u64, Ordering::Relaxed);
                    self.cur = b;
                }
                Some(Err(e)) => return Err(std::io::Error::other(e)),
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.cur.len());
        buf[..n].copy_from_slice(&self.cur[..n]);
        self.cur = self.cur.slice(n..);
        Ok(n)
    }
}

/// Writes the outer tar's entries to `dir`, decompressing compressed blobs, and returns the
/// layer files in order (from `manifest.json`). The cache makes room beforehand; the size
/// limit evicts other images rather than refusing this one.
fn unpack_export(reader: impl Read, dir: &Path, cancel: &CancellationToken) -> Result<Vec<PathBuf>, VfsError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let io = |e: std::io::Error| VfsError::Other(e.to_string().into());
    let mut archive = tar::Archive::new(reader);
    let mut manifest: Option<Vec<u8>> = None;
    let mut aliases: HashMap<String, String> = HashMap::new();
    let file_for = |name: &str| dir.join(name.replace('/', "_"));
    for entry in archive.entries().map_err(io)? {
        if cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let mut entry = entry.map_err(io)?;
        let name = String::from_utf8_lossy(&entry.path_bytes()).trim_start_matches("./").to_string();
        match entry.header().entry_type() {
            tar::EntryType::Symlink | tar::EntryType::Link => {
                if let Ok(Some(t)) = entry.link_name() {
                    let target = t.to_string_lossy().to_string();
                    let resolved = if entry.header().entry_type() == tar::EntryType::Symlink {
                        let base = name.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                        String::from_utf8_lossy(&normalize(
                            join_link(format!("/{base}").as_bytes(), target.as_bytes()).as_slice(),
                        ))
                        .trim_start_matches('/')
                        .to_string()
                    } else {
                        target
                    };
                    aliases.insert(name, resolved);
                }
                continue;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {}
            _ => continue,
        }
        if name == "manifest.json" {
            let mut v = Vec::new();
            entry.take(16 << 20).read_to_end(&mut v).map_err(io)?;
            manifest = Some(v);
            continue;
        }
        let mut head = [0u8; 4];
        let mut got = 0;
        while got < 4 {
            let n = entry.read(&mut head[got..]).map_err(io)?;
            if n == 0 {
                break;
            }
            got += n;
        }
        let rest = Read::chain(std::io::Cursor::new(head[..got].to_vec()), entry);
        let out = file_for(&name);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&out)
            .map_err(|e| VfsError::from_io(e, &out))?;
        let mut f = std::io::BufWriter::new(file);
        let mut src: Box<dyn Read> = if got >= 2 && head[..2] == [0x1f, 0x8b] {
            Box::new(flate2::read::GzDecoder::new(rest))
        } else if got == 4 && head == [0x28, 0xb5, 0x2f, 0xfd] {
            Box::new(zstd::stream::read::Decoder::new(rest).map_err(io)?)
        } else {
            Box::new(rest)
        };
        let mut buf = [0u8; 64 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(VfsError::Cancelled);
            }
            let n = src.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut f, &buf[..n]).map_err(io)?;
        }
    }
    let manifest = manifest.ok_or_else(|| VfsError::Other("the image export has no manifest.json".into()))?;
    let json: serde_json::Value =
        serde_json::from_slice(&manifest).map_err(|e| VfsError::Other(e.to_string().into()))?;
    let layers = json
        .get(0)
        .and_then(|m| m.get("Layers"))
        .and_then(|l| l.as_array())
        .ok_or_else(|| VfsError::Other("manifest.json lists no layers".into()))?;
    Ok(layers
        .iter()
        .filter_map(|l| l.as_str())
        .map(|l| {
            let mut name = l.to_string();
            for _ in 0..8 {
                match aliases.get(&name) {
                    Some(t) => name = t.clone(),
                    None => break,
                }
            }
            file_for(&name)
        })
        .collect())
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0)
}

type Loading = Arc<tokio::sync::OnceCell<Arc<ImageIndex>>>;

/// Exports in progress, by (engine, image): bytes read so far and the expected total.
type Progress = HashMap<(String, String), (Arc<AtomicU64>, u64)>;

/// Exported, indexed images, shared by every `docker-image://` location.
pub struct ImageCache {
    engines: Arc<Engines>,
    root: PathBuf,
    limit: AtomicU64,
    loaded: Mutex<HashMap<(String, String), Loading>>,
    progress: Mutex<Progress>,
}

impl ImageCache {
    pub fn new(engines: Arc<Engines>, root: PathBuf, limit: u64) -> Arc<Self> {
        Arc::new(Self {
            engines,
            root,
            limit: AtomicU64::new(limit),
            loaded: Mutex::default(),
            progress: Mutex::default(),
        })
    }

    pub fn set_limit(&self, bytes: u64) {
        self.limit.store(bytes, Ordering::Relaxed);
    }

    pub fn progress(&self, engine: &str, image: &str) -> Option<IndexProgress> {
        let p = self.progress.lock().unwrap();
        let (done, total) = p.get(&(engine.to_string(), image.to_string()))?;
        Some(IndexProgress { done: done.load(Ordering::Relaxed), total: *total, entries: false })
    }

    pub async fn index(
        &self,
        engine: &str,
        image: &str,
        cancel: &CancellationToken,
    ) -> Result<Arc<ImageIndex>, VfsError> {
        let key = (engine.to_string(), image.to_string());
        let cell = self.loaded.lock().unwrap().entry(key.clone()).or_default().clone();
        let r = cell.get_or_try_init(|| self.load(engine, image, cancel)).await.cloned();
        if r.is_err() {
            self.loaded.lock().unwrap().remove(&key);
        }
        r
    }

    async fn load(&self, engine: &str, image: &str, cancel: &CancellationToken) -> Result<Arc<ImageIndex>, VfsError> {
        let conn = |e: DockerError| VfsError::Connection(e.to_string());
        let (_, docker) = self.engines.named(engine).await.map_err(conn)?;
        let info =
            docker.inspect_image(image, None::<bollard::query_parameters::InspectImageOptions>).await.map_err(|e| {
                match DockerError::from(e) {
                    DockerError::NotFound(_) => VfsError::NotFound,
                    e => VfsError::Connection(e.to_string()),
                }
            })?;
        let id = info.id.clone().unwrap_or_else(|| image.to_string());
        let hex: String = id.trim_start_matches("sha256:").chars().take(16).collect();
        let dir = self.root.join(format!("{engine}-{hex}"));
        let marker = dir.join("complete");
        let size = info.size.unwrap_or(0).max(0) as u64;
        if let Ok(text) = std::fs::read_to_string(&marker) {
            // Reuse: the marker lists the layer files.
            let layers: Vec<PathBuf> = text.lines().map(|l| dir.join(l)).collect();
            if layers.iter().all(|l| l.exists()) {
                let _ =
                    std::fs::File::options().append(true).open(&marker).and_then(|f| f.set_modified(SystemTime::now()));
                let c = cancel.clone();
                return tokio::task::spawn_blocking(move || build_index(layers, &c))
                    .await
                    .map_err(|e| VfsError::Other(e.to_string().into()))?
                    .map(Arc::new);
            }
        }
        let limit = self.limit.load(Ordering::Relaxed);
        if size > limit {
            return Err(VfsError::Other(
                format!(
                    "This image is {} MB, more than the {} MB scratch cache allows (Settings › Archives).",
                    size >> 20,
                    limit >> 20
                )
                .into(),
            ));
        }
        self.make_room(size, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| VfsError::from_io(e, &dir))?;
        }

        let received = Arc::new(AtomicU64::new(0));
        let key = (engine.to_string(), image.to_string());
        self.progress.lock().unwrap().insert(key.clone(), (received.clone(), size.max(1)));
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, String>>(16);
        let stream = docker.export_image(&id, None::<bollard::query_parameters::ExportImageOptions>);
        let pump_cancel = cancel.clone();
        let pump = tokio::spawn(async move {
            let mut stream = Box::pin(stream);
            loop {
                tokio::select! {
                    chunk = stream.next() => match chunk {
                        Some(Ok(b)) => if tx.send(Ok(b)).await.is_err() { break },
                        Some(Err(e)) => { let _ = tx.send(Err(e.to_string())).await; break }
                        None => break,
                    },
                    _ = pump_cancel.cancelled() => break,
                }
            }
        });
        let (d, c) = (dir.clone(), cancel.clone());
        let result = tokio::task::spawn_blocking(move || {
            let layers = unpack_export(ChannelReader { rx, cur: Bytes::new(), received }, &d, &c)?;
            let index = build_index(layers.clone(), &c)?;
            let names: Vec<String> =
                layers.iter().filter_map(|l| l.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
            std::fs::write(d.join("complete"), names.join("\n")).map_err(|e| VfsError::from_io(e, &d))?;
            Ok::<_, VfsError>(index)
        })
        .await
        .map_err(|e| VfsError::Other(e.to_string().into()))?;
        pump.abort();
        self.progress.lock().unwrap().remove(&key);
        match result {
            Ok(index) => Ok(Arc::new(index)),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// Removes least recently used images until `need` more bytes fit under the limit.
    fn make_room(&self, need: u64, keep: &Path) {
        let limit = self.limit.load(Ordering::Relaxed);
        let Ok(entries) = std::fs::read_dir(&self.root) else { return };
        let mut dirs: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p != keep)
            .map(|p| {
                let used = std::fs::metadata(p.join("complete")).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
                (used, dir_size(&p), p)
            })
            .collect();
        let mut total: u64 = dirs.iter().map(|d| d.1).sum();
        dirs.sort_by_key(|d| d.0);
        for (_, size, path) in dirs {
            if total + need <= limit {
                break;
            }
            if std::fs::remove_dir_all(&path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
    }
}

/// One image's file system.
pub struct ImageFs {
    cache: Arc<ImageCache>,
    engine: String,
    image: String,
    key: String,
}

impl ImageFs {
    pub fn new(cache: Arc<ImageCache>, engine: &str, image: &str) -> Arc<Self> {
        Arc::new(Self {
            cache,
            engine: engine.into(),
            image: image.into(),
            key: format!("docker-image://{engine}/{image}"),
        })
    }

    async fn index(&self, cancel: &CancellationToken) -> Result<Arc<ImageIndex>, VfsError> {
        self.cache.index(&self.engine, &self.image, cancel).await
    }

    async fn file(&self, uri: &VfsUri, cancel: &CancellationToken) -> Result<(PathBuf, u64, u64), VfsError> {
        let index = self.index(cancel).await?;
        let (_, node) = index.resolve(uri.path().as_bytes()).ok_or(VfsError::NotFound)?;
        match (&node.meta.kind, node.data) {
            (EntryKind::Dir, _) => Err(VfsError::IsADirectory),
            (_, Some((layer, offset, size))) => Ok((index.layers[layer].clone(), offset, size)),
            _ => Err(VfsError::Unsupported),
        }
    }
}

#[async_trait::async_trait]
impl FileSystem for ImageFs {
    fn capabilities(&self, _: &VfsUri) -> VfsCapabilities {
        VfsCapabilities {
            seekable_read: true,
            atomic_rename: false,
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
        let index = self.index(&cancel).await?;
        index.node(&normalize(uri.path().as_bytes())).map(|n| n.meta.clone()).ok_or(VfsError::NotFound)
    }

    async fn read_dir(&self, uri: &VfsUri, tx: DirBatchSender, cancel: CancellationToken) -> Result<(), VfsError> {
        let index = self.index(&cancel).await?;
        let (path, node) = index.resolve(uri.path().as_bytes()).ok_or(VfsError::NotFound)?;
        if node.meta.kind != EntryKind::Dir {
            return Err(VfsError::NotADirectory);
        }
        let kids = index.children.get(&path).cloned().unwrap_or_default();
        let entries: Vec<DirEntry> = kids
            .iter()
            .filter_map(|k| {
                let n = index.nodes.get(k)?;
                let name = k.rsplit(|b| *b == b'/').next()?;
                Some(DirEntry { name: VfsPath::from_bytes(name), meta: n.meta.clone() })
            })
            .collect();
        for batch in entries.chunks(1000) {
            if tx.send(batch.to_vec()).await.is_err() {
                break;
            }
        }
        Ok(())
    }

    async fn open_read(
        &self,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, VfsError> {
        let (layer, offset, size) = self.file(uri, &cancel).await?;
        let mut f = tokio::fs::File::open(&layer).await.map_err(|e| VfsError::from_io(e, &layer))?;
        f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| VfsError::from_io(e, &layer))?;
        Ok(Box::new(f.take(size)))
    }

    async fn read_range(&self, uri: &VfsUri, range: Range<u64>, cancel: CancellationToken) -> Result<Bytes, VfsError> {
        let (layer, offset, size) = self.file(uri, &cancel).await?;
        let start = range.start.min(size);
        let end = range.end.min(size);
        let len = end.saturating_sub(start) as usize;
        if len == 0 {
            return Ok(Bytes::new());
        }
        let mut f = tokio::fs::File::open(&layer).await.map_err(|e| VfsError::from_io(e, &layer))?;
        f.seek(std::io::SeekFrom::Start(offset + start)).await.map_err(|e| VfsError::from_io(e, &layer))?;
        let mut buf = vec![0u8; len];
        f.read_exact(&mut buf).await.map_err(|e| VfsError::from_io(e, &layer))?;
        Ok(Bytes::from(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(dir: &Path, name: &str, entries: &[(&str, Option<&str>)]) -> PathBuf {
        let path = dir.join(name);
        let mut b = tar::Builder::new(std::fs::File::create(&path).unwrap());
        for (p, data) in entries {
            let mut h = tar::Header::new_gnu();
            match data {
                Some(d) if d.starts_with("->") => {
                    h.set_entry_type(tar::EntryType::Symlink);
                    h.set_size(0);
                    h.set_mode(0o777);
                    b.append_link(&mut h, p, &d[2..]).unwrap();
                }
                Some(d) => {
                    h.set_size(d.len() as u64);
                    h.set_mode(0o644);
                    b.append_data(&mut h, p, d.as_bytes()).unwrap();
                }
                None => {
                    h.set_entry_type(tar::EntryType::Directory);
                    h.set_size(0);
                    h.set_mode(0o755);
                    b.append_data(&mut h, p, &[][..]).unwrap();
                }
            }
        }
        b.finish().unwrap();
        path
    }

    #[test]
    fn merges_layers_with_whiteouts() {
        let dir = tempfile::tempdir().unwrap();
        let l1 = layer(
            dir.path(),
            "1.tar",
            &[
                ("etc/", None),
                ("etc/a", Some("one")),
                ("etc/b", Some("bee")),
                ("opt/x/", None),
                ("opt/x/old", Some("o")),
                ("lib", Some("->usr/lib")),
            ],
        );
        let l2 = layer(
            dir.path(),
            "2.tar",
            &[
                ("etc/.wh.b", Some("")),
                ("etc/a", Some("two")),
                ("opt/x/.wh..wh..opq", Some("")),
                ("opt/x/new", Some("n")),
                ("usr/lib/z", Some("zz")),
            ],
        );
        let index = build_index(vec![l1, l2], &CancellationToken::new()).unwrap();
        let names = |p: &str| {
            let mut v: Vec<String> = index
                .children
                .get(p.as_bytes())
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|k| String::from_utf8_lossy(k).into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(names("/etc"), ["/etc/a"]);
        assert_eq!(names("/opt/x"), ["/opt/x/new"]);
        assert_eq!(index.nodes[b"/etc/a".as_slice()].data.unwrap().0, 1);
        assert!(index.nodes[b"/lib".as_slice()].meta.is_dir_like());
        assert_eq!(index.resolve(b"/lib/z").unwrap().0, b"/usr/lib/z");
        assert!(index.nodes.contains_key(b"/usr".as_slice()), "implied folder");
    }
}
