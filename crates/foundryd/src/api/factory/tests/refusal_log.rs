use axum::http::StatusCode;

use super::arbiter::{answer, owned, start};
use super::*;
use crate::test_log::Logged;

const TOKEN: &str = "ghs_refusalLogToken0123456789abcdefXYZ";

fn from_here(logged: &Logged) -> Vec<String> {
    logged
        .warnings()
        .into_iter()
        .filter(|line| line.contains("worker route"))
        .collect()
}

#[tokio::test]
async fn a_refused_ruling_start_logs_one_line_with_the_route_the_status_and_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let logged = Logged::default();
    let _capture = logged.capture();

    let (status, said) = answer(
        &api,
        Worker::Arbiter(id),
        start(|body| body["effort"] = "".into()),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let line = &warnings[0];
    assert!(line.contains("Arbiter("), "{line}");
    assert!(line.contains(&id.to_string()), "{line}");
    assert!(line.contains("422"), "{line}");
    assert!(line.contains("an effort is one word"), "{line}");
}

#[tokio::test]
async fn a_refused_ruling_start_logs_no_token_it_was_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    type Change = Box<dyn Fn(&mut Value)>;
    let bad: Vec<Change> = vec![
        Box::new(|body| body["effort"] = "".into()),
        Box::new(|body| body["head"] = "abc123".into()),
        Box::new(|body| body["pull_request"] = TOKEN.into()),
        Box::new(|body| body[TOKEN] = "x".into()),
        Box::new(|body| body["login"] = serde_json::json!([TOKEN])),
    ];
    for change in bad {
        let logged = Logged::default();
        let _capture = logged.capture();

        let (status, said) = answer(
            &api,
            Worker::Arbiter(id),
            start(|body| {
                body["token"] = TOKEN.into();
                change(body);
            }),
        )
        .await;

        assert!(status.is_client_error(), "{status}: {said}");
        assert_eq!(from_here(&logged).len(), 1, "{}", logged.text());
        assert!(!logged.text().contains(TOKEN), "{}", logged.text());
    }
}

#[tokio::test]
async fn a_route_answered_202_logs_no_line_from_here() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let logged = Logged::default();
    let _capture = logged.capture();

    let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(from_here(&logged).is_empty(), "{}", logged.text());
}

#[tokio::test]
async fn a_5xx_a_worker_route_answers_is_logged_once() {
    let id = WorkspaceId::random();
    let logged = Logged::default();
    let _capture = logged.capture();

    let response = refused(
        Worker::Arbiter(id),
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the store is gone".into(),
        ),
    );

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body, serde_json::json!({ "error": "the store is gone" }));
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let line = &warnings[0];
    assert!(line.contains("Arbiter("), "{line}");
    assert!(line.contains("500"), "{line}");
    assert!(line.contains("the store is gone"), "{line}");
}

fn a_live_session_of_mine(api: &Api) -> SessionId {
    let me = api.peers.me();
    let id = SessionId::random();
    let mut store = crate::lock::lock(&api.store);
    let version = store.own_next_version().unwrap();
    let record = foundry_proto::record::AnyRecord::Session(foundry_proto::record::Record {
        owner: me,
        version,
        deleted: false,
        body: foundry_proto::record::Session {
            id,
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "claude-opus-5-5".into(),
            state: foundry_proto::state::SessionState::Working,
            ..foundry_proto::record::Session::fixture()
        },
    });
    store.apply(&record, me).unwrap();
    id
}

#[tokio::test]
async fn a_turn_read_answered_not_written_yet_logs_no_line() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let session = a_live_session_of_mine(&api);
    let logged = Logged::default();
    let _capture = logged.capture();

    let (status, said) = answer(
        &api,
        Worker::Turn(session),
        Bytes::from(serde_json::json!({ "turn": 1 }).to_string()),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    let body: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "error": format!("turn 1 of factory session {session} is not written yet")
        })
    );
    assert!(logged.warnings().is_empty(), "{}", logged.text());
    assert!(from_here(&logged).is_empty(), "{}", logged.text());
}

#[tokio::test]
async fn a_turn_read_answered_gone_still_logs_one_line_from_here() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let session = SessionId::random();
    let logged = Logged::default();
    let _capture = logged.capture();

    let (status, said) = answer(
        &api,
        Worker::Turn(session),
        Bytes::from(serde_json::json!({ "turn": 1 }).to_string()),
    )
    .await;

    assert_eq!(status, StatusCode::GONE, "{said}");
    let lines = from_here(&logged);
    assert_eq!(lines.len(), 1, "{}", logged.text());
    assert!(lines[0].contains("Turn("), "{}", lines[0]);
    assert!(lines[0].contains("410"), "{}", lines[0]);
}
