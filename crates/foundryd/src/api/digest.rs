use std::sync::{Arc, Mutex};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use foundry_proto::units::EpochMs;
use serde::Deserialize;
use serde_json::Value;

use super::factory::believed_statuses;
use super::{ApiError, blocking, hidden, on_store};
use crate::attention::Attention;
use crate::digest::since;
use crate::secrets::Secrets;
use crate::store::{SharedStore, Store};
use crate::sync::Peers;

#[derive(Clone)]
struct Served {
    attention: Arc<Attention>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    secrets: Arc<dyn Secrets>,
}

pub fn router(
    attention: Arc<Attention>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    secrets: Arc<dyn Secrets>,
) -> Router {
    Router::new()
        .route("/api/digest", get(digest))
        .with_state(Served {
            attention,
            store,
            peers,
            secrets,
        })
}

#[derive(Deserialize)]
struct Asked {
    since: u64,
}

async fn digest(
    State(served): State<Served>,
    asked: Result<Query<Asked>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Ok(Query(Asked { since: from })) = asked else {
        return Err(ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "since is a time in milliseconds".into(),
        ));
    };
    let items = served.attention.items().await?;
    let online = served.peers.online();
    let status = on_store(&served.store, move |store| {
        believed_statuses(store, &store.settings()?, &online)
    })
    .await?;
    let store = SharedStore::from(served.store);
    let digest = blocking(move || since(&store, &items, &status, EpochMs(from))).await??;
    hidden::answer(served.secrets, &digest).await
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod route {
    use std::sync::{Arc, Mutex};

    use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunId};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::record::{AnyRecord, Record};
    use foundry_proto::settings::{Machine, Project, SharedSettings};
    use foundry_proto::units::EpochMs;
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::test_secrets::Switch;
    use super::router;
    use crate::attention::Attention;
    use crate::coordinator::Coordinator;
    use crate::factory::ledger::testing::{T0, open_store, put};
    use crate::secrets::Secrets as _;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    async fn asked(me: MachineId, store: &Arc<Mutex<Store>>, path: &str) -> (u16, String) {
        asked_with(me, store, Arc::new(Switch::default()), path).await
    }

    async fn asked_with(
        me: MachineId,
        store: &Arc<Mutex<Store>>,
        secrets: Arc<Switch>,
        path: &str,
    ) -> (u16, String) {
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        let attention = Attention::new(me, store.clone(), peers.clone(), coordinator);
        let app = router(Arc::new(attention), store.clone(), peers, secrets);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        server.abort();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, body.to_owned())
    }

    #[tokio::test]
    async fn a_since_that_is_not_a_whole_number_is_400() {
        let (_data, store) = open_store();
        for query in [
            "",
            "?since=",
            "?since=yesterday",
            "?since=1.5",
            "?since=-1",
            "?from=1",
        ] {
            let path = format!("/api/digest{query}");
            let (status, body) = asked(MachineId::random(), &store, &path).await;
            assert_eq!(status, 400, "{query} {body}");
            assert!(
                body.contains("since is a time in milliseconds"),
                "{query} {body}"
            );
        }
    }

    #[tokio::test]
    async fn the_digest_has_this_machines_attention_list_and_the_believed_statuses() {
        let (_data, store) = open_store();
        let me = MachineId::random();
        let project = ProjectId::random();
        let run = RunId::new("o/alpha", 7, 1).unwrap();
        let reason = json!({ "reason": "the gate is red" });
        put(&store, me, 1, &run, 1, T0, "stuck", reason, None);
        let schedule = ScheduleId::random();
        let session = json!({
            "id": uuid::Uuid::new_v4(), "workspace": uuid::Uuid::new_v4(),
            "terminal": uuid::Uuid::new_v4(), "model": "sonnet", "state": "waiting_for_you",
            "origin": { "kind": "scheduled", "schedule": schedule, "slot": 5 },
        });
        {
            let mut store = store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.projects.push(Project {
                id: project,
                name: "alpha".into(),
                repo: "https://github.com/o/alpha.git".into(),
                login: None,
            });
            store.apply_settings(held).unwrap();
            let status = |ready: Value| {
                let status = json!({
                    "project": project, "pass": 41, "holds": true, "generation": 3,
                    "not_holding": null, "idle": null, "owner_ignored": false,
                    "ready": ready, "feedback_waiting": [], "runs": [], "held_up": [],
                    "gate_infra": [], "finished": [], "foreign": [],
                    "credential": null,
                });
                FactoryBody::Status(serde_json::from_value(status).unwrap())
            };
            let ours = status(json!([{ "issue": 4, "title": "Ours", "reason": "held: x" }]));
            let theirs = status(json!([{ "issue": 5, "title": "Theirs", "reason": "held: x" }]));
            store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body: serde_json::from_value(session).unwrap(),
                    })
                })
                .unwrap();
            let asks = FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule,
                slot: EpochMs(5),
                at: EpochMs(1),
                event: TrailEvent::State {
                    to: TrailState::WaitingForYou,
                    waiting_for: Some("a permission".into()),
                },
            });
            let records = [
                (me, 2, ours),
                (me, 3, asks),
                (MachineId::random(), 2, theirs),
            ];
            for (owner, version, body) in records {
                let record = FactoryRecord {
                    owner,
                    version,
                    body,
                };
                store.apply_factory(&record, owner).unwrap();
            }
        }
        let read = async |since: u64| -> Value {
            let (status, body) = asked(me, &store, &format!("/api/digest?since={since}")).await;
            assert_eq!(status, 200, "{body}");
            serde_json::from_str(&body).unwrap()
        };
        let digest = read(T0 - 1).await;
        assert_eq!(digest["from"], T0 - 1);
        assert_eq!(digest["wedged_runs"][0]["reason"], "the gate is red");
        assert_eq!(digest["held"][0]["title"], "Ours");
        assert_eq!(digest["held"].as_array().unwrap().len(), 1);
        let needs = digest["needs_you"].as_array().unwrap();
        let waiting: Vec<&Value> = needs
            .iter()
            .filter(|n| n["item"]["kind"] == "session_waiting")
            .collect();
        assert_eq!(waiting.len(), 1, "{digest}");
        assert_eq!(waiting[0]["waiting_for"], "a permission");
        assert_eq!(read(T0).await["wedged_runs"], json!([]));
    }

    #[tokio::test]
    async fn a_dismissed_stuck_run_is_in_neither_list() {
        let (_data, store) = open_store();
        let (me, project) = (MachineId::random(), ProjectId::random());
        let run = RunId::new("o/alpha", 7, 1).unwrap();
        let settings = |change: &dyn Fn(&mut SharedSettings)| {
            let mut store = store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(&mut held);
            store.apply_settings(held).unwrap();
        };
        settings(&|held| {
            held.projects.push(Project {
                id: project,
                name: "alpha".into(),
                repo: "https://github.com/o/alpha.git".into(),
                login: None,
            });
            held.machines.push(Machine {
                id: me,
                name: "forge-mac".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            });
            let on = json!({ "on": true, "logins": ["octocat"] });
            let on = serde_json::from_value(on).unwrap();
            held.project_factory.insert(project, on);
        });
        let reason = json!({ "reason": "the gate is red" });
        put(&store, me, 1, &run, 1, T0, "stuck", reason, None);
        let status = json!({
            "project": project, "pass": 41, "holds": true, "generation": 3,
            "not_holding": null, "idle": null, "owner_ignored": false,
            "ready": [], "feedback_waiting": [], "runs": [], "held_up": [{
                "run": run, "kind": "stuck", "reason": "the gate is red", "held_since": T0,
            }],
            "gate_infra": [], "finished": [], "foreign": [], "credential": null,
        });
        let record = FactoryRecord {
            owner: me,
            version: 2,
            body: FactoryBody::Status(serde_json::from_value(status).unwrap()),
        };
        store.lock().unwrap().apply_factory(&record, me).unwrap();
        let read = async || -> (usize, usize) {
            let (status, body) = asked(me, &store, "/api/digest?since=0").await;
            assert_eq!(status, 200, "{body}");
            let digest: Value = serde_json::from_str(&body).unwrap();
            let stuck = digest["needs_you"].as_array().unwrap().iter();
            (
                stuck.filter(|n| n["item"]["kind"] == "run_stuck").count(),
                digest["wedged_runs"].as_array().unwrap().len(),
            )
        };
        assert_eq!(read().await, (1, 1));
        settings(&|held| {
            held.dismissed.insert(format!("run_stuck:{run}@{T0}"));
        });
        assert_eq!(read().await, (0, 0));
    }

    #[tokio::test]
    async fn a_known_secret_is_hidden_and_an_unreadable_secret_store_is_503() {
        const HELD: &str = "correct-horse-battery";
        let (_data, store) = open_store();
        let me = MachineId::random();
        {
            let mut store = store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.projects.push(Project {
                id: ProjectId::random(),
                name: "alpha".into(),
                repo: "https://github.com/o/alpha.git".into(),
                login: None,
            });
            store.apply_settings(held).unwrap();
        }
        let run = RunId::new("o/alpha", 7, 1).unwrap();
        let reason = json!({ "reason": format!("the push with {HELD} was refused") });
        put(&store, me, 1, &run, 1, T0, "stuck", reason, None);
        let secrets = Arc::new(Switch::default());
        secrets.set("github:softfac-bot", HELD).unwrap();
        let path = "/api/digest?since=0";
        let (status, body) = asked_with(me, &store, secrets.clone(), path).await;
        assert_eq!(status, 200, "{body}");
        let digest: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            digest["wedged_runs"][0]["reason"],
            "the push with *** was refused"
        );
        assert_eq!(digest["wedged_runs"][0]["run"], run.to_string());
        assert!(!body.contains(HELD), "{body}");
        secrets.readable(false);
        let (status, body) = asked_with(me, &store, secrets, path).await;
        assert_eq!(status, 503, "{body}");
        assert!(
            body.contains("the secret store could not be read"),
            "{body}"
        );
        assert!(!body.contains("was refused"), "{body}");
    }
}
