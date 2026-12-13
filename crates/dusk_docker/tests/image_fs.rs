//! `DockerImageFs` on the smallest local image (`DUSKC_DOCKER_TEST=<engine>`). The export goes
//! to a temporary folder that is removed afterwards.

use dusk_docker::image_fs::{ImageCache, ImageFs};
use dusk_vfs::{DockerKind, FileSystem, VfsPath, VfsUri};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn smallest_image() {
    let Some(engine) = std::env::var("DUSKC_DOCKER_TEST").ok().filter(|e| !e.is_empty()) else { return };
    let engines = dusk_docker::Engines::new();
    let (_, docker) = engines.named(&engine).await.unwrap();
    let snap = dusk_docker::client::snapshot(&docker).await.unwrap();
    let Some(image) = snap.images.iter().filter(|i| i.size > 0).min_by_key(|i| i.size) else { return };
    eprintln!("image {} ({} MB)", image.label(), image.size >> 20);
    let scratch = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(engines.clone(), scratch.path().to_path_buf(), 2 << 30);
    let fs = ImageFs::new(cache.clone(), &engine, &image.id);
    let uri = |p: &str| VfsUri::docker(DockerKind::Image, &engine, &image.id, VfsPath::from_bytes(p));
    let t = std::time::Instant::now();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    fs.read_dir(&uri("/"), tx, CancellationToken::new()).await.expect("list /");
    let mut root = Vec::new();
    while let Some(b) = rx.recv().await {
        root.extend(b.into_iter().map(|e| e.name.to_string_lossy().into_owned()));
    }
    root.sort();
    eprintln!("first open {:?}: / = {root:?}", t.elapsed());
    assert!(root.contains(&"etc".to_string()));
    let os = fs.read_range(&uri("/etc/os-release"), 0..4096, CancellationToken::new()).await.unwrap();
    eprintln!("{}", String::from_utf8_lossy(&os).lines().next().unwrap_or(""));
    assert!(String::from_utf8_lossy(&os).contains("ID="));
    let on_disk: u64 = walk(scratch.path());
    eprintln!("scratch use: {} MB", on_disk >> 20);
    // A second cache over the same folder reuses the export.
    let again = ImageFs::new(ImageCache::new(engines, scratch.path().to_path_buf(), 2 << 30), &engine, &image.id);
    let t = std::time::Instant::now();
    again.metadata(&uri("/etc"), CancellationToken::new()).await.unwrap();
    eprintln!("reopen from cache {:?}", t.elapsed());
}

fn walk(p: &std::path::Path) -> u64 {
    std::fs::read_dir(p)
        .map(|d| {
            d.flatten()
                .map(|e| if e.path().is_dir() { walk(&e.path()) } else { e.metadata().map(|m| m.len()).unwrap_or(0) })
                .sum()
        })
        .unwrap_or(0)
}
