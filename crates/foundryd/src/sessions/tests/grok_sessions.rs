use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::AccountId;
use foundry_proto::record::SessionAccount;
use serde_json::{Value, json};

use super::super::brief::StepKind;
use super::at_limit_from_its_hooks::{held, served};
use super::resume_on_its_account::{bound, replacement, resumed};
use super::unsettle::{ended, put};
use super::*;
use crate::sessions::{codex, grok};

const WAITS: &str = "- wait_line: never\n";
const PROMPTED: &str = "- wait_prompt\n- wait_line: never\n";
const NEVER_SET: [&str; 6] = [
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "XAI_API_KEY",
    "GROK_BASE_URL",
    "CLAUDE_CONFIG_DIR",
];

struct Grok {
    f: Fixture,
}

fn shown() -> String {
    let set = grok::env(Path::new("home"));
    let names = set
        .iter()
        .map(|(name, _)| name.as_str())
        .chain([grok::HOOK_CONFIG])
        .chain(NEVER_SET);
    let mut script = "- print_args\n".to_owned();
    for name in names {
        script.push_str(&format!("- print_env: {name}\n"));
    }
    script + "- print: script-done\n- wait_line: never\n"
}

fn with(mut base: Value, fields: Value) -> Value {
    base.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    base
}

fn event(name: &str, conversation: &str, fields: Value) -> Value {
    with(
        json!({
            "cwd": "/w/tidy",
            "hook_event_name": name,
            "session_id": conversation,
            "permission_mode": "bypassPermissions",
        }),
        fields,
    )
}

fn stop(conversation: &str, prompt: &str) -> Value {
    event(
        "Stop",
        conversation,
        json!({
            "backgroundTasks": [],
            "sessionCrons": [],
            "lastAssistantMessage": "All done.",
            "last_assistant_message": "All done.",
            "promptId": prompt,
            "reason": "end_turn",
        }),
    )
}

fn failure(conversation: &str, prompt: &str, class: &str) -> Value {
    event(
        "StopFailure",
        conversation,
        json!({"promptId": prompt, "error": class}),
    )
}

fn prompted(conversation: &str, prompt: &str) -> Value {
    event(
        "UserPromptSubmit",
        conversation,
        json!({"prompt": "go on then", "promptId": prompt}),
    )
}

fn account_refusal<T: std::fmt::Debug>(result: Result<T, SessionError>) -> (&'static str, String) {
    match result {
        Err(SessionError::Account { reason, said }) => (reason, said),
        other => panic!("{other:?}"),
    }
}

fn files_in(folder: PathBuf) -> usize {
    std::fs::read_dir(folder).map_or(0, Iterator::count)
}

impl Grok {
    async fn new(script: &str) -> Self {
        let f = Fixture::new(script).await;
        Self::holds(&f);
        Self { f }
    }

    fn holds(f: &Fixture) {
        let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
        f.sessions.login().hold(
            f.me,
            f.store.clone(),
            Some(f.data.path().join("default-login")),
        );
    }

    fn account(&self, name: &str, status: AccountStatus) -> AccountRecord {
        let folder = self.f.data.path().join("accounts").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("auth.json"), r#"{"signed":"in"}"#).unwrap();
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id: AccountId::random(),
            owner: self.f.me,
            provider: Provider::Grok,
            identity: IdentityKey::new("grok", name),
            email: format!("{name} label"),
            plan: Plan::default(),
            directory: folder.to_string_lossy().into_owned(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        };
        self.write(&record);
        record
    }

    fn write(&self, record: &AccountRecord) {
        self.f
            .store
            .lock()
            .unwrap()
            .write_own_factory(self.f.me, FactoryBody::Account(record.clone()))
            .unwrap();
    }

    fn bar(&self, record: &AccountRecord) {
        let mut store = self.f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Grok)
            .or_default()
            .removed
            .insert(record.identity.clone());
        store.apply_settings(settings).unwrap();
    }

    fn choice(account: &AccountRecord) -> StartChoice {
        StartChoice {
            provider: Provider::Grok,
            account: Some(account.identity.clone()),
            ..StartChoice::default()
        }
    }

    async fn try_start(
        &self,
        prompt: Option<&str>,
        choice: StartChoice,
    ) -> Result<SessionId, SessionError> {
        self.f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                self.f.worktree.path(),
                MODEL,
                prompt,
                &choice,
            )
            .await
    }

    async fn start(&self, account: &AccountRecord, prompt: Option<&str>) -> SessionId {
        self.try_start(prompt, Self::choice(account)).await.unwrap()
    }

    fn ended_on(&self, account: &AccountRecord) -> Session {
        Session {
            provider: Provider::Grok,
            account: bound(&account.identity, &account.directory),
            ..ended(&self.f)
        }
    }

    async fn printed(&self, id: SessionId) -> Shown {
        Shown::until(&self.f, id, |shown| shown.text.contains("script-done")).await
    }

    async fn send(&self, id: SessionId, payload: &Value) -> u16 {
        let body: &'static str = payload.to_string().leak();
        post(self.f.url(id), Some(self.f.token(id)), body).await
    }

    fn count(&self, id: SessionId, kind: StepKind) -> usize {
        self.f
            .sessions
            .trail(id)
            .unwrap_or_default()
            .iter()
            .filter(|mark| mark.kind == kind)
            .count()
    }

    fn said(&self, id: SessionId) -> Option<String> {
        self.f.sessions.briefs().get(&id)?.said.clone()
    }

    fn conversation(&self, id: SessionId) -> Option<String> {
        self.f.record(id)?.body.conversation
    }

    async fn at_work(&self, status: AccountStatus) -> (AccountRecord, SessionId, String) {
        let record = self.account("work", status);
        let choice = StartChoice {
            try_again: true,
            ..Self::choice(&record)
        };
        let id = self.try_start(Some("fix it"), choice).await.unwrap();
        self.f.until_state(id, SessionState::Working).await;
        let conversation = self.conversation(id).expect("a conversation");
        (record, id, conversation)
    }

    fn assert_nothing_left(&self) {
        assert_eq!(session_records(&self.f.store, self.f.me), 0);
        assert!(lock(&self.f.sessions.inner.live).is_empty());
        assert_eq!(files_in(self.f.data.path().join("sessions")), 0);
        assert!(self.f.sessions.briefs().is_empty());
    }
}

#[tokio::test]
async fn a_start_that_names_no_account_of_this_machine_is_refused() {
    let grok = Grok::new(WAITS).await;
    let kept = grok.account("kept", AccountStatus::Ready);
    let gone = grok.account("gone", AccountStatus::Ready);
    grok.write(&AccountRecord {
        removed: true,
        ..gone.clone()
    });
    let barred = grok.account("barred", AccountStatus::Ready);
    grok.bar(&barred);

    for (which, account) in [
        ("none named", None),
        ("not held", Some(IdentityKey::new("grok", "elsewhere"))),
        ("removed", Some(gone.identity)),
        ("removed for every machine", Some(barred.identity)),
    ] {
        let choice = StartChoice {
            account,
            ..Grok::choice(&kept)
        };
        let refused = account_refusal(grok.try_start(Some("fix it"), choice).await);
        assert_eq!(
            refused,
            ("no_account", "No Grok account on this machine.".to_owned()),
            "{which}"
        );
    }
    grok.assert_nothing_left();
}

#[tokio::test]
async fn a_refused_start_names_the_machine_by_its_listed_name() {
    let grok = Grok::new(WAITS).await;
    let out = grok.account("out", AccountStatus::SignedOut);
    {
        let mut store = grok.f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(Machine {
            id: grok.f.me,
            name: "studio".into(),
            address: String::new(),
            key: foundry_proto::hex::Hex::default(),
        });
        store.apply_settings(settings).unwrap();
    }

    let none = StartChoice {
        account: None,
        ..Grok::choice(&out)
    };
    assert_eq!(
        account_refusal(grok.try_start(None, none).await).1,
        "No Grok account on studio."
    );
    assert_eq!(
        account_refusal(grok.try_start(None, Grok::choice(&out)).await).1,
        "out label is signed out on studio."
    );
}

#[tokio::test]
async fn a_start_on_a_signed_out_account_is_refused_even_when_it_tries_again() {
    let grok = Grok::new(WAITS).await;
    let out = grok.account("out", AccountStatus::SignedOut);
    for try_again in [false, true] {
        let choice = StartChoice {
            try_again,
            ..Grok::choice(&out)
        };
        assert_eq!(
            account_refusal(grok.try_start(Some("fix it"), choice).await),
            (
                "account_signed_out",
                "out label is signed out on this machine.".to_owned()
            )
        );
    }
    grok.assert_nothing_left();
}

#[tokio::test]
async fn a_start_on_a_failed_account_is_refused_unless_it_tries_again() {
    let grok = Grok::new(WAITS).await;
    let failed = grok.account("failed", AccountStatus::Failed);

    let refused = account_refusal(grok.try_start(None, Grok::choice(&failed)).await);
    assert_eq!(refused.0, "account_turn_failed");
    grok.assert_nothing_left();

    let choice = StartChoice {
        try_again: true,
        ..Grok::choice(&failed)
    };
    let id = grok.try_start(None, choice).await.unwrap();
    let body = grok.f.record(id).unwrap().body;
    assert_eq!(body.account, bound(&failed.identity, &failed.directory));
}

#[tokio::test]
async fn a_start_runs_grok_on_its_account_with_its_own_curl_settings_and_no_gateway() {
    let grok = Grok::new(&shown()).await;
    grok.account("other", AccountStatus::Ready);
    let record = grok.account("work", AccountStatus::Ready);

    let choice = StartChoice {
        effort: Some("high".into()),
        ..Grok::choice(&record)
    };
    let id = grok.try_start(Some("fix it"), choice).await.unwrap();

    let body = grok.f.record(id).unwrap().body;
    assert_eq!(body.provider, Provider::Grok);
    assert_eq!(body.account, bound(&record.identity, &record.directory));
    let shown = grok.printed(id).await;
    let args = shown.args();
    let from = args.iter().position(|arg| arg == "--trust").unwrap();
    assert_eq!(
        args[from..],
        [
            "--trust",
            "--permission-mode",
            "bypassPermissions",
            "-m",
            MODEL,
            "--effort",
            "high",
            "fix it",
        ]
    );
    let mut set = grok::env(Path::new(&record.directory));
    let curl = grok.f.curl_file(id);
    set.push((
        grok::HOOK_CONFIG.to_owned(),
        curl.to_string_lossy().into_owned(),
    ));
    let lines: Vec<&str> = shown.text.lines().map(str::trim_end).collect();
    for (name, value) in &set {
        assert!(
            lines.contains(&&*format!("{name}={value}")),
            "{name}: {}",
            shown.text
        );
    }
    for name in NEVER_SET {
        assert!(
            lines.contains(&&*format!("{name} unset")),
            "{name}: {}",
            shown.text
        );
    }
    let command = super::key_accounts::command(&grok.f, id);
    assert!(command.starts_with("/usr/bin/env -u "), "{command}");
    for name in codex::REMOVED {
        assert!(command.contains(&format!(" -u {name} ")), "{command}");
    }
    for (name, _) in &set {
        assert!(!command.contains(&format!(" -u {name} ")), "{command}");
    }
    let given = std::fs::read_to_string(grok.f.given_file(id)).unwrap();
    assert!(!given.contains(&grok.f.key));
    let live = grok.f.sessions.inner.live(id).unwrap();
    assert!(!live.first_pending.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_blank_model_is_left_to_grok_at_a_start_and_a_resume() {
    for model in ["", " "] {
        let grok = Grok::new(&shown()).await;
        let record = grok.account("work", AccountStatus::Ready);
        let old = Session {
            model: model.into(),
            ..grok.ended_on(&record)
        };
        let old = put(&grok.f, grok.f.me, false, old);

        let started = grok
            .f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                grok.f.worktree.path(),
                model,
                Some("fix it"),
                &Grok::choice(&record),
            )
            .await
            .unwrap();
        resumed(&grok.f, old).await.unwrap();

        let resumed = replacement(&grok.f, old).unwrap().body.id;
        for (id, last) in [(started, "fix it"), (resumed, "conv-a")] {
            let args = grok.printed(id).await.args();
            assert_eq!(args.last().unwrap(), last, "{args:?}");
            assert!(!args.iter().any(|arg| arg == "-m"), "{args:?}");
        }
    }
}

#[tokio::test]
async fn a_start_brings_the_accounts_hooks_files_up_to_date() {
    let grok = Grok::new(WAITS).await;
    let record = grok.account("work", AccountStatus::Ready);
    let wanted = TempDir::new().unwrap();
    grok::write_hooks(wanted.path()).unwrap();
    let hooks = Path::new(&record.directory).join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("foundry.json"), "{}").unwrap();

    grok.start(&record, None).await;

    for file in ["foundry.json", "foundry.sh"] {
        let read = |folder: &Path| std::fs::read_to_string(folder.join(file)).unwrap();
        let home = |text: String, home: &Path| text.replace(&*home.to_string_lossy(), "HOME");
        assert_eq!(
            home(read(&hooks), Path::new(&record.directory)),
            home(read(&wanted.path().join("hooks")), wanted.path()),
            "{file}"
        );
    }
}

#[tokio::test]
async fn a_prompt_grok_would_misread_goes_through_a_file_of_the_session() {
    let grok = Grok::new("- wait_prompt\n- wait_line: never\n").await;
    let record = grok.account("work", AccountStatus::Ready);

    let id = grok.start(&record, Some("first line\nsecond line")).await;

    let shown = Shown::until(&grok.f, id, |shown| shown.prompts().len() == 1).await;
    let said = shown.prompts().remove(0);
    let file = said
        .strip_prefix("Read the file ")
        .and_then(|rest| rest.strip_suffix(" and follow it."))
        .unwrap_or_else(|| panic!("{said}"));
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "first line\nsecond line"
    );
}

#[tokio::test]
async fn the_lessons_of_the_hub_are_given_as_for_a_manual_claude_session() {
    let grok = Grok::new(&shown()).await;
    let record = grok.account("work", AccountStatus::Ready);
    let skill = grok.f.home.path().join(".claude/skills/triage");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();

    let id = grok.start(&record, None).await;

    let skills = crate::skills::folder(grok.f.data.path(), id);
    let wanted = crate::lessons::lessons_prompt(&skills.canonicalize().unwrap());
    let args = grok.printed(id).await.args();
    let at = args.iter().position(|arg| arg == "--rules").unwrap();
    assert_eq!(args[at + 1], wanted.lines().next().unwrap());
}

#[tokio::test]
async fn a_start_whose_hooks_files_cannot_be_written_leaves_nothing() {
    let grok = Grok::new(WAITS).await;
    let record = grok.account("work", AccountStatus::Ready);
    std::fs::write(Path::new(&record.directory).join("hooks"), "in the way").unwrap();

    let refused = grok
        .try_start(Some("first line\nsecond line"), Grok::choice(&record))
        .await;

    assert!(
        matches!(refused, Err(SessionError::Io { .. })),
        "{refused:?}"
    );
    grok.assert_nothing_left();
}

#[tokio::test]
async fn a_start_whose_terminal_cannot_open_leaves_nothing() {
    let grok = Arc::new(Grok::new(WAITS).await);
    let record = grok.account("work", AccountStatus::Ready);
    let sessions = grok.f.data.path().join("sessions");
    let gate = grok.f.sessions.inner.launch_gate.lock().await;
    let starting = grok.clone();
    let choice = Grok::choice(&record);
    let start = tokio::spawn(async move {
        starting
            .try_start(Some("first line\nsecond line"), choice)
            .await
    });
    until("the session's files or a refusal", || {
        start.is_finished() || files_in(sessions.clone()) >= 3
    })
    .await;
    assert!(!start.is_finished(), "{:?}", start.await);
    std::fs::remove_dir_all(grok.f.worktree.path()).unwrap();
    drop(gate);

    assert!(start.await.unwrap().is_err());

    grok.assert_nothing_left();
}

#[tokio::test]
async fn a_resume_runs_on_its_own_account_with_its_conversation() {
    for status in [AccountStatus::Ready, AccountStatus::Failed] {
        let grok = Grok::new(&shown()).await;
        grok.account("other", AccountStatus::Ready);
        let record = grok.account("work", status);
        let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));

        let outcome = resumed(&grok.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&grok.f, old).unwrap();
        assert_eq!(new.owner, grok.f.me);
        assert_eq!(new.body.provider, Provider::Grok);
        assert_eq!(new.body.account, bound(&record.identity, &record.directory));
        let shown = grok.printed(new.body.id).await;
        let args = shown.args();
        assert_eq!(args[args.len() - 2..], ["--resume", "conv-a"]);
        let home = format!("GROK_HOME={}", record.directory);
        assert!(shown.text.lines().any(|line| line.trim_end() == home));
    }
}

#[tokio::test]
async fn a_resume_is_refused_when_its_account_was_removed_or_is_signed_out() {
    type Change = fn(&Grok, &AccountRecord);
    let removed: Change = |grok, record| {
        grok.write(&AccountRecord {
            removed: true,
            ..record.clone()
        });
    };
    let barred: Change = |grok, record| grok.bar(record);
    let signed_out: Change = |grok, record| {
        grok.write(&AccountRecord {
            status: AccountStatus::SignedOut,
            ..record.clone()
        });
    };
    for (which, change, reason) in [
        ("removed", removed, "account_removed"),
        ("removed for every machine", barred, "account_removed"),
        ("signed out", signed_out, "account_signed_out"),
    ] {
        let grok = Grok::new(WAITS).await;
        grok.account("other", AccountStatus::Ready);
        let record = grok.account("work", AccountStatus::Ready);
        let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
        change(&grok, &record);
        let before = grok.f.record(old).unwrap();

        let (refused, said) = account_refusal(resumed(&grok.f, old).await);

        assert_eq!(refused, reason, "{which}");
        assert!(said.contains("work label"), "{which}: {said}");
        assert_eq!(grok.f.record(old).unwrap(), before, "{which}");
        assert!(!before.deleted);
        assert_eq!(session_records(&grok.f.store, grok.f.me), 1, "{which}");
        assert!(lock(&grok.f.sessions.inner.live).is_empty());
    }
}

#[tokio::test]
async fn a_resume_never_moves_to_another_account_or_another_folder() {
    for (which, identity, folder) in [
        ("another account in its folder", Some("before"), None),
        ("its account in another folder", None, Some("before")),
    ] {
        let grok = Grok::new(WAITS).await;
        let record = grok.account("work", AccountStatus::Ready);
        let body = Session {
            account: Some(SessionAccount {
                identity: identity.map_or(record.identity.clone(), |name| {
                    IdentityKey::new("grok", name)
                }),
                directory: folder.map_or(record.directory.clone(), |name| {
                    format!("{}-{name}", record.directory)
                }),
                past_gateway: false,
            }),
            ..grok.ended_on(&record)
        };
        let old = put(&grok.f, grok.f.me, false, body);

        assert_eq!(
            account_refusal(resumed(&grok.f, old).await).0,
            "account_removed",
            "{which}"
        );
    }
}

mod hooks {
    use super::*;

    fn dropped(conversation: &str) -> Vec<(&'static str, Value)> {
        let old = "conv-replaced";
        let child = json!({"subagentType": "explore", "promptId": "p2"});
        vec![
            (
                "another notification",
                event(
                    "Notification",
                    conversation,
                    json!({"notification_type": "elicitation_dialog", "message": "Pick one"}),
                ),
            ),
            (
                "a stop at shutdown",
                with(stop(conversation, "p2"), json!({"reason": "shutdown"})),
            ),
            (
                "a session end",
                event("SessionEnd", conversation, json!({"reason": "shutdown"})),
            ),
            (
                "an event with no meaning here",
                event("PreCompact", conversation, json!({})),
            ),
            ("no event name", json!({"session_id": "conv-other"})),
            (
                "a subagent's start",
                event("SubagentStart", conversation, child.clone()),
            ),
            (
                "a subagent's end",
                event("SubagentStop", conversation, child.clone()),
            ),
            (
                "a subagent's session",
                event("SessionStart", "conv-child", child.clone()),
            ),
            (
                "a subagent's prompt",
                event(
                    "UserPromptSubmit",
                    "conv-child",
                    with(child.clone(), json!({"prompt": "look around"})),
                ),
            ),
            (
                "a subagent's stop",
                with(stop("conv-child", "p2"), child.clone()),
            ),
            (
                "a subagent's failure",
                with(failure("conv-child", "p2", "authentication_failed"), child),
            ),
            ("a late stop", stop(conversation, "p1")),
            (
                "a late failure",
                failure(conversation, "p1", "authentication_failed"),
            ),
            (
                "a late cancel",
                event("StopCancelled", conversation, json!({"promptId": "p1"})),
            ),
            ("a stop of a replaced conversation", stop(old, "p0")),
            (
                "a failure of a replaced conversation",
                failure(old, "p0", "authentication_failed"),
            ),
        ]
    }

    #[tokio::test]
    async fn a_dropped_event_changes_nothing() {
        for status in [AccountStatus::Ready, AccountStatus::Failed] {
            let grok = Grok::new(PROMPTED).await;
            let (record, id, conversation) = grok.at_work(status).await;
            for prompt in ["p1", "p2"] {
                let sent = grok.send(id, &prompted(&conversation, prompt)).await;
                assert_eq!(sent, 204);
            }
            let all = || {
                (
                    grok.f.record(id).unwrap(),
                    grok.f.sessions.briefs().get(&id).cloned(),
                    grok.f.sessions.trail(id),
                    held(&grok.f, &record),
                    grok.f.state(id),
                )
            };
            let before = all();
            assert_eq!(before.3.status, status);

            for (which, payload) in dropped(&conversation) {
                assert_eq!(grok.send(id, &payload).await, 204, "{which}");
                assert_eq!(all(), before, "{which}");
            }

            assert_eq!(grok.send(id, &stop(&conversation, "p2")).await, 204);
            grok.f.until_state(id, SessionState::Idle).await;
            assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
        }
    }

    #[tokio::test]
    async fn a_body_that_is_not_json_is_refused_and_changes_nothing() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, _) = grok.at_work(AccountStatus::Ready).await;
        let before = grok.f.record(id).unwrap();

        let sent = post(grok.f.url(id), Some(grok.f.token(id)), "{not json").await;

        assert_eq!(sent, 400);
        assert_eq!(grok.f.record(id).unwrap(), before);
    }

    #[tokio::test]
    async fn a_tool_call_reads_as_a_command_and_gets_no_decision() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let call = event(
            "PreToolUse",
            &conversation,
            json!({
                "tool_name": "run_terminal_command",
                "tool_input": {"command": "cargo test", "description": "Runs them"},
            }),
        );

        assert_eq!(grok.send(id, &call).await, 204);

        let brief = grok.f.sessions.briefs().get(&id).cloned().unwrap();
        assert_eq!(brief.now.unwrap().text, "$ cargo test");
    }

    #[tokio::test]
    async fn a_failed_turn_that_lists_a_running_subagent_reads_failed() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let failed = with(
            failure(&conversation, "p2", "server_error"),
            json!({"backgroundTasks": [{"type": "subagent", "status": "running"}]}),
        );
        for payload in [prompted(&conversation, "p2"), failed] {
            assert_eq!(grok.send(id, &payload).await, 204);
        }
        assert_eq!(grok.f.state(id), Some(SessionState::Idle));
        let trail = grok.f.sessions.trail(id).unwrap();
        let end = serde_json::to_value(trail.last().unwrap()).unwrap();
        assert_eq!(end["kind"], "done");
        assert_eq!(end["outcome"], "failed");
    }

    #[tokio::test]
    async fn a_failure_while_a_subagent_waits_marks_its_step_and_leaves_a_stuck_session_stuck() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let call = json!({
            "tool_name": "run_terminal_command",
            "tool_use_id": "one",
            "tool_input": {"command": "cargo test"},
        });
        let question = json!({
            "session_id": "conv-child",
            "subagentType": "explore",
            "tool_name": "ask_user_question",
        });
        for payload in [
            prompted(&conversation, "p2"),
            event("PreToolUse", &conversation, call.clone()),
            with(event("PreToolUse", &conversation, json!({})), question),
        ] {
            assert_eq!(grok.send(id, &payload).await, 204);
        }
        grok.f.until_state(id, SessionState::WaitingForYou).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let inner = &grok.f.sessions.inner;
        let live = inner.live(id).unwrap();
        let works = Event::Journal {
            state: SessionState::Working,
            new_lines: true,
        };
        for silence in [works, Event::Stalled] {
            inner.event(&live, silence).await.unwrap();
        }
        let before = grok.f.record(id).unwrap();
        assert_eq!(before.body.state, SessionState::Stuck);

        let failure = with(call, json!({"error": "Exit code 1"}));
        let failure = event("PostToolUseFailure", &conversation, failure);
        assert_eq!(grok.send(id, &failure).await, 204);

        let trail = grok.f.sessions.trail(id).unwrap();
        let step = trail.iter().find(|step| step.text == "$ cargo test");
        assert_eq!(step.unwrap().code, Some(1));
        assert_eq!(grok.f.record(id).unwrap(), before);
    }

    #[tokio::test]
    async fn a_failed_command_marks_its_step_and_a_late_one_leaves_the_session_idle() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let call = |name: &str, call: &str, more: Value| {
            let tool = json!({
                "tool_name": "run_terminal_command",
                "tool_use_id": call,
                "tool_input": {"command": format!("run {call}")},
            });
            event(name, &conversation, with(tool, more))
        };
        let failed = |id: &str| {
            let error = json!({"error": format!("Exit code 3\n{id} broke")});
            call("PostToolUseFailure", id, error)
        };
        let step = |name: &str| {
            let trail = grok.f.sessions.trail(id).unwrap();
            let text = format!("$ run {name}");
            let step = trail.into_iter().find(|step| step.text == text).unwrap();
            serde_json::to_value(step).unwrap()
        };
        let approval = event(
            "Notification",
            &conversation,
            json!({"notification_type": "permission_prompt", "message": "Allow it?"}),
        );
        for payload in [
            prompted(&conversation, "p2"),
            call("PreToolUse", "early", json!({})),
            call("PreToolUse", "late", json!({})),
            approval,
        ] {
            assert_eq!(grok.send(id, &payload).await, 204);
        }
        grok.f.until_state(id, SessionState::WaitingForYou).await;

        assert_eq!(grok.send(id, &failed("early")).await, 204);
        assert_eq!(step("early")["outcome"], "failed");
        assert_eq!(step("early")["code"], 3);
        assert_eq!(step("early")["error"], "Exit code 3\nearly broke");
        assert_eq!(step("late").get("outcome"), None);
        assert_eq!(grok.f.state(id), Some(SessionState::Working));

        assert_eq!(grok.send(id, &stop(&conversation, "p2")).await, 204);
        grok.f.until_state(id, SessionState::Idle).await;
        let before = grok.f.record(id).unwrap();
        assert_eq!(grok.send(id, &failed("late")).await, 204);
        assert_eq!(step("late")["outcome"], "failed");
        assert_eq!(grok.f.record(id).unwrap(), before);
    }

    #[tokio::test]
    async fn a_later_event_gives_the_transcript_the_first_one_lacked() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let body = grok.f.record(id).unwrap().body;
        assert!(body.transcript.is_some(), "{body:?}");
        assert_ne!(conversation, "conv-next");

        let path = "/home/x/sessions/conv-next/updates.jsonl";
        let start = event("SessionStart", "conv-next", json!({"source": "new"}));
        let first = prompted("conv-next", "p8");
        let named = with(
            prompted("conv-next", "p9"),
            json!({"transcript_path": path}),
        );
        let bare = prompted("conv-next", "p10");
        assert_eq!(grok.send(id, &start).await, 204);
        for (payload, transcript) in [(first, None), (named, Some(path)), (bare, Some(path))] {
            assert_eq!(grok.send(id, &payload).await, 204);
            let body = grok.f.record(id).unwrap().body;
            assert_eq!(body.conversation.as_deref(), Some("conv-next"));
            assert_eq!(body.transcript.as_deref(), transcript, "{payload}");
        }
    }

    #[tokio::test]
    async fn only_a_refused_sign_in_marks_the_account_failed() {
        let grok = Grok::new(PROMPTED).await;
        let (record, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let before = held(&grok.f, &record);
        for class in ["billing_error", "rate_limit", "server_error", "model_error"] {
            grok.send(id, &prompted(&conversation, class)).await;
            let failed = failure(&conversation, class, class);
            assert_eq!(grok.send(id, &failed).await, 204);
            grok.f.until_state(id, SessionState::Idle).await;
            assert_eq!(held(&grok.f, &record), before, "{class}");
        }

        grok.send(id, &prompted(&conversation, "p1")).await;
        let failed = failure(&conversation, "p1", "authentication_failed");
        assert_eq!(grok.send(id, &failed).await, 204);

        let after = held(&grok.f, &record);
        assert_eq!(after.status, AccountStatus::Failed);
        assert_eq!(after.at_limit, None);
    }

    #[tokio::test]
    async fn only_a_completed_turn_makes_a_failed_account_ready() {
        let grok = Grok::new(PROMPTED).await;
        let (record, id, conversation) = grok.at_work(AccountStatus::Failed).await;
        let before = held(&grok.f, &record);
        let others = [
            event("StopCancelled", &conversation, json!({"promptId": "p1"})),
            event(
                "Notification",
                &conversation,
                json!({"notification_type": "idle_prompt"}),
            ),
            failure(&conversation, "p1", "billing_error"),
            failure(&conversation, "p1", "rate_limit"),
        ];
        for payload in others {
            grok.send(id, &prompted(&conversation, "p1")).await;
            assert_eq!(grok.send(id, &payload).await, 204);
            grok.f.until_state(id, SessionState::Idle).await;
            assert_eq!(held(&grok.f, &record), before, "{payload}");
        }

        grok.send(id, &prompted(&conversation, "p2")).await;
        assert_eq!(grok.send(id, &stop(&conversation, "p2")).await, 204);

        assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
    }
}

mod with_the_stand_in {
    use super::*;

    #[tokio::test]
    async fn an_approval_waits_and_the_turn_ends_with_its_last_message() {
        let grok = Grok::new(
            "- wait_prompt
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
",
        )
        .await;
        let record = grok.account("work", AccountStatus::Ready);
        let id = grok.start(&record, Some("fix it")).await;
        grok.f.until_state(id, SessionState::WaitingForYou).await;
        assert_eq!(grok.said(id), None);

        type_keys(&grok.f, id, b"y\n").await;

        grok.f.until_state(id, SessionState::Idle).await;
        until("the last message", || {
            grok.said(id).as_deref() == Some("All done.")
        })
        .await;
        assert_eq!(grok.count(id, StepKind::Prompt), 1);
        assert_eq!(grok.count(id, StepKind::Done), 1);
        let brief = grok.f.sessions.briefs().get(&id).cloned().unwrap();
        assert_eq!(brief.title.as_deref(), Some("fix it"));
        let body = grok.f.record(id).unwrap().body;
        assert!(body.conversation.is_some());
        let transcript = body.transcript.expect("a transcript");
        assert!(transcript.starts_with(&record.directory), "{transcript}");
    }

    #[tokio::test]
    async fn a_question_waits_for_its_answer() {
        let grok = Grok::new(
            "- wait_prompt
- question: {question: Which one?, options: [this, that]}
- wait_line: never
",
        )
        .await;
        let record = grok.account("work", AccountStatus::Ready);
        let id = grok.start(&record, Some("fix it")).await;
        grok.f.until_state(id, SessionState::WaitingForYou).await;

        type_keys(&grok.f, id, b"1\n").await;

        grok.f.until_state(id, SessionState::Working).await;
    }

    #[tokio::test]
    async fn a_cancelled_turn_goes_idle_and_the_session_can_be_resumed() {
        let grok = Grok::new(
            "- wait_prompt
- cancel
- idle_prompt
- print: cancelled-here
- wait_prompt
- stop: {last_assistant_message: Second try.}
- exit: 0
",
        )
        .await;
        let record = grok.account("work", AccountStatus::Failed);
        let choice = StartChoice {
            try_again: true,
            ..Grok::choice(&record)
        };
        let id = grok.try_start(Some("fix it"), choice).await.unwrap();
        Shown::until(&grok.f, id, |shown| shown.text.contains("cancelled-here")).await;
        assert_eq!(grok.f.state(id), Some(SessionState::Idle));
        assert_eq!(held(&grok.f, &record), record);
        assert_eq!(grok.said(id), None);

        type_keys(&grok.f, id, b"go on\n").await;
        grok.f.until_state(id, SessionState::Finished).await;

        assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
        let conversation = grok.conversation(id).unwrap();
        let outcome = resumed(&grok.f, id).await;
        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&grok.f, id).unwrap().body;
        assert_eq!(new.account, bound(&record.identity, &record.directory));
        until("the resumed session to report", || {
            grok.f.state(new.id) == Some(SessionState::Idle)
        })
        .await;
        assert_eq!(grok.conversation(new.id), Some(conversation));
    }

    #[tokio::test]
    async fn a_refused_sign_in_stops_the_next_start_until_try_again_completes_a_turn() {
        const LIMITED: &str = "- wait_prompt
- fail: {error: rate_limit, message: Slow down.}
- wait_prompt
- fail: {error: authentication_failed, message: Sign in again.}
- wait_line: never
";
        const COMPLETES: &str = "- wait_prompt
- stop: {last_assistant_message: All done.}
- wait_line: never
";
        let grok = Grok::new(LIMITED).await;
        let record = grok.account("work", AccountStatus::Ready);
        let id = grok.start(&record, Some("fix it")).await;
        until("the limited turn to end", || {
            grok.count(id, StepKind::Prompt) == 1 && grok.f.state(id) == Some(SessionState::Idle)
        })
        .await;
        assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);

        type_keys(&grok.f, id, b"go on\n").await;
        until("the refused turn to fail the account", || {
            held(&grok.f, &record).status == AccountStatus::Failed
        })
        .await;
        grok.f.until_state(id, SessionState::Idle).await;

        std::fs::write(grok.f.data.path().join("script.yaml"), COMPLETES).unwrap();
        let again = Grok::choice(&record);
        let refused = grok.try_start(Some("fix it"), again.clone()).await;
        let (reason, said) = account_refusal(refused);
        assert_eq!(reason, "account_turn_failed");
        assert!(said.contains("Try again"), "{said}");
        assert_eq!(session_records(&grok.f.store, grok.f.me), 1);

        let choice = StartChoice {
            try_again: true,
            ..again.clone()
        };
        let next = grok.try_start(Some("fix it"), choice).await.unwrap();
        until("the completed turn to make the account ready", || {
            held(&grok.f, &record).status == AccountStatus::Ready
        })
        .await;
        until("the completed turn to be said", || {
            grok.said(next).as_deref() == Some("All done.")
        })
        .await;
        grok.try_start(Some("fix it"), again).await.unwrap();
    }

    #[tokio::test]
    async fn two_sessions_on_one_account_each_have_their_own_state() {
        let grok = Grok::new(
            "- wait_prompt
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
",
        )
        .await;
        let record = grok.account("work", AccountStatus::Ready);
        let one = grok.start(&record, Some("fix one")).await;
        let two = grok.start(&record, Some("fix two")).await;
        for id in [one, two] {
            grok.f.until_state(id, SessionState::WaitingForYou).await;
        }

        type_keys(&grok.f, one, b"y\n").await;
        grok.f.until_state(one, SessionState::Idle).await;

        assert_eq!(grok.f.state(two), Some(SessionState::WaitingForYou));
        assert_eq!(grok.said(two), None);
        assert_ne!(grok.conversation(one), grok.conversation(two));

        type_keys(&grok.f, two, b"y\n").await;
        grok.f.until_state(two, SessionState::Idle).await;
        assert_eq!(grok.f.record(one).unwrap().body.account, {
            grok.f.record(two).unwrap().body.account
        });
    }
}

#[tokio::test]
async fn a_session_taken_up_after_a_restart_is_not_on_the_gateway_and_still_reports() {
    let mut grok = Grok::new(PROMPTED).await;
    let (record, id, conversation) = grok.at_work(AccountStatus::Ready).await;
    let f = &mut grok.f;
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
    Grok::holds(f);
    std::fs::remove_file(f.given_file(id)).unwrap();

    served(f).await;
    f.sessions.adopt().await;

    let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
    assert!(!given.contains(&f.key));
    let live = f.sessions.inner.live(id).expect("taken up");
    assert!(!live.first_pending.load(Ordering::SeqCst));
    let before = grok.f.record(id).unwrap();
    let end = event("SessionEnd", &conversation, json!({"reason": "shutdown"}));
    assert_eq!(grok.send(id, &end).await, 204);
    assert_eq!(grok.f.record(id).unwrap(), before);
    let failed = failure(&conversation, "p1", "authentication_failed");
    assert_eq!(grok.send(id, &failed).await, 204);
    assert_eq!(grok.f.state(id), Some(SessionState::Idle));
    assert_eq!(held(&grok.f, &record).status, AccountStatus::Failed);
}

mod grok_seat {
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::CouncilLens;

    use super::*;
    use crate::factory::council::SEAT_LINE;
    use crate::factory::messages::Message;
    use crate::sessions::factory::{CouncilStart, MARK};

    const BRIEF: &str = "the brief";
    const TOKENS: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];

    struct Seats {
        grok: Grok,
        workspace: WorkspaceId,
        project: ProjectId,
    }

    fn script(then: &str) -> String {
        let mut script = "- print_cwd\n- print_args\n".to_owned();
        for name in ["GROK_HOME", grok::HOOK_CONFIG, grok::SEAT]
            .iter()
            .chain(&TOKENS)
            .chain(&NEVER_SET)
        {
            script.push_str(&format!("- print_env: {name}\n"));
        }
        script + "- print: script-done\n" + then
    }

    impl Seats {
        async fn new(script: &str) -> Self {
            let seats = Self {
                grok: Grok::new(script).await,
                workspace: WorkspaceId::random(),
                project: ProjectId::random(),
            };
            let owner = seats.grok.f.me;
            let write = |version| {
                AnyRecord::Workspace(Record {
                    owner,
                    version,
                    deleted: false,
                    body: Workspace {
                        id: seats.workspace,
                        project: seats.project,
                        name: "w".into(),
                        branch: "feature".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
            };
            seats.grok.f.store.lock().unwrap().write_own(write).unwrap();
            seats
        }

        async fn try_start(&self) -> Result<SessionId, SessionError> {
            let lens = Some(CouncilLens::Correctness);
            self.try_start_as(lens, "correctness").await
        }

        async fn try_start_as(
            &self,
            lens: Option<CouncilLens>,
            label: &str,
        ) -> Result<SessionId, SessionError> {
            let start = CouncilStart {
                provider: Provider::Grok,
                project: self.project,
                lens,
                label: label.into(),
                model: MODEL.into(),
                effort: "high".into(),
                account: None,
                added: None,
            };
            let brief = Message::new(SEAT_LINE.to_owned(), BRIEF.to_owned());
            let f = &self.grok.f;
            f.sessions
                .start_council_session(self.workspace, f.worktree.path(), start, brief)
                .await
        }

        fn folder(&self, id: SessionId) -> PathBuf {
            let sessions = self.grok.f.data.path().canonicalize().unwrap();
            sessions.join("sessions").join(id.to_string())
        }

        fn messages(&self, id: SessionId) -> PathBuf {
            self.folder(id).join("messages")
        }

        fn once(&self, record: &AccountRecord) -> SessionId {
            self.begun_in(record, None)
        }

        fn begun_in(&self, record: &AccountRecord, first: Option<SessionId>) -> SessionId {
            let body = Session {
                workspace: self.workspace,
                model: MODEL.into(),
                ..self.grok.ended_on(record)
            };
            let old = put(&self.grok.f, self.grok.f.me, false, body);
            let kept = grok::Seat {
                effort: "high".into(),
                first: first.unwrap_or(old),
            };
            kept.keep(Path::new(&record.directory), old).unwrap();
            old
        }

        fn refusals(&self, id: SessionId) -> PathBuf {
            self.messages(id)
                .with_file_name("notes")
                .join("council-refused")
        }

        fn profile(&self, id: SessionId, home: &Path, first: Option<SessionId>) -> toml::Value {
            let text = |path: &Path| toml::Value::from(path.to_string_lossy().into_owned());
            let worktree = self.grok.f.worktree.path().canonicalize().unwrap();
            let mut read = vec![text(&worktree), text(&self.folder(id))];
            read.extend(first.map(|first| text(&self.messages(first))));
            let home = home.canonicalize().unwrap();
            let write = vec![
                text(&home.join("vendor")),
                text(&self.messages(id).with_file_name("notes")),
            ];
            toml::toml! {
                [profiles.foundry-seat]
                extends = "strict"
                restrict_network = false
                workspace_write = false
                read_only = (toml::Value::Array(read))
                read_write = (toml::Value::Array(write))
            }
            .into()
        }

        fn kept(home: &Path, id: SessionId) -> PathBuf {
            home.join("vendor/foundry-seats").join(id.to_string())
        }

        fn one_to_go_and_one_to_stay(&self, goes: Session, stays: Session) -> [SessionId; 2] {
            let ids = [goes.id, stays.id];
            for body in [goes, stays] {
                let home = PathBuf::from(&body.account.as_ref().unwrap().directory);
                let id = put(&self.grok.f, self.grok.f.me, false, body);
                let effort = "high".to_owned();
                grok::Seat { effort, first: id }.keep(&home, id).unwrap();
                std::fs::create_dir_all(Self::kept(&home, id)).unwrap();
            }
            ids
        }

        fn written(&self, id: SessionId) -> toml::Value {
            let path = self.messages(id).join(".grok/sandbox.toml");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let text = std::fs::read_to_string(path).unwrap();
            toml::Value::Table(text.parse().unwrap())
        }

        async fn assert_a_seat(&self, id: SessionId, home: &Path, rest: &[&str]) -> Shown {
            let shown = self.grok.printed(id).await;
            let args = shown.args();
            let from = args.iter().position(|arg| arg == "--trust").unwrap();
            let wanted = [
                "--trust",
                "--permission-mode",
                "bypassPermissions",
                "--tools",
                "read_file,grep,list_dir",
                "--disable-web-search",
                "--no-memory",
                "--no-subagents",
                "--no-plan",
                "--sandbox",
                "foundry-seat",
                "-m",
                MODEL,
                "--effort",
                "high",
            ];
            assert_eq!(args[from..][..wanted.len()], wanted);
            let last = &args[from + wanted.len()..];
            assert_eq!(last.len(), rest.len(), "{args:?}");
            for (arg, holds) in last.iter().zip(rest) {
                assert!(arg.contains(holds), "{args:?}");
            }
            let printed = |name: &str| {
                let lines = shown.text.lines().map(str::trim_end);
                let mut found = lines.filter_map(|line| line.strip_prefix(name));
                found
                    .next()
                    .unwrap_or_else(|| panic!("{name} {}", shown.text))
                    .to_owned()
            };
            let folder = self.folder(id);
            let text = |path: &Path| path.to_string_lossy().into_owned();
            assert_eq!(printed("CWD="), text(&self.messages(id)));
            assert_eq!(printed("GROK_HOME="), text(&home.canonicalize().unwrap()));
            assert_eq!(
                printed("FOUNDRY_HOOK_CONFIG="),
                text(&folder.join("hook.curl"))
            );
            let refusals = self.refusals(id);
            assert_eq!(printed("FOUNDRY_SEAT="), text(&refusals));
            assert_eq!(std::fs::read(&refusals).unwrap(), b"");
            for name in TOKENS.iter().chain(&NEVER_SET) {
                assert_eq!(printed(name), " unset", "{name}");
            }
            assert!(home.join("hooks/foundry-seat.json").is_file());
            assert!(home.join("hooks/foundry-seat.sh").is_file());
            assert!(home.join("hooks/foundry.json").is_file());
            assert!(home.join("vendor").is_dir());
            assert!(!crate::skills::folder(self.grok.f.data.path(), id).exists());
            let sessions = &self.grok.f.sessions;
            assert!(sessions.is_gate_session(id));
            assert_eq!(sessions.is_factory(id), Some(self.project));
            assert!(lock(&sessions.inner.factory).seats.contains_key(&id));
            shown
        }
    }

    #[tokio::test]
    async fn a_seat_starts_in_its_messages_folder_with_its_command_and_no_github_token() {
        let seats = Seats::new(&script(WAITS)).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);

        let id = seats.try_start().await.unwrap();

        let folder = seats.messages(id);
        let folder = folder.to_string_lossy();
        seats.assert_a_seat(id, home, &[&folder]).await;
        assert_eq!(seats.written(id), seats.profile(id, home, None));
        let body = seats.grok.f.record(id).unwrap().body;
        assert_eq!(body.provider, Provider::Grok);
        assert_eq!(body.account, bound(&record.identity, &record.directory));
        let bodies: Vec<String> = std::fs::read_dir(&*folder)
            .unwrap()
            .filter_map(|entry| std::fs::read_to_string(entry.unwrap().path()).ok())
            .collect();
        assert!(bodies.iter().any(|body| body == BRIEF), "{bodies:?}");
        let command = super::super::key_accounts::command(&seats.grok.f, id);
        for name in TOKENS {
            assert!(command.contains(&format!(" -u {name} ")), "{command}");
        }
        assert!(!command.contains(&seats.grok.f.token(id)), "{command}");
    }

    #[tokio::test]
    async fn a_seat_takes_the_lowest_ready_account_of_this_machine() {
        let seats = Seats::new(WAITS).await;
        seats.grok.account("a-failed", AccountStatus::Failed);
        seats.grok.account("c", AccountStatus::Ready);
        let lowest = seats.grok.account("b", AccountStatus::Ready);

        let id = seats.try_start().await.unwrap();

        let body = seats.grok.f.record(id).unwrap().body;
        assert_eq!(body.account, bound(&lowest.identity, &lowest.directory));
    }

    #[tokio::test]
    async fn a_seat_passes_over_a_ready_account_whose_sign_in_file_is_gone() {
        let seats = Seats::new(WAITS).await;
        let gone = seats.grok.account("a", AccountStatus::Ready);
        std::fs::remove_file(Path::new(&gone.directory).join("auth.json")).unwrap();

        let refused = seats.grok.f.sessions.grok_seat_ready(None).await;

        assert_eq!(account_refusal(refused).0, "account_signed_out");
        let signed_in = seats.grok.account("b", AccountStatus::Ready);
        seats.grok.f.sessions.grok_seat_ready(None).await.unwrap();
        let id = seats.try_start().await.unwrap();
        let body = seats.grok.f.record(id).unwrap().body;
        assert_eq!(
            body.account,
            bound(&signed_in.identity, &signed_in.directory)
        );
    }

    #[tokio::test]
    async fn a_seat_with_no_ready_account_is_refused_and_leaves_nothing() {
        let seats = Seats::new(WAITS).await;
        let refused = account_refusal(seats.try_start().await);
        assert_eq!(refused.0, "no_account");
        assert_eq!(
            seats
                .grok
                .f
                .sessions
                .grok_seat_ready(None)
                .await
                .unwrap_err()
                .to_string(),
            refused.1
        );

        seats.grok.account("out", AccountStatus::SignedOut);
        let refused = account_refusal(seats.try_start().await);
        assert_eq!(refused.0, "account_signed_out");
        assert!(seats.grok.f.sessions.grok_seat_ready(None).await.is_err());
        assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());

        seats.grok.account("work", AccountStatus::Ready);
        seats.grok.f.sessions.grok_seat_ready(None).await.unwrap();
    }

    #[tokio::test]
    async fn a_seat_is_refused_when_the_accounts_own_profile_would_outrank_its_own() {
        for own in ["[profiles.foundry-seat]\nextends = \"off\"\n", "not toml ["] {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);
            std::fs::write(home.join("sandbox.toml"), own).unwrap();

            let refused = seats.try_start().await.unwrap_err().to_string();

            assert!(refused.contains("sandbox.toml"), "{refused}");
            assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());
            assert_eq!(files_in(home.join("foundry-seats")), 0);
            assert!(!home.join("vendor/foundry-seats").exists());
        }
    }

    #[tokio::test]
    async fn a_seat_whose_record_cannot_be_kept_leaves_nothing_in_its_accounts_folder() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);
        std::fs::write(home.join("foundry-seats"), "").unwrap();

        let refused = seats.try_start().await;

        assert!(
            matches!(refused, Err(SessionError::Io { .. })),
            "{refused:?}"
        );
        assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());
        assert_eq!(files_in(home.join("vendor/foundry-seats")), 0);
    }

    #[tokio::test]
    async fn a_seat_ended_while_it_starts_leaves_nothing_in_its_accounts_folder() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);
        let launch = factory::FactoryLaunch {
            checks: None,
            builder: String::new(),
            provider: Provider::Grok,
            id: SessionId::random(),
            mark: factory::Mark {
                owner: factory::MarkOwner::Project(seats.project),
                kind: None,
            },
            effort: "high".into(),
            env: Vec::new(),
            generation: 1,
            first_body: None,
            comment: None,
            args: factory::FactoryArgs::Council,
            hub: None,
            run: None,
            suite_elsewhere: false,
            account: None,
            review: None,
        };
        let f = &seats.grok.f;

        let ended = f
            .sessions
            .inner
            .clone()
            .start_kind(
                seats.workspace,
                f.worktree.path(),
                MODEL,
                None,
                Kind::Gate(&launch),
            )
            .await;

        assert!(matches!(ended, Err(SessionError::Ended)), "{ended:?}");
        assert!(home.join("foundry-seats").is_dir());
        assert_eq!(files_in(home.join("foundry-seats")), 0);
        assert_eq!(files_in(home.join("vendor/foundry-seats")), 0);
    }

    #[tokio::test]
    async fn a_seat_that_ended_is_resumed_as_a_seat_with_the_same_profile_name() {
        let seats = Seats::new(&script("- wait_prompt\n- wait_line: \"\"\n- exit: 0\n")).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);
        let old = seats.try_start().await.unwrap();
        let f = &seats.grok.f;
        f.until_state(old, SessionState::Working).await;
        let conversation = seats.grok.conversation(old).expect("a conversation");
        f.enter(old).await;
        f.until_state(old, SessionState::Finished).await;
        until("the seat's files to go", || f.files_gone(old)).await;

        let outcome = resumed(f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(f, old).unwrap().body.id;
        seats
            .assert_a_seat(new, home, &["--resume", &conversation])
            .await;
        assert_eq!(seats.written(new), seats.profile(new, home, Some(old)));
    }

    #[tokio::test]
    async fn a_seat_resumed_twice_still_reads_the_folder_its_conversation_began_in() {
        let seats = Seats::new(&script(WAITS)).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);
        let began = SessionId::random();
        let old = seats.begun_in(&record, Some(began));
        assert!(!seats.messages(began).exists());

        let outcome = resumed(&seats.grok.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&seats.grok.f, old).unwrap().body.id;
        seats
            .assert_a_seat(new, home, &["--resume", "conv-a"])
            .await;
        assert!(seats.messages(began).is_dir());
        assert_eq!(seats.written(new), seats.profile(new, home, Some(began)));
        assert_eq!(grok::Seat::kept(home, new).unwrap().first, began);
    }

    #[tokio::test]
    async fn a_seat_whose_record_is_gone_is_never_resumed_as_a_persons_session() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let old = seats.once(&record);
        let home = Path::new(&record.directory);
        std::fs::remove_dir_all(home.join("foundry-seats")).unwrap();
        assert!(!grok::is_a_seats(home, old));
        std::fs::create_dir_all(seats.folder(old)).unwrap();
        let mark = seats.folder(old).join(MARK);
        std::fs::write(mark, seats.project.to_string()).unwrap();

        let refused = resumed(&seats.grok.f, old).await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            said,
            "this council seat's Grok record is gone, so it cannot be resumed."
        );
        assert!(replacement(&seats.grok.f, old).is_none());
    }

    #[tokio::test]
    async fn a_seats_record_goes_when_its_settled_session_expires() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let expired = Session {
            since: Some(1),
            ..seats.grok.ended_on(&record)
        };
        let [gone, stays] = seats.one_to_go_and_one_to_stay(expired, seats.grok.ended_on(&record));
        let home = Path::new(&record.directory);
        assert!(grok::is_a_seats(home, gone));

        seats.grok.f.sessions.expire_settled().await;

        assert!(!grok::is_a_seats(home, gone));
        assert!(grok::is_a_seats(home, stays));
    }

    #[tokio::test]
    async fn a_seats_record_goes_when_its_settled_session_is_forgotten() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let [forgotten, stays] = [(), ()].map(|()| seats.grok.ended_on(&record));
        let [gone, stays] = seats.one_to_go_and_one_to_stay(forgotten, stays);
        let home = Path::new(&record.directory);

        seats.grok.f.sessions.forget_settled(gone).await.unwrap();

        assert!(!grok::is_a_seats(home, gone));
        assert!(grok::is_a_seats(home, stays));
    }

    #[tokio::test]
    async fn a_starting_daemon_removes_a_seats_record_that_no_session_has() {
        let seats = Seats::new(WAITS).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let stays = seats.once(&record);
        let home = Path::new(&record.directory);
        let gone = SessionId::random();
        let effort = "high".to_owned();
        grok::Seat {
            effort,
            first: gone,
        }
        .keep(home, gone)
        .unwrap();
        std::fs::create_dir_all(Seats::kept(home, gone)).unwrap();

        seats.grok.f.sessions.adopt().await;

        assert!(!grok::is_a_seats(home, gone));
        assert!(grok::is_a_seats(home, stays));
    }

    #[tokio::test]
    async fn a_manual_session_beside_a_seat_keeps_its_own_command() {
        let seats = Seats::new(&script(WAITS)).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        seats.try_start().await.unwrap();

        let id = seats.grok.start(&record, Some("fix it")).await;

        let shown = seats.grok.printed(id).await;
        assert!(
            !shown
                .args()
                .iter()
                .any(|arg| arg == "--sandbox" || arg == "--tools")
        );
        assert!(shown.text.contains("FOUNDRY_SEAT unset"), "{}", shown.text);
    }

    #[tokio::test]
    async fn a_seat_taken_up_after_a_restart_is_checked_and_has_its_curl_settings_again() {
        let mut seats = Seats::new(PROMPTED).await;
        seats.grok.account("work", AccountStatus::Ready);
        let id = seats.try_start().await.unwrap();
        seats.grok.f.until_state(id, SessionState::Working).await;
        let own = seats.folder(id).join("hook.curl");
        std::fs::write(&own, "stale").unwrap();
        let f = &mut seats.grok.f;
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
        Grok::holds(f);

        served(f).await;
        f.sessions.adopt().await;

        assert_eq!(
            std::fs::read_to_string(own).unwrap(),
            std::fs::read_to_string(f.curl_file(id)).unwrap()
        );
        assert!(lock(&f.sessions.inner.factory).seats.contains_key(&id));
    }

    fn read(cwd: &Path, tool: &str, path: &Path) -> Value {
        let input = json!({"target_file": path, "target_directory": path, "path": path});
        event(
            "PreToolUse",
            "conv-a",
            json!({"cwd": cwd, "tool_name": tool, "tool_input": input}),
        )
    }

    async fn checked(
        f: &Fixture,
        id: SessionId,
        payload: &Value,
        asks: bool,
    ) -> (StatusCode, Bytes) {
        let mut headers = HeaderMap::new();
        let token = format!("Bearer {}", f.token(id));
        headers.insert("authorization", HeaderValue::from_str(&token).unwrap());
        if asks {
            headers.insert(
                grok::SEAT_CHECK,
                HeaderValue::from_static(grok::SEAT_CHECKED),
            );
        }
        let answered = crate::sessions::hooks::hook(
            State(f.sessions.inner.clone()),
            ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
            UrlPath(id.to_string()),
            headers,
            Bytes::from(payload.to_string()),
        )
        .await;
        let status = answered.status();
        let body = axum::body::to_bytes(answered.into_body(), 1 << 16)
            .await
            .unwrap();
        (status, body)
    }

    fn decision(body: &[u8]) -> String {
        let answer: Value = serde_json::from_slice(body).unwrap();
        let decided = &answer["hookSpecificOutput"]["permissionDecision"];
        decided
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"))
            .to_owned()
    }

    #[tokio::test]
    async fn a_seats_read_is_allowed_or_denied_and_one_refusal_is_counted_once() {
        let seats = Seats::new(PROMPTED).await;
        seats.grok.account("work", AccountStatus::Ready);
        let id = seats.try_start().await.unwrap();
        let f = &seats.grok.f;
        let inside = f.worktree.path().canonicalize().unwrap();
        let cwd = seats.messages(id);

        let payload = read(&cwd, "read_file", &inside);
        let (status, body) = checked(f, id, &payload, true).await;
        assert_eq!(
            (status, decision(&body).as_str()),
            (StatusCode::OK, "allow")
        );
        assert_eq!(f.sessions.seat_reads_refused(id), 0);

        for (at, (tool, path)) in [
            ("read_file", Path::new("/etc/passwd")),
            ("run_terminal_command", inside.as_path()),
            ("server__tool", inside.as_path()),
        ]
        .into_iter()
        .enumerate()
        {
            let payload = read(&cwd, tool, path);
            let (status, body) = checked(f, id, &payload, false).await;
            assert_eq!((status, body.len()), (StatusCode::NO_CONTENT, 0), "{tool}");
            let (status, body) = checked(f, id, &payload, true).await;
            assert_eq!((status, decision(&body).as_str()), (StatusCode::OK, "deny"));
            assert_eq!(f.sessions.seat_reads_refused(id) as usize, at + 1, "{tool}");
        }
    }

    #[tokio::test]
    async fn a_council_member_starts_as_a_seat_and_is_held_to_a_seats_reads() {
        let seats = Seats::new(&script(WAITS)).await;
        let record = seats.grok.account("work", AccountStatus::Ready);
        let home = Path::new(&record.directory);

        let id = seats.try_start_as(None, "Member 01").await.unwrap();

        let cwd = seats.messages(id);
        seats
            .assert_a_seat(id, home, &[&cwd.to_string_lossy()])
            .await;
        assert_eq!(seats.written(id), seats.profile(id, home, None));
        let f = &seats.grok.f;
        let inside = f.worktree.path().canonicalize().unwrap();
        let link = inside.join("link");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        for (tool, path, wanted) in [
            ("read_file", inside.as_path(), "allow"),
            ("read_file", Path::new("/etc/passwd"), "deny"),
            ("read_file", link.as_path(), "deny"),
            ("search_replace", inside.as_path(), "deny"),
        ] {
            let (status, body) = checked(f, id, &read(&cwd, tool, path), true).await;
            assert_eq!(status, StatusCode::OK, "{tool} {path:?}");
            assert_eq!(decision(&body), wanted, "{tool} {path:?}");
        }
        assert_eq!(f.sessions.seat_reads_refused(id), 3);
    }

    #[tokio::test]
    async fn a_refusal_the_check_itself_noted_is_in_the_seats_count() {
        let seats = Seats::new(PROMPTED).await;
        seats.grok.account("work", AccountStatus::Ready);
        let id = seats.try_start().await.unwrap();
        let f = &seats.grok.f;
        let cwd = seats.messages(id);
        let payload = read(&cwd, "read_file", Path::new("/etc/passwd"));
        checked(f, id, &payload, true).await;
        let noted = seats.refusals(id);

        std::fs::write(&noted, "refused\nrefused\n").unwrap();
        assert_eq!(f.sessions.seat_reads_refused(id), 3);

        std::fs::remove_file(&noted).unwrap();
        assert_eq!(f.sessions.seat_reads_refused(id), u32::MAX);
    }

    #[tokio::test]
    async fn a_seats_reply_is_its_turns_text() {
        let seats = Seats::new(
            "- wait_prompt\n- stop: {last_assistant_message: the review}\n- wait_line: never\n",
        )
        .await;
        seats.grok.account("work", AccountStatus::Ready);
        let id = seats.try_start().await.unwrap();
        let f = &seats.grok.f;
        let turn = crate::sessions::turns::turn_file(&seats.folder(id), 1);
        until("the turn's file", || turn.is_file()).await;

        let said = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(said.message, "the review");
        assert_eq!(said.api_error, None);
    }

    #[tokio::test]
    async fn a_manual_session_gets_no_decision_even_when_it_asks_for_one() {
        let grok = Grok::new(PROMPTED).await;
        let (_, id, _) = grok.at_work(AccountStatus::Ready).await;
        let payload = read(Path::new("/"), "read_file", Path::new("/etc/passwd"));
        for asks in [false, true] {
            let answered = checked(&grok.f, id, &payload, asks).await;
            assert_eq!(answered, (StatusCode::NO_CONTENT, Bytes::new()));
        }
    }
}

mod what_a_start_looks_at {
    use super::*;

    const NOT_INSTALLED: &str = "Grok is not installed on vps.";
    const TOO_OLD: &str = "Grok on vps is 1.0.115. Foundry needs 1.0.116 or later. \
                               Run `grok update` there.";

    async fn named(script: &str) -> Grok {
        let grok = Grok::new(script).await;
        {
            let mut store = grok.f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines = vec![Machine {
                id: grok.f.me,
                name: "vps".into(),
                address: String::new(),
                key: foundry_proto::hex::Hex::default(),
            }];
            store.apply_settings(settings).unwrap();
        }
        grok
    }

    fn runs(grok: &mut Grok, command: Vec<String>) {
        let config = Config {
            agy: vec!["agy".into()],
            grok: command,
            foundryd: built("foundryd"),
            codex: Vec::new(),
            claude: Vec::new(),
            claude_json: grok.f.claude_json(),
            hook_port: grok.f.port,
            gateway_url: None,
            sandbox: None,
        };
        grok.f.sessions = Sessions::new(
            grok.f.me,
            grok.f.store.clone(),
            grok.f.terminals.clone(),
            grok.f.data.path(),
            config,
        )
        .with_folders(crate::workspaces::folder_in);
        Grok::holds(&grok.f);
    }

    fn runs_script(grok: &mut Grok, script: &str) {
        let at = grok.f.data.path().join("grok.sh");
        std::fs::write(&at, script).unwrap();
        let command = vec!["sh".into(), at.to_string_lossy().into_owned()];
        runs(grok, command);
    }

    fn is_now(grok: &Grok, version: &str) {
        let script = format!("version: {version}\nsteps:\n- wait_line: never\n");
        std::fs::write(grok.f.data.path().join("script.yaml"), script).unwrap();
    }

    fn refused<T: std::fmt::Debug>(result: Result<T, SessionError>) -> String {
        match result {
            Err(SessionError::Refused(said)) => said,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn lose(record: &AccountRecord, left: Option<&str>) {
        let file = Path::new(&record.directory).join("auth.json");
        match left {
            Some(left) => std::fs::write(file, left).unwrap(),
            None => std::fs::remove_file(file).unwrap(),
        }
    }

    #[tokio::test]
    async fn a_machine_with_no_grok_refuses_a_start_before_anything_else() {
        let mut grok = named(WAITS).await;
        let out = grok.account("out", AccountStatus::SignedOut);
        let kept = grok.account("kept", AccountStatus::Ready);
        runs(&mut grok, vec!["grok-that-is-nowhere".into()]);

        for (which, account) in [
            ("Ready", Some(kept.identity.clone())),
            ("signed out", Some(out.identity)),
            ("none", None),
        ] {
            let choice = StartChoice {
                account,
                ..Grok::choice(&kept)
            };
            let said = refused(grok.try_start(Some("fix it"), choice).await);
            assert_eq!(said, NOT_INSTALLED, "{which}");
        }
        grok.assert_nothing_left();
    }

    #[tokio::test]
    async fn an_older_grok_refuses_a_start_before_its_account_is_looked_at() {
        let grok = named(WAITS).await;
        let kept = grok.account("kept", AccountStatus::Ready);
        let out = grok.account("out", AccountStatus::SignedOut);
        is_now(&grok, "1.0.115");

        for account in [Some(kept.identity.clone()), Some(out.identity), None] {
            let choice = StartChoice {
                account,
                try_again: true,
                ..Grok::choice(&kept)
            };
            assert_eq!(
                refused(grok.try_start(Some("fix it"), choice).await),
                TOO_OLD
            );
        }
        grok.assert_nothing_left();

        is_now(&grok, "1.0.116");
        grok.start(&kept, None).await;
    }

    #[tokio::test]
    async fn a_start_reads_the_version_in_an_empty_folder_of_its_own_and_leaves_none() {
        let mut grok = named(WAITS).await;
        let kept = grok.account("kept", AccountStatus::Ready);
        let data = grok.f.data.path().to_path_buf();
        let seen = data.join("seen");
        runs_script(
            &mut grok,
            &format!(
                "[ \"$1\" = --version ] || exec sleep 600\n\
                     echo \"$GROK_HOME|$(ls -A \"$GROK_HOME\" | wc -l | tr -d ' ')|\
                     $GROK_DISABLE_AUTOUPDATER\" >> '{}'\n\
                     : > \"$GROK_HOME/left-by-grok\"\n\
                     echo 'grok 1.0.116 (abc) [stable]'\n",
                seen.display()
            ),
        );

        grok.start(&kept, None).await;
        grok.start(&kept, None).await;

        let seen = std::fs::read_to_string(seen).unwrap();
        let homes: Vec<&str> = seen
            .lines()
            .map(|line| {
                let [home, held, updater] = line.split('|').collect::<Vec<_>>()[..] else {
                    panic!("{line}");
                };
                assert_eq!((held, updater), ("0", "1"), "{line}");
                home
            })
            .collect();
        assert_eq!(homes.len(), 2);
        assert_ne!(homes[0], homes[1]);
        for home in homes {
            assert!(Path::new(home).starts_with(&data), "{home}");
            assert_ne!(home, kept.directory);
            assert!(!Path::new(home).exists(), "{home}");
        }
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_read_refuses_nothing() {
        let mut grok = named(WAITS).await;
        let kept = grok.account("kept", AccountStatus::Ready);
        runs_script(
            &mut grok,
            "[ \"$1\" = --version ] && exit 3\nexec sleep 600\n",
        );
        grok.start(&kept, None).await;
    }

    #[tokio::test]
    async fn a_start_whose_sign_in_file_is_gone_or_empty_signs_the_account_out() {
        for status in [AccountStatus::Ready, AccountStatus::Failed] {
            for left in [None, Some(""), Some("{}")] {
                let grok = named(WAITS).await;
                let record = grok.account("work", status);
                let other = grok.account("other", AccountStatus::Ready);
                lose(&record, left);

                for try_again in [false, true] {
                    let choice = StartChoice {
                        try_again,
                        ..Grok::choice(&record)
                    };
                    let said = account_refusal(grok.try_start(Some("fix it"), choice).await);
                    assert_eq!(
                        said,
                        (
                            "account_signed_out",
                            "work label is signed out on vps.".to_owned()
                        ),
                        "{status:?} {left:?}"
                    );
                }
                assert_eq!(
                    held(&grok.f, &record),
                    AccountRecord {
                        status: AccountStatus::SignedOut,
                        ..record
                    }
                );
                assert_eq!(held(&grok.f, &other), other);
                grok.assert_nothing_left();
            }
        }
    }

    #[tokio::test]
    async fn a_sign_in_file_that_is_there_changes_no_status() {
        let grok = named(WAITS).await;
        for status in [AccountStatus::SignedOut, AccountStatus::Failed] {
            let record = grok.account("work", status);
            assert!(grok.try_start(None, Grok::choice(&record)).await.is_err());
            assert_eq!(held(&grok.f, &record), record);
        }
    }

    #[tokio::test]
    async fn a_resume_looks_at_the_sign_in_file_and_not_at_the_version() {
        for left in [None, Some("{}")] {
            let grok = named(WAITS).await;
            let record = grok.account("work", AccountStatus::Failed);
            let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
            let before = grok.f.record(old).unwrap();
            lose(&record, left);

            assert_eq!(
                account_refusal(resumed(&grok.f, old).await),
                (
                    "account_signed_out",
                    "work label is signed out on vps.".to_owned()
                )
            );
            assert_eq!(held(&grok.f, &record).status, AccountStatus::SignedOut);
            assert_eq!(grok.f.record(old).unwrap(), before);
            assert_eq!(session_records(&grok.f.store, grok.f.me), 1);
        }

        let grok = named(WAITS).await;
        is_now(&grok, "1.0.115");
        let record = grok.account("work", AccountStatus::Failed);
        let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
        let outcome = resumed(&grok.f, old).await;
        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    }
}
