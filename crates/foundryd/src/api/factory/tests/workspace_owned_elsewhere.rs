use axum::http::StatusCode;
use foundry_proto::record::{AnyRecord, Record, Workspace};

use super::super::super::council_review::{Councils, test_hosts::Parked};
use super::arbiter::{HEAD, a_repo_in, answer, held, review_body, start as ruling};
use super::council_review_routes::council;
use super::director::{start as directing, waiting};
use super::*;

const BUSY: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn file_ask(commit: &str) -> Bytes {
    let path = FactoryFile::AcReceipt.path();
    Bytes::from(serde_json::json!({ "path": path, "commit": commit }).to_string())
}

fn here_and_elsewhere(dir: &std::path::Path) -> (Api, WorkspaceId, WorkspaceId) {
    let (mut api, _held, ours) = held(dir);
    waiting(&mut api);
    api.councils = Councils::new(Arc::new(Parked));
    let (other, id) = (MachineId::random(), WorkspaceId::random());
    let record = AnyRecord::Workspace(Record {
        owner: other,
        version: 1,
        deleted: false,
        body: Workspace {
            id,
            project: ProjectId(uuid::Uuid::from_u128(5)),
            name: "fac/9-1-g1".into(),
            branch: String::new(),
            base: "main".into(),
            setup: None,
        },
    });
    let mut store = crate::lock::lock(&api.store);
    store.apply(&record, other).unwrap();
    assert_eq!(store.workspace(id).unwrap().unwrap().owner, other);
    drop(store);
    (api, ours, id)
}

fn start_jobs(api: &Api, id: WorkspaceId) {
    let mut review: ReviewAsk = serde_json::from_slice(&review_body()).unwrap();
    review.review.head = BUSY.into();
    api.rounds.begin(
        id,
        ReviewStart {
            project: review.project,
            model: review.model,
            effort: review.effort,
            review: review.review,
        },
    );
    let head = |body: &mut Value| body["head"] = BUSY.into();
    assert!(
        api.arbiters
            .begin(id, serde_json::from_slice(&ruling(head)).unwrap())
    );
    api.directors
        .begin(id, serde_json::from_slice(&directing(head)).unwrap());
    api.councils
        .begin(id, serde_json::from_slice(&council(head)).unwrap());
}

fn jobs(api: &Api, id: WorkspaceId, head: &str) -> [bool; 4] {
    [
        api.rounds.has(id, head, 1),
        api.arbiters.has(id, "9-1-a1", head),
        api.directors.has(id, "9-1-d1", head),
        api.councils.has(id, "9-1-a1", head),
    ]
}

async fn refused_with_no_side_effect(worker: fn(WorkspaceId) -> Worker, body: Bytes) {
    let dir = tempfile::tempdir().unwrap();
    let (api, _, foreign) = here_and_elsewhere(dir.path());
    for id in [foreign, WorkspaceId::random()] {
        start_jobs(&api, id);

        let (status, said) = answer(&api, worker(id), body.clone()).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap(),
            serde_json::json!({ "error": format!("no workspace {id} here") })
        );
        assert_eq!(jobs(&api, id, BUSY), [true; 4], "a job was stopped");
        assert_eq!(jobs(&api, id, HEAD), [false; 4], "a job was started");
        assert_eq!(api.sessions.factory_ends(id), 0, "sessions were ended");
    }
}

#[tokio::test]
async fn an_end_is_404_and_stops_nothing() {
    refused_with_no_side_effect(Worker::End, Bytes::new()).await;
}

#[tokio::test]
async fn a_review_start_is_404_and_touches_no_job() {
    refused_with_no_side_effect(Worker::Review, review_body()).await;
}

#[tokio::test]
async fn a_ruling_start_is_404_and_touches_no_job() {
    refused_with_no_side_effect(Worker::Arbiter, ruling(|_| {})).await;
}

#[tokio::test]
async fn a_ruling_stop_is_404_and_stops_nothing() {
    refused_with_no_side_effect(Worker::ArbiterStop, Bytes::new()).await;
}

#[tokio::test]
async fn a_director_start_is_404_and_touches_no_job() {
    refused_with_no_side_effect(Worker::Director, directing(|_| {})).await;
}

#[tokio::test]
async fn a_file_read_is_404_and_touches_no_job() {
    refused_with_no_side_effect(Worker::File, file_ask(HEAD)).await;
}

#[tokio::test]
async fn the_same_requests_are_taken_for_a_workspace_of_this_machine() {
    type Ask = (fn(WorkspaceId) -> Worker, Bytes, StatusCode);
    let asks: [Ask; 5] = [
        (Worker::End, Bytes::new(), StatusCode::NO_CONTENT),
        (Worker::Review, review_body(), StatusCode::ACCEPTED),
        (Worker::Arbiter, ruling(|_| {}), StatusCode::ACCEPTED),
        (Worker::ArbiterStop, Bytes::new(), StatusCode::OK),
        (Worker::Director, directing(|_| {}), StatusCode::ACCEPTED),
    ];
    for (worker, body, taken) in asks {
        let dir = tempfile::tempdir().unwrap();
        let (api, ours, _) = here_and_elsewhere(dir.path());
        let (status, said) = answer(&api, worker(ours), body).await;
        assert_eq!(status, taken, "{:?}: {said}", worker(ours));
    }
    let dir = tempfile::tempdir().unwrap();
    let (api, ours, _) = here_and_elsewhere(dir.path());
    let (_, head) = a_repo_in(&api, ours).await;
    let (status, said) = answer(&api, Worker::File(ours), file_ask(&head)).await;
    assert_eq!(status, StatusCode::OK, "{said}");
}

fn source_of(name: &str) -> &'static str {
    let source = include_str!("../worker.rs");
    let from = source.find(&format!("\nasync fn {name}(")).unwrap();
    let body = &source[from..];
    &body[..body.find("\n}\n").unwrap()]
}

#[test]
fn six_routes_ask_owned_here_and_repeat_no_owner_check() {
    let compares = |name: &str| source_of(name).matches(".owner == ").count();
    let repeat: Vec<&str> = [
        "end",
        "review",
        "arbiter",
        "arbiter_stop",
        "director",
        "file",
    ]
    .into_iter()
    .filter(|name| {
        let asks = source_of(name)
            .matches("owned_here(api, id).await?;")
            .count();
        compares(name) != 0 || asks != 1
    })
    .collect();
    assert!(repeat.is_empty(), "these do not use owned_here: {repeat:?}");
    assert_eq!(compares("owned_here"), 1);
}
