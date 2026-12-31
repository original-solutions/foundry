use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

fn stopped(daemon: &Daemon, workspace: WorkspaceId, run: &str) -> SessionId {
    let transcript = daemon.data.path().join("conv-stopped.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let mut store = daemon.store.lock().unwrap();
    let version = store.own_next_version().unwrap();
    let mut record = peer_session(daemon.me, version, SessionState::Finished);
    let AnyRecord::Session(session) = &mut record else {
        unreachable!()
    };
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    session.body.workspace = workspace;
    session.body.since = Some(u64::try_from(since.as_millis()).unwrap());
    session.body.conversation = Some("conv-stopped".into());
    session.body.transcript = Some(transcript.to_string_lossy().into_owned());
    session.body.run = Some(run.parse().unwrap());
    let id = session.body.id;
    store.apply(&record, daemon.me).unwrap();
    id
}

async fn resumed(comment: Option<u64>) -> (Daemon, serde_json::Value, SessionId) {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "stopped").await;
    daemon
        .secrets
        .set(
            &format!("{}{FACTORY_LOGIN}", crate::secrets::GITHUB_PREFIX),
            TOKEN,
        )
        .unwrap();
    let old = stopped(&daemon, workspace, "acme__widgets__2056__1");
    let mut body = serde_json::json!({
        "project": project,
        "login": FACTORY_LOGIN,
        "model": MODEL,
        "effort": "high",
        "message": { "line": "Try the other approach." },
        "run": "acme__widgets__2056__2",
    });
    if let Some(comment) = comment {
        body["comment"] = comment.into();
    }
    let reply = carried(
        &daemon,
        &format!("/api/sessions/{old}/factory/resume"),
        Some(body),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let answer = reply.json();
    let session = serde_json::from_value(answer["session"].clone()).unwrap();
    (daemon, answer, session)
}

fn mark(daemon: &Daemon, session: SessionId) -> std::path::PathBuf {
    daemon
        .data
        .path()
        .join("sessions")
        .join(session.to_string())
        .join("asked-by-comment")
}

#[tokio::test]
async fn the_route_marks_the_session_with_the_comment_and_answers_with_it() {
    let (daemon, answer, session) = resumed(Some(31)).await;
    assert_eq!(answer["comment"], 31, "{answer}");
    assert_eq!(
        std::fs::read_to_string(mark(&daemon, session)).unwrap(),
        "31"
    );
}

async fn whether_started(daemon: &Daemon, old: SessionId, run: &str) -> serde_json::Value {
    let reply = carried(
        daemon,
        &format!("/api/sessions/{old}/factory/resumed"),
        Some(serde_json::json!({ "run": run })),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

#[tokio::test]
async fn asked_whether_a_resume_started_the_route_says_no_and_starts_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "stopped").await;
    let old = stopped(&daemon, workspace, "acme__widgets__2056__1");
    let answer = whether_started(&daemon, old, "acme__widgets__2056__2").await;
    assert_eq!(answer, serde_json::json!({ "started": false }));
    let sessions = daemon
        .store
        .lock()
        .unwrap()
        .sessions_of(daemon.me)
        .unwrap()
        .into_iter()
        .map(|record| record.body.id)
        .collect::<Vec<_>>();
    assert_eq!(sessions, [old]);
}

#[tokio::test]
async fn asked_whether_a_resume_started_the_route_answers_as_the_start_did() {
    let (daemon, answer, session) = resumed(Some(31)).await;
    let old = daemon
        .store
        .lock()
        .unwrap()
        .session(session)
        .unwrap()
        .and_then(|record| record.body.resumed_from)
        .unwrap();
    let again = whether_started(&daemon, old, "acme__widgets__2056__2").await;
    assert_eq!(again, answer);
    assert_eq!(
        whether_started(&daemon, old, "acme__widgets__2056__3").await,
        serde_json::json!({ "started": false })
    );
}

#[tokio::test]
async fn the_route_marks_nothing_for_a_resume_no_comment_asked_for() {
    let (daemon, answer, session) = resumed(None).await;
    assert!(answer.get("comment").is_none(), "{answer}");
    assert!(!mark(&daemon, session).exists());
}
