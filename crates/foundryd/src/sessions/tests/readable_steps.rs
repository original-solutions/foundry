use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde_json::{Value, json};

use super::*;
use crate::secrets::HIDDEN_UNREADABLE;
use crate::sessions::brief::{Mark, Outcome, StepKind};

const AT_WORK: &str = r#"
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, prompt: fix it}
- hook: {event: PreToolUse, tool_name: Bash, tool_use_id: a, tool_input: {command: cargo test}}
- wait_input
"#;
const PERMISSION: &str = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#;
const STOP: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"All done."}"#;

fn body(payload: &Value) -> &'static str {
    Box::leak(payload.to_string().into_boxed_str())
}

fn failed(call: &str) -> Value {
    json!({
        "hook_event_name": "PostToolUseFailure",
        "tool_name": "Bash",
        "tool_use_id": call,
        "error": "Exit code 3\nno such file",
        "is_interrupt": false,
    })
}

async fn at_work() -> (Fixture, SessionId) {
    let f = Fixture::new(AT_WORK).await;
    let id = f.start().await;
    until("the command to be in the trail", || {
        steps(&f, id).len() == 2
    })
    .await;
    f.until_state(id, SessionState::Working).await;
    (f, id)
}

pub(super) async fn hooked(f: &Fixture) -> SessionId {
    let id = SessionId::random();
    let token = "hook-token-of-a-session-without-a-terminal".to_string();
    let curl = f.curl_file(id);
    std::fs::create_dir_all(curl.parent().unwrap()).unwrap();
    std::fs::write(
        &curl,
        format!("header = \"Authorization: Bearer {token}\"\n"),
    )
    .unwrap();
    let session = Session {
        provider: foundry_proto::factory::Provider::Claude,
        id,
        workspace: WorkspaceId::random(),
        terminal: TerminalId(uuid::Uuid::nil()),
        model: MODEL.to_string(),
        ran_model: None,
        state: SessionState::Starting,
        name: None,
        since: Some(crate::wall::system_ms()),
        folder: None,
        conversation: None,
        transcript: None,
        resumed_from: None,
        account: None,
        run: None,
        origin: None,
        director_thread: false,
        cut_off: false,
        review: None,
    };
    let inner = &f.sessions.inner;
    let live = Arc::new(Live {
        id,
        provider: session.provider,
        token,
        given: Vec::new(),
        account_dir: None,
        on_a_plan: false,
        body: tokio::sync::Mutex::new(session.clone()),
        activity: watch::Sender::new(tokio::time::Instant::now()),
        started: watch::Sender::new(None),
        first_pending: Arc::default(),
        first_typed: AtomicBool::new(false),
        ended_on_purpose: AtomicBool::new(false),
        ending_on_purpose: AtomicU32::new(0),
        cut_off: AtomicBool::new(false),
        brief: Mutex::default(),
        tasks: Mutex::default(),
        harvesting: Arc::default(),
        also_hide: Vec::new(),
        hook_applied: Mutex::default(),
        begun: None,
        journal: None,
        grok: Mutex::default(),
        seat_events: Mutex::default(),
    });
    lock(&inner.live).insert(id, live);
    inner.write(session).await.unwrap();
    for payload in [
        r#"{"hook_event_name":"SessionStart"}"#,
        r#"{"hook_event_name":"UserPromptSubmit","prompt":"fix it"}"#,
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_use_id":"a","tool_input":{"command":"cargo test"}}"#,
    ] {
        post(f, id, payload).await;
    }
    assert_eq!(steps(f, id).len(), 2);
    f.until_state(id, SessionState::Working).await;
    id
}

async fn hooked_at_work() -> (Fixture, SessionId) {
    let f = Fixture::new(AT_WORK).await;
    let id = hooked(&f).await;
    (f, id)
}

fn steps(f: &Fixture, id: SessionId) -> Vec<Mark> {
    f.sessions.trail(id).unwrap_or_default()
}

async fn post(f: &Fixture, id: SessionId, payload: &'static str) {
    assert_eq!(
        loopback_hook(f, id, payload).await,
        StatusCode::NO_CONTENT,
        "{payload}"
    );
}

#[tokio::test]
async fn a_failure_while_the_turn_runs_marks_its_step_and_changes_the_state_as_a_finished_tool_does()
 {
    let (f, id) = hooked_at_work().await;
    post(&f, id, PERMISSION).await;
    f.until_state(id, SessionState::WaitingForYou).await;

    post(&f, id, body(&failed("a"))).await;

    assert_eq!(f.state(id), Some(SessionState::Working));
    let command = &steps(&f, id)[1];
    assert_eq!(command.outcome, Some(Outcome::Failed));
    assert_eq!(command.code, Some(3));
}

#[tokio::test]
async fn a_failure_after_the_turn_ended_marks_its_step_and_the_session_stays_idle() {
    let (f, id) = hooked_at_work().await;
    post(&f, id, STOP).await;
    f.until_state(id, SessionState::Idle).await;
    let before = f.record(id).unwrap();
    let brief = f.sessions.briefs()[&id].clone();

    post(&f, id, body(&failed("a"))).await;
    post(&f, id, body(&failed("never-seen"))).await;

    let after = f.record(id).unwrap();
    assert_eq!(after.body, before.body);
    assert_eq!(after.version, before.version);
    let steps = steps(&f, id);
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert_eq!(steps[1].outcome, Some(Outcome::Failed));
    assert_eq!(steps[2].kind, StepKind::Done);
    assert_eq!(steps[2].outcome, None);
    let now = f.sessions.briefs()[&id].clone();
    assert_eq!(
        (now.title, now.now, now.said),
        (brief.title, brief.now, brief.said)
    );
}

#[tokio::test]
async fn an_interrupt_while_the_session_waits_marks_the_step_stopped_and_leaves_the_state() {
    let (f, id) = hooked_at_work().await;
    post(&f, id, PERMISSION).await;
    f.until_state(id, SessionState::WaitingForYou).await;
    let before = f.record(id).unwrap();
    let mut interrupt = failed("a");
    interrupt["is_interrupt"] = json!(true);

    post(&f, id, body(&interrupt)).await;

    let after = f.record(id).unwrap();
    assert_eq!((after.version, after.body), (before.version, before.body));
    let command = steps(&f, id)[1].clone();
    assert_eq!(command.outcome, Some(Outcome::Stopped));
    assert_eq!((command.code, command.error), (None, None));
}

#[tokio::test]
async fn a_session_that_waited_through_an_interrupt_is_not_stuck_later() {
    let (f, id) = at_work().await;
    post(&f, id, PERMISSION).await;
    f.until_state(id, SessionState::WaitingForYou).await;
    let mut interrupt = failed("a");
    interrupt["is_interrupt"] = json!(true);
    tokio::time::sleep(Duration::from_millis(300)).await;

    post(&f, id, body(&interrupt)).await;

    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
    let command = steps(&f, id)[1].clone();
    assert_eq!(command.outcome, Some(Outcome::Stopped));
    assert_eq!((command.code, command.error), (None, None));

    tokio::time::pause();
    settle().await;
    tokio::time::advance(Duration::from_secs(11 * 60)).await;
    settle().await;
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test]
async fn the_sessions_own_token_is_hidden_in_an_error_and_in_what_the_agent_said() {
    let (f, id) = hooked_at_work().await;
    let token = f.token(id);
    let (head, tail) = token.split_at(token.len() / 2);
    let mut failure = failed("a");
    failure["error"] = json!(format!("Exit code 3\n{head}\u{1b}[31m{tail}"));
    post(&f, id, body(&failure)).await;
    let stop =
        json!({"hook_event_name": "Stop", "last_assistant_message": format!("It is\n{token}")});
    post(&f, id, body(&stop)).await;

    let steps = steps(&f, id);
    assert_eq!(steps[1].error.as_deref(), Some("Exit code 3\n•••"));
    assert_eq!(steps[2].said.as_deref(), Some("It is\n•••"));
}

struct Unread {
    inner: Arc<Kept<Arc<MemorySecrets>>>,
    unreadable: Arc<AtomicBool>,
}

impl Secrets for Unread {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.inner.set(name, value)
    }
    fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        self.inner.update(name, edit)
    }
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err(SecretsError::Unreadable {
                path: PathBuf::from("/secrets"),
            });
        }
        self.inner.hidden()
    }
}

#[tokio::test]
async fn a_step_that_arrives_while_the_store_cannot_be_read_is_kept_without_its_words() {
    let unreadable = Arc::new(AtomicBool::new(false));
    let flag = unreadable.clone();
    let f = Fixture::build_seen(AT_WORK, "fs", true, move |inner| {
        Arc::new(Unread {
            inner,
            unreadable: flag,
        })
    })
    .await;
    let id = hooked(&f).await;

    unreadable.store(true, Ordering::SeqCst);
    let next = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "b",
        "tool_input": {"command": "ls"}});
    post(&f, id, body(&next)).await;
    post(&f, id, body(&failed("b"))).await;
    post(&f, id, STOP).await;

    let steps = steps(&f, id);
    assert_eq!(steps[1].text, "$ cargo test");
    assert_eq!(steps[2].text, HIDDEN_UNREADABLE);
    assert_eq!(steps[2].tool.as_deref(), Some(HIDDEN_UNREADABLE));
    assert_eq!(steps[2].outcome, Some(Outcome::Failed));
    assert_eq!((steps[2].code, steps[2].error.clone()), (Some(3), None));
    assert_eq!(steps[3].text, "");
    assert_eq!(steps[3].said, None);
}
