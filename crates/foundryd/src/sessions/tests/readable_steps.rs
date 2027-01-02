use serde_json::{Value, json};

use super::*;
use crate::secrets::{Edit, SecretsError};
use crate::sessions::brief::Mark;

const STORED: &str = "correct-horse-battery-staple";

const TURN_OF_TWO: &str = "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, prompt: \"Fix the build\"}
- hook: {event: PreToolUse, tool_name: Bash, tool_use_id: one, tool_input: {command: \"true\"}}
- hook: {event: PreToolUse, tool_name: Bash, tool_use_id: two, tool_input: {command: \"cargo test\"}}
- wait_input
";

struct Closes {
    inner: Arc<dyn Secrets>,
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl Closes {
    fn open(&self) -> Result<(), SecretsError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            });
        }
        Ok(())
    }
}

impl Secrets for Closes {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.open()?;
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.inner.set(name, value)
    }
    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        self.inner.update(name, edit)
    }
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.open()?;
        self.inner.names()
    }
    fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
        self.open()?;
        self.inner.entries()
    }
}

async fn takes(f: &Fixture, id: SessionId, body: Value) {
    let body: &'static str = Box::leak(body.to_string().into_boxed_str());
    assert_eq!(loopback_hook(f, id, body).await, StatusCode::NO_CONTENT);
}

fn fails(id: &str, error: &str) -> Value {
    json!({
        "hook_event_name": "PostToolUseFailure",
        "tool_name": "Bash",
        "tool_use_id": id,
        "error": error,
    })
}

fn passes(id: &str) -> Value {
    json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": id})
}

fn steps(f: &Fixture, id: SessionId) -> Value {
    serde_json::to_value(f.sessions.trail(id).unwrap()).unwrap()
}

async fn two_running(f: &Fixture) -> SessionId {
    let id = f.start().await;
    until("the trail to hold both commands", || {
        f.sessions
            .trail(id)
            .is_some_and(|trail: Vec<Mark>| trail.len() == 3)
    })
    .await;
    id
}

#[tokio::test]
async fn only_the_failed_one_of_two_commands_is_marked_whichever_result_comes_first() {
    let output = "line of output\n".repeat(700);
    let failure = fails("two", &format!("Exit code 3\n{output}the end"));
    for results in [
        [passes("one"), failure.clone()],
        [failure.clone(), passes("one")],
    ] {
        let f = Fixture::new(TURN_OF_TWO).await;
        let id = two_running(&f).await;
        for result in results {
            takes(&f, id, result).await;
        }
        let steps = steps(&f, id);
        assert_eq!(steps[1].get("outcome"), None, "{steps}");
        assert_eq!(steps[2]["outcome"], "failed");
        assert_eq!(steps[2]["code"], 3);
        let kept = steps[2]["error"].as_str().unwrap();
        assert_eq!(kept.chars().count(), 1_000);
        assert!(kept.ends_with("the end"), "{kept}");
        assert_eq!(f.state(id), Some(SessionState::Working));
    }
}

#[tokio::test]
async fn a_failure_after_its_turn_ended_marks_its_step_and_the_session_stays_idle() {
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    takes(
        &f,
        id,
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "Done.\n\nAll of it.",
            "background_tasks": [],
        }),
    )
    .await;
    f.until_state(id, SessionState::Idle).await;
    assert!(f.sessions.at_rest(id));

    takes(&f, id, fails("two", "Exit code 3\nlate")).await;
    let marked = steps(&f, id);
    assert_eq!(marked[2]["outcome"], "failed");
    assert_eq!(marked[3]["kind"], "done");
    assert_eq!(marked[3]["text"], "");
    assert_eq!(marked[3]["said"], "Done.\n\nAll of it.");
    for nothing in [
        fails("two", "Exit code 9\nagain"),
        fails("gone", "Exit code 9"),
        json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "error": "x"}),
    ] {
        takes(&f, id, nothing).await;
    }
    assert_eq!(steps(&f, id), marked);
    assert_eq!(f.state(id), Some(SessionState::Idle));
    assert!(f.sessions.at_rest(id));
}

#[tokio::test]
async fn a_failure_after_a_background_agents_notice_ends_the_wait_of_a_turn_that_goes_on() {
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    for hook in [
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "Both run.",
            "background_tasks": [{"type": "subagent", "status": "running"}],
        }),
        json!({"hook_event_name": "UserPromptSubmit", "prompt": "<task-notification>"}),
        json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission",
        }),
    ] {
        takes(&f, id, hook).await;
    }
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));

    takes(&f, id, fails("two", "Exit code 1")).await;
    assert_eq!(steps(&f, id)[2]["outcome"], "failed");
    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_second_start_with_a_known_id_adds_no_step() {
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    let before = steps(&f, id);
    takes(
        &f,
        id,
        json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_use_id": "two",
            "tool_input": {"command": "cargo test"},
        }),
    )
    .await;
    assert_eq!(steps(&f, id), before);
}

#[tokio::test]
async fn an_interrupted_command_reads_stopped_and_a_session_waiting_for_you_still_waits() {
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    takes(
        &f,
        id,
        json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission",
        }),
    )
    .await;
    f.until_state(id, SessionState::WaitingForYou).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut stopped = fails("two", "Exit code 137\nstopped");
    stopped["is_interrupt"] = json!(true);
    takes(&f, id, stopped).await;
    let steps = steps(&f, id);
    assert_eq!(steps[2]["outcome"], "stopped");
    assert_eq!(steps[2].get("code"), None);
    assert_eq!(steps[2].get("error"), None);
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11 * 60)).await;
    settle().await;
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test]
async fn a_failed_edit_keeps_no_word_of_its_error() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, prompt: \"Fix the build\"}
- hook: {event: PreToolUse, tool_name: Edit, tool_use_id: one, tool_input: {file_path: \"a.rs\"}}
- hook: {event: PostToolUseFailure, tool_name: Edit, tool_use_id: one, error: \"not found: quoted from the file\"}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    until("the edit to read failed", || {
        f.sessions.trail(id).is_some() && steps(&f, id)[1]["outcome"] == "failed"
    })
    .await;
    assert!(!steps(&f, id).to_string().contains("quoted from the file"));
}

#[tokio::test]
async fn a_stored_secret_split_by_a_colour_code_where_the_error_is_cut_is_in_no_step() {
    let f = Fixture::new(TURN_OF_TWO).await;
    f.secrets.set("github:other", STORED).unwrap();
    let id = two_running(&f).await;
    let (head, tail) = STORED.split_at(9);
    takes(
        &f,
        id,
        fails(
            "two",
            &format!(
                "Exit code 1\n{}{head}\u{1b}[31m{tail}\u{1b}[0m{}",
                "before ".repeat(100),
                " after".repeat(164)
            ),
        ),
    )
    .await;
    let steps = steps(&f, id);
    let error = steps[2]["error"].as_str().unwrap();
    assert!(error.ends_with("after after"), "{error}");
    for part in STORED.split('-') {
        assert!(!steps.to_string().contains(part), "{part} in {steps}");
    }
}

#[tokio::test]
async fn with_a_store_that_cannot_be_read_no_text_is_kept() {
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let switch = closed.clone();
    let f = Fixture::build_seen(TURN_OF_TWO, "steps", true, |secrets| {
        Arc::new(Closes {
            inner: secrets,
            closed: switch,
        })
    })
    .await;
    f.secrets.set("github:other", STORED).unwrap();
    let id = two_running(&f).await;
    closed.store(true, std::sync::atomic::Ordering::SeqCst);
    takes(
        &f,
        id,
        json!({
            "hook_event_name": "PreToolUse",
            "tool_name": STORED,
            "tool_use_id": "three",
            "tool_input": {"command": format!("login {STORED}")},
        }),
    )
    .await;
    takes(&f, id, fails("two", &format!("Exit code 1\n{STORED}"))).await;
    takes(
        &f,
        id,
        json!({"hook_event_name": "Stop", "last_assistant_message": STORED}),
    )
    .await;
    let steps = steps(&f, id);
    assert_eq!(steps[3]["text"], crate::secrets::HIDDEN_UNREADABLE);
    assert_eq!(steps[3]["tool"], crate::secrets::HIDDEN_UNREADABLE);
    assert_eq!(steps[2]["outcome"], "failed");
    assert_eq!(steps[2].get("error"), None);
    assert_eq!(steps[4]["text"], "");
    assert_eq!(steps[4].get("said"), None);
    assert!(!steps.to_string().contains(STORED));
}

#[tokio::test]
async fn a_failure_in_a_running_turn_ends_the_wait_as_a_used_tool_does() {
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    takes(
        &f,
        id,
        json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission",
        }),
    )
    .await;
    f.until_state(id, SessionState::WaitingForYou).await;

    takes(&f, id, fails("two", "Exit code 1\nno")).await;
    assert_eq!(steps(&f, id)[2]["outcome"], "failed");
    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_kept_step_is_hidden_again_from_a_key_given_to_a_later_session() {
    const LATER: &str = "given-to-the-next-session";
    let f = Fixture::new(TURN_OF_TWO).await;
    let id = two_running(&f).await;
    takes(&f, id, fails("two", &format!("Exit code 1\n{LATER}"))).await;
    takes(
        &f,
        id,
        json!({"hook_event_name": "Stop", "last_assistant_message": LATER}),
    )
    .await;
    assert_eq!(steps(&f, id).to_string().matches(LATER).count(), 2);

    f.secrets.set(GATEWAY, LATER).unwrap();
    f.start().await;
    let steps = steps(&f, id).to_string();
    assert!(!steps.contains(LATER), "{steps}");
}
