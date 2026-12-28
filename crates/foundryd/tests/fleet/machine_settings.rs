//! Fleet tests of a secret stored from one machine's UI and carried to the machine it names:
//! it lands in that machine's secret store only, and in no record, answer or log line.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundry_proto::messages::{MACHINE_SETTINGS_SINCE, PeerMessage};
use foundry_proto::settings::Machine;
use foundryd::api::{self, Api};
use foundryd::gateway::Reader;
use foundryd::secrets::{Kept, Secrets};
use foundryd::sessions::{self, Sessions};
use foundryd::store::Store;
use foundryd::sync::{Conn, Dialer, Peers};
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;
use futures::future::BoxFuture;
use serde_json::Value;
use tempfile::TempDir;
use tokio::task::JoinHandle;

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
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            &data,
            data.join("foundry-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(me, store.clone(), &data, terminals.clone()));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            &data,
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["false".into()],
                claude_json: data.join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let secrets = Arc::new(Kept::new(crate::factory::Held::default()));
        let mut api = Api::new(
            store,
            peers.clone(),
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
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

/// Counts the links it is asked to dial, and opens none.
struct Counted(Arc<AtomicUsize>);

impl Dialer for Counted {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(io::Error::other("no links in this test")) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_secret_naming_a_protocol_6_peer_is_503_and_never_dialled() {
    let logged = Logged::everywhere();
    let (me, old) = (MachineId::random(), MachineId::random());
    let dir = tempfile::tempdir().unwrap();
    let dials = Arc::new(AtomicUsize::new(0));
    // Peers with no run loop of their own, so nothing dials but a call.
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert!(store.apply_settings(settings_for(&[me, old])).unwrap());
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(Counted(dials.clone())));
    let served = Served::over(me, store, peers.clone()).await;
    let (near, far) = Conn::pair();
    let accepting = peers.clone();
    tokio::spawn(async move { accepting.accept(far).await });
    for message in [
        PeerMessage::Hello {
            protocol: MACHINE_SETTINGS_SINCE - 1,
            machine: old,
            versions: Default::default(),
            factory_versions: Default::default(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: MACHINE_SETTINGS_SINCE - 1,
            records: Vec::new(),
        },
    ] {
        near.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    until(WAIT, "the old peer is heard from", || {
        peers.online().contains(&old)
    })
    .await;
    let body = serde_json::json!({ "name": "github:octocat", "value": TOKEN }).to_string();

    for (path, body) in [
        (format!("/api/machines/{old}/secrets"), body),
        (
            format!("/api/machines/{old}/github/default"),
            r#"{"login":"octocat"}"#.to_owned(),
        ),
    ] {
        let (status, text) = served.post(&path, &body).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
        assert!(!text.contains(TOKEN), "{text}");
    }
    assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
    assert_eq!(served.holds("github:octocat"), None);
    let log = logged.text();
    assert!(
        !log.contains(TOKEN) && !log.contains(&hex(TOKEN)),
        "the log holds the value"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_vims_token_naming_a_protocol_7_peer_is_503_and_never_dialled() {
    let logged = Logged::everywhere();
    let (me, old) = (MachineId::random(), MachineId::random());
    let dir = tempfile::tempdir().unwrap();
    let dials = Arc::new(AtomicUsize::new(0));
    // Peers with no run loop of their own, so nothing dials but a call.
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert!(store.apply_settings(settings_for(&[me, old])).unwrap());
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(Counted(dials.clone())));
    let served = Served::over(me, store, peers.clone()).await;
    let (near, far) = Conn::pair();
    let accepting = peers.clone();
    tokio::spawn(async move { accepting.accept(far).await });
    for message in [
        PeerMessage::Hello {
            protocol: MACHINE_SETTINGS_SINCE,
            machine: old,
            versions: Default::default(),
            factory_versions: Default::default(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: MACHINE_SETTINGS_SINCE,
            records: Vec::new(),
        },
    ] {
        near.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    until(WAIT, "the old peer is heard from", || {
        peers.online().contains(&old)
    })
    .await;
    let body = serde_json::json!({ "name": "vims", "value": TOKEN }).to_string();

    for (path, body) in [(format!("/api/machines/{old}/secrets"), body)] {
        let (status, text) = served.post(&path, &body).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
        assert!(!text.contains(TOKEN), "{text}");
    }
    assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
    assert_eq!(served.holds("vims"), None);
    let log = logged.text();
    assert!(
        !log.contains(TOKEN) && !log.contains(&hex(TOKEN)),
        "the log holds the value"
    );
}
