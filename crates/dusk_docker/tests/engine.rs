//! Runs against a real engine when `DUSKC_DOCKER_TEST=<endpoint name>` is set (e.g. `orbstack`).

use dusk_docker::{Engines, client};

fn engine() -> Option<String> {
    std::env::var("DUSKC_DOCKER_TEST").ok().filter(|e| !e.is_empty())
}

#[tokio::test]
async fn lists_everything() {
    let Some(name) = engine() else { return };
    let engines = Engines::new();
    let (_, docker) = engines.named(&name).await.expect("engine");
    let snap = client::snapshot(&docker).await.expect("snapshot");
    eprintln!(
        "{} containers, {} stacks, {} images, {} volumes",
        snap.containers.len(),
        snap.stacks.len(),
        snap.images.len(),
        snap.volumes.len()
    );
    for c in &snap.containers {
        eprintln!("  {:?} {} {} {} {:?}", c.state, c.name, c.image, c.status, c.project);
    }
    for i in snap.images.iter().take(5) {
        eprintln!("  image {} {} {}", i.label(), i.short_id(), i.size);
    }
    let sizes = client::volume_sizes(&docker).await.expect("df");
    eprintln!("volume sizes: {sizes:?}");
}

/// Logs, stats, processes and inspect for the first running container.
#[tokio::test]
async fn details_of_a_running_container() {
    use futures_util::StreamExt;
    let Some(name) = engine() else { return };
    let (_, docker) = Engines::new().named(&name).await.expect("engine");
    let snap = client::snapshot(&docker).await.unwrap();
    let Some(c) = snap.containers.iter().find(|c| c.state.is_running()) else {
        eprintln!("no running container");
        return;
    };
    let lines: Vec<_> = dusk_docker::live::logs(&docker, &c.id, 5, false).collect().await;
    eprintln!("{} log lines: {:?}", lines.len(), lines.last());
    let s = dusk_docker::live::sample(&docker, &c.id).await.unwrap();
    eprintln!("sample {s:?}");
    assert!(s.mem_used > 0);
    let top = dusk_docker::live::top(&docker, &c.id).await.unwrap();
    eprintln!("top {:?} {} processes", top.titles, top.processes.len());
    let sections = dusk_docker::live::inspect_container(&docker, &c.id).await.unwrap();
    eprintln!("sections {:?}", sections.iter().map(|s| (&s.title, s.rows.len())).collect::<Vec<_>>());
    let image = snap.images.iter().find(|i| client::uses_image(&c.image, &i.id, &i.tags));
    if let Some(i) = image {
        let (sections, layers) = dusk_docker::live::inspect_image(&docker, &i.id).await.unwrap();
        eprintln!(
            "image {} sections, {} layers; top layer {:?}",
            sections.len(),
            layers.len(),
            layers.first().map(|l| &l.created_by)
        );
    }
}
