use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use foundry_proto::factory::{AccountRecord, AccountStatus, Provider};
use foundry_proto::messages::GROK_SINCE;
use foundry_proto::record::SessionAccount;
use serde_json::{Value, json};

use crate::accounts::codex_sessions::{made, project, session};
use crate::accounts::provider_keys::linked;
use crate::accounts::{Counted, Served, speaks};
use crate::antigravity::shows;
use crate::*;

const LIFE: &str = "
- wait_prompt
- run: touch made-by-grok
- wait_line: next
- question: {question: Which side?, options: [left, right]}
- wait_line: next
- approval: touch asked-by-grok
- wait_line: finish
- stop: {last_assistant_message: All done.}
- wait_prompt
- wait_line: esc
- cancel
- wait_prompt
";

const TWO: &str = "
- wait_prompt
- question: {question: Which side?, options: [left, right]}
- wait_line: finish
- stop: {last_assistant_message: All done.}
- wait_prompt
";

const SHORT: &str = "
- wait_prompt
- stop: {last_assistant_message: All done.}
- wait_prompt
";

const KEY: &str = "xai-fleet-marker-0123456789abcdef";

impl Served {
    fn grok_does(&self, script: &str) {
        std::fs::write(self.data.path().join("grok.yaml"), script).unwrap();
    }

    fn grok_ran_with(&self) -> String {
        std::fs::read_to_string(self.data.path().join("bin/grok-env")).unwrap_or_default()
    }

    async fn told(&self, path: &str, body: Value) -> Value {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let (status, text) = self.post(path, &body).await;
        assert_eq!(status, 200, "{path}: {text}");
        assert!(!text.contains(KEY), "{path}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn signs_in_grok(&self, on: &Daemon) -> AccountRecord {
        let answer = self
            .told(
                &format!("/api/machines/{}/accounts/sign-in", on.id),
                json!({"provider": "grok", "label": "work"}),
            )
            .await;
        let ended = self.ended(on.id, answer["sign_in"].as_str().unwrap()).await;
        assert_eq!(ended["state"], "signed_in", "{ended}");
        let held = grok_accounts(on);
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0].status, AccountStatus::Ready);
        held[0].clone()
    }

    async fn starts_grok(&self, workspace: &str, account: &AccountRecord) -> String {
        made(
            self,
            &format!("/api/workspaces/{workspace}/sessions"),
            json!({
                "model": "grok-marker",
                "provider": "grok",
                "account": account.identity,
                "prompt": "fix it",
            }),
        )
        .await
    }

    async fn goes_on_from(&self, on: &Daemon, ended: &Session) -> (String, Value) {
        let (status, text) = self
            .post(&format!("/api/terminals/{}/close", ended.terminal), "")
            .await;
        assert_eq!(status, 204, "{text}");
        let answer = self
            .told(&format!("/api/sessions/{}/unsettle", ended.id), Value::Null)
            .await;
        let next = lock(&on.store)
            .sessions_of(on.id)
            .unwrap()
            .into_iter()
            .find(|held| held.body.resumed_from == Some(ended.id))
            .expect("the session that goes on from it");
        (next.body.id.to_string(), answer)
    }
}

fn grok_accounts(daemon: &Daemon) -> Vec<AccountRecord> {
    let mut held = lock(&daemon.store).accounts().unwrap();
    held.retain(|account| account.provider == Provider::Grok);
    held
}

fn runs_on(account: &AccountRecord) -> SessionAccount {
    SessionAccount {
        identity: account.identity.clone(),
        directory: account.directory.clone(),
        past_gateway: false,
    }
}

async fn far_work(fleet: &Fleet, from: &Served, remotes: &Path) -> String {
    let project = project(fleet, remotes).await;
    made(
        from,
        "/api/workspaces",
        json!({"project": project, "base": "main", "name": "far work", "machine": fleet.daemons[1].id}),
    )
    .await
}

async fn held_by(daemon: &Daemon, account: &AccountRecord) {
    until(STEP_BOUND, "the machine asked holds the account", || {
        grok_accounts(daemon) == [account.clone()]
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_runs_without_asking_waits_twice_ends_a_turn_is_cancelled_and_is_resumed() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    on_b.grok_does(LIFE);
    linked(&fleet).await;
    let account = on_a.signs_in_grok(b).await;
    held_by(a, &account).await;
    let remotes = tempfile::tempdir().unwrap();
    let workspace = far_work(&fleet, &on_a, remotes.path()).await;

    let id = on_a.starts_grok(&workspace, &account).await;

    let ran = Path::new(&account.directory).join("sessions");
    until(STEP_BOUND, "the command to run", || {
        let conversation = session(b, &id).and_then(|held| held.body.conversation);
        conversation.is_some_and(|conversation| {
            std::fs::read_to_string(ran.join(conversation).join("transcript.jsonl"))
                .is_ok_and(|text| text.contains("touch made-by-grok"))
        })
    })
    .await;
    let working = shows(a, &id, SessionState::Working).await;
    assert_eq!(working.provider, Provider::Grok);
    assert_eq!(working.account, Some(runs_on(&account)));
    assert!(
        on_b.grok_ran_with()
            .contains("--permission-mode bypassPermissions"),
        "{}",
        on_b.grok_ran_with()
    );

    on_b.types(working.terminal, "next").await;
    shows(a, &id, SessionState::WaitingForYou).await;
    on_b.types(working.terminal, "left").await;
    shows(a, &id, SessionState::Working).await;

    on_b.types(working.terminal, "next").await;
    shows(a, &id, SessionState::WaitingForYou).await;
    on_b.types(working.terminal, "y").await;
    shows(a, &id, SessionState::Working).await;

    on_b.types(working.terminal, "finish").await;
    shows(a, &id, SessionState::Idle).await;
    until(STEP_BOUND, "the last message", || {
        on_b.sessions
            .briefs()
            .values()
            .any(|brief| brief.said.as_deref() == Some("All done."))
    })
    .await;

    on_b.types(working.terminal, "do more").await;
    shows(a, &id, SessionState::Working).await;
    on_b.types(working.terminal, "esc").await;
    shows(a, &id, SessionState::Idle).await;

    on_b.types(working.terminal, "/quit").await;
    let ended = shows(a, &id, SessionState::Finished).await;
    let conversation = ended.conversation.clone().expect("the conversation it had");

    let (next, answer) = on_a.goes_on_from(b, &ended).await;

    let resumed = shows(a, &next, SessionState::Idle).await;
    assert_ne!(next, id);
    assert_eq!(answer["terminal"], resumed.terminal.to_string());
    assert_eq!(resumed.conversation, Some(conversation));
    assert_eq!(resumed.provider, Provider::Grok);
    assert_eq!(resumed.account, Some(runs_on(&account)));
    assert_eq!(resumed.workspace, ended.workspace);
    assert_eq!(session(a, &next).unwrap().owner, b.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_sessions_at_once_on_one_account_are_told_apart() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    on_b.grok_does(TWO);
    linked(&fleet).await;
    let account = on_a.signs_in_grok(b).await;
    held_by(a, &account).await;
    let remotes = tempfile::tempdir().unwrap();
    let workspace = far_work(&fleet, &on_a, remotes.path()).await;

    let first = on_a.starts_grok(&workspace, &account).await;
    let second = on_a.starts_grok(&workspace, &account).await;

    let one = shows(a, &first, SessionState::WaitingForYou).await;
    let two = shows(a, &second, SessionState::WaitingForYou).await;
    assert_ne!(one.terminal, two.terminal);
    assert!(one.conversation.is_some() && two.conversation.is_some());
    assert_ne!(one.conversation, two.conversation);
    assert_eq!(one.account, Some(runs_on(&account)));
    assert_eq!(two.account, one.account);

    on_b.types(one.terminal, "left").await;
    shows(a, &first, SessionState::Working).await;
    on_b.types(one.terminal, "finish").await;
    shows(a, &first, SessionState::Idle).await;
    let other = session(a, &second).unwrap().body;
    assert_eq!(other.state, SessionState::WaitingForYou);

    on_b.types(two.terminal, "right").await;
    shows(a, &second, SessionState::Working).await;
    on_b.types(two.terminal, "finish").await;
    shows(a, &second, SessionState::Idle).await;
    assert_eq!(grok_accounts(b), [account]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_for_a_machine_older_than_grok_is_refused_and_never_sent() {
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
    let _near = speaks(&peers, old, GROK_SINCE - 1).await;

    let (status, text) = served
        .post(
            &format!("/api/workspaces/{far}/sessions"),
            r#"{"model":"grok-marker","provider":"grok","account":"grok/work"}"#,
        )
        .await;

    assert_eq!(status, 503, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        answer["error"],
        "machine-1 runs an older Foundry, which cannot run Grok. Update it first."
    );
    assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
}

fn files(dir: &Path) -> BTreeMap<PathBuf, (Option<Vec<u8>>, i64, i64)> {
    let mut held = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let of = std::fs::metadata(&folder).unwrap();
        held.insert(folder.clone(), (None, of.mtime(), of.mtime_nsec()));
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let of = std::fs::metadata(&path).unwrap();
                let bytes = std::fs::read(&path).unwrap();
                held.insert(path, (Some(bytes), of.mtime(), of.mtime_nsec()));
            }
        }
    }
    held
}

#[test]
fn a_key_the_daemon_holds_and_the_persons_own_grok_are_left_out_of_all_of_it() {
    let module = module_path!();
    let name = "a_key_the_daemon_holds_and_the_persons_own_grok_are_left_out_of_all_of_it";
    if ran_in_child(
        module,
        name,
        tokio::runtime::Builder::new_multi_thread(),
        nothing_private_and_nothing_of_the_persons,
    ) {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let gitconfig = home.path().join(".gitconfig");
    std::fs::write(&gitconfig, "").unwrap();
    let own = home.path().join(".grok");
    std::fs::create_dir_all(own.join("hooks")).unwrap();
    std::fs::write(own.join("auth.json"), r#"{"token":"the person's own"}"#).unwrap();
    std::fs::write(own.join("config.toml"), "theme = \"dark\"\n").unwrap();
    std::fs::write(own.join("hooks/mine.json"), "{}").unwrap();
    let before = files(&own);

    run_child(module, name, home.path(), &gitconfig, |child| {
        child.env("XAI_API_KEY", KEY);
    });

    assert_eq!(files(&own), before);
}

async fn nothing_private_and_nothing_of_the_persons() {
    assert_eq!(std::env::var("XAI_API_KEY").as_deref(), Ok(KEY));
    let logged = Logged::everywhere();
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    on_b.grok_does(SHORT);
    linked(&fleet).await;
    let account = on_a.signs_in_grok(b).await;
    held_by(a, &account).await;
    let remotes = tempfile::tempdir().unwrap();
    let workspace = far_work(&fleet, &on_a, remotes.path()).await;

    let id = on_a.starts_grok(&workspace, &account).await;
    let idle = shows(a, &id, SessionState::Idle).await;
    on_b.types(idle.terminal, "/quit").await;
    let ended = shows(a, &id, SessionState::Finished).await;
    let (next, _) = on_a.goes_on_from(b, &ended).await;
    shows(a, &next, SessionState::Idle).await;

    let ran = on_b.grok_ran_with();
    let runs: Vec<&str> = ran.split("GROK RUN ").skip(1).collect();
    for want in ["login ", "--version", "fix it", "--resume "] {
        assert!(
            runs.iter()
                .any(|run| run.lines().next().unwrap().contains(want)),
            "no run of Grok with {want}: {ran}"
        );
    }
    let own = std::env::var("HOME").unwrap() + "/.grok";
    for run in &runs {
        let home = run
            .lines()
            .find_map(|line| line.strip_prefix("GROK_HOME="))
            .unwrap_or_else(|| panic!("a run of Grok with no GROK_HOME: {run}"));
        assert_ne!(home, own, "{run}");
        if !run.lines().next().unwrap().contains("--version") {
            assert_eq!(home, account.directory, "{run}");
        }
    }
    assert!(!ran.contains(KEY), "a run of Grok was given the key");
    assert!(!ran.contains("XAI_API_KEY"), "{ran}");
    for daemon in &fleet.daemons {
        for record in daemon.dump() {
            assert!(!record.contains(KEY), "{record}");
        }
        for account in grok_accounts(daemon) {
            let record = serde_json::to_string(&account).unwrap();
            assert!(!record.contains(KEY), "{record}");
        }
    }
    assert!(!logged.text().contains(KEY), "the log holds the key");
}
