use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_millis()).unwrap()
}

fn ended(daemon: &Daemon, workspace: WorkspaceId, transcript: String) -> SessionId {
    let mut store = daemon.store.lock().unwrap();
    let version = store.own_next_version().unwrap();
    let mut record = peer_session(daemon.me, version, SessionState::Finished);
    let AnyRecord::Session(session) = &mut record else {
        unreachable!()
    };
    session.body.workspace = workspace;
    session.body.since = Some(now_ms());
    session.body.conversation = Some("conv-a".into());
    session.body.transcript = Some(transcript);
    let id = session.body.id;
    store.apply(&record, daemon.me).unwrap();
    id
}

fn written_transcript(daemon: &Daemon) -> String {
    let path = daemon.data.path().join("conv-a.jsonl");
    std::fs::write(&path, "{}\n").unwrap();
    path.to_string_lossy().into_owned()
}

fn sessions_with(daemon: &Daemon, from: SessionId) -> Vec<Record<Session>> {
    daemon
        .records()
        .into_iter()
        .filter_map(|r| match r {
            AnyRecord::Session(s) if s.body.resumed_from == Some(from) => Some(s),
            _ => None,
        })
        .collect()
}

async fn unsettle(daemon: &Daemon, id: SessionId) -> Reply {
    daemon
        .call("POST", &format!("/api/sessions/{id}/unsettle"), None)
        .await
}

#[tokio::test]
async fn a_settled_session_is_resumed_in_a_new_terminal_and_a_second_call_is_404() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "resumed").await;
    let transcript = written_transcript(&daemon);
    let id = ended(&daemon, workspace, transcript.clone());

    let reply = unsettle(&daemon, id).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let terminal: TerminalId = serde_json::from_value(reply.json()["terminal"].clone()).unwrap();
    let new = sessions_with(&daemon, id);
    assert_eq!(new.len(), 1, "{new:?}");
    assert_eq!(new[0].body.terminal, terminal);
    assert_eq!(new[0].body.workspace, workspace);
    assert_eq!(new[0].body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(new[0].body.transcript.as_deref(), Some(transcript.as_str()));
    let old = session_record(&daemon, id);
    assert!(old.deleted);
    assert_eq!(old.body.conversation, None);
    assert_eq!(old.body.transcript, None);

    let reply = unsettle(&daemon, id).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    assert_eq!(sessions_with(&daemon, id).len(), 1);
}

#[tokio::test]
async fn an_unknown_session_is_404() {
    let daemon = Daemon::new(TURN).await;
    let reply = unsettle(&daemon, SessionId::random()).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_session_whose_transcript_is_missing_is_410_and_deleted() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "gone").await;
    let missing = daemon.data.path().join("nowhere.jsonl");
    let id = ended(&daemon, workspace, missing.to_string_lossy().into_owned());

    let reply = unsettle(&daemon, id).await;
    assert_eq!(reply.status, 410, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"error": "The conversation is gone"})
    );
    let old = session_record(&daemon, id);
    assert!(old.deleted);
    assert_eq!(old.body.conversation, None);
    assert!(sessions_with(&daemon, id).is_empty());
}

#[tokio::test]
async fn a_session_whose_archived_workspace_cannot_be_restored_is_409_and_kept() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "archived").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let id = ended(&daemon, workspace, written_transcript(&daemon));
    let before = session_record(&daemon, id);
    let archived = daemon.store.lock().unwrap().workspace(workspace).unwrap();

    let reply = unsettle(&daemon, id).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"error": "The session's folder is neither the workspace's folder nor its old branch-named folder"})
    );
    assert_eq!(session_record(&daemon, id), before);
    let after = daemon.store.lock().unwrap().workspace(workspace).unwrap();
    assert!(after.as_ref().is_some_and(|r| r.deleted));
    assert_eq!(after, archived);
}

#[tokio::test]
async fn a_transcript_that_cannot_be_read_is_500_and_changes_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "unreadable").await;
    let file = daemon.data.path().join("plain");
    std::fs::write(&file, "x").unwrap();
    let under = file.join("conv-a.jsonl");
    let id = ended(&daemon, workspace, under.to_string_lossy().into_owned());
    let before = session_record(&daemon, id);

    let reply = unsettle(&daemon, id).await;
    assert_eq!(reply.status, 500, "{}", reply.body);
    assert_eq!(session_record(&daemon, id), before);
}

#[tokio::test]
async fn an_unsettle_of_an_offline_machines_session_is_503_and_changes_nothing() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let theirs = peer_session(peer, 1, SessionState::Finished);
    daemon.store.lock().unwrap().apply(&theirs, peer).unwrap();
    let AnyRecord::Session(record) = &theirs else {
        unreachable!()
    };

    let reply = unsettle(&daemon, record.body.id).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");
    assert_eq!(&session_record(&daemon, record.body.id), record);
}
