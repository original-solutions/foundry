use std::sync::atomic::Ordering;

use foundry_proto::ids::{ProjectId, TerminalId};
use foundry_proto::record::Workspace;

use super::*;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn transcript(f: &Fixture) -> String {
    let path = f.data.path().join("conv-a.jsonl");
    std::fs::write(&path, "{}\n").unwrap();
    path.to_string_lossy().into_owned()
}

pub(super) fn ended(f: &Fixture) -> Session {
    Session {
        id: SessionId::random(),
        workspace: WorkspaceId::random(),
        terminal: TerminalId::random(),
        model: "old-model".into(),
        state: SessionState::Finished,
        name: Some("kept".into()),
        since: Some(now_ms()),
        folder: Some(f.worktree.path().to_string_lossy().into_owned()),
        conversation: Some("conv-a".into()),
        transcript: Some(transcript(f)),
        ..Session::fixture()
    }
}

pub(super) fn put(f: &Fixture, owner: MachineId, deleted: bool, body: Session) -> SessionId {
    let id = body.id;
    let mut store = f.store.lock().unwrap();
    let version = if owner == f.me {
        store.own_next_version().unwrap()
    } else {
        1
    };
    let record = Record {
        owner,
        version,
        deleted,
        body,
    };
    store.apply(&AnyRecord::Session(record), owner).unwrap();
    id
}

fn settled(f: &Fixture, body: Session) -> SessionId {
    put(f, f.me, false, body)
}

fn archive(f: &Fixture, id: WorkspaceId) {
    let mut store = f.store.lock().unwrap();
    let record = Record {
        owner: f.me,
        version: store.own_next_version().unwrap(),
        deleted: true,
        body: Workspace {
            id,
            project: ProjectId::random(),
            name: "w".into(),
            branch: "feature".into(),
            base: "main".into(),
            setup: None,
        },
    };
    store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
}

fn stored(f: &Fixture, id: SessionId) -> Record<Session> {
    f.store.lock().unwrap().session(id).unwrap().unwrap()
}

fn terminal_deleted(f: &Fixture, id: TerminalId) -> Option<bool> {
    f.store
        .lock()
        .unwrap()
        .terminal(id)
        .unwrap()
        .map(|r| r.deleted)
}

async fn unsettle(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
    let worktree = f.worktree.path().to_path_buf();
    f.sessions
        .unsettle(id, no_restore, |resume| async move {
            f.sessions.start_resumed(&worktree, &resume).await
        })
        .await
}

async fn no_restore(_: WorkspaceId, _: Option<String>) -> Result<Result<(), String>, SessionError> {
    panic!("nothing is restored");
}

fn revive(f: &Fixture, id: WorkspaceId) {
    let mut store = f.store.lock().unwrap();
    let mut record = store.workspace(id).unwrap().unwrap();
    record.version = store.own_next_version().unwrap();
    record.deleted = false;
    store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
}

fn workspace_deleted(f: &Fixture, id: WorkspaceId) -> bool {
    f.store
        .lock()
        .unwrap()
        .workspace(id)
        .unwrap()
        .unwrap()
        .deleted
}

async fn never_started(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
    f.sessions
        .unsettle(id, no_restore, |_| async {
            panic!("nothing is started");
        })
        .await
}

fn replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
    f.store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .filter(|r| r.body.resumed_from == Some(old))
        .collect()
}

fn started(outcome: Result<Unsettled, SessionError>) -> TerminalId {
    match outcome {
        Ok(Unsettled::Started(terminal)) => terminal,
        other => panic!("not started: {other:?}"),
    }
}

fn assert_cleared_and_deleted(f: &Fixture, id: SessionId) {
    let old = stored(f, id);
    assert!(old.deleted);
    assert_eq!(old.body.folder, None);
    assert_eq!(old.body.conversation, None);
    assert_eq!(old.body.transcript, None);
    assert_eq!(old.body.resumed_from, None);
}

const WAITS: &str = "- print_args\n- print: ARGS-DONE\n- wait_input\n";

#[tokio::test]
async fn a_settled_session_is_resumed_in_a_new_session_that_carries_its_conversation() {
    let f = Fixture::new(WAITS).await;
    let body = ended(&f);
    let (workspace, folder, transcript) =
        (body.workspace, body.folder.clone(), body.transcript.clone());
    let old = settled(&f, body);

    let terminal = started(unsettle(&f, old).await);

    let new = replacements(&f, old);
    assert_eq!(new.len(), 1);
    let new = &new[0];
    assert_ne!(new.body.id, old);
    assert!(!new.deleted);
    assert_eq!(new.body.terminal, terminal);
    assert_eq!(new.body.workspace, workspace);
    assert_eq!(new.body.model, "old-model");
    assert_eq!(new.body.folder, folder);
    assert_eq!(new.body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(new.body.transcript, transcript);
    assert_eq!(new.body.name.as_deref(), Some("kept"));
    assert_cleared_and_deleted(&f, old);
    assert!(lock(&f.sessions.inner.unsettle).is_empty());
}

#[tokio::test]
async fn a_settled_session_with_a_conversation_and_no_transcript_path_is_resumed() {
    let f = Fixture::new(WAITS).await;
    let old = settled(
        &f,
        Session {
            transcript: None,
            ..ended(&f)
        },
    );

    let terminal = started(unsettle(&f, old).await);

    let new = replacements(&f, old);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].body.terminal, terminal);
    assert_eq!(new[0].body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(new[0].body.transcript, None);
    assert_cleared_and_deleted(&f, old);
}

#[tokio::test]
async fn the_new_session_runs_claude_with_resume_and_its_conversation_and_no_prompt() {
    let f = Fixture::new(WAITS).await;
    let old = settled(&f, ended(&f));

    started(unsettle(&f, old).await);

    let new = replacements(&f, old)[0].body.id;
    let shown = Shown::until(&f, new, |s| s.text.contains("ARGS-DONE")).await;
    let args = shown.args();
    let at = args.iter().position(|a| a == "--resume").unwrap();
    assert_eq!(args[at + 1], "conv-a");
    assert!(args.iter().any(|a| a == "--model"));
    assert_eq!(args.iter().filter(|a| *a == "--resume").count(), 1);
    let live = f.sessions.inner.live(new).unwrap();
    assert!(!live.first_pending.load(Ordering::SeqCst));
}

#[tokio::test]
async fn an_exited_session_whose_terminal_is_still_there_has_it_closed() {
    let f = Fixture::new("").await;
    let path = transcript(&f);
    let old = exited_with_its_terminal_there(&f, &path).await;
    let old_terminal = f.record(old).unwrap().body.terminal;
    assert_eq!(terminal_deleted(&f, old_terminal), Some(false));
    std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();

    let terminal = started(unsettle(&f, old).await);

    assert_ne!(terminal, old_terminal);
    assert_eq!(terminal_deleted(&f, old_terminal), Some(true));
    assert_cleared_and_deleted(&f, old);
    let new = &replacements(&f, old)[0];
    assert_eq!(new.body.transcript.as_deref(), Some(path.as_str()));
    assert_eq!(new.body.model, MODEL);
}

#[tokio::test]
async fn a_second_call_for_the_same_session_is_unknown() {
    let f = Fixture::new(WAITS).await;
    let old = settled(&f, ended(&f));
    started(unsettle(&f, old).await);

    assert!(matches!(
        never_started(&f, old).await,
        Ok(Unsettled::Unknown)
    ));
    assert_eq!(replacements(&f, old).len(), 1);
}

#[tokio::test]
async fn two_calls_at_once_start_one_session() {
    let f = Fixture::new(WAITS).await;
    let old = settled(&f, ended(&f));

    let (a, b) = tokio::join!(unsettle(&f, old), unsettle(&f, old));

    let outcomes = [a.unwrap(), b.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Unsettled::Started(_)))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Unsettled::Unknown))
            .count(),
        1
    );
    assert_eq!(replacements(&f, old).len(), 1);
    assert!(lock(&f.sessions.inner.unsettle).is_empty());
}

#[tokio::test]
async fn a_resumed_claude_that_exits_at_once_leaves_one_resumable_session() {
    let f = Fixture::new("- exit: 1\n").await;
    let old = settled(&f, ended(&f));

    started(unsettle(&f, old).await);

    let new = replacements(&f, old)[0].body.id;
    until("the new session to end", || {
        f.state(new).is_some_and(SessionState::is_ended)
    })
    .await;
    let resumable: Vec<_> = f
        .store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .filter(|r| !r.deleted && r.body.state.is_ended() && r.body.conversation.is_some())
        .collect();
    assert_eq!(resumable.len(), 1);
    assert_eq!(resumable[0].body.id, new);
    assert_eq!(resumable[0].body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(resumable[0].body.resumed_from, Some(old));
}

#[tokio::test]
async fn a_start_that_fails_changes_nothing() {
    let f = Fixture::new(WAITS).await;
    let old = settled(&f, ended(&f));
    let before = stored(&f, old);

    let outcome = f
        .sessions
        .unsettle(old, no_restore, |_| async {
            Err::<TerminalId, _>(SessionError::Ended)
        })
        .await;

    assert!(matches!(outcome, Err(SessionError::Ended)));
    assert_eq!(stored(&f, old), before);
    assert!(lock(&f.sessions.inner.unsettle).is_empty());
}

#[tokio::test]
async fn a_session_that_is_not_resumable_or_not_this_machines_is_unknown() {
    let f = Fixture::new(WAITS).await;
    let other = put(&f, MachineId::random(), false, ended(&f));
    let deleted = put(&f, f.me, true, ended(&f));
    let running = settled(
        &f,
        Session {
            state: SessionState::Working,
            ..ended(&f)
        },
    );
    let silent = settled(
        &f,
        Session {
            conversation: None,
            ..ended(&f)
        },
    );
    let undated = settled(
        &f,
        Session {
            since: None,
            ..ended(&f)
        },
    );
    let old = settled(
        &f,
        Session {
            since: Some(now_ms() - 7 * DAY_MS - 1000),
            ..ended(&f)
        },
    );

    for id in [
        SessionId::random(),
        other,
        deleted,
        running,
        silent,
        undated,
        old,
    ] {
        assert!(
            matches!(never_started(&f, id).await, Ok(Unsettled::Unknown)),
            "{id}"
        );
    }
    assert_eq!(stored(&f, old).body.conversation.as_deref(), Some("conv-a"));
    assert!(!stored(&f, old).deleted);
}

#[tokio::test]
async fn a_failed_session_just_inside_its_seven_days_is_resumed() {
    let f = Fixture::new(WAITS).await;
    let old = settled(
        &f,
        Session {
            state: SessionState::Failed,
            since: Some(now_ms() - 7 * DAY_MS + 60_000),
            ..ended(&f)
        },
    );

    started(unsettle(&f, old).await);

    assert_cleared_and_deleted(&f, old);
}

#[tokio::test]
async fn a_settled_session_whose_transcript_is_missing_is_gone_and_deleted() {
    let f = Fixture::new(WAITS).await;
    let old = settled(
        &f,
        Session {
            transcript: Some(
                f.data
                    .path()
                    .join("missing.jsonl")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..ended(&f)
        },
    );

    assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

    assert_cleared_and_deleted(&f, old);
    assert!(replacements(&f, old).is_empty());
}

#[tokio::test]
async fn an_ended_session_whose_transcript_is_missing_keeps_its_terminal_and_record() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /nowhere/a.jsonl}
- wait_input
- exit: 0
",
    )
    .await;
    let old = f.start().await;
    until("conversation", || {
        f.record(old).and_then(|r| r.body.conversation).is_some()
    })
    .await;
    f.enter(old).await;
    f.until_state(old, SessionState::Finished).await;
    let terminal = f.record(old).unwrap().body.terminal;

    assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

    let kept = stored(&f, old);
    assert!(!kept.deleted);
    assert_eq!(kept.body.state, SessionState::Finished);
    assert_eq!(kept.body.terminal, terminal);
    assert_eq!(kept.body.folder, None);
    assert_eq!(kept.body.conversation, None);
    assert_eq!(kept.body.transcript, None);
    assert_eq!(terminal_deleted(&f, terminal), Some(false));
}

#[tokio::test]
async fn a_transcript_that_cannot_be_read_is_an_error_and_changes_nothing() {
    let f = Fixture::new(WAITS).await;
    let file = transcript(&f);
    let old = settled(
        &f,
        Session {
            transcript: Some(format!("{file}/below.jsonl")),
            ..ended(&f)
        },
    );
    let before = stored(&f, old);

    assert!(matches!(
        never_started(&f, old).await,
        Err(SessionError::Io { .. })
    ));

    assert_eq!(stored(&f, old), before);
}

#[tokio::test]
async fn a_session_whose_workspace_cannot_be_restored_is_refused_and_kept() {
    let f = Fixture::new(WAITS).await;
    let body = ended(&f);
    archive(&f, body.workspace);
    let old = settled(&f, body);
    let before = stored(&f, old);

    let outcome = f
        .sessions
        .unsettle(
            old,
            |_, _| async { Ok::<_, SessionError>(Err("the branch is gone".to_owned())) },
            |_| async { panic!("nothing is started") },
        )
        .await;

    assert_eq!(
        outcome.unwrap(),
        Unsettled::Unrestored("the branch is gone".into())
    );
    assert_eq!(stored(&f, old), before);
    assert!(lock(&f.sessions.inner.unsettle).is_empty());
}

#[tokio::test]
async fn a_session_whose_workspace_was_archived_has_it_restored_at_its_folder_then_starts() {
    let f = Fixture::new(WAITS).await;
    let body = ended(&f);
    let (workspace, folder) = (body.workspace, body.folder.clone());
    archive(&f, workspace);
    let old = settled(&f, body);
    let worktree = f.worktree.path().to_path_buf();
    let asked = Mutex::new(Vec::new());
    let asked = &asked;
    let fixture = &f;

    let outcome = f
        .sessions
        .unsettle(
            old,
            |id, at| async move {
                lock(asked).push((id, at, workspace_deleted(fixture, id)));
                revive(fixture, id);
                Ok::<_, SessionError>(Ok(()))
            },
            |resume| async move { fixture.sessions.start_resumed(&worktree, &resume).await },
        )
        .await;

    started(outcome);
    assert_eq!(*lock(asked), vec![(workspace, folder, true)]);
    assert!(!workspace_deleted(&f, workspace));
    assert_eq!(replacements(&f, old).len(), 1);
    assert_cleared_and_deleted(&f, old);
}

#[tokio::test]
async fn a_session_whose_workspace_is_live_never_asks_for_a_restore() {
    let f = Fixture::new(WAITS).await;
    let old = settled(&f, ended(&f));

    started(unsettle(&f, old).await);

    assert_eq!(replacements(&f, old).len(), 1);
}

#[tokio::test]
async fn a_restore_that_fails_is_returned_and_the_old_record_kept() {
    let f = Fixture::new(WAITS).await;
    let body = ended(&f);
    archive(&f, body.workspace);
    let old = settled(&f, body);
    let before = stored(&f, old);

    let outcome = f
        .sessions
        .unsettle(
            old,
            |_, _| async { Err::<Result<(), String>, _>(SessionError::Ended) },
            |_| async { panic!("nothing is started") },
        )
        .await;

    assert!(matches!(outcome, Err(SessionError::Ended)), "{outcome:?}");
    assert_eq!(stored(&f, old), before);
    assert!(lock(&f.sessions.inner.unsettle).is_empty());
}

#[tokio::test]
async fn a_start_that_fails_after_a_restore_keeps_the_old_record_and_a_retry_only_starts() {
    let f = Fixture::new(WAITS).await;
    let body = ended(&f);
    let workspace = body.workspace;
    archive(&f, workspace);
    let old = settled(&f, body);
    let before = stored(&f, old);
    let restores = Mutex::new(0);
    let restores = &restores;
    let fixture = &f;

    let failed = f
        .sessions
        .unsettle(
            old,
            |id, _| async move {
                *lock(restores) += 1;
                revive(fixture, id);
                Ok::<_, SessionError>(Ok(()))
            },
            |_| async { Err::<TerminalId, _>(SessionError::Ended) },
        )
        .await;

    assert!(matches!(failed, Err(SessionError::Ended)), "{failed:?}");
    assert_eq!(stored(&f, old), before);
    assert!(!workspace_deleted(&f, workspace));
    assert!(replacements(&f, old).is_empty());

    started(unsettle(&f, old).await);

    assert_eq!(*lock(restores), 1);
    assert_eq!(replacements(&f, old).len(), 1);
    assert_cleared_and_deleted(&f, old);
}

#[tokio::test]
async fn two_settled_sessions_in_one_archived_workspace_restore_it_once() {
    let f = Fixture::new(WAITS).await;
    let first_body = ended(&f);
    let workspace = first_body.workspace;
    archive(&f, workspace);
    let first = settled(&f, first_body);
    let second = settled(
        &f,
        Session {
            workspace,
            conversation: Some("conv-b".into()),
            ..ended(&f)
        },
    );
    let restores = Mutex::new(0);
    let restores = &restores;
    let fixture = &f;
    let mut terminals = Vec::new();

    for old in [first, second] {
        let worktree = f.worktree.path().to_path_buf();
        let outcome = f
            .sessions
            .unsettle(
                old,
                |id, _| async move {
                    *lock(restores) += 1;
                    revive(fixture, id);
                    Ok::<_, SessionError>(Ok(()))
                },
                |resume| async move { fixture.sessions.start_resumed(&worktree, &resume).await },
            )
            .await;
        terminals.push(started(outcome));
    }

    assert_eq!(*lock(restores), 1);
    assert_ne!(terminals[0], terminals[1]);
    let one = replacements(&f, first);
    let two = replacements(&f, second);
    assert_eq!(one.len(), 1);
    assert_eq!(two.len(), 1);
    assert_eq!(one[0].body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(two[0].body.conversation.as_deref(), Some("conv-b"));
}

fn claude_with_conversation(f: &Fixture, transcript: &str, then: &str) {
    std::fs::write(
        f.data.path().join("script.yaml"),
        format!(
            "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{transcript}'}}
{then}"
        ),
    )
    .unwrap();
}

async fn running_with_conversation(f: &Fixture) -> SessionId {
    let old = f.start().await;
    until("conversation", || {
        f.record(old).and_then(|r| r.body.conversation).is_some()
    })
    .await;
    old
}

async fn exited_with_its_terminal_there(f: &Fixture, transcript: &str) -> SessionId {
    claude_with_conversation(f, transcript, "- wait_input\n- exit: 0\n");
    let old = running_with_conversation(f).await;
    f.enter(old).await;
    f.until_state(old, SessionState::Finished).await;
    old
}

async fn ended_by_its_hook_while_running(f: &Fixture, transcript: &str) -> SessionId {
    claude_with_conversation(
        f,
        transcript,
        "- hook: {event: SessionEnd}\n- wait_input\n- exit: 3\n",
    );
    let old = running_with_conversation(f).await;
    f.until_state(old, SessionState::Finished).await;
    old
}

#[tokio::test]
async fn a_session_ended_by_its_hook_while_claude_runs_stays_deleted_after_claude_exits() {
    let f = Fixture::new("").await;
    let path = transcript(&f);
    let old = ended_by_its_hook_while_running(&f, &path).await;
    std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();

    started(unsettle(&f, old).await);
    until("the old claude to exit", || f.files_gone(old)).await;

    assert_cleared_and_deleted(&f, old);
    let open: Vec<_> = f
        .store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .filter(|r| !r.deleted)
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].body.resumed_from, Some(old));
}

#[tokio::test]
async fn a_session_ended_by_its_hook_whose_transcript_is_missing_stays_cleared_after_claude_exits()
{
    let f = Fixture::new("").await;
    let old = ended_by_its_hook_while_running(&f, "/nowhere/a.jsonl").await;

    assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));
    f.enter(old).await;
    until("the old claude's failed exit to be written", || {
        stored(&f, old).body.state == SessionState::Failed
    })
    .await;

    let kept = stored(&f, old);
    assert!(!kept.deleted);
    assert_eq!(kept.body.folder, None);
    assert_eq!(kept.body.conversation, None);
    assert_eq!(kept.body.transcript, None);
}

#[tokio::test]
async fn a_start_that_fails_keeps_a_terminal_that_is_still_there() {
    let f = Fixture::new("").await;
    let path = transcript(&f);
    let old = exited_with_its_terminal_there(&f, &path).await;
    let before = stored(&f, old);

    let outcome = f
        .sessions
        .unsettle(old, no_restore, |_| async {
            Err::<TerminalId, _>(SessionError::Ended)
        })
        .await;

    assert!(matches!(outcome, Err(SessionError::Ended)));
    assert_eq!(terminal_deleted(&f, before.body.terminal), Some(false));
    assert_eq!(stored(&f, old), before);
}

#[tokio::test]
async fn an_archived_session_whose_transcript_is_missing_is_gone_and_deleted() {
    let f = Fixture::new(WAITS).await;
    let body = Session {
        transcript: Some(
            f.data
                .path()
                .join("missing.jsonl")
                .to_string_lossy()
                .into_owned(),
        ),
        ..ended(&f)
    };
    archive(&f, body.workspace);
    let old = settled(&f, body);

    assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

    assert_cleared_and_deleted(&f, old);
}

#[tokio::test]
async fn the_new_session_starts_with_the_old_folder_as_it_was() {
    for folder in [Some("/elsewhere/legacy".to_string()), None] {
        let f = Fixture::new(WAITS).await;
        let old = settled(
            &f,
            Session {
                folder: folder.clone(),
                ..ended(&f)
            },
        );

        started(unsettle(&f, old).await);

        assert_eq!(replacements(&f, old)[0].body.folder, folder);
    }
}

mod half_done_resume {
    use super::*;

    async fn restart(f: &mut Fixture) {
        restart_with(f, |_| {}).await;
    }

    async fn restart_with(f: &mut Fixture, before_adopt: impl FnOnce(&Sessions)) {
        f.server.abort();
        let _ = (&mut f.server).await;
        let new = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        before_adopt(&new);
        drop(std::mem::replace(&mut f.sessions, new));
        f.sessions.adopt().await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
            .await
            .unwrap();
        let router = f.sessions.router();
        f.server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    }

    async fn stopped_half_way(f: &Fixture, old: SessionId) {
        let worktree = f.worktree.path().to_path_buf();
        let outcome = f
            .sessions
            .unsettle(old, no_restore, |resume| async move {
                f.sessions.start_resumed(&worktree, &resume).await?;
                Err::<TerminalId, _>(SessionError::Ended)
            })
            .await;
        assert!(matches!(outcome, Err(SessionError::Ended)));
    }

    fn markers(f: &Fixture) -> usize {
        std::fs::read_dir(f.data.path().join("sessions"))
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "resumed"))
                    .count()
            })
            .unwrap_or(0)
    }

    fn live_replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
        replacements(f, old)
            .into_iter()
            .filter(|r| !r.deleted)
            .collect()
    }

    #[tokio::test]
    async fn a_retry_after_a_stop_half_way_hands_over_the_replacement_even_without_the_transcript()
    {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        let path = body.transcript.clone().unwrap();
        let old = settled(&f, body);

        stopped_half_way(&f, old).await;

        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert!(!stored(&f, old).deleted);
        std::fs::remove_file(path).unwrap();
        let live = f.sessions.inner.live(new[0].body.id).unwrap();

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, new[0].body.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old).len(), 1);
        let after = f.sessions.inner.live(new[0].body.id).unwrap();
        assert!(Arc::ptr_eq(&live, &after));
        assert!(matches!(
            never_started(&f, old).await,
            Ok(Unsettled::Unknown)
        ));
    }

    #[tokio::test]
    async fn a_retry_after_a_restart_finishes_a_replacement_that_has_already_exited() {
        let mut f = Fixture::new("- exit: 1\n").await;
        let old = settled(&f, ended(&f));
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        until("the replacement to end", || {
            f.state(new.id).is_some_and(SessionState::is_ended)
        })
        .await;

        restart(&mut f).await;
        let terminal = started(never_started(&f, old).await);

        assert_handed_over_to_the_exited(&f, old, new.id, terminal);
    }

    fn assert_handed_over_to_the_exited(
        f: &Fixture,
        old: SessionId,
        replacement: SessionId,
        terminal: TerminalId,
    ) {
        let kept = stored(f, replacement);
        assert_eq!(terminal, kept.body.terminal);
        assert!(!kept.deleted);
        assert!(kept.body.state.is_ended());
        assert!(kept.body.conversation.is_some());
        assert_cleared_and_deleted(f, old);
        assert_eq!(live_replacements(f, old).len(), 1);
        assert!(live_replacements(f, replacement).is_empty());
    }

    #[tokio::test]
    async fn an_exited_replacement_is_handed_over_even_without_the_transcript() {
        let f = Fixture::new("- exit: 1\n").await;
        let body = ended(&f);
        let path = body.transcript.clone().unwrap();
        let old = settled(&f, body);
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        until("the replacement to end", || {
            f.state(new.id).is_some_and(SessionState::is_ended)
        })
        .await;
        std::fs::remove_file(path).unwrap();

        let terminal = started(never_started(&f, old).await);

        assert_handed_over_to_the_exited(&f, old, new.id, terminal);
    }

    #[tokio::test]
    async fn an_exited_replacement_in_a_workspace_archived_since_is_handed_over() {
        let f = Fixture::new("- exit: 1\n").await;
        let body = ended(&f);
        let workspace = body.workspace;
        let old = settled(&f, body);
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        until("the replacement to end", || {
            f.state(new.id).is_some_and(SessionState::is_ended)
        })
        .await;
        archive(&f, workspace);

        let terminal = started(never_started(&f, old).await);

        assert_handed_over_to_the_exited(&f, old, new.id, terminal);
    }

    #[tokio::test]
    async fn a_retry_after_a_restart_closes_an_old_terminal_that_was_never_cleared() {
        let mut f = Fixture::new("").await;
        let path = transcript(&f);
        let old = exited_with_its_terminal_there(&f, &path).await;
        let old_terminal = f.record(old).unwrap().body.terminal;
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
        stopped_half_way(&f, old).await;
        assert_eq!(terminal_deleted(&f, old_terminal), Some(false));

        restart(&mut f).await;
        let id = replacements(&f, old)[0].body.id;
        let live = f.sessions.inner.live(id).unwrap();
        let terminal = started(never_started(&f, old).await);

        let new = live_replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert_eq!(terminal, new[0].body.terminal);
        assert_eq!(terminal_deleted(&f, old_terminal), Some(true));
        assert_cleared_and_deleted(&f, old);
        let after = f.sessions.inner.live(id).unwrap();
        assert!(Arc::ptr_eq(&live, &after));
    }

    #[tokio::test]
    async fn a_stop_before_the_replacements_record_leaves_one_terminal_and_session_after_a_restart()
    {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        f.sessions
            .inner
            .stop_before_record
            .store(true, Ordering::SeqCst);

        assert!(unsettle(&f, old).await.is_err());

        assert!(replacements(&f, old).is_empty());
        assert_eq!(markers(&f), 1);

        restart(&mut f).await;

        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        let new = &new[0];
        assert!(!new.deleted);
        assert_eq!(terminal_deleted(&f, new.body.terminal), Some(false));
        assert!(f.sessions.inner.live(new.body.id).is_some());
        assert!(marker_of(&f, old).exists());

        let terminal = started(never_started(&f, old).await);

        assert_eq!(markers(&f), 0);
        assert_eq!(terminal, new.body.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old).len(), 1);
        let open = f
            .store
            .lock()
            .unwrap()
            .terminals_by_workspace(f.me)
            .unwrap()
            .into_values()
            .flatten()
            .filter(|t| !t.deleted)
            .count();
        assert_eq!(open, 1);
    }

    #[tokio::test]
    async fn a_recovered_replacement_whose_claude_exited_before_the_restart_is_handed_over() {
        let mut f = Fixture::new("- exit: 1\n").await;
        let old = settled(&f, ended(&f));
        f.sessions
            .inner
            .stop_before_record
            .store(true, Ordering::SeqCst);
        assert!(unsettle(&f, old).await.is_err());
        let body = marker_body(&f);
        until("the replacement's terminal to exit", || {
            exited(&f, body.terminal)
        })
        .await;

        restart(&mut f).await;

        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        let id = new[0].body.id;
        until("the recovered replacement to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;
        let terminal = started(never_started(&f, old).await);
        assert_handed_over_to_the_exited(&f, old, id, terminal);
    }

    #[tokio::test]
    async fn a_resumed_start_whose_record_cannot_be_written_leaves_no_marker() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        fail_next_writes(&f, 1);

        assert!(unsettle(&f, old).await.is_err());

        assert!(replacements(&f, old).is_empty());
        assert_eq!(markers(&f), 0);
    }

    fn sessions_dir(f: &Fixture) -> PathBuf {
        f.data.path().join("sessions")
    }

    fn resume_files(f: &Fixture) -> Vec<String> {
        std::fs::read_dir(sessions_dir(f))
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                    .filter(|name| name.contains(".resumed"))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn marker_body(f: &Fixture) -> Session {
        let path = std::fs::read_dir(sessions_dir(f))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "resumed"))
            .unwrap();
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn marker_of(f: &Fixture, old: SessionId) -> PathBuf {
        sessions_dir(f).join(format!("{old}.resumed"))
    }

    fn write_marker(f: &Fixture, body: &Session) {
        let path = marker_of(f, body.resumed_from.unwrap());
        std::fs::create_dir_all(sessions_dir(f)).unwrap();
        std::fs::write(path, serde_json::to_vec(body).unwrap()).unwrap();
    }

    fn open_terminals(f: &Fixture) -> usize {
        f.store
            .lock()
            .unwrap()
            .terminals_by_workspace(f.me)
            .unwrap()
            .into_values()
            .flatten()
            .filter(|t| !t.deleted)
            .count()
    }

    async fn stopped_before_record(f: &Fixture, old: SessionId) -> Session {
        f.sessions
            .inner
            .stop_before_record
            .store(true, Ordering::SeqCst);
        assert!(unsettle(f, old).await.is_err());
        f.sessions
            .inner
            .stop_before_record
            .store(false, Ordering::SeqCst);
        assert_eq!(markers(f), 1);
        assert!(replacements(f, old).is_empty());
        marker_body(f)
    }

    #[tokio::test]
    async fn a_deleted_replacement_is_not_handed_over_and_a_new_session_is_started() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let gone = Session {
            id: SessionId::random(),
            terminal: TerminalId::random(),
            state: SessionState::Starting,
            resumed_from: Some(old),
            ..ended(&f)
        };
        let gone_terminal = gone.terminal;
        write_marker(&f, &gone);
        put(&f, f.me, true, gone);

        let terminal = started(unsettle(&f, old).await);

        assert_ne!(terminal, gone_terminal);
        let live = live_replacements(&f, old);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].body.terminal, terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
    }

    #[tokio::test]
    async fn a_replacement_owned_by_another_machine_is_ignored() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let theirs = Session {
            id: SessionId::random(),
            terminal: TerminalId::random(),
            state: SessionState::Starting,
            resumed_from: Some(old),
            ..ended(&f)
        };
        let (their_id, their_terminal) = (theirs.id, theirs.terminal);
        let other = MachineId::random();
        write_marker(&f, &theirs);
        put(&f, other, false, theirs);

        let terminal = started(unsettle(&f, old).await);

        assert_ne!(terminal, their_terminal);
        let live = live_replacements(&f, old);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].body.terminal, terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
        let kept = stored(&f, their_id);
        assert_eq!(kept.owner, other);
        assert!(!kept.deleted);
    }

    #[tokio::test]
    async fn a_marked_session_whose_record_resumes_another_session_is_not_handed_over() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let marked = Session {
            id: SessionId::random(),
            terminal: TerminalId::random(),
            state: SessionState::Starting,
            resumed_from: Some(old),
            ..ended(&f)
        };
        let (marked_id, marked_terminal) = (marked.id, marked.terminal);
        write_marker(&f, &marked);
        let elsewhere = SessionId::random();
        put(
            &f,
            f.me,
            false,
            Session {
                resumed_from: Some(elsewhere),
                ..marked
            },
        );

        let terminal = started(unsettle(&f, old).await);

        assert_ne!(terminal, marked_terminal);
        let live = live_replacements(&f, old);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].body.terminal, terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
        let kept = stored(&f, marked_id);
        assert_eq!(kept.body.resumed_from, Some(elsewhere));
        assert!(!kept.deleted);
    }

    #[tokio::test]
    async fn a_resume_that_succeeds_leaves_no_marker() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));

        started(unsettle(&f, old).await);

        assert_eq!(markers(&f), 0);
        assert!(resume_files(&f).is_empty());
    }

    #[tokio::test]
    async fn a_marker_beside_a_record_that_moved_on_is_removed_and_the_record_kept() {
        let mut f = Fixture::new("- exit: 1\n").await;
        let old = settled(&f, ended(&f));
        started(unsettle(&f, old).await);
        let new = replacements(&f, old)[0].body.clone();
        until("the replacement to end", || {
            f.state(new.id).is_some_and(SessionState::is_ended)
        })
        .await;
        until("its files to go", || f.files_gone(new.id)).await;
        let before = stored(&f, new.id);
        write_marker(
            &f,
            &Session {
                state: SessionState::Starting,
                ..new.clone()
            },
        );

        restart(&mut f).await;

        assert_eq!(stored(&f, new.id), before);
        assert_eq!(markers(&f), 0);
    }

    #[tokio::test]
    async fn a_resumed_start_whose_marker_cannot_be_written_leaves_nothing_behind() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let before = stored(&f, old);
        f.sessions.inner.fail_marker.store(true, Ordering::SeqCst);

        assert!(unsettle(&f, old).await.is_err());

        assert_eq!(stored(&f, old), before);
        assert!(replacements(&f, old).is_empty());
        assert!(resume_files(&f).is_empty(), "{:?}", resume_files(&f));
        assert_eq!(open_terminals(&f), 0);
    }

    #[tokio::test]
    async fn a_busy_store_at_the_restart_is_tried_again_until_the_replacement_is_recorded() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        fail_next_writes(&f, 1);

        restart(&mut f).await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].body.id, body.id);
        assert!(marker_of(&f, old).exists());
        assert!(f.sessions.inner.live(body.id).is_some());

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, body.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old).len(), 1);
        assert_eq!(open_terminals(&f), 1);
        assert_eq!(markers(&f), 0);
    }

    #[tokio::test]
    async fn a_marker_whose_old_session_was_deleted_is_recorded_and_removed_at_a_restart() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        put(&f, f.me, true, stored(&f, old).body);

        restart(&mut f).await;

        let new = live_replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].body.id, body.id);
        assert_eq!(markers(&f), 0);
        assert!(f.sessions.inner.live(body.id).is_some());
        assert_eq!(open_terminals(&f), 1);
    }

    #[tokio::test]
    async fn a_marker_kept_after_a_refused_write_keeps_its_sessions_files() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        assert!(f.given_file(body.id).exists());
        f.store.lock().unwrap().refuse_writes(true);

        restart(&mut f).await;
        f.store.lock().unwrap().refuse_writes(false);

        assert_eq!(markers(&f), 1);
        assert!(f.given_file(body.id).exists());
        assert!(replacements(&f, old).is_empty());

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, body.terminal);
        assert_eq!(live_replacements(&f, old).len(), 1);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
    }

    #[tokio::test]
    async fn a_leftover_marker_with_no_record_is_handed_over_by_a_retry() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        assert!(f.sessions.inner.live(body.id).is_none());

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, body.terminal);
        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].body.id, body.id);
        assert!(!new[0].deleted);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
        assert_eq!(open_terminals(&f), 1);
        assert!(f.sessions.inner.live(body.id).is_some());
    }

    #[tokio::test]
    async fn a_leftover_marker_that_cannot_be_recorded_fails_the_retry_and_starts_nothing() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let before = stored(&f, old);
        stopped_before_record(&f, old).await;
        f.store.lock().unwrap().refuse_writes(true);

        let outcome = never_started(&f, old).await;
        f.store.lock().unwrap().refuse_writes(false);

        assert!(outcome.is_err(), "{outcome:?}");
        assert_eq!(stored(&f, old), before);
        assert!(replacements(&f, old).is_empty());
        assert_eq!(markers(&f), 1);
        assert_eq!(open_terminals(&f), 1);
    }

    fn exited(f: &Fixture, terminal: TerminalId) -> bool {
        f.store
            .lock()
            .unwrap()
            .terminal(terminal)
            .unwrap()
            .is_some_and(|t| has_ended(&t))
    }

    #[tokio::test]
    async fn a_retry_on_the_first_of_two_chained_resumes_starts_nothing() {
        let f = Fixture::new(WAITS).await;
        let first = settled(&f, ended(&f));
        stopped_half_way(&f, first).await;
        let middle = replacements(&f, first)[0].body.clone();
        assert!(!stored(&f, first).deleted);
        put(
            &f,
            f.me,
            false,
            Session {
                state: SessionState::Finished,
                since: Some(now_ms()),
                ..middle.clone()
            },
        );

        let last = started(unsettle(&f, middle.id).await);

        assert_cleared_and_deleted(&f, middle.id);
        assert_eq!(live_replacements(&f, middle.id).len(), 1);
        assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
        assert_cleared_and_deleted(&f, first);
        assert!(matches!(
            never_started(&f, first).await,
            Ok(Unsettled::Unknown)
        ));
        assert_eq!(open_terminals(&f), 1);
    }

    #[tokio::test]
    async fn a_recorded_replacement_that_nothing_follows_is_taken_up_by_a_retry() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        put(&f, f.me, false, body.clone());
        assert!(f.sessions.inner.live(body.id).is_none());

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, body.terminal);
        assert_cleared_and_deleted(&f, old);
        assert!(f.sessions.inner.live(body.id).is_some());
        assert_eq!(open_terminals(&f), 1);
    }

    #[tokio::test]
    async fn a_retry_hands_over_a_leftover_marker_whose_claude_has_exited() {
        let f = Fixture::new("- exit: 1\n").await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        until("the replacement's terminal to exit", || {
            exited(&f, body.terminal)
        })
        .await;

        let terminal = started(never_started(&f, old).await);
        until("the replacement to end", || {
            f.state(body.id).is_some_and(SessionState::is_ended)
        })
        .await;

        assert_handed_over_to_the_exited(&f, old, body.id, terminal);
        assert_eq!(markers(&f), 0);
    }

    #[tokio::test]
    async fn a_half_done_resume_in_a_workspace_archived_since_is_still_handed_over() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        let workspace = body.workspace;
        let old = settled(&f, body);
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        archive(&f, workspace);

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, new.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old).len(), 1);
    }

    #[tokio::test]
    async fn a_half_done_resume_past_its_seven_days_is_still_handed_over() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        let window = u64::try_from(crate::sessions::expiry::SETTLED_FOR.as_millis()).unwrap();
        put(
            &f,
            f.me,
            false,
            Session {
                since: Some(now_ms() - window - 60_000),
                ..stored(&f, old).body
            },
        );

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, new.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old).len(), 1);
    }

    fn finished(f: &Fixture, body: &Session) {
        put(
            f,
            f.me,
            false,
            Session {
                state: SessionState::Finished,
                since: Some(now_ms()),
                ..body.clone()
            },
        );
    }

    #[tokio::test]
    async fn a_retry_on_a_middle_resume_closes_the_terminal_left_open_by_the_first() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let first = exited_with_its_terminal_there(&f, &path).await;
        let first_terminal = stored(&f, first).body.terminal;
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
        stopped_half_way(&f, first).await;
        let middle = replacements(&f, first)[0].body.clone();
        finished(&f, &middle);

        let last = started(unsettle(&f, middle.id).await);

        assert_eq!(terminal_deleted(&f, first_terminal), Some(true));
        assert_cleared_and_deleted(&f, first);
        assert_cleared_and_deleted(&f, middle.id);
        assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
        assert_eq!(open_terminals(&f), 1);
    }

    #[tokio::test]
    async fn a_chain_cut_short_by_a_failed_close_is_finished_by_a_retry_on_its_last_session() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let first = exited_with_its_terminal_there(&f, &path).await;
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
        stopped_half_way(&f, first).await;
        let second = replacements(&f, first)[0].body.clone();
        f.terminals.close(second.terminal).await.unwrap();
        until("the second to end", || {
            f.state(second.id).is_some_and(SessionState::is_ended)
        })
        .await;
        stopped_half_way(&f, second.id).await;
        let third = replacements(&f, second.id)[0].body.clone();
        finished(&f, &third);
        let worktree = f.worktree.path().to_path_buf();
        let fixture = &f;

        let outcome = f
            .sessions
            .unsettle(third.id, no_restore, |resume| async move {
                let terminal = fixture.sessions.start_resumed(&worktree, &resume).await?;
                fixture.store.lock().unwrap().fail(Op::Apply("terminal"), 1);
                Ok::<_, SessionError>(terminal)
            })
            .await;

        assert!(outcome.is_err(), "{outcome:?}");
        f.store.lock().unwrap().clear_faults();
        let fourth = live_replacements(&f, third.id);
        assert_eq!(fourth.len(), 1);

        let terminal = started(never_started(&f, third.id).await);

        assert_eq!(terminal, fourth[0].body.terminal);
        for id in [first, second.id, third.id] {
            assert_cleared_and_deleted(&f, id);
        }
        assert_eq!(open_terminals(&f), 1);
    }

    #[tokio::test]
    async fn a_retry_that_cannot_read_a_leftover_marker_fails_and_starts_nothing() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let before = stored(&f, old);
        stopped_before_record(&f, old).await;
        let marker = marker_of(&f, old);
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();

        let outcome = never_started(&f, old).await;

        assert!(outcome.is_err(), "{outcome:?}");
        assert_eq!(stored(&f, old), before);
        assert_eq!(open_terminals(&f), 1);
        assert_eq!(markers(&f), 1);
    }

    #[tokio::test]
    async fn a_retry_leaves_a_marker_still_being_written_alone() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        std::fs::create_dir_all(sessions_dir(&f)).unwrap();
        let partial = sessions_dir(&f).join(format!("{}.resumed.tmp", SessionId::random()));
        std::fs::write(&partial, b"{").unwrap();

        started(unsettle(&f, old).await);

        assert!(partial.exists());
    }

    #[tokio::test]
    async fn markers_that_do_not_hold_their_session_are_removed_at_the_restart() {
        let mut f = Fixture::new(WAITS).await;
        std::fs::create_dir_all(sessions_dir(&f)).unwrap();
        let garbled = sessions_dir(&f).join(format!("{}.resumed", SessionId::random()));
        std::fs::write(&garbled, b"not json").unwrap();
        let other = Session {
            id: SessionId::random(),
            ..ended(&f)
        };
        let misnamed = sessions_dir(&f).join(format!("{}.resumed", SessionId::random()));
        std::fs::write(&misnamed, serde_json::to_vec(&other).unwrap()).unwrap();

        restart(&mut f).await;

        assert_eq!(markers(&f), 0);
        assert!(f.record(other.id).is_none());
    }

    #[tokio::test]
    async fn a_marker_that_cannot_be_read_at_the_restart_is_kept_for_a_retry() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        let marker = marker_of(&f, old);
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&marker).is_ok() {
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
            return;
        }

        restart(&mut f).await;

        assert_eq!(markers(&f), 1);
        assert!(f.given_file(body.id).exists());
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();

        let terminal = started(never_started(&f, old).await);

        assert_eq!(terminal, body.terminal);
        assert_cleared_and_deleted(&f, old);
        assert_eq!(markers(&f), 0);
        assert!(f.sessions.inner.live(body.id).is_some());
    }

    #[tokio::test]
    async fn a_retry_leaves_an_earlier_session_handed_over_in_full_as_it_was() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let first = exited_with_its_terminal_there(&f, &path).await;
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
        started(unsettle(&f, first).await);
        assert_cleared_and_deleted(&f, first);
        let middle = replacements(&f, first)[0].body.clone();
        finished(&f, &middle);
        stopped_half_way(&f, middle.id).await;
        let handed_over = stored(&f, first).version;

        let last = started(unsettle(&f, middle.id).await);

        assert_eq!(stored(&f, first).version, handed_over);
        assert_cleared_and_deleted(&f, middle.id);
        assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
    }

    #[tokio::test]
    async fn a_restart_leaves_the_markers_of_a_resume_under_way_alone() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        stopped_before_record(&f, old).await;
        let marker = marker_of(&f, old);
        let partial = sessions_dir(&f).join(format!("{old}.resumed.tmp"));
        std::fs::copy(&marker, &partial).unwrap();
        lock(&f.sessions.inner.unsettle).insert(old, Arc::default());

        f.sessions.adopt().await;

        assert!(marker.exists());
        assert!(partial.exists());
        assert!(replacements(&f, old).is_empty());
    }

    #[tokio::test]
    async fn a_retry_goes_past_an_unreadable_marker_of_a_session_already_recorded() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let other = settled(&f, ended(&f));
        std::fs::create_dir_all(sessions_dir(&f)).unwrap();
        let marker = sessions_dir(&f).join(format!("{other}.resumed"));
        std::fs::create_dir(&marker).unwrap();

        let terminal = started(unsettle(&f, old).await);

        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old)[0].body.terminal, terminal);
        assert!(marker.exists());
    }

    #[tokio::test]
    async fn a_restart_that_cannot_list_the_resume_markers_removes_no_sessions_files() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let body = stopped_before_record(&f, old).await;
        std::fs::remove_file(marker_of(&f, old)).unwrap();
        assert!(f.given_file(body.id).exists());

        restart_with(&mut f, |sessions| {
            sessions.inner.fail_listing.store(true, Ordering::SeqCst);
        })
        .await;

        assert!(f.given_file(body.id).exists());
    }
    #[tokio::test]
    async fn a_retry_goes_past_an_unreadable_marker_of_a_session_with_no_record() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        std::fs::create_dir_all(sessions_dir(&f)).unwrap();
        let marker = marker_of(&f, SessionId::random());
        std::fs::create_dir(&marker).unwrap();

        let terminal = started(unsettle(&f, old).await);

        assert_cleared_and_deleted(&f, old);
        assert_eq!(live_replacements(&f, old)[0].body.terminal, terminal);
        assert!(marker.exists());
    }

    #[tokio::test]
    async fn a_resume_and_a_retry_after_a_stop_half_way_read_no_list_of_the_machines_sessions() {
        let f = Fixture::new(WAITS).await;
        let first = settled(&f, ended(&f));
        let second = settled(&f, ended(&f));
        stopped_half_way(&f, second).await;
        let new = replacements(&f, second)[0].body.clone();
        f.store.lock().unwrap().fail(Op::SessionsOf, 1_000);

        let resumed = unsettle(&f, first).await;
        let retried = never_started(&f, second).await;
        f.store.lock().unwrap().clear_faults();

        started(resumed);
        assert_eq!(started(retried), new.terminal);
        assert_cleared_and_deleted(&f, first);
        assert_cleared_and_deleted(&f, second);
    }

    #[tokio::test]
    async fn a_half_done_resume_keeps_its_marker_named_for_the_old_session_until_the_hand_over() {
        let mut f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        stopped_half_way(&f, old).await;
        let new = replacements(&f, old)[0].body.clone();
        assert_eq!(marker_body(&f), new);
        assert!(marker_of(&f, old).exists());

        restart(&mut f).await;

        assert!(marker_of(&f, old).exists());
        started(never_started(&f, old).await);
        assert_eq!(markers(&f), 0);
        assert!(resume_files(&f).is_empty(), "{:?}", resume_files(&f));
    }

    #[tokio::test]
    async fn a_retry_that_cannot_read_the_marker_of_a_recorded_replacement_fails_and_starts_nothing()
     {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        stopped_half_way(&f, old).await;
        let before = stored(&f, old);
        let marker = marker_of(&f, old);
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();

        let outcome = never_started(&f, old).await;

        assert!(outcome.is_err(), "{outcome:?}");
        assert_eq!(stored(&f, old), before);
        assert_eq!(live_replacements(&f, old).len(), 1);
        assert_eq!(open_terminals(&f), 1);
    }

    mod resumed_name {
        use super::*;

        #[tokio::test]
        async fn a_settled_session_never_renamed_is_resumed_with_no_name() {
            let f = Fixture::new(WAITS).await;
            let old = settled(
                &f,
                Session {
                    name: None,
                    ..ended(&f)
                },
            );

            started(unsettle(&f, old).await);

            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert!(!new[0].deleted);
            assert_eq!(new[0].body.name, None);
        }

        #[tokio::test]
        async fn a_retry_after_a_stop_half_way_hands_over_a_replacement_with_the_old_name() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            stopped_half_way(&f, old).await;

            let terminal = started(never_started(&f, old).await);

            let new = live_replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(new[0].body.terminal, terminal);
            assert_eq!(new[0].body.name.as_deref(), Some("kept"));
            assert_cleared_and_deleted(&f, old);
        }

        #[tokio::test]
        async fn a_replacement_recovered_from_its_marker_after_a_restart_has_the_old_name() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let marked = stopped_before_record(&f, old).await;
            assert_eq!(marked.name.as_deref(), Some("kept"));

            restart(&mut f).await;
            let terminal = started(never_started(&f, old).await);

            let new = live_replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(new[0].body.terminal, terminal);
            assert_eq!(new[0].body.name.as_deref(), Some("kept"));
            assert_cleared_and_deleted(&f, old);
        }
    }
}
