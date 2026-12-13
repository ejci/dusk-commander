//! `ArchiveFs` on real archives built here: listing and reading for every format, nesting,
//! and the security invariant (SPEC §4.3) — archives with Zip Slip paths or symlinks that
//! leave the archive are refused.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dusk_vfs::{ArchiveFormat, CancellationToken, DirEntry, EntryKind, FileSystem, Vfs, VfsError, VfsPath, VfsUri};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn vfs(dir: &Path) -> Arc<Vfs> {
    Vfs::new(dir.join("scratch"), 64 << 20)
}

async fn list(fs: &Vfs, uri: &VfsUri) -> Result<Vec<DirEntry>, VfsError> {
    let (tx, mut rx) = mpsc::channel(8);
    let fs_uri = uri.clone();
    let task = async move { fs.read_dir(&fs_uri, tx, CancellationToken::new()).await };
    let collect = async {
        let mut out = Vec::new();
        while let Some(b) = rx.recv().await {
            out.extend(b);
        }
        out
    };
    let (r, mut entries) = tokio::join!(task, collect);
    r?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn names(entries: &[DirEntry]) -> Vec<String> {
    entries.iter().map(|e| e.name.to_string_lossy().into_owned()).collect()
}

async fn read(fs: &Vfs, uri: &VfsUri) -> Vec<u8> {
    let mut r = fs.open_read(uri, CancellationToken::new()).await.unwrap();
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.unwrap();
    out
}

fn p(s: &str) -> VfsPath {
    VfsPath::from_bytes(s)
}

/// The same small tree in every format: `docs/readme.md`, `src/main.rs`, `big.bin`, a link.
fn tar_bytes() -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut add = |path: &str, data: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_700_000_000);
        h.set_cksum();
        b.append_data(&mut h, path, data).unwrap();
    };
    add("docs/readme.md", b"# hi\n");
    add("src/main.rs", b"fn main() {}\n");
    add("big.bin", &vec![7u8; 300_000]);
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    h.set_cksum();
    b.append_link(&mut h, "docs/main-link", "../src/main.rs").unwrap();
    b.into_inner().unwrap()
}

fn write_archives(dir: &Path) -> Vec<(PathBuf, ArchiveFormat)> {
    let tar = tar_bytes();
    let plain = dir.join("t.tar");
    std::fs::write(&plain, &tar).unwrap();
    let gz = dir.join("t.tar.gz");
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&tar).unwrap();
    std::fs::write(&gz, enc.finish().unwrap()).unwrap();
    let zst = dir.join("t.tar.zst");
    std::fs::write(&zst, zstd::encode_all(&tar[..], 1).unwrap()).unwrap();
    let zip = dir.join("t.zip");
    write_zip(&zip, |w| {
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        w.start_file("docs/readme.md", o).unwrap();
        w.write_all(b"# hi\n").unwrap();
        w.start_file("src/main.rs", o).unwrap();
        w.write_all(b"fn main() {}\n").unwrap();
        w.start_file("big.bin", o).unwrap();
        w.write_all(&vec![7u8; 300_000]).unwrap();
        w.add_symlink("docs/main-link", "../src/main.rs", o).unwrap();
    });
    vec![
        (plain, ArchiveFormat::Tar),
        (gz, ArchiveFormat::TarGz),
        (zst, ArchiveFormat::TarZst),
        (zip, ArchiveFormat::Zip),
    ]
}

fn write_zip(path: &Path, f: impl FnOnce(&mut zip::ZipWriter<std::fs::File>)) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    f(&mut w);
    w.finish().unwrap();
}

#[test]
fn lists_and_reads_every_format() {
    let dir = tempfile::tempdir().unwrap();
    let fs = vfs(dir.path());
    rt().block_on(async {
        for (file, format) in write_archives(dir.path()) {
            let root = VfsUri::archive(VfsUri::local(file.as_path()), format);
            let top = list(&fs, &root).await.unwrap();
            assert_eq!(names(&top), ["big.bin", "docs", "src"], "{format:?}");
            assert!(top[1].meta.is_dir_like());
            let docs = list(&fs, &root.join(&p("docs"))).await.unwrap();
            assert_eq!(names(&docs), ["main-link", "readme.md"], "{format:?}");
            assert!(matches!(&docs[0].meta.kind, EntryKind::Symlink { target, .. } if target.as_bytes() == b"../src/main.rs"));
            assert_eq!(read(&fs, &root.join(&p("docs")).join(&p("readme.md"))).await, b"# hi\n");
            assert_eq!(read(&fs, &root.join(&p("big.bin"))).await, vec![7u8; 300_000], "{format:?}");
            // Following the link inside the archive.
            assert_eq!(read(&fs, &root.join(&p("docs")).join(&p("main-link"))).await, b"fn main() {}\n");
            let meta = fs.metadata(&root.join(&p("big.bin")), CancellationToken::new()).await.unwrap();
            assert_eq!(meta.size, Some(300_000));
            assert!(meta.modified.is_some(), "{format:?}");
            assert!(matches!(list(&fs, &root.join(&p("nope"))).await, Err(VfsError::NotFound)));
            assert!(matches!(list(&fs, &root.join(&p("big.bin"))).await, Err(VfsError::NotADirectory)));
            assert!(fs.backend(&root).as_writable().is_none());
            let seekable = fs.capabilities(&root).seekable_read;
            assert_eq!(seekable, !format.is_sequential());
            if seekable {
                let main = root.join(&p("src")).join(&p("main.rs"));
                let range = fs.read_range(&main, 3..7, CancellationToken::new()).await.unwrap();
                assert_eq!(&range[..], b"main");
            }
        }
    });
}

#[test]
fn opens_an_archive_inside_an_archive() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner.zip");
    write_zip(&inner, |w| {
        w.start_file("deep/note.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"nested").unwrap();
    });
    let mut b = tar::Builder::new(Vec::new());
    b.append_path_with_name(&inner, "pkg/inner.zip").unwrap();
    let tgz = dir.path().join("outer.tgz");
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&b.into_inner().unwrap()).unwrap();
    std::fs::write(&tgz, enc.finish().unwrap()).unwrap();

    let fs = vfs(dir.path());
    let outer = VfsUri::archive(VfsUri::local(tgz.as_path()), ArchiveFormat::TarGz);
    let nested = VfsUri::archive(outer.join(&p("pkg")).join(&p("inner.zip")), ArchiveFormat::Zip);
    let note = nested.join(&p("deep")).join(&p("note.txt"));
    rt().block_on(async {
        assert_eq!(read(&fs, &note).await, b"nested");
        // The URI survives its string form.
        assert_eq!(VfsUri::parse(&note.to_bytes()).unwrap(), note);
    });
    assert_eq!(std::fs::read_dir(dir.path().join("scratch")).unwrap().count(), 1);
}

/// A tar with raw names the `tar` builder itself would refuse.
fn raw_tar(entries: &[(&[u8], tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, ty, link) in entries {
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.as_old_mut().linkname[..link.len()].copy_from_slice(link);
        h.set_entry_type(*ty);
        h.set_size(if *ty == tar::EntryType::Regular { 4 } else { 0 });
        h.set_mode(0o644);
        h.set_cksum();
        out.extend_from_slice(h.as_bytes());
        if *ty == tar::EntryType::Regular {
            let mut block = [0u8; 512];
            block[..4].copy_from_slice(b"evil");
            out.extend_from_slice(&block);
        }
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

#[test]
fn refuses_zip_slip_and_escaping_symlinks() {
    use tar::EntryType::{Regular, Symlink};
    let dir = tempfile::tempdir().unwrap();
    let mut cases: Vec<(PathBuf, ArchiveFormat)> = Vec::new();
    let mut tar_case = |name: &str, entries: &[(&[u8], tar::EntryType, &[u8])]| {
        let path = dir.path().join(name);
        std::fs::write(&path, raw_tar(entries)).unwrap();
        cases.push((path, ArchiveFormat::Tar));
    };
    tar_case("slip.tar", &[(b"ok.txt", Regular, b""), (b"../../evil.sh", Regular, b"")]);
    tar_case("abs-link.tar", &[(b"etc", Symlink, b"/etc")]);
    tar_case("up-link.tar", &[(b"a/up", Symlink, b"../../outside")]);
    tar_case("through-link.tar", &[(b"l", Symlink, b"sub"), (b"l/passwd", Regular, b"")]);
    let zip_slip = dir.path().join("slip.zip");
    write_zip(&zip_slip, |w| {
        w.start_file("good.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.start_file("../../../tmp/evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"evil").unwrap();
    });
    cases.push((zip_slip, ArchiveFormat::Zip));
    let zip_link = dir.path().join("link.zip");
    write_zip(&zip_link, |w| {
        w.add_symlink("home", "../../../../Users", zip::write::SimpleFileOptions::default()).unwrap();
    });
    cases.push((zip_link, ArchiveFormat::Zip));

    let fs = vfs(dir.path());
    rt().block_on(async {
        for (file, format) in cases {
            let root = VfsUri::archive(VfsUri::local(file.as_path()), format);
            let result = list(&fs, &root).await;
            assert!(matches!(result, Err(VfsError::UnsafeArchive(_))), "{}: {result:?}", file.display());
            let read = fs.open_read(&root.join(&p("ok.txt")), CancellationToken::new()).await;
            assert!(matches!(read, Err(VfsError::UnsafeArchive(_))));
        }
    });
}

#[test]
fn cancelling_an_index_stops_promptly() {
    let dir = tempfile::tempdir().unwrap();
    // ~200 MB of tar in 100 KB files, zstd level 1: long enough to cancel in the middle.
    let path = dir.path().join("large.tar.zst");
    {
        let file = std::fs::File::create(&path).unwrap();
        let enc = zstd::stream::write::Encoder::new(file, 1).unwrap().auto_finish();
        let mut b = tar::Builder::new(enc);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let data: Vec<u8> = (0..100_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        for i in 0..2000 {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, format!("d{}/f{i}", i % 50), &data[..]).unwrap();
        }
        b.into_inner().unwrap();
    }
    let fs = vfs(dir.path());
    let container = VfsUri::local(path.as_path());
    let root = VfsUri::archive(container.clone(), ArchiveFormat::TarZst);
    rt().block_on(async {
        let cancel = CancellationToken::new();
        let (tx, _rx) = mpsc::channel(8);
        let job = {
            let (fs, root, cancel) = (fs.clone(), root.clone(), cancel.clone());
            tokio::spawn(async move { fs.read_dir(&root, tx, cancel).await })
        };
        // Wait until indexing has made progress, then cancel.
        let started = Instant::now();
        loop {
            if let Some(pr) = fs.archive_progress(&root)
                && pr.done > 0
            {
                assert!(pr.total > pr.done && !pr.entries);
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "indexing never reported progress");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let t = Instant::now();
        cancel.cancel();
        let result = job.await.unwrap();
        let took = t.elapsed();
        assert!(matches!(result, Err(VfsError::Cancelled)), "{result:?}");
        assert!(took < Duration::from_millis(200), "cancel took {took:?}");
        assert!(fs.archive_progress(&root).is_none());
        // A later mount indexes from scratch and works.
        let entries = list(&fs, &root).await.unwrap();
        assert_eq!(entries.len(), 50);
    });
}
