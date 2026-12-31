use foundry_proto::ids::ProjectId;
use foundry_proto::record::Workspace;

use super::unsettle::{ended, put};
use super::*;

fn conversation(f: &Fixture, id: SessionId) -> Option<String> {
    f.record(id).and_then(|r| r.body.conversation)
}

async fn until_conversation(f: &Fixture, id: SessionId, want: &str) {
    until(&format!("conversation {want}"), || {
        conversation(f, id).as_deref() == Some(want)
    })
    .await;
}

async fn until_printed(f: &Fixture, id: SessionId, text: &str) {
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    read_until(&snapshot.bytes, &mut output, |seen| seen.contains(text)).await;
}

fn write_workspace(f: &Fixture, id: WorkspaceId, project: ProjectId, branch: &str) {
    let mut store = f.store.lock().unwrap();
    let record = Record {
        owner: f.me,
        version: store.own_next_version().unwrap(),
        deleted: false,
        body: Workspace {
            id,
            project,
            name: "w".into(),
            branch: branch.into(),
            base: "main".into(),
            setup: None,
        },
    };
    store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
}

#[tokio::test]
async fn a_persons_session_records_the_folder_it_was_launched_in_from_its_first_record() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;

    let first = records_of(&f.store, f.me, id).into_iter().next().unwrap();

    assert_eq!(
        first.body.folder.as_deref(),
        Some(f.worktree.path().to_string_lossy().as_ref())
    );
    assert_eq!(first.body.conversation, None);
    assert_eq!(first.body.transcript, None);
}

#[tokio::test]
async fn each_prompt_records_its_conversation_and_transcript_and_a_new_one_keeps_since() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A-AGAIN
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- print: SAW-B
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until_printed(&f, id, "SAW-A").await;
    until_conversation(&f, id, "conv-a").await;
    let a = f.record(id).unwrap();
    assert_eq!(a.body.state, SessionState::Working);
    assert_eq!(a.body.transcript.as_deref(), Some("/t/a.jsonl"));

    f.enter(id).await;
    until_printed(&f, id, "SAW-A-AGAIN").await;
    assert_eq!(f.record(id).unwrap().version, a.version);

    f.enter(id).await;
    until_conversation(&f, id, "conv-b").await;
    let b = f.record(id).unwrap();
    assert_eq!(b.body.state, SessionState::Working);
    assert_eq!(b.body.transcript.as_deref(), Some("/t/b.jsonl"));
    assert_eq!(b.body.since, a.body.since);
    assert_eq!(b.body.folder, a.body.folder);
}

#[tokio::test]
async fn a_prompt_whose_session_id_is_empty_or_starts_with_a_dash_is_ignored() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: '-x', transcript_path: /t/x.jsonl}
- print: SAW-DASH
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: UserPromptSubmit, session_id: '', transcript_path: /t/e.jsonl}
- hook: {event: UserPromptSubmit, session_id: '--resume', transcript_path: /t/r.jsonl}
- print: SAW-BAD
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until_printed(&f, id, "SAW-DASH").await;
    f.until_state(id, SessionState::Working).await;
    assert_eq!(conversation(&f, id), None);
    assert_eq!(f.record(id).unwrap().body.transcript, None);

    f.enter(id).await;
    until_conversation(&f, id, "conv-a").await;
    f.enter(id).await;
    until_printed(&f, id, "SAW-BAD").await;

    let body = f.record(id).unwrap().body;
    assert_eq!(body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(body.transcript.as_deref(), Some("/t/a.jsonl"));
}

#[tokio::test]
async fn a_clear_then_an_end_keeps_the_conversation_of_the_last_prompt() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a}
- hook: {event: SessionStart, source: clear, session_id: conv-c, transcript_path: /t/c.jsonl}
- print: CLEARED
- wait_input
- exit: 0
",
    )
    .await;
    let id = f.start().await;
    until_printed(&f, id, "CLEARED").await;

    f.enter(id).await;
    f.until_state(id, SessionState::Finished).await;

    let body = f.record(id).unwrap().body;
    assert_eq!(body.conversation.as_deref(), Some("conv-a"));
    assert_eq!(body.transcript.as_deref(), Some("/t/a.jsonl"));
    assert_eq!(
        body.folder.as_deref(),
        Some(f.worktree.path().to_string_lossy().as_ref())
    );
}

#[tokio::test]
async fn a_prompt_after_a_clear_records_the_new_conversation() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/b.jsonl}
- print: CLEARED
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until_printed(&f, id, "CLEARED").await;
    assert_eq!(conversation(&f, id).as_deref(), Some("conv-a"));

    f.enter(id).await;
    until_conversation(&f, id, "conv-b").await;
    assert_eq!(
        f.record(id).unwrap().body.transcript.as_deref(),
        Some("/t/b.jsonl")
    );
}

#[tokio::test]
async fn a_prompt_with_an_empty_or_missing_transcript_records_none() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: FIRST
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: ''}
- print: SECOND
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: THIRD
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-c}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until_printed(&f, id, "FIRST").await;
    until_conversation(&f, id, "conv-a").await;

    f.enter(id).await;
    until_conversation(&f, id, "conv-b").await;
    assert_eq!(f.record(id).unwrap().body.transcript, None);

    until_printed(&f, id, "SECOND").await;
    f.enter(id).await;
    until_conversation(&f, id, "conv-a").await;
    assert_eq!(
        f.record(id).unwrap().body.transcript.as_deref(),
        Some("/t/a.jsonl")
    );

    until_printed(&f, id, "THIRD").await;
    f.enter(id).await;
    until_conversation(&f, id, "conv-c").await;
    assert_eq!(f.record(id).unwrap().body.transcript, None);
}

#[tokio::test]
async fn a_prompt_whose_record_cannot_be_written_at_first_is_written_on_the_next_try() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until_conversation(&f, id, "conv-a").await;
    f.until_state(id, SessionState::Working).await;
    fail_next_writes(&f, 1);

    let body = r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-b","transcript_path":"/t/b.jsonl"}"#;
    assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);

    let record = f.record(id).unwrap().body;
    assert_eq!(record.conversation.as_deref(), Some("conv-b"));
    assert_eq!(record.transcript.as_deref(), Some("/t/b.jsonl"));
}

async fn started_without_a_folder(f: &Fixture, workspace: WorkspaceId) -> SessionId {
    let id = f
        .sessions
        .start(workspace, f.worktree.path(), MODEL)
        .await
        .unwrap();
    let live = f.sessions.inner.live(id).unwrap();
    live.body.lock().await.folder = None;
    id
}

const PROMPT_LATER: &str = "
- hook: {event: SessionStart}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
";

#[tokio::test]
async fn a_session_with_no_folder_takes_its_workspaces_folder_at_its_next_prompt() {
    let f = Fixture::new(PROMPT_LATER).await;
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    write_workspace(&f, workspace, project, "feature");
    let id = started_without_a_folder(&f, workspace).await;
    f.until_state(id, SessionState::Idle).await;

    f.enter(id).await;
    until_conversation(&f, id, "conv-a").await;

    let want = f
        .data
        .path()
        .join("worktrees")
        .join(project.to_string())
        .join(workspace.to_string());
    assert_eq!(
        f.record(id).unwrap().body.folder.as_deref(),
        Some(want.to_string_lossy().as_ref())
    );
}

#[tokio::test]
async fn a_session_with_no_folder_and_no_workspace_record_still_records_its_conversation() {
    let f = Fixture::new(PROMPT_LATER).await;
    let id = started_without_a_folder(&f, WorkspaceId::random()).await;
    f.until_state(id, SessionState::Idle).await;

    f.enter(id).await;
    until_conversation(&f, id, "conv-a").await;

    assert_eq!(f.record(id).unwrap().body.folder, None);
}

#[tokio::test]
async fn a_session_with_no_folder_in_a_branch_named_workspace_takes_that_folder() {
    let f = Fixture::new(PROMPT_LATER).await;
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    write_workspace(&f, workspace, project, "old-branch");
    let legacy = f
        .data
        .path()
        .join("worktrees")
        .join(project.to_string())
        .join("old-branch");
    std::fs::create_dir_all(&legacy).unwrap();
    let id = started_without_a_folder(&f, workspace).await;
    f.until_state(id, SessionState::Idle).await;

    f.enter(id).await;
    until_conversation(&f, id, "conv-a").await;

    assert_eq!(
        f.record(id).unwrap().body.folder.as_deref(),
        Some(legacy.to_string_lossy().as_ref())
    );
}

#[tokio::test]
async fn an_expired_session_takes_the_messages_it_was_sent_with_it() {
    let f = Fixture::new("- wait_input\n").await;
    let expired = || Session {
        since: Some(1),
        ..ended(&f)
    };
    let (sent, unsent, kept) = (expired(), expired(), ended(&f));
    let [gone, untouched, left] = [&sent, &unsent, &kept]
        .map(|body| f.data.path().join("sessions").join(body.id.to_string()));
    for home in [&gone, &left] {
        std::fs::create_dir_all(home.join("told")).unwrap();
        std::fs::write(home.join("told/a.json"), "{}").unwrap();
    }
    std::fs::create_dir_all(&untouched).unwrap();
    for body in [sent, unsent, kept] {
        put(&f, f.me, false, body);
    }

    f.sessions.expire_settled().await;

    assert!(!gone.exists());
    assert!(untouched.is_dir());
    assert!(left.join("told/a.json").is_file());
}
