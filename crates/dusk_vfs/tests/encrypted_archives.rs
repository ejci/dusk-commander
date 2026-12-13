//! M6 archives: 7z (solid and not) and encrypted zip / 7z archives (SPEC §2.3). An encrypted
//! archive answers `PasswordRequired` until a password is set, `WrongPassword` for a wrong
//! one (which is then forgotten), and lists and reads normally with the right one.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use dusk_vfs::{ArchiveFormat, CancellationToken, DirEntry, FileSystem, Vfs, VfsError, VfsPath, VfsUri};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, NtTime, Password, SourceReader};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

const PASSWORD: &str = "correct horse";

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn p(s: &str) -> VfsPath {
    VfsPath::from_bytes(s)
}

async fn list(fs: &Vfs, uri: &VfsUri) -> Result<Vec<DirEntry>, VfsError> {
    let (tx, mut rx) = mpsc::channel(8);
    let task = fs.read_dir(uri, tx, CancellationToken::new());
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

async fn read(fs: &Vfs, uri: &VfsUri) -> Result<Vec<u8>, VfsError> {
    let mut r = fs.open_read(uri, CancellationToken::new()).await?;
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.map_err(|e| VfsError::Other(e.to_string().into()))?;
    Ok(out)
}

fn big() -> Vec<u8> {
    (0..300_000u32).map(|i| (i % 251) as u8).collect()
}

/// The tree every archive here holds.
fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("docs/readme.md", b"# hi\n".to_vec()),
        ("src/main.rs", b"fn main() {}\n".to_vec()),
        ("big.bin", big()),
        ("empty.txt", Vec::new()),
    ]
}

fn write_7z(path: &Path, password: Option<&str>, encrypt_header: bool, solid: bool) {
    let mut w = ArchiveWriter::create(path).unwrap();
    if let Some(pw) = password {
        w.set_content_methods(vec![AesEncoderOptions::new(Password::new(pw)).into(), Lzma2Options::default().into()]);
    }
    w.set_encrypt_header(encrypt_header);
    let stamp = NtTime::try_from(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
    let entry = |name: &str| {
        let mut e = ArchiveEntry::new_file(name);
        e.has_last_modified_date = true;
        e.last_modified_date = stamp;
        e
    };
    w.push_archive_entry::<&[u8]>(ArchiveEntry::new_directory("docs"), None).unwrap();
    if solid {
        let all = files();
        let entries = all.iter().map(|(n, _)| entry(n)).collect();
        let readers = all.iter().map(|(_, d)| SourceReader::new(&d[..])).collect();
        w.push_archive_entries(entries, readers).unwrap();
    } else {
        for (name, data) in files() {
            w.push_archive_entry(entry(name), Some(&data[..])).unwrap();
        }
    }
    w.finish().unwrap();
}

enum ZipCipher {
    Aes,
    ZipCrypto,
}

fn write_zip(path: &Path, cipher: ZipCipher) {
    use zip::unstable::write::FileOptionsExt;
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data) in files() {
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let o = match cipher {
            ZipCipher::Aes => o.with_aes_encryption(zip::AesMode::Aes256, PASSWORD),
            ZipCipher::ZipCrypto => o.with_deprecated_encryption(PASSWORD.as_bytes()).unwrap(),
        };
        w.start_file(name, o).unwrap();
        w.write_all(&data).unwrap();
    }
    w.finish().unwrap();
}

async fn check_tree(fs: &Vfs, root: &VfsUri, what: &str) {
    let top = list(fs, root).await.unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(names(&top), ["big.bin", "docs", "empty.txt", "src"], "{what}");
    assert_eq!(read(fs, &root.join(&p("docs")).join(&p("readme.md"))).await.unwrap(), b"# hi\n", "{what}");
    assert_eq!(read(fs, &root.join(&p("big.bin"))).await.unwrap(), big(), "{what}");
    assert_eq!(read(fs, &root.join(&p("src")).join(&p("main.rs"))).await.unwrap(), b"fn main() {}\n", "{what}");
    assert_eq!(read(fs, &root.join(&p("empty.txt"))).await.unwrap(), b"", "{what}");
    let meta = fs.metadata(&root.join(&p("big.bin")), CancellationToken::new()).await.unwrap();
    assert_eq!(meta.size, Some(300_000), "{what}");
}

#[test]
fn plain_7z_lists_and_reads_solid_or_not() {
    let dir = tempfile::tempdir().unwrap();
    let fs = Vfs::new(dir.path().join("scratch"), 64 << 20);
    rt().block_on(async {
        for solid in [false, true] {
            let file = dir.path().join(format!("plain-{solid}.7z"));
            write_7z(&file, None, false, solid);
            let root = VfsUri::archive(VfsUri::local(file.as_path()), ArchiveFormat::SevenZ);
            check_tree(&fs, &root, &format!("7z solid={solid}")).await;
            let meta = fs.metadata(&root.join(&p("big.bin")), CancellationToken::new()).await.unwrap();
            assert_eq!(meta.modified, Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)));
            assert!(!fs.capabilities(&root).seekable_read);
            assert_eq!(VfsUri::parse(&root.to_bytes()).unwrap(), root);
        }
    });
}

/// Runs the password flow on one archive: refused without a password, refused with a wrong
/// one (forgotten afterwards), then listed and read with the right one.
async fn password_flow(fs: &Arc<Vfs>, root: &VfsUri, what: &str) {
    let container = root.container().unwrap();
    let err = list(fs, root).await.unwrap_err();
    assert!(matches!(err, VfsError::PasswordRequired { .. }), "{what}: no password");
    assert_eq!(err.password_archive(), Some(container), "{what}: names the archive");
    fs.archives().set_password(container, "wrong".into());
    assert!(matches!(list(fs, root).await, Err(VfsError::WrongPassword { .. })), "{what}: wrong password");
    assert!(matches!(list(fs, root).await, Err(VfsError::PasswordRequired { .. })), "{what}: wrong one is forgotten");
    fs.archives().set_password(container, PASSWORD.into());
    check_tree(fs, root, what).await;
}

#[test]
fn encrypted_7z_needs_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let fs = Vfs::new(dir.path().join("scratch"), 64 << 20);
    rt().block_on(async {
        for (encrypt_header, solid) in [(false, false), (true, false), (true, true)] {
            let file = dir.path().join(format!("enc-{encrypt_header}-{solid}.7z"));
            write_7z(&file, Some(PASSWORD), encrypt_header, solid);
            let root = VfsUri::archive(VfsUri::local(file.as_path()), ArchiveFormat::SevenZ);
            password_flow(&fs, &root, &format!("7z header={encrypt_header} solid={solid}")).await;
        }
    });
}

#[test]
fn encrypted_zip_needs_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let fs = Vfs::new(dir.path().join("scratch"), 64 << 20);
    rt().block_on(async {
        for (cipher, name) in [(ZipCipher::Aes, "aes"), (ZipCipher::ZipCrypto, "zipcrypto")] {
            let file = dir.path().join(format!("{name}.zip"));
            write_zip(&file, cipher);
            let root = VfsUri::archive(VfsUri::local(file.as_path()), ArchiveFormat::Zip);
            password_flow(&fs, &root, name).await;
        }
    });
}

/// An encrypted archive inside a plain one is staged to scratch and asks for its password.
#[test]
fn nested_encrypted_archive() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner.7z");
    write_7z(&inner, Some(PASSWORD), true, true);
    let outer = dir.path().join("outer.zip");
    let mut w = zip::ZipWriter::new(std::fs::File::create(&outer).unwrap());
    w.start_file("pkg/inner.7z", zip::write::SimpleFileOptions::default()).unwrap();
    w.write_all(&std::fs::read(&inner).unwrap()).unwrap();
    w.finish().unwrap();
    let fs = Vfs::new(dir.path().join("scratch"), 64 << 20);
    let zip_root = VfsUri::archive(VfsUri::local(outer.as_path()), ArchiveFormat::Zip);
    let root = VfsUri::archive(zip_root.join(&p("pkg")).join(&p("inner.7z")), ArchiveFormat::SevenZ);
    rt().block_on(password_flow(&fs, &root, "nested 7z"));
}
