use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::settings::Skill;
use foundryd::skills::bundle;
use foundryd::skills::fetch::Fetcher;
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::*;

const WAIT: Duration = Duration::from_secs(20);

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o600);
        builder.append_data(&mut header, path, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

async fn serve_skills(daemon: &Daemon, data_dir: &Path) -> (SocketAddr, JoinHandle<()>) {
    let routes = foundryd::api::skills::router(
        data_dir.to_owned(),
        daemon.coordinator(),
        daemon.store.clone(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (addr, server)
}

async fn upload(addr: SocketAddr, tar: Vec<u8>) -> (u16, Value) {
    let url = format!("http://{addr}/api/skills");
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .into();
        let mut response = agent
            .post(&url)
            .header("content-type", "application/x-tar")
            .send(&tar[..])
            .unwrap();
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    })
    .await
    .unwrap()
}

async fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = found() {
            return value;
        }
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_bundle_uploaded_on_one_machine_is_fetched_by_the_other() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let (on_a, on_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (addr, server) = serve_skills(b, on_b.path()).await;
    b.peers.serve_calls(addr, foundryd::api::carries);
    let large: Vec<u8> = (0..3 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    let tar = archive(&[
        (
            "SKILL.md",
            b"---\nname: weekly-deps\ndescription: Updates the dependencies.\n---\n# Deps\n",
        ),
        ("references/data.bin", &large),
    ]);

    let (status, answer) = upload(addr, tar).await;
    assert_eq!(status, 201, "{answer}");
    let skill: Skill = until("a holds the uploaded skill", || {
        a.settings().skills.into_values().next()
    })
    .await;
    let uploaded = std::fs::read(bundle::path(on_b.path(), &skill.digest)).unwrap();
    assert!(uploaded.len() > 2 * 1024 * 1024);
    until("a hears b", || {
        a.peers.online().contains(&b.id).then_some(())
    })
    .await;

    let fetcher = Arc::new(Fetcher::new(
        a.id,
        on_a.path().to_owned(),
        a.store.clone(),
        Arc::new(a.peers.clone()),
    ));
    let running = tokio::spawn(Arc::clone(&fetcher).run());
    let into = on_a.path().join("delivered");
    let delivery =
        foundryd::skills::deliver(on_a.path(), &into, &a.settings(), Some(&fetcher), WAIT)
            .await
            .unwrap()
            .unwrap();
    running.abort();
    server.abort();

    let fetched = std::fs::read(bundle::path(on_a.path(), &skill.digest)).unwrap();
    assert_eq!(fetched, uploaded);
    assert_eq!(
        delivery.skills,
        [(skill.name.clone(), skill.digest.clone())]
    );
    let delivered = into.join("foundry/skills/weekly-deps");
    assert_eq!(
        std::fs::read(delivered.join("references/data.bin")).unwrap(),
        large
    );
    assert!(
        std::fs::read_to_string(delivered.join("SKILL.md"))
            .unwrap()
            .contains("# Deps")
    );
}
