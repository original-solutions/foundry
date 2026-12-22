use std::sync::{Arc, Mutex};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use foundry_proto::units::EpochMs;
use serde::Deserialize;

use super::factory::believed_statuses;
use super::{ApiError, on_store};
use crate::attention::Attention;
use crate::digest::shape::Digest;
use crate::digest::since;
use crate::store::Store;
use crate::sync::Peers;

#[derive(Clone)]
struct Served {
    attention: Arc<Attention>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
}

pub fn router(attention: Arc<Attention>, store: Arc<Mutex<Store>>, peers: Peers) -> Router {
    Router::new()
        .route("/api/digest", get(digest))
        .with_state(Served {
            attention,
            store,
            peers,
        })
}

#[derive(Deserialize)]
struct Asked {
    since: u64,
}

async fn digest(
    State(served): State<Served>,
    asked: Result<Query<Asked>, QueryRejection>,
) -> Result<Json<Digest>, ApiError> {
    let Ok(Query(Asked { since: from })) = asked else {
        return Err(ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "since is a time in milliseconds".into(),
        ));
    };
    let items = served.attention.items().await?;
    let online = served.peers.online();
    let digest = on_store(&served.store, move |store| {
        let status = believed_statuses(store, &store.settings()?, &online)?;
        since(store, &items, &status, EpochMs(from))
    })
    .await?;
    Ok(Json(digest))
}

#[cfg(test)]
mod route {
    use std::sync::{Arc, Mutex};

    use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunId};
    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::record::{AnyRecord, Record};
    use foundry_proto::settings::{Machine, Project};
    use foundry_proto::units::EpochMs;
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::router;
    use crate::attention::Attention;
    use crate::coordinator::Coordinator;
    use crate::factory::ledger::testing::{T0, open_store, put};
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    async fn asked(me: MachineId, store: &Arc<Mutex<Store>>, path: &str) -> (u16, String) {
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        let attention = Attention::new(me, store.clone(), peers.clone(), coordinator);
        let app = router(Arc::new(attention), store.clone(), peers);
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
}
