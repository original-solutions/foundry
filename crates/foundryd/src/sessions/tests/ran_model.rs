use super::resume_on_its_account::{replacement, resumed, settled};
use super::*;

const RAN: &str = "claude-opus-5-6";
const TOOL: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#;
const TOOL_OPUS: &str =
    r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-opus-5-6"}"#;
const TOOL_FABLE: &str =
    r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-fable-5"}"#;

async fn on_opus(script: &str) -> (Fixture, SessionId) {
    let f = Fixture::new(script).await;
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), "opus")
        .await
        .unwrap();
    (f, id)
}

async fn working() -> (Fixture, SessionId) {
    let (f, id) = on_opus("- hook: {event: SessionStart}\n- wait_input\n").await;
    f.until_state(id, SessionState::Idle).await;
    said(&f, id, TOOL).await;
    assert_eq!(f.state(id), Some(SessionState::Working));
    (f, id)
}

async fn said(f: &Fixture, id: SessionId, body: &'static str) {
    assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
}

fn ran(f: &Fixture, id: SessionId) -> Option<String> {
    f.record(id).unwrap().body.ran_model
}

#[tokio::test]
async fn a_session_started_on_an_alias_records_the_version_its_hooks_report() {
    let (f, id) = on_opus(
        "
- hook: {event: SessionStart}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: PreToolUse, tool_name: Bash, model: claude-opus-5-6}
- wait_input
",
    )
    .await;
    f.until_state(id, SessionState::Idle).await;
    assert_eq!(ran(&f, id), None);

    f.enter(id).await;
    f.until_state(id, SessionState::Working).await;
    assert_eq!(ran(&f, id), None);

    f.enter(id).await;
    until("the version to be recorded", || ran(&f, id).is_some()).await;

    let body = f.record(id).unwrap().body;
    assert_eq!(body.model, "opus");
    assert_eq!(body.ran_model.as_deref(), Some(RAN));
}

#[tokio::test]
async fn a_prompt_that_carries_a_model_records_it_with_the_conversation() {
    let (f, id) = working().await;

    said(
            &f,
            id,
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-a","transcript_path":"/t/a.jsonl","prompt":"go","model":"claude-opus-5-6"}"#,
        )
        .await;

    let body = f.record(id).unwrap().body;
    assert_eq!(body.ran_model.as_deref(), Some(RAN));
    assert_eq!(body.conversation.as_deref(), Some("conv-a"));
}

#[tokio::test]
async fn a_subagents_hook_never_changes_the_version() {
    let (f, id) = working().await;
    said(&f, id, TOOL_OPUS).await;

    said(
            &f,
            id,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-sonnet-5-6","agent_id":"a2b86f9ab36581028"}"#,
        )
        .await;

    assert_eq!(ran(&f, id).as_deref(), Some(RAN));
}

#[tokio::test]
async fn a_hook_with_no_usable_model_leaves_the_version_as_it_was() {
    let (f, id) = working().await;
    said(&f, id, TOOL_OPUS).await;

    for body in [
        TOOL,
        r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-a","prompt":"go"}"#,
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":""}"#,
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":null}"#,
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":{"id":"claude-fable-5"}}"#,
    ] {
        said(&f, id, body).await;
        assert_eq!(ran(&f, id).as_deref(), Some(RAN), "{body}");
    }
}

#[tokio::test]
async fn a_changed_model_is_written_with_no_change_of_state_and_since_stays() {
    let (f, id) = working().await;
    said(&f, id, TOOL_OPUS).await;
    let before = f.record(id).unwrap();

    said(&f, id, TOOL_FABLE).await;

    let after = f.record(id).unwrap();
    assert_eq!(after.body.ran_model.as_deref(), Some("claude-fable-5"));
    assert!(after.version > before.version);
    assert_eq!(after.body.state, before.body.state);
    assert_eq!(after.body.since, before.body.since);
    assert_eq!(after.body.model, "opus");
}

#[tokio::test]
async fn the_same_model_again_writes_no_new_version_of_the_record() {
    let (f, id) = working().await;
    said(&f, id, TOOL_OPUS).await;
    let before = f.record(id).unwrap().version;

    said(&f, id, TOOL_OPUS).await;

    assert_eq!(f.record(id).unwrap().version, before);
}

#[tokio::test]
async fn a_version_the_store_refuses_is_written_once_it_answers() {
    let (f, id) = working().await;
    fail_next_writes(&f, 1);

    said(&f, id, TOOL_OPUS).await;

    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
    assert_eq!(ran(&f, id).as_deref(), Some(RAN));
}

#[tokio::test]
async fn a_resumed_session_starts_with_no_version_and_gets_its_own_from_its_first_hook() {
    let f = Fixture::new("- print_args\n- hook: {event: SessionStart}\n- wait_input\n").await;
    let old = settled(&f, None);
    let mut record = f.record(old).unwrap();
    record.body.ran_model = Some("claude-haiku-4-5-20251001".into());
    {
        let mut store = f.store.lock().unwrap();
        record.version = store.own_next_version().unwrap();
        store.apply(&AnyRecord::Session(record), f.me).unwrap();
    }

    resumed(&f, old).await.unwrap();
    let new = replacement(&f, old).unwrap().body;
    assert_eq!(new.model, "old-model");
    assert_eq!(new.ran_model, None);
    let args = Shown::until(&f, new.id, |seen| {
        seen.args().iter().any(|arg| arg == "old-model")
    })
    .await
    .args();
    assert!(
        args.windows(2).any(|pair| pair == ["--model", "old-model"]),
        "{args:?}"
    );
    f.until_state(new.id, SessionState::Idle).await;
    assert_eq!(ran(&f, new.id), None);

    said(&f, new.id, TOOL_OPUS).await;

    assert_eq!(ran(&f, new.id).as_deref(), Some(RAN));
}
