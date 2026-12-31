use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_millis()).unwrap()
}

fn settled_in(daemon: &Daemon, workspace: WorkspaceId, folder: &Path) -> SessionId {
    let transcript = daemon.data.path().join("conv-a.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let mut store = daemon.store.lock().unwrap();
    let version = store.own_next_version().unwrap();
    let mut record = peer_session(daemon.me, version, SessionState::Finished);
    let AnyRecord::Session(session) = &mut record else {
        unreachable!()
    };
    session.body.workspace = workspace;
    session.body.since = Some(now_ms());
    session.body.folder = Some(folder.to_string_lossy().into_owned());
    session.body.conversation = Some("conv-a".into());
    session.body.transcript = Some(transcript.to_string_lossy().into_owned());
    let id = session.body.id;
    store.apply(&record, daemon.me).unwrap();
    id
}

async fn post(daemon: &Daemon, id: SessionId, action: &str) -> Reply {
    daemon
        .call("POST", &format!("/api/sessions/{id}/{action}"), None)
        .await
}

#[tokio::test]
async fn a_session_whose_branch_is_gone_cannot_be_resumed_but_is_forgotten_once() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "forgotten").await;
    let body = daemon
        .store
        .lock()
        .unwrap()
        .workspace(workspace)
        .unwrap()
        .unwrap()
        .body;
    let folder = daemon
        .data
        .path()
        .join("worktrees")
        .join(project.to_string())
        .join(workspace.to_string());
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let clone = daemon
        .data
        .path()
        .join("clones")
        .join(format!("{project}.git"));
    git(&clone, &["branch", "-D", &body.branch]);
    let id = settled_in(&daemon, workspace, &folder);

    let reply = post(&daemon, id, "unsettle").await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"error": format!("The workspace's branch {} is gone", body.branch)})
    );
    assert!(!session_record(&daemon, id).deleted);

    let reply = post(&daemon, id, "forget").await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(reply.body, "");
    let record = session_record(&daemon, id);
    assert!(record.deleted);
    assert_eq!(record.body.folder, None);
    assert_eq!(record.body.conversation, None);
    assert_eq!(record.body.transcript, None);

    let reply = post(&daemon, id, "forget").await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"error": format!("no resumable session {id} on this machine")})
    );
}

#[tokio::test]
async fn a_forget_with_a_malformed_id_is_refused_as_an_unsettle_is() {
    let daemon = Daemon::new(TURN).await;
    let unsettle = daemon
        .call("POST", "/api/sessions/not-an-id/unsettle", None)
        .await;
    let forget = daemon
        .call("POST", "/api/sessions/not-an-id/forget", None)
        .await;
    assert_eq!(forget.status, unsettle.status, "{}", forget.body);
    assert_eq!(forget.body, unsettle.body);
    assert_eq!(
        forget.json(),
        serde_json::json!({"error": "no session \"not-an-id\" here"})
    );
}
