use std::sync::atomic::{AtomicUsize, Ordering};

use foundry_proto::factory::Provider;
use foundry_proto::messages::ANTIGRAVITY_SINCE;
use serde_json::{Value, json};

use crate::accounts::codex_sessions::{made, project, session};
use crate::accounts::provider_keys::linked;
use crate::accounts::{Counted, Served, speaks};
use crate::*;

const LIFE: &str = "
- wait_prompt
- approval: touch it
- wait_line: next
- question: {question: Which side?, options: [left, right]}
- wait_line: finish
- stop: {last_assistant_message: All done.}
- wait_prompt
- wait_line: esc
- cancel
- wait_prompt
";

impl Served {
    fn agy_home(&self) -> PathBuf {
        self.data.path().join("agy-home/.gemini/antigravity-cli")
    }

    fn is_signed_in(&self) -> bool {
        self.agy_home().join("fake-auth-status.json").exists()
    }

    fn signed_in_with(&self, script: &str) {
        std::fs::create_dir_all(self.agy_home()).unwrap();
        std::fs::write(
            self.agy_home().join("fake-auth-status.json"),
            r#"{"loggedIn": true}"#,
        )
        .unwrap();
        std::fs::write(self.data.path().join("agy.yaml"), script).unwrap();
    }

    pub(crate) async fn types(&self, terminal: TerminalId, line: &str) {
        self.terminals
            .input(terminal, bytes::Bytes::from(format!("{line}\n")))
            .await
            .unwrap();
    }
}

pub(crate) async fn shows(on: &Daemon, id: &str, want: SessionState) -> Session {
    until(STEP_BOUND, &format!("the session to be {want:?}"), || {
        session(on, id).is_some_and(|held| held.body.state == want)
    })
    .await;
    session(on, id).unwrap().body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_on_another_machine_asks_twice_ends_a_turn_is_cancelled_and_is_resumed() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    on_b.signed_in_with(LIFE);
    linked(&fleet).await;
    let remotes = tempfile::tempdir().unwrap();
    let project = project(&fleet, remotes.path()).await;
    let workspace = made(
        &on_a,
        "/api/workspaces",
        json!({"project": project, "base": "main", "name": "far work", "machine": b.id}),
    )
    .await;

    let id = made(
        &on_a,
        &format!("/api/workspaces/{workspace}/sessions"),
        json!({"model": "gemini-4-neon-low", "provider": "antigravity", "prompt": "fix it"}),
    )
    .await;

    let asked = shows(a, &id, SessionState::WaitingForYou).await;
    assert_eq!(asked.provider, Provider::Antigravity);
    assert_eq!(asked.account, None);
    on_b.types(asked.terminal, "y").await;
    shows(a, &id, SessionState::Working).await;

    on_b.types(asked.terminal, "next").await;
    shows(a, &id, SessionState::WaitingForYou).await;
    on_b.types(asked.terminal, "left").await;
    shows(a, &id, SessionState::Working).await;

    on_b.types(asked.terminal, "finish").await;
    shows(a, &id, SessionState::Idle).await;
    until(STEP_BOUND, "the last message", || {
        on_b.sessions
            .briefs()
            .values()
            .any(|brief| brief.said.as_deref() == Some("All done."))
    })
    .await;

    on_b.types(asked.terminal, "do more").await;
    shows(a, &id, SessionState::Working).await;
    on_b.types(asked.terminal, "esc").await;
    shows(a, &id, SessionState::Idle).await;

    on_b.types(asked.terminal, "/exit").await;
    let ended = shows(a, &id, SessionState::Finished).await;
    let conversation = ended.conversation.expect("the conversation it had");

    let (status, text) = on_a
        .post(&format!("/api/terminals/{}/close", ended.terminal), "")
        .await;
    assert_eq!(status, 204, "{text}");
    let (status, text) = on_a.post(&format!("/api/sessions/{id}/unsettle"), "").await;
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();

    let next = b
        .store
        .lock()
        .unwrap()
        .sessions_of(b.id)
        .unwrap()
        .into_iter()
        .find(|held| held.body.resumed_from == Some(ended.id))
        .expect("the session that goes on from it")
        .body
        .id
        .to_string();
    let resumed = shows(a, &next, SessionState::Idle).await;
    assert_ne!(next, id);
    assert_eq!(answer["terminal"], resumed.terminal.to_string());
    assert_eq!(resumed.conversation, Some(conversation));
    assert_eq!(resumed.provider, Provider::Antigravity);
    assert_eq!(resumed.workspace, ended.workspace);
    assert_eq!(session(a, &next).unwrap().owner, b.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_on_another_machine_ends_with_that_machine_signed_in_and_no_account() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    linked(&fleet).await;
    assert!(!on_b.is_signed_in());

    let (status, text) = on_a
        .post(
            &format!("/api/machines/{}/accounts/sign-in", b.id),
            r#"{"provider":"antigravity"}"#,
        )
        .await;

    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    let terminal: uuid::Uuid = answer["terminal"].as_str().unwrap().parse().unwrap();
    until(STEP_BOUND, "the account is signed in", || {
        on_b.is_signed_in()
    })
    .await;
    on_b.types(TerminalId(terminal), "/exit").await;
    let ended = on_a.ended(b.id, answer["sign_in"].as_str().unwrap()).await;
    assert_eq!(ended, json!({"state": "machine_signed_in"}));
    assert!(!on_a.is_signed_in(), "the other machine is as it was");
    for daemon in &fleet.daemons {
        assert_eq!(lock(&daemon.store).accounts().unwrap(), []);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_for_a_machine_older_than_antigravity_is_refused_and_never_sent() {
    let (me, old) = (MachineId::random(), MachineId::random());
    let dir = tempfile::tempdir().unwrap();
    let dials = Arc::new(AtomicUsize::new(0));
    let far = WorkspaceId::random();
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert!(store.apply_settings(settings_for(&[me, old])).unwrap());
    let there = workspace(far, false)(old, 1);
    assert_eq!(store.apply(&there, old).unwrap(), Applied::Stored);
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(Counted(dials.clone())));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    peers.coordinate(coordinator.clone());
    let served = Served::over(me, store, peers.clone(), coordinator, "a@example.com").await;
    let _near = speaks(&peers, old, ANTIGRAVITY_SINCE - 1).await;

    let (status, text) = served
        .post(
            &format!("/api/workspaces/{far}/sessions"),
            r#"{"model":"gemini-4-neon-low","provider":"antigravity"}"#,
        )
        .await;

    assert_eq!(status, 503, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        answer["error"],
        "machine-1 runs an older Foundry, which cannot run Antigravity. Update it first."
    );
    assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
}
