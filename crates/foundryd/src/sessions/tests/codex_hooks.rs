use foundry_proto::factory::Provider;
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;
use serde_json::{Value, json};

use super::*;

const SCRIPT: &str = "
- hook: {event: SessionStart}
- wait_input
- exit: 0
";
const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0xc0de_c5e5));
const SLOT: EpochMs = EpochMs(1_766_400_000_000);
const SESSION_START: &str = include_str!("../../fixtures/codex/hooks/recorded/session_start.json");
pub(super) const PROMPT: &str =
    include_str!("../../fixtures/codex/hooks/recorded/user_prompt_submit.json");
pub(super) const MODEL_REQUEST_ENDED: &str =
    include_str!("../../fixtures/codex/hooks/recorded/post_model_request.json");
pub(super) const STOP: &str = include_str!("../../fixtures/codex/hooks/recorded/stop.json");
const TOOL_CALL: &str = include_str!("../../fixtures/codex/hooks/recorded/pre_tool_use.json");
pub(super) const PERMISSION: &str =
    include_str!("../../fixtures/codex/hooks/recorded/permission_request.json");
pub(super) const INTERRUPT: &str =
    include_str!("../../fixtures/codex/hooks/recorded/interrupt.json");
pub(super) const SESSION_END: &str =
    include_str!("../../fixtures/codex/hooks/recorded/session_end.json");

pub(super) fn payload(fixture: &str) -> Value {
    serde_json::from_str(fixture).unwrap()
}

pub(super) fn with(fixture: &str, field: &str, value: Value) -> Value {
    let mut payload = payload(fixture);
    payload[field] = value;
    payload
}

async fn on_codex(f: &mut Fixture, id: SessionId) {
    f.until_state(id, SessionState::Idle).await;
    f.server.abort();
    let _ = (&mut f.server).await;
    let next = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        f.sessions.inner.config.clone(),
    )
    .with_secrets(f.secrets.clone())
    .with_folders(crate::workspaces::folder_in);
    drop(std::mem::replace(&mut f.sessions, next));
    let mut body = f.record(id).unwrap().body;
    body.provider = Provider::Codex;
    let owner = f.me;
    f.store
        .lock()
        .unwrap()
        .write_own(|version| {
            AnyRecord::Session(Record {
                owner,
                version,
                deleted: false,
                body,
            })
        })
        .unwrap();
    f.sessions.adopt().await;
    assert_eq!(f.record(id).unwrap().body.provider, Provider::Codex);
    assert_eq!(f.state(id), Some(SessionState::Idle));
}

async fn codex(f: &mut Fixture) -> SessionId {
    let id = f.start().await;
    on_codex(f, id).await;
    id
}

pub(super) async fn answer(f: &Fixture, id: SessionId, payload: &Value) -> (StatusCode, Bytes) {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
    );
    let answered = hooks::hook(
        State(f.sessions.inner.clone()),
        ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
        UrlPath(id.to_string()),
        headers,
        Bytes::from(payload.to_string()),
    )
    .await;
    let status = answered.status();
    let body = axum::body::to_bytes(answered.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, body)
}

pub(super) async fn post(f: &Fixture, id: SessionId, payload: &Value) -> SessionState {
    let answered = answer(f, id, payload).await;
    assert_eq!(answered, (StatusCode::NO_CONTENT, Bytes::new()));
    f.state(id).unwrap()
}

fn said(f: &Fixture, id: SessionId) -> Option<String> {
    f.sessions.briefs()[&id].said.clone()
}

pub(super) fn files_holding(folder: &Path, marker: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(files_holding(&path, marker));
        } else if kind.is_file()
            && String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains(marker)
        {
            found.push(path);
        }
    }
    found
}

#[tokio::test]
async fn a_session_end_finishes_nothing_and_the_exit_does() {
    let mut f = Fixture::new(SCRIPT).await;
    let id = codex(&mut f).await;

    assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
    assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
    assert_eq!(
        post(&f, id, &payload(SESSION_END)).await,
        SessionState::Idle
    );
    assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
    assert_eq!(
        post(&f, id, &payload(PERMISSION)).await,
        SessionState::WaitingForYou
    );
    assert_eq!(
        post(&f, id, &payload(TOOL_CALL)).await,
        SessionState::Working
    );
    assert_eq!(post(&f, id, &payload(INTERRUPT)).await, SessionState::Idle);

    f.enter(id).await;
    f.until_state(id, SessionState::Finished).await;
}

#[tokio::test]
async fn a_claude_session_keeps_its_own_meaning_of_the_names_both_agents_use() {
    let f = Fixture::new(SCRIPT).await;
    let id = f.start().await;
    f.until_state(id, SessionState::Idle).await;

    assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
    for fixture in [PERMISSION, INTERRUPT] {
        assert_eq!(
            post(&f, id, &payload(fixture)).await,
            SessionState::Working,
            "{fixture}"
        );
    }
    assert_eq!(
        post(&f, id, &payload(SESSION_END)).await,
        SessionState::Finished
    );
}

#[tokio::test]
async fn a_failed_model_request_is_left_to_the_stall_and_its_error_is_kept_nowhere() {
    const MARKER: &str = "codex-error-marker-2150";
    let logged = Logged::everywhere();
    let mut f = Fixture::new(SCRIPT).await;
    let choice = StartChoice {
        origin: Some(Origin::Scheduled {
            schedule: SCHEDULE,
            slot: SLOT,
        }),
        ..StartChoice::default()
    };
    let id = f
        .sessions
        .start_chosen(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            None,
            &choice,
        )
        .await
        .unwrap();
    on_codex(&mut f, id).await;
    assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
    let mut failed = with(MODEL_REQUEST_ENDED, "status", json!("failed"));
    failed["error"] = json!(MARKER);
    failed["response_id"] = Value::Null;
    failed["token_usage"] = Value::Null;
    let before = f.record(id).unwrap().body;
    assert_eq!(post(&f, id, &failed).await, SessionState::Working);
    assert_eq!(f.record(id).unwrap().body, before);

    tokio::time::sleep(Duration::from_millis(300)).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10 * 60 + 1)).await;
    until_paused("the session to be stuck", || {
        f.state(id) == Some(SessionState::Stuck)
    })
    .await;
    tokio::time::resume();
    assert_eq!(post(&f, id, &failed).await, SessionState::Stuck);

    let events = f.store.lock().unwrap().slot_events(SCHEDULE, SLOT).unwrap();
    assert!(!events.is_empty());
    let kept = [
        format!("{:?}", f.record(id).unwrap()),
        format!("{:?}", f.sessions.briefs()),
        format!("{:?}", f.sessions.trail(id).unwrap()),
        format!("{events:?}"),
        logged.text(),
    ];
    for text in kept {
        assert!(!text.is_empty() && !text.contains(MARKER), "{text}");
    }
    assert_eq!(files_holding(f.data.path(), MARKER), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_stop_says_its_last_message_and_one_without_it_leaves_what_was_said() {
    let mut f = Fixture::new(SCRIPT).await;
    let id = codex(&mut f).await;

    let done = with(STOP, "last_assistant_message", json!("All tests pass."));
    assert_eq!(post(&f, id, &done).await, SessionState::Idle);
    assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));

    let silent = with(STOP, "last_assistant_message", Value::Null);
    assert_eq!(post(&f, id, &silent).await, SessionState::Idle);
    assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));

    post(&f, id, &payload(PROMPT)).await;
    post(&f, id, &silent).await;
    assert_eq!(said(&f, id), None);
}

#[tokio::test]
async fn a_stop_without_a_message_that_waits_to_be_recorded_brings_no_old_message_back() {
    let mut f = Fixture::new(SCRIPT).await;
    let id = codex(&mut f).await;
    let done = with(STOP, "last_assistant_message", json!("All tests pass."));
    let silent = with(STOP, "last_assistant_message", Value::Null);
    let cleared = with(SESSION_START, "source", json!("clear"));
    let live = f.sessions.inner.live(id).unwrap();
    let stops = || lock(&live.brief).trail.len();

    for forgets in [cleared, payload(PROMPT)] {
        post(&f, id, &done).await;
        let before = stops();
        let recording = live.body.lock().await;
        let meanwhile = async {
            until("the stop to be noted", || stops() > before).await;
            assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));
            let forgotten = async {
                until("the message to be forgotten", || said(&f, id).is_none()).await;
                drop(recording);
            };
            tokio::join!(answer(&f, id, &forgets), forgotten).0
        };
        let (stopped, forgot) = tokio::join!(answer(&f, id, &silent), meanwhile);
        assert_eq!(stopped.0, StatusCode::NO_CONTENT);
        assert_eq!(forgot.0, StatusCode::NO_CONTENT);
        assert_eq!(said(&f, id), None, "{forgets}");
    }
}

#[tokio::test]
async fn a_claude_stop_without_a_last_message_still_clears_it() {
    let f = Fixture::new(SCRIPT).await;
    let id = f.start().await;
    f.until_state(id, SessionState::Idle).await;

    post(
        &f,
        id,
        &with(STOP, "last_assistant_message", json!("Done.")),
    )
    .await;
    assert_eq!(said(&f, id).as_deref(), Some("Done."));
    post(&f, id, &with(STOP, "last_assistant_message", Value::Null)).await;
    assert_eq!(said(&f, id), None);
}

#[tokio::test]
async fn a_null_transcript_leaves_the_one_there_only_while_the_conversation_is_the_same() {
    let mut f = Fixture::new(SCRIPT).await;
    let id = codex(&mut f).await;
    let prompt = payload(PROMPT);
    let transcript = prompt["transcript_path"].as_str().map(str::to_owned);
    assert!(transcript.is_some());

    post(&f, id, &payload(SESSION_START)).await;
    post(&f, id, &prompt).await;
    let held = f.record(id).unwrap().body;
    assert_eq!(held.conversation.as_deref(), prompt["session_id"].as_str());
    assert_eq!(held.transcript, transcript);

    let mut next = with(PROMPT, "transcript_path", Value::Null);
    post(&f, id, &next).await;
    let held = f.record(id).unwrap().body;
    assert_eq!(held.conversation.as_deref(), prompt["session_id"].as_str());
    assert_eq!(held.transcript, transcript);

    next["session_id"] = json!("01a29fb0-next");
    post(&f, id, &next).await;
    let held = f.record(id).unwrap().body;
    assert_eq!(held.conversation.as_deref(), Some("01a29fb0-next"));
    assert_eq!(held.transcript, None);
}

#[tokio::test]
async fn a_claude_prompt_with_no_transcript_still_clears_the_one_there() {
    let f = Fixture::new(SCRIPT).await;
    let id = f.start().await;
    f.until_state(id, SessionState::Idle).await;

    post(&f, id, &payload(PROMPT)).await;
    assert!(f.record(id).unwrap().body.transcript.is_some());
    post(&f, id, &with(PROMPT, "transcript_path", Value::Null)).await;
    assert_eq!(f.record(id).unwrap().body.transcript, None);
}
