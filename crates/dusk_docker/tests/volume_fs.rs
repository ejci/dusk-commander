//! `DockerVolumeFs` on a throwaway volume (`DUSKC_DOCKER_TEST=<engine>`): read through the
//! engine's Mac folder where there is one (OrbStack) and through a helper container.

use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{
    CreateContainerOptions, RemoveContainerOptions, RemoveVolumeOptions, StartContainerOptions, WaitContainerOptions,
};
use dusk_docker::volume_fs::{VolumeFs, VolumeHandle, helper_for_test, remove_helper_for_test};
use dusk_vfs::{DockerKind, FileSystem, VfsPath, VfsUri};
use futures_util::StreamExt;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

async fn names(fs: &dyn FileSystem, uri: &VfsUri) -> Vec<String> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let (r, mut all) = tokio::join!(fs.read_dir(uri, tx, CancellationToken::new()), async {
        let mut v = Vec::new();
        while let Some(b) = rx.recv().await {
            v.extend(b.into_iter().map(|e| e.name.to_string_lossy().into_owned()));
        }
        v
    });
    r.expect("read_dir");
    all.sort();
    all
}

#[tokio::test]
async fn throwaway_volume() {
    let Some(engine) = std::env::var("DUSKC_DOCKER_TEST").ok().filter(|e| !e.is_empty()) else { return };
    let engines = dusk_docker::Engines::new();
    let (_, docker) = engines.named(&engine).await.unwrap();
    let snap = dusk_docker::client::snapshot(&docker).await.unwrap();
    let Some(image) = snap
        .images
        .iter()
        .flat_map(|i| i.tags.iter())
        .find(|t| t.contains("alpine") || t.starts_with("busybox"))
        .cloned()
    else {
        eprintln!("no small image with a shell; skipped");
        return;
    };
    let volume = format!("duskc-test-{}", std::process::id());
    // Fill the volume with a throwaway container.
    let body = ContainerCreateBody {
        image: Some(image),
        entrypoint: Some(vec!["sh".into()]),
        cmd: Some(vec![
            "-c".into(),
            "mkdir -p '/v/dir one' && printf hello > '/v/dir one/a.txt' && printf x > /v/.dot".into(),
        ]),
        host_config: Some(HostConfig { binds: Some(vec![format!("{volume}:/v")]), ..Default::default() }),
        labels: Some([("ejci.app.duskcommander.test".to_string(), "1".to_string())].into()),
        ..Default::default()
    };
    let c = docker.create_container(None::<CreateContainerOptions>, body).await.unwrap();
    docker.start_container(&c.id, None::<StartContainerOptions>).await.unwrap();
    let _ = docker.wait_container(&c.id, None::<WaitContainerOptions>).collect::<Vec<_>>().await;
    docker.remove_container(&c.id, Some(RemoveContainerOptions { force: true, ..Default::default() })).await.unwrap();

    let uri = |p: &str| VfsUri::docker(DockerKind::Volume, &engine, &volume, VfsPath::from_bytes(p));
    let fs = VolumeHandle(VolumeFs::new(engines.clone(), &engine, &volume));
    assert_eq!(names(&fs, &uri("/")).await, [".dot", "dir one"]);
    let mut s = String::new();
    fs.open_read(&uri("/dir one/a.txt"), CancellationToken::new()).await.unwrap().read_to_string(&mut s).await.unwrap();
    assert_eq!(s, "hello");

    let (id, helper) = helper_for_test(&engines, &engine, &volume).await.unwrap();
    assert_eq!(names(helper.as_ref(), &uri("/")).await, [".dot", "dir one"]);
    assert_eq!(names(helper.as_ref(), &uri("/dir one")).await, ["a.txt"]);
    let mut s = String::new();
    helper
        .open_read(&uri("/dir one/a.txt"), CancellationToken::new())
        .await
        .unwrap()
        .read_to_string(&mut s)
        .await
        .unwrap();
    assert_eq!(s, "hello");
    assert!(helper.as_writable().is_none(), "volumes are read-only");
    remove_helper_for_test(&engines, &engine, &id).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    docker.remove_volume(&volume, None::<RemoveVolumeOptions>).await.unwrap();
}
