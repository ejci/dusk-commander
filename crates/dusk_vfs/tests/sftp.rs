//! SFTP specifics beyond the shared conformance cases (SPEC §2.3): strict host-key checking
//! stays OpenSSH's, `sftp://host` opens the home folder, a dropped connection reconnects and
//! is reported, and archives on the server mount like local ones.

#[path = "support/sshd.rs"]
mod sshd;

use std::io::Write;
use std::sync::Arc;

use dusk_vfs::{ArchiveFormat, CancellationToken, ConnState, FileSystem, Vfs, VfsError, VfsPath, VfsUri};
use tokio::io::AsyncReadExt;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn setup() -> Option<(sshd::Sshd, Arc<Vfs>)> {
    let Some(server) = sshd::Sshd::start() else {
        eprintln!("sshd unavailable; SFTP tests skipped");
        return None;
    };
    let vfs = Vfs::with_ssh(server.dir.path().join("scratch"), 64 << 20, server.options.clone());
    Some((server, vfs))
}

async fn read(fs: &Vfs, uri: &VfsUri) -> Result<Vec<u8>, VfsError> {
    let mut r = fs.open_read(uri, CancellationToken::new()).await?;
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.map_err(|e| VfsError::Other(Box::new(e)))?;
    Ok(out)
}

#[test]
fn an_unknown_host_key_is_refused() {
    let Some((_server, vfs)) = setup() else { return };
    let uri = VfsUri::sftp("duskc-test-unknown-key", VfsPath::root());
    let err = rt().block_on(vfs.metadata(&uri, CancellationToken::new())).unwrap_err();
    let VfsError::Connection(why) = &err else { panic!("expected a connection error, got {err:?}") };
    assert!(why.contains("Host key verification failed"), "{why}");
    assert!(matches!(vfs.sftp().state("duskc-test-unknown-key"), Some(ConnState::Failed(_))));
}

#[test]
fn home_folder_resolves() {
    let Some((server, vfs)) = setup() else { return };
    let home = VfsUri::parse(format!("sftp://{}", server.host).as_bytes()).unwrap();
    assert!(home.is_unresolved_home());
    let resolved = rt().block_on(vfs.resolve(&home, CancellationToken::new())).unwrap();
    assert!(resolved.path().is_absolute(), "{resolved}");
    assert_eq!(resolved.path().to_string_lossy(), server.home());
}

#[test]
fn a_dropped_connection_reconnects() {
    let Some((server, vfs)) = setup() else { return };
    let root = server.root("drop");
    server.write(&root.join("a.txt"), b"hello");
    let file = VfsUri::sftp(server.host.clone(), root.join("a.txt").as_path());
    rt().block_on(async {
        assert_eq!(read(&vfs, &file).await.unwrap(), b"hello");
        assert_eq!(vfs.sftp().state(&server.host), Some(ConnState::Connected));
        let mut changes = vfs.sftp().subscribe();
        changes.borrow_and_update();
        server.drop_connections();
        // A later call notices and reconnects. The killed processes take a moment to go on a
        // slow machine (CI), so retry a few times with a short pause, as a user would.
        let mut errors = Vec::new();
        let mut ok = false;
        for attempt in 0..6u64 {
            match read(&vfs, &file).await {
                Ok(data) => {
                    assert_eq!(data, b"hello");
                    ok = true;
                    break;
                }
                Err(e) => {
                    assert!(e.is_retryable(), "{e:?}");
                    errors.push(format!("{e:?}"));
                    tokio::time::sleep(std::time::Duration::from_millis(100 * (attempt + 1))).await;
                }
            }
        }
        assert!(ok, "not reconnected after {} tries: {errors:#?}", errors.len());
        assert!(changes.has_changed().unwrap(), "the state change was published");
        assert_eq!(vfs.sftp().state(&server.host), Some(ConnState::Connected));
    });
}

#[test]
fn archives_on_the_server_mount() {
    let Some((server, vfs)) = setup() else { return };
    let root = server.root("archives");
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file("docs/readme.md", zip::write::SimpleFileOptions::default()).unwrap();
    w.write_all(b"# remote\n").unwrap();
    server.write(&root.join("remote.zip"), &w.finish().unwrap().into_inner());
    let container = VfsUri::sftp(server.host.clone(), root.join("remote.zip").as_path());
    let inside = VfsUri::archive(container, ArchiveFormat::Zip)
        .join(&VfsPath::from_bytes("docs"))
        .join(&VfsPath::from_bytes("readme.md"));
    assert_eq!(rt().block_on(read(&vfs, &inside)).unwrap(), b"# remote\n");
    assert_eq!(VfsUri::parse(&inside.to_bytes()).unwrap(), inside);
}

#[test]
fn hosts_are_separate_instances() {
    let Some((server, vfs)) = setup() else { return };
    let a = vfs.backend(&VfsUri::sftp(server.host.clone(), VfsPath::root()));
    let b = vfs.backend(&VfsUri::sftp("other-host", VfsPath::root()));
    assert_ne!(a.instance_key(), b.instance_key());
    assert!(a.as_writable().is_some());
    assert!(!a.capabilities(&VfsUri::sftp(server.host.clone(), VfsPath::root())).supports_trash);
}
