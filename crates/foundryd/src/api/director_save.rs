use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::routing::post;
use axum::{Json, Router};
use foundry_proto::director_thread::{DirectorSaved, ProposedLearning};
use foundry_proto::factory::FactoryBody;
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{Edit, EditId, Stamp};
use serde::Serialize;
use uuid::Uuid;

use super::director_settings::learning_refusal;
use super::{ApiError, answered, not_carried, on_store};
use crate::attention::{Acting, acting_for};
use crate::coordinator::Coordinator;
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::{CARRIED, CallError};

struct Held {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>, peers: Peers) -> Router {
    Router::new()
        .route(
            "/api/director/summaries/{seq}/{by}/learnings/{index}/save",
            post(save),
        )
        .with_state(Arc::new(Held {
            coordinator,
            store,
            peers,
        }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorProposalSaved {
    saved: bool,
}

fn edit_of(summary: Stamp, proposal: u32) -> EditId {
    let place = (u128::from(summary.seq) << 32) | u128::from(proposal);
    EditId(Uuid::from_u128(summary.by.0.as_u128() ^ place))
}

fn named(seq: &str, by: &str, index: &str) -> Option<(Stamp, u32)> {
    let summary = Stamp {
        seq: seq.parse().ok()?,
        by: MachineId(by.parse().ok()?),
    };
    Some((summary, index.parse().ok()?))
}

fn proposed(
    store: &Store,
    summary: &Stamp,
    proposal: u32,
) -> Result<Option<ProposedLearning>, StoreError> {
    Ok(store
        .director_summary(summary)?
        .and_then(|held| held.learnings.into_iter().nth(proposal as usize)))
}

async fn save(
    State(held): State<Arc<Held>>,
    Path((seq, by, index)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let gone = || ApiError::NotFound("no such proposed learning here".to_owned());
    let (summary, proposal) = named(&seq, &by, &index).ok_or_else(gone)?;
    match acting_for(
        held.coordinator.acting().await?,
        held.peers.me(),
        headers.contains_key(CARRIED),
    ) {
        Acting::Here => {}
        Acting::NoLonger => {
            return Err(ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "this machine no longer acts as coordinator, so nothing was saved; press Save \
                 again"
                    .to_owned(),
            ));
        }
        Acting::Carry(acting) => {
            let path = format!(
                "/api/director/summaries/{}/{}/learnings/{proposal}/save",
                summary.seq, summary.by
            );
            return Ok(match held.peers.call(acting, &path, None, &[]).await {
                Ok(answer) => answered(answer),
                Err(CallError::Older(name)) => {
                    return Err(ApiError::Rejected(
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!(
                            "{name} runs an older Foundry, which cannot save a proposed \
                             learning: update {name}"
                        ),
                    ));
                }
                Err(refused) => not_carried(&refused),
            });
        }
    }
    let (learning, saved) = on_store(&held.store, move |store| {
        Ok((
            proposed(store, &summary, proposal)?,
            store.proposal_saved(&summary, proposal)?,
        ))
    })
    .await?;
    let learning = learning.ok_or_else(gone)?;
    if !saved {
        held.coordinator
            .edit_as(
                edit_of(summary, proposal),
                Edit::AddLearning {
                    project: learning.project,
                    text: learning.text,
                },
            )
            .await
            .map_err(learning_refusal)?;
        let me = held.peers.me();
        on_store(&held.store, move |store| {
            store.write_own_factory(
                me,
                FactoryBody::DirectorSaved(DirectorSaved { summary, proposal }),
            )
        })
        .await?;
    }
    Ok(Json(DirectorProposalSaved { saved: true }).into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::director_thread::{DirectorSaved, DirectorSummary, ProposedLearning};
    use foundry_proto::factory::FactoryBody;
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::messages::{DIRECTOR_SAVE_SINCE, PROTOCOL, PeerMessage};
    use foundry_proto::settings::{Edit, Machine, Project, Stamp};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::{edit_of, router};
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::call::CARRIED;
    use crate::sync::{Conn, Dialer, Peers};

    struct Answers(Arc<Mutex<Vec<String>>>);

    impl Dialer for Answers {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            let (near, far) = Conn::pair();
            let paths = self.0.clone();
            tokio::spawn(async move {
                let Conn { send, mut recv } = far;
                let Some(text) = recv.recv().await else {
                    return;
                };
                if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                    paths.lock().unwrap().push(call.path);
                }
                let body = Hex::of(br#"{"saved":true}"#);
                let answer = json!({ "type": "answer", "status": 200, "body": body, "version": 0 });
                let _ = send.send(answer.to_string()).await;
            });
            Box::pin(async { Ok(near) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        me: MachineId,
        project: ProjectId,
        store: Arc<Mutex<Store>>,
        coordinator: Arc<Coordinator>,
        peers: Peers,
        called: Arc<Mutex<Vec<String>>>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new() -> Self {
            Self::with(None).await
        }

        async fn with(acting: Option<MachineId>) -> Self {
            Self::speaking(acting, PROTOCOL).await
        }

        async fn speaking(acting: Option<MachineId>, protocol: u16) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let project = ProjectId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.projects.push(Project {
                id: project,
                name: "foundry".into(),
                repo: "acme/foundry".into(),
            });
            held.machines = [Some(me), acting]
                .into_iter()
                .flatten()
                .map(|id| Machine {
                    id,
                    name: id.to_string(),
                    address: "100.64.0.1".into(),
                    key: Hex::default(),
                })
                .collect();
            held.priority = acting.into_iter().chain([me]).collect();
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let called = Arc::new(Mutex::new(Vec::new()));
            let peers = Peers::new(me, store.clone(), Arc::new(Answers(called.clone())));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let app = router(coordinator.clone(), store.clone(), peers.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let served = Self {
                _data: data,
                me,
                project,
                store,
                coordinator,
                peers,
                called,
                addr,
                _server: server,
            };
            if let Some(peer) = acting {
                served.link(peer, protocol).await;
            }
            served
        }

        async fn link(&self, peer: MachineId, protocol: u16) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            tokio::spawn(async move {
                let _send = send;
                while recv.recv().await.is_some() {}
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(tokio::time::Instant::now() < deadline, "no link");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        fn summarised(&self, texts: &[&str]) -> Stamp {
            let proposals = texts.iter().map(|text| (self.project, *text)).collect();
            self.summarised_for(proposals)
        }

        fn summarised_for(&self, proposals: Vec<(ProjectId, &str)>) -> Stamp {
            let learnings = proposals
                .into_iter()
                .map(|(project, text)| ProposedLearning {
                    project,
                    text: text.into(),
                    quotes: vec![],
                })
                .collect();
            let (place, _) = self
                .store
                .lock()
                .unwrap()
                .write_thread_entry(self.me, |place| {
                    FactoryBody::DirectorSummary(DirectorSummary {
                        place,
                        at: "2026-12-22T09:00:00.000Z".into(),
                        text: "What happened.".into(),
                        learnings,
                        covers: vec![],
                    })
                })
                .unwrap();
            place
        }

        fn learnings(&self) -> Vec<(u64, String)> {
            let settings = self.store.lock().unwrap().settings().unwrap();
            settings
                .learnings
                .get(&self.project)
                .into_iter()
                .flatten()
                .map(|(number, learning)| (*number, learning.text.clone()))
                .collect()
        }

        fn saved(&self, summary: Stamp, index: u32) -> bool {
            self.store
                .lock()
                .unwrap()
                .proposal_saved(&summary, index)
                .unwrap()
        }

        async fn press(&self, summary: Stamp, index: u32) -> (u16, Value) {
            self.call(&path(summary, index), "").await
        }

        async fn call(&self, path: &str, marked: &str) -> (u16, Value) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{marked}\
                 Content-Length: 0\r\n\r\n",
                self.addr
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the route answers in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
            )
        }
    }

    fn path(summary: Stamp, index: u32) -> String {
        format!(
            "/api/director/summaries/{}/{}/learnings/{index}/save",
            summary.seq, summary.by
        )
    }

    fn only(number: u64, text: &str) -> Vec<(u64, String)> {
        vec![(number, text.to_owned())]
    }

    #[tokio::test]
    async fn a_save_carried_to_the_acting_machine_is_saved_there() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file."]);

        let carried = format!("{CARRIED}: 1\r\n");
        let answer = served.call(&path(summary, 0), &carried).await;

        assert_eq!(answer, (200, json!({ "saved": true })));
        assert_eq!(served.learnings(), only(1, "Name the file."));
        assert!(served.saved(summary, 0));
    }

    #[tokio::test]
    async fn a_proposal_saved_twice_adds_one_learning_with_a_new_number() {
        let served = Served::new().await;
        served
            .coordinator
            .edit(Edit::AddLearning {
                project: served.project,
                text: "Keep a flag off until its release.".into(),
            })
            .await
            .unwrap();
        let summary = served.summarised(&["Name the file.", "Run one test."]);
        assert!(!served.saved(summary, 1));

        let first = served.press(summary, 1).await;
        let second = served.press(summary, 1).await;

        assert_eq!(first, (200, json!({ "saved": true })));
        assert_eq!(second, (200, json!({ "saved": true })));
        assert_eq!(
            served.learnings(),
            [
                (1, "Keep a flag off until its release.".to_owned()),
                (2, "Run one test.".to_owned()),
            ]
        );
        assert!(served.saved(summary, 1));
        assert!(!served.saved(summary, 0));
    }

    #[tokio::test]
    async fn a_saved_learning_that_was_discarded_is_not_added_again_by_another_press() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file."]);
        assert_eq!(served.press(summary, 0).await.0, 200);
        assert_eq!(served.learnings(), only(1, "Name the file."));
        served
            .coordinator
            .edit(Edit::RemoveLearning {
                project: served.project,
                number: 1,
            })
            .await
            .unwrap();

        assert_eq!(served.press(summary, 0).await.0, 200);

        assert_eq!(served.learnings(), []);
    }

    #[tokio::test]
    async fn a_proposal_another_coordinator_recorded_as_saved_is_not_added_by_a_press_here() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file.", "Run one test."]);
        served
            .store
            .lock()
            .unwrap()
            .write_own_factory(
                served.me,
                FactoryBody::DirectorSaved(DirectorSaved {
                    summary,
                    proposal: 0,
                }),
            )
            .unwrap();

        assert_eq!(
            served.press(summary, 0).await,
            (200, json!({ "saved": true }))
        );
        assert_eq!(served.learnings(), []);

        assert_eq!(served.press(summary, 1).await.0, 200);
        assert_eq!(served.learnings(), only(1, "Run one test."));
    }

    #[tokio::test]
    async fn two_presses_at_once_add_one_learning() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file."]);

        let (first, second) = tokio::join!(served.press(summary, 0), served.press(summary, 0));

        assert_eq!((first.0, second.0), (200, 200));
        assert_eq!(served.learnings(), only(1, "Name the file."));
    }

    #[tokio::test]
    async fn a_press_after_one_cut_short_before_its_record_adds_nothing_more_and_writes_it() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file."]);
        served
            .coordinator
            .edit_as(
                edit_of(summary, 0),
                Edit::AddLearning {
                    project: served.project,
                    text: "Name the file.".into(),
                },
            )
            .await
            .unwrap();
        assert!(!served.saved(summary, 0));

        assert_eq!(served.press(summary, 0).await.0, 200);

        assert_eq!(served.learnings(), only(1, "Name the file."));
        assert!(served.saved(summary, 0));
    }

    #[test]
    fn every_proposal_has_an_edit_of_its_own() {
        let by = MachineId::random();
        let mut seen = std::collections::BTreeSet::new();
        for seq in [1, 2, 3] {
            for index in [0, 1, 2] {
                let summary = Stamp { seq, by };
                assert_eq!(edit_of(summary, index), edit_of(summary, index));
                assert!(seen.insert(edit_of(summary, index)), "{seq} {index}");
            }
        }
    }

    #[tokio::test]
    async fn a_summary_or_a_proposal_that_is_not_there_is_404_and_adds_nothing() {
        let served = Served::new().await;
        let summary = served.summarised(&["Name the file."]);
        let other = Stamp {
            seq: summary.seq,
            by: MachineId::random(),
        };
        let bad_machine = format!(
            "/api/director/summaries/{}/nobody/learnings/0/save",
            summary.seq
        );

        for path in [path(summary, 1), path(other, 0), bad_machine] {
            let (status, answer) = served.call(&path, "").await;
            assert_eq!(status, 404, "{path}");
            assert!(answer["error"].is_string(), "{path} answered {answer}");
        }

        assert_eq!(served.learnings(), []);
        assert!(!served.saved(summary, 1));
    }

    #[tokio::test]
    async fn a_proposal_for_a_project_that_is_gone_is_404_and_is_not_marked_saved() {
        let served = Served::new().await;
        let summary = served.summarised_for(vec![(ProjectId::random(), "Name the file.")]);

        let (status, answer) = served.press(summary, 0).await;

        assert_eq!(status, 404);
        assert!(answer["error"].is_string(), "{answer}");
        assert!(!served.saved(summary, 0));
    }

    #[tokio::test]
    async fn a_press_on_a_machine_that_does_not_act_is_carried_to_the_one_that_does() {
        let served = Served::with(Some(MachineId::random())).await;
        let summary = served.summarised(&["Name the file."]);

        let (status, answer) = served.press(summary, 0).await;

        assert_eq!((status, answer), (200, json!({ "saved": true })));
        assert_eq!(*served.called.lock().unwrap(), [path(summary, 0)]);
        assert_eq!(served.learnings(), []);
        assert!(!served.saved(summary, 0));
    }

    #[tokio::test]
    async fn a_press_with_an_older_acting_machine_is_503_saying_to_update_it_and_sends_nothing() {
        let acting = MachineId::random();
        let served = Served::speaking(Some(acting), DIRECTOR_SAVE_SINCE - 1).await;
        let summary = served.summarised(&["Name the file."]);

        let answer = served.press(summary, 0).await;

        let error = format!(
            "{acting} runs an older Foundry, which cannot save a proposed learning: update {acting}"
        );
        assert_eq!(answer, (503, json!({ "error": error })));
        assert!(served.called.lock().unwrap().is_empty());
        assert_eq!(served.learnings(), vec![]);
        assert!(!served.saved(summary, 0));
    }

    #[tokio::test]
    async fn a_press_carried_to_a_machine_that_no_longer_acts_is_503_and_saves_nothing() {
        let served = Served::with(Some(MachineId::random())).await;
        let summary = served.summarised(&["Name the file."]);

        let (status, answer) = served
            .call(&path(summary, 0), &format!("{CARRIED}: 1\r\n"))
            .await;

        assert_eq!(status, 503, "{answer}");
        assert_eq!(*served.called.lock().unwrap(), Vec::<String>::new());
        assert!(!served.saved(summary, 0));
    }
}
