//! Fleet tests of a secret stored from one machine's UI and carried to the machine it names:
//! it lands in that machine's secret store only, and in no record, answer or log line.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundryd::api;
use foundryd::gateway::Reader;
use foundryd::secrets::{Kept, Secrets};
use foundryd::store::Store;
use foundryd::sync::Peers;
use tempfile::TempDir;
use tokio::task::JoinHandle;

use crate::inert_api::inert_api;
use crate::*;

const WAIT: Duration = Duration::from_secs(20);

/// A token as a user pastes it.
const TOKEN: &str = "ghp_FleetSettingsToken0123456789abcdef";

/// A machine's settings routes on a loopback port, over its store and peers and a secret store
/// of its own, and the carry layer that sends a call naming another machine there.
struct Served {
    addr: SocketAddr,
    secrets: Arc<Kept<crate::factory::Held>>,
    server: JoinHandle<()>,
    _dir: TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Served {
    async fn of(daemon: &Daemon) -> Self {
        Self::over(daemon.id, daemon.store.clone(), daemon.peers.clone()).await
    }

    /// The routes of machine `me` over `store` and `peers`.
    async fn over(me: MachineId, store: Arc<Mutex<Store>>, peers: Peers) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let secrets = Arc::new(Kept::new(crate::factory::Held::default()));
        let mut api = inert_api(me, store, peers.clone(), &data);
        api.secrets = Some(secrets.clone());
        let reader = Arc::new(Reader::new(None, secrets.clone()));
        let app = api::machine_settings::router(api, reader);
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        peers.serve_calls(addr, foundryd::api::carries);
        Self {
            addr,
            secrets,
            server,
            _dir: dir,
        }
    }

    /// `(status, body)` of a `POST` of `body` to `path` on this machine.
    async fn post(&self, path: &str, body: &str) -> (u16, String) {
        let url = format!("http://{}{path}", self.addr);
        let body = body.to_owned();
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let mut answer = agent
                .post(url)
                .header("content-type", "application/json")
                .send(body.as_bytes())
                .unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (answer.status().as_u16(), text)
        })
        .await
        .unwrap()
    }

    fn holds(&self, name: &str) -> Option<String> {
        self.secrets.get(name).unwrap()
    }
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_secret_stored_from_one_machine_reaches_only_the_machine_it_names() {
    let logged = Logged::everywhere();
    let fleet = Fleet::start(3);
    let mut served = Vec::new();
    for daemon in &fleet.daemons {
        served.push(Served::of(daemon).await);
    }
    let (a, b) = (fleet.daemons[0].id, fleet.daemons[1].id);
    until(WAIT, "A links to B", || {
        fleet.daemons[0].peers.linked().contains(&b) && fleet.daemons[0].peers.online().contains(&b)
    })
    .await;
    let body = serde_json::json!({ "name": "github:octocat", "value": TOKEN }).to_string();

    let (status, text) = served[0]
        .post(&format!("/api/machines/{b}/secrets"), &body)
        .await;
    assert_eq!(status, 204, "{text}");
    let (status, text) = served[0]
        .post(
            &format!("/api/machines/{b}/github/default"),
            r#"{"login":"octocat"}"#,
        )
        .await;
    assert_eq!(status, 204, "{text}");

    assert_eq!(served[1].holds("github:octocat").as_deref(), Some(TOKEN));
    assert_eq!(
        served[1].holds("github-default").as_deref(),
        Some("octocat")
    );
    for (i, other) in [(0, &served[0]), (2, &served[2])] {
        assert_eq!(other.holds("github:octocat"), None, "machine {i}");
        assert_eq!(other.holds("github-default"), None, "machine {i}");
    }
    // A name not held there is refused there, and nothing about it is stored on A.
    let (status, text) = served[0]
        .post(
            &format!("/api/machines/{a}/github/default"),
            r#"{"login":"octocat"}"#,
        )
        .await;
    assert_eq!(status, 409, "{text}");

    tokio::time::sleep(Duration::from_millis(500)).await;
    for (i, daemon) in fleet.daemons.iter().enumerate() {
        for record in daemon.dump() {
            assert!(!record.contains(TOKEN), "machine {i}: {record}");
            assert!(!record.contains(&hex(TOKEN)), "machine {i}: {record}");
        }
    }
    let log = logged.text();
    assert!(!log.contains(TOKEN), "the log holds the value");
    assert!(!log.contains(&hex(TOKEN)), "the log holds the value's hex");
}
