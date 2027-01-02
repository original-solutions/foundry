use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider, RunId,
};
use foundry_proto::ids::{AccountId, TerminalId};
use foundry_proto::record::SessionAccount;

use super::at_limit_from_its_hooks::served;
use super::start_on_an_account::{held_login, seen};
use super::*;
use crate::accounts::{key_name, url_name};

pub(super) const SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: CODEX_HOME
- print_env: FOUNDRY_PROVIDER_KEY
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: CLAUDE_CONFIG_DIR
- first_prompt
- print_args
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";
const ACCOUNT: &str = "0b6f1a52-7c1d-4b7e-9a3c-2f1f9f0f6a11";
const SECRET: &str = "sk-marker-codex-52ab90";
pub(super) const STATUS_FILE: &str = "fake-auth-status.json";
const PROFILE: &str = "model_reasoning_effort = \"high\"\n";

struct Codex {
    f: Fixture,
    home: TempDir,
    workspace: WorkspaceId,
}

impl Codex {
    async fn new() -> Self {
        Self::acting(SCRIPT).await
    }

    async fn acting(script: &str) -> Self {
        let mut f = Fixture::new(script).await;
        held_login(&mut f, None);
        f.sessions
            .login()
            .set_codex(f.sessions.inner.config.codex.clone());
        served(&mut f).await;
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(STATUS_FILE), r#"{"loggedIn":true}"#).unwrap();
        let codex = Codex {
            f,
            home,
            workspace: WorkspaceId::random(),
        };
        codex.hold(None);
        codex
    }

    fn account(&self, key: Option<&codex::Key>) -> SessionAccount {
        let identity = if key.is_some() {
            IdentityKey::new("key", ACCOUNT)
        } else {
            IdentityKey::new("org", "a@example.com")
        };
        SessionAccount {
            identity,
            directory: self.home.path().to_string_lossy().into_owned(),
            past_gateway: false,
        }
    }

    fn hold(&self, key: Option<&codex::Key>) {
        let id: AccountId = AccountId(ACCOUNT.parse().unwrap());
        let SessionAccount {
            identity,
            directory,
            ..
        } = self.account(key);
        let record = AccountRecord {
            kind: match key {
                None => AccountKind::Subscription,
                Some(codex::Key { base_url: None, .. }) => AccountKind::ApiKey,
                Some(_) => AccountKind::Endpoint,
            },
            id,
            owner: self.f.me,
            provider: Provider::Codex,
            identity,
            email: "a@example.com".into(),
            plan: Plan::default(),
            directory,
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        };
        self.f
            .store
            .lock()
            .unwrap()
            .write_own_factory(self.f.me, FactoryBody::Account(record))
            .unwrap();
        if let Some(key) = key {
            let secrets = &self.f.secrets;
            secrets.set(&key_name(id), &key.value).unwrap();
            if let Some(url) = &key.base_url {
                secrets.set(&url_name(id), url).unwrap();
            }
        }
    }

    async fn start_in(
        &self,
        worktree: &Path,
        prompt: Option<&str>,
        key: Option<&codex::Key>,
        effort: Option<&str>,
    ) -> Result<SessionId, SessionError> {
        self.hold(key);
        let choice = StartChoice {
            provider: Provider::Codex,
            account: Some(self.account(key).identity),
            effort: effort.map(str::to_owned),
            ..StartChoice::default()
        };
        self.f
            .sessions
            .start_chosen(self.workspace, worktree, MODEL, prompt, &choice)
            .await
    }

    async fn start_as(
        &self,
        prompt: Option<&str>,
        key: Option<codex::Key>,
    ) -> Result<SessionId, SessionError> {
        self.start_in(self.f.worktree.path(), prompt, key.as_ref(), Some("high"))
            .await
    }

    async fn start(&self) -> SessionId {
        self.start_as(None, None).await.unwrap()
    }

    fn profile(&self, id: SessionId) -> PathBuf {
        self.home.path().join(format!("foundry-{id}.config.toml"))
    }

    fn table(&self, id: SessionId) -> toml::Table {
        std::fs::read_to_string(self.profile(id))
            .unwrap()
            .parse()
            .unwrap()
    }

    fn profiles(&self) -> usize {
        std::fs::read_dir(self.home.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("foundry-")
            })
            .count()
    }

    async fn settled(&self, key: Option<codex::Key>) -> SessionId {
        let id = self.start_as(Some("fix it"), key).await.unwrap();
        seen(&self.f, id).await;
        until("the conversation to be recorded", || {
            self.f.record(id).unwrap().body.conversation.is_some()
        })
        .await;
        self.f.enter(id).await;
        self.f.until_state(id, SessionState::Finished).await;
        until("the session's files to go", || self.f.files_gone(id)).await;
        id
    }

    fn rewrite(&self, id: SessionId, change: impl FnOnce(&mut Session)) {
        let mut store = self.f.store.lock().unwrap();
        let mut body = store.session(id).unwrap().unwrap().body;
        change(&mut body);
        let me = self.f.me;
        store
            .write_own(|version| {
                AnyRecord::Session(Record {
                    owner: me,
                    version,
                    deleted: false,
                    body,
                })
            })
            .unwrap();
    }

    async fn resumed(&self, old: SessionId) -> Result<Unsettled, SessionError> {
        let worktree = self.f.worktree.path().to_path_buf();
        self.f
            .sessions
            .unsettle(old, no_restore, |resume| async move {
                self.f.sessions.start_resumed(&worktree, &resume).await
            })
            .await
    }

    fn replacement(&self, old: SessionId) -> Session {
        super::resume_on_its_account::replacement(&self.f, old)
            .expect("a new session continues the old one")
            .body
    }

    fn command(&self, id: SessionId) -> String {
        super::key_accounts::command(&self.f, id)
    }

    fn held(&self, id: SessionId) -> Vec<String> {
        self.f.sessions.inner.live(id).unwrap().given.clone()
    }

    fn ended(&self) -> Session {
        Session {
            provider: Provider::Codex,
            account: Some(self.account(None)),
            ..super::unsettle::ended(&self.f)
        }
    }

    fn running_terminal(&self) -> TerminalId {
        let id = TerminalId::random();
        let owner = self.f.me;
        let write = |version| {
            AnyRecord::Terminal(Record {
                owner,
                version,
                deleted: false,
                body: Terminal {
                    id,
                    workspace: self.workspace,
                    state: TerminalState::Running,
                    exit_code: None,
                },
            })
        };
        self.f.store.lock().unwrap().write_own(write).unwrap();
        id
    }

    fn ended_with_profile(&self, change: impl FnOnce(&mut Session)) -> (Session, Resume) {
        let mut body = self.ended();
        change(&mut body);
        super::unsettle::put(&self.f, self.f.me, false, body.clone());
        std::fs::write(self.profile(body.id), PROFILE).unwrap();
        let resume = Resume {
            workspace: body.workspace,
            model: body.model.clone(),
            from: body.id,
            name: body.name.clone(),
            folder: body.folder.clone(),
            conversation: body.conversation.clone().unwrap(),
            transcript: None,
            account: body.account.clone(),
            provider: body.provider,
            review: None,
            gate: None,
        };
        (body, resume)
    }

    fn assert_left_alone(&self, old: &Session) {
        assert_eq!(session_records(&self.f.store, self.f.me), 1);
        assert_eq!(&self.f.record(old.id).unwrap().body, old);
        let profile = std::fs::read_to_string(self.profile(old.id)).unwrap();
        assert_eq!(profile, PROFILE);
        assert_eq!(self.profiles(), 1);
        assert!(lock(&self.f.sessions.inner.live).is_empty());
    }
}

async fn no_restore(_: WorkspaceId, _: Option<String>) -> Result<Result<(), String>, SessionError> {
    panic!("nothing is restored");
}

fn key(base_url: Option<&str>) -> codex::Key {
    codex::Key {
        value: SECRET.into(),
        base_url: base_url.map(str::to_owned),
    }
}

fn args(seen: &str) -> Vec<&str> {
    seen.lines()
        .filter_map(|line| line.trim_end().strip_prefix("ARG="))
        .skip_while(|arg| *arg != "-p" && *arg != "resume")
        .collect()
}

mod builds {
    use foundry_proto::ids::ProjectId;

    use super::*;
    use crate::factory::messages::Message;
    use crate::sessions::factory::FactoryStart;

    const LOGIN: &str = "factory-bot";
    const TOKEN: &str = "ghp_madeUpBuildToken1234567890abcdEFGHij";
    const ROUNDS: &str = "
- hook: {event: SessionStart}
- print_env: CODEX_HOME
- print_env: OPENAI_API_KEY
- print_env: FOUNDRY_PROVIDER_KEY
- print_cwd
- first_prompt
- print_args
- stop: {last_assistant_message: done}
- wait_prompt
- stop: {last_assistant_message: done again}
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";

    fn builder(c: &Codex) {
        c.hold(Some(&key(None)));
        c.f.secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        let skill = c.f.home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: factory-build\ndescription: d\n---\n",
        )
        .unwrap();
        let hub = c.f.home.path().to_path_buf();
        c.f.sessions.inner.git_home.set(hub).unwrap();
    }

    fn start_for(project: ProjectId) -> FactoryStart {
        FactoryStart {
            builder: String::new(),
            project,
            login: LOGIN.into(),
            model: MODEL.into(),
            effort: "high".into(),
            run: None,
            suite_elsewhere: true,
            provider: Provider::Codex,
        }
    }

    fn brief(text: &str) -> Message {
        Message::new(
            "/factory-build acme/widgets#7 {body}".to_owned(),
            text.to_owned(),
        )
    }

    fn messages(c: &Codex, id: SessionId) -> PathBuf {
        let sessions = c.f.curl_file(id).parent().unwrap().canonicalize().unwrap();
        sessions.join(id.to_string()).join("messages")
    }

    fn holds(folder: &Path, text: &str) -> bool {
        std::fs::read_dir(folder).unwrap().any(|entry| {
            std::fs::read_to_string(entry.unwrap().path()).is_ok_and(|body| body == text)
        })
    }

    #[tokio::test]
    async fn a_build_with_a_builder_is_told_to_follow_that_skill() {
        let c = Codex::acting(
            "- hook: {event: SessionStart}\n- first_prompt\n- print_env: DONE_PRINTING\n- wait_input\n",
        )
        .await;
        builder(&c);
        let skill = c.f.home.path().join(".claude/skills/acme-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: acme-build\ndescription: d\n---\n",
        )
        .unwrap();
        let start = FactoryStart {
            builder: "acme-build".into(),
            ..start_for(ProjectId::random())
        };
        let line = Message::new(
            "/acme-build acme/widgets#7 {body}".to_owned(),
            "the issue".to_owned(),
        );
        let id =
            c.f.sessions
                .start_factory(c.workspace, c.f.worktree.path(), start, line)
                .await
                .unwrap();
        let seen = seen(&c.f, id).await;
        let told = seen
            .lines()
            .find_map(|line| line.trim_end().split_once("PROMPT="))
            .map(|(_, prompt)| serde_json::from_str::<String>(prompt).unwrap())
            .unwrap_or_else(|| panic!("{seen}"));
        let follows = format!(
            "Read {} and follow it with these arguments: acme/widgets#7 ",
            skill.canonicalize().unwrap().join("SKILL.md").display()
        );
        assert!(told.starts_with(&follows), "{told}");
    }

    fn is_paid_by(c: &Codex, paid: Option<&codex::Key>, shown: &str) {
        let home = format!("CODEX_HOME={}", c.home.path().display());
        assert!(shown.contains(&home), "{shown}");
        assert!(shown.contains("OPENAI_API_KEY unset"), "{shown}");
        assert_eq!(
            shown.contains("FOUNDRY_PROVIDER_KEY unset"),
            paid.is_none(),
            "{shown}"
        );
    }

    #[tokio::test]
    async fn one_run_starts_takes_a_feedback_round_and_resumes_on_codex() {
        one_run(Some(key(None))).await;
    }

    #[tokio::test]
    async fn one_run_starts_takes_a_feedback_round_and_resumes_on_a_chatgpt_plan() {
        one_run(None).await;
    }

    async fn one_run(paid: Option<codex::Key>) {
        let c = Codex::acting(ROUNDS).await;
        builder(&c);
        c.hold(paid.as_ref());
        let project = ProjectId::random();
        let worktree = c.f.worktree.path().to_path_buf();

        let first =
            c.f.sessions
                .start_factory(
                    c.workspace,
                    &worktree,
                    start_for(project),
                    brief("the issue"),
                )
                .await
                .unwrap();
        until("the first turn to end", || {
            c.f.sessions.briefs()[&first].said.as_deref() == Some("done")
        })
        .await;
        c.f.until_state(first, SessionState::Idle).await;
        let body = c.f.record(first).unwrap().body;
        assert_eq!(body.provider, Provider::Codex);
        assert_eq!(body.model, MODEL);
        assert_eq!(body.account, Some(c.account(paid.as_ref())));
        assert!(holds(&messages(&c, first), "the issue"));

        let feedback = Message::new("Read {body}".to_owned(), "the gate failed".to_owned());
        c.f.sessions
            .send_factory(first, feedback, None)
            .await
            .unwrap();
        let shown = seen(&c.f, first).await;
        assert!(holds(&messages(&c, first), "the gate failed"));
        assert!(shown.contains("PROMPT="), "{shown}");
        assert!(!shown.contains(TOKEN));
        is_paid_by(&c, paid.as_ref(), &shown);

        until("the conversation to be recorded", || {
            c.f.record(first).unwrap().body.conversation.is_some()
        })
        .await;
        let ended = c.f.record(first).unwrap().body;
        c.f.enter(first).await;
        c.f.until_state(first, SessionState::Finished).await;
        until("the build's files to go", || c.f.files_gone(first)).await;

        let resume = Resume {
            workspace: c.workspace,
            model: MODEL.into(),
            from: first,
            name: None,
            folder: ended.folder.clone(),
            conversation: ended.conversation.clone().unwrap(),
            transcript: None,
            account: ended.account.clone(),
            provider: Provider::Codex,
            review: None,
            gate: None,
        };
        let (second, _) =
            c.f.sessions
                .start_factory_resumed(
                    &worktree,
                    &resume,
                    start_for(project),
                    brief("the second attempt"),
                    None,
                )
                .await
                .unwrap();

        c.f.until_state(second, SessionState::Idle).await;
        let terminal = c.f.record(second).unwrap().body.terminal;
        let (snapshot, mut output) = c.f.terminals.attach(terminal).await.unwrap();
        let shown = read_until(&snapshot.bytes, &mut output, |seen| {
            seen.contains(&format!("ARG={}", resume.conversation)) && seen.contains("CWD=")
        })
        .await;
        is_paid_by(&c, paid.as_ref(), &shown);
        let profile = format!("foundry-{second}");
        assert_eq!(
            args(&shown)[..8],
            [
                "resume",
                "-p",
                &profile,
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
                &resume.conversation,
            ]
        );
        let cwd = shown
            .lines()
            .find_map(|line| line.trim_end().strip_prefix("CWD="))
            .unwrap_or_else(|| panic!("{shown}"));
        assert_eq!(Path::new(cwd), messages(&c, second));
        assert!(holds(&messages(&c, second), "the second attempt"));
        assert_eq!(c.f.record(second).unwrap().body.account, ended.account);
        assert_eq!(c.f.sessions.is_factory(second), Some(project));
    }

    #[tokio::test]
    async fn a_live_builds_tool_calls_are_answered_with_an_allow_or_a_deny() {
        let c = Codex::new().await;
        builder(&c);
        let worktree = c.f.worktree.path().canonicalize().unwrap();
        let start = start_for(ProjectId::random());
        let id =
            c.f.sessions
                .start_factory(c.workspace, &worktree, start, brief("the issue"))
                .await
                .unwrap();
        seen(&c.f, id).await;
        let tree = worktree.display();
        let ask = async |tool: &str, input: serde_json::Value| {
            let payload = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "cwd": messages(&c, id),
                "tool_name": tool,
                "tool_input": input,
            });
            let (status, body) = codex_hooks::answer(&c.f, id, &payload).await;
            assert_eq!(status, StatusCode::OK, "{tool}");
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()
        };
        let patch = |name: &str| {
            let patch = format!("*** Begin Patch\n*** Add File: {name}\n+x\n*** End Patch");
            serde_json::json!({"command": patch})
        };

        let allow = claude::tool_allow(state::Hook::PreToolUse);
        let open = patch(&format!("{tree}/src/new.rs"));
        assert_eq!(ask("apply_patch", open).await, allow);
        let task = serde_json::json!({"message": "look"});
        assert_eq!(ask("collaborationspawn_agent", task).await, allow);
        for shut in [format!("{tree}/.codex/config.toml"), "notes.txt".to_owned()] {
            let answer = ask("apply_patch", patch(&shut)).await;
            let said = &answer["hookSpecificOutput"];
            assert_eq!(said["permissionDecision"], "deny", "{answer}");
            let reason = said["permissionDecisionReason"].as_str().unwrap();
            assert!(
                reason.starts_with(&format!("{shut} is outside")),
                "{reason}"
            );
        }
    }

    #[tokio::test]
    async fn a_build_is_paid_by_a_chatgpt_plan_with_no_key_and_the_sandbox_of_any_build() {
        let c = Codex::new().await;
        builder(&c);
        let project = ProjectId::random();
        let build = async || {
            let id =
                c.f.sessions
                    .start_factory(
                        c.workspace,
                        c.f.worktree.path(),
                        start_for(project),
                        brief("the issue"),
                    )
                    .await
                    .unwrap();
            let shown = seen(&c.f, id).await;
            (id, shown)
        };
        let (keyed, _) = build().await;
        assert!(c.held(keyed).iter().any(|given| given == SECRET));
        c.hold(None);

        let (id, shown) = build().await;

        is_on_the_plan(&c, id, &shown);
        assert_eq!(sandbox_of(&c, id), sandbox_of(&c, keyed));
    }
}

fn sandbox_of(c: &Codex, id: SessionId) -> toml::Value {
    let real = |path: &Path| path.canonicalize().unwrap();
    let own = [c.f.data.path(), c.f.worktree.path(), c.f.home.path()].map(real);
    shared_sandbox(c.table(id)["permissions"].clone(), id, &own)
}

fn shared_sandbox(permissions: toml::Value, id: SessionId, own: &[PathBuf; 3]) -> toml::Value {
    let id = id.to_string();
    let sessions = own[0].join("sessions");
    let of_another = |path: &Path| {
        let of_a_test = own.iter().any(|root| root.parent() == path.parent());
        let of_a_session = path.parent().is_some_and(|up| up.starts_with(&sessions));
        (of_a_test && !own.iter().any(|root| root == path))
            || (of_a_session && !path.to_string_lossy().contains(&id))
    };
    let toml::Value::Table(mut profiles) = permissions else {
        panic!("the permissions are a table");
    };
    for (_, profile) in &mut profiles {
        let files = profile["filesystem"].as_table_mut().unwrap();
        let mut kept = toml::Table::new();
        for (path, access) in std::mem::take(files) {
            if !of_another(Path::new(&path)) {
                kept.insert(path.replace(&id, "ID"), access);
            }
        }
        assert!(kept.keys().any(|path| path.contains("ID")), "{kept}");
        *files = kept;
    }
    toml::Value::Table(profiles)
}

fn is_on_the_plan(c: &Codex, id: SessionId, shown: &str) {
    let home = format!("CODEX_HOME={}", c.home.path().display());
    assert!(shown.contains(&home), "{shown}");
    assert!(shown.contains("FOUNDRY_PROVIDER_KEY unset"), "{shown}");
    assert!(!shown.contains(SECRET), "{shown}");
    assert!(!c.held(id).iter().any(|given| given == SECRET));
    let command = c.command(id);
    assert!(
        command.starts_with("/usr/bin/env -u OPENAI_API_KEY -u CODEX_API_KEY "),
        "{command}"
    );
    let table = c.table(id);
    let provider = &table["model_providers"]["foundry"];
    assert_eq!(table["model_provider"].as_str(), Some("foundry"));
    assert_eq!(provider["requires_openai_auth"].as_bool(), Some(true));
    assert_eq!(provider["request_max_retries"].as_integer(), Some(0));
    assert_eq!(provider["stream_max_retries"].as_integer(), Some(0));
    assert_eq!(provider.get("env_key"), None);
    assert_eq!(provider.get("base_url"), None);
    let body = c.f.record(id).unwrap().body;
    assert_eq!(body.account, Some(c.account(None)));
}

mod seats {
    use foundry_proto::ids::ProjectId;

    use foundry_proto::settings::CouncilLens;

    use super::super::codex_accounts::{codex as codex_account, held_codex, put_first};
    use super::*;
    use crate::factory::council::{SEAT_LINE, follow_up_line};
    use crate::factory::messages::Message;
    use crate::sessions::factory::CouncilStart;

    const TOKENS_SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- first_prompt
- print_args
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";

    fn assert_blank_github_tokens(seen: &str) {
        for line in ["GH_TOKEN=", "GITHUB_TOKEN="] {
            assert!(seen.lines().any(|l| l.trim_end() == line), "{line} {seen}");
        }
    }

    fn starts(account: Option<IdentityKey>) -> CouncilStart {
        CouncilStart {
            provider: Provider::Codex,
            project: ProjectId::random(),
            lens: Some(CouncilLens::Correctness),
            label: "correctness".into(),
            model: MODEL.into(),
            effort: "high".into(),
            account,
            added: None,
            repo: None,
        }
    }

    async fn start_seat(c: &Codex, first: Message) -> Result<SessionId, SessionError> {
        start_as(c, starts(None), first).await
    }

    async fn start_as(
        c: &Codex,
        start: CouncilStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        c.f.sessions
            .start_council_session(c.workspace, c.f.worktree.path(), start, first)
            .await
    }

    #[tokio::test]
    async fn each_seat_runs_on_the_account_it_names_with_that_accounts_login() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        served(&mut f).await;
        let plan = codex_account(&f, "plan", AccountKind::Subscription, AccountStatus::Ready);
        let key = codex_account(&f, "ours", AccountKind::ApiKey, AccountStatus::Ready);
        put_first(&f, &plan);
        assert_ne!(plan.directory, key.directory);

        for (named, given) in [
            (&key, "FOUNDRY_PROVIDER_KEY=a-stored-key"),
            (&plan, "FOUNDRY_PROVIDER_KEY unset"),
        ] {
            let start = starts(Some(named.identity.clone()));
            let id = f
                .sessions
                .start_council_session(WorkspaceId::random(), f.worktree.path(), start, brief())
                .await
                .unwrap();

            let shown = seen(&f, id).await;
            let home = format!("CODEX_HOME={}", named.directory);
            assert!(shown.contains(&home), "{} {shown}", named.email);
            assert!(shown.contains(given), "{} {shown}", named.email);
            let account = f.record(id).unwrap().body.account.unwrap();
            assert_eq!(account.identity, named.identity);
            assert_eq!(account.directory, named.directory);
        }
    }

    fn brief() -> Message {
        Message::new(SEAT_LINE.to_owned(), "the brief".to_owned())
    }

    fn line_only() -> Message {
        Message {
            line: "review it".to_owned(),
            body: None,
        }
    }

    fn messages(c: &Codex, id: SessionId) -> PathBuf {
        let sessions = c.f.curl_file(id).parent().unwrap().canonicalize().unwrap();
        sessions.join(id.to_string()).join("messages")
    }

    fn bodies(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn a_seat_starts_codex_on_its_model_with_the_path_of_its_brief() {
        let c = Codex::acting(TOKENS_SCRIPT).await;
        c.hold(Some(&key(None)));

        let id = start_seat(&c, brief()).await.unwrap();

        let seen = seen(&c.f, id).await;
        let args = args(&seen);
        let profile = format!("foundry-{id}");
        assert_eq!(
            args[..7],
            [
                "-p",
                &profile,
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
                "--",
            ]
        );
        let folder = messages(&c, id);
        assert!(args[7].contains(&*folder.to_string_lossy()), "{args:?}");
        assert_eq!(bodies(&folder), ["the brief"]);
        assert_eq!(c.f.record(id).unwrap().body.provider, Provider::Codex);
        assert_blank_github_tokens(&seen);
    }

    #[tokio::test]
    async fn a_seats_profile_is_the_checked_one_with_its_own_paths() {
        let c = Codex::new().await;
        c.hold(Some(&key(None)));
        let skill = c.f.home.path().join(".claude/skills/release-check");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: release-check\ndescription: d\n---\n",
        )
        .unwrap();
        let _ =
            c.f.sessions
                .inner
                .git_home
                .set(c.f.home.path().to_path_buf());

        let id = start_seat(&c, brief()).await.unwrap();

        let program = codex::program_folder(
            &c.f.sessions.inner.config.codex,
            std::env::var_os("PATH").as_deref(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(c.profile(id)).unwrap(),
            codex::tests::seat_profile(
                &c.f.worktree.path().canonicalize().unwrap(),
                &messages(&c, id),
                &program,
                &c.f.curl_file(id),
            )
        );
        assert!(!crate::skills::folder(c.f.data.path(), id).exists());
    }

    #[tokio::test]
    async fn a_council_member_starts_under_a_seats_profile_with_no_github_token() {
        let c = Codex::acting(TOKENS_SCRIPT).await;
        c.hold(Some(&key(None)));
        let member = CouncilStart {
            lens: None,
            label: "Member 01".into(),
            ..starts(None)
        };

        let id = start_as(&c, member, brief()).await.unwrap();

        let seen = seen(&c.f, id).await;
        assert_eq!(args(&seen)[..2], ["-p".to_owned(), format!("foundry-{id}")]);
        assert_blank_github_tokens(&seen);
        let program = codex::program_folder(
            &c.f.sessions.inner.config.codex,
            std::env::var_os("PATH").as_deref(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(c.profile(id)).unwrap(),
            codex::tests::seat_profile(
                &c.f.worktree.path().canonicalize().unwrap(),
                &messages(&c, id),
                &program,
                &c.f.curl_file(id),
            )
        );
    }

    #[tokio::test]
    async fn a_seat_runs_in_its_messages_folder_and_not_in_the_worktree() {
        let c = Codex::acting(
                "- hook: {event: SessionStart}\n- print_cwd\n- print_env: DONE_PRINTING\n- wait_input\n",
            )
            .await;
        c.hold(Some(&key(None)));

        let id = start_seat(&c, brief()).await.unwrap();

        let seen = seen(&c.f, id).await;
        let cwd = seen
            .lines()
            .find_map(|line| line.trim_end().strip_prefix("CWD="))
            .unwrap_or_else(|| panic!("{seen}"));
        assert_eq!(Path::new(cwd), messages(&c, id));
    }

    #[tokio::test]
    async fn a_message_to_a_seat_names_its_file_by_the_folder_its_profile_names() {
        let c = Codex::acting(
                "- hook: {event: SessionStart}\n- sleep_ms: 50\n- first_prompt\n- sleep_ms: 100\n- stop: {last_assistant_message: done}\n- wait_prompt\n- print_env: DONE_PRINTING\n- wait_input\n",
            )
            .await;
        c.hold(Some(&key(None)));
        let link = c.f.curl_file(SessionId::random());
        let link = link.parent().unwrap();
        let real = c.f.data.path().join("real-sessions");
        if link.exists() {
            std::fs::rename(link, &real).unwrap();
        } else {
            std::fs::create_dir(&real).unwrap();
        }
        std::os::unix::fs::symlink(&real, link).unwrap();
        let id = start_seat(&c, brief()).await.unwrap();
        until("the seat's first turn to finish", || {
            let turn = c.f.store.lock().unwrap().session_turn(id).unwrap();
            turn.is_some_and(|t| t.turn == 1 && t.prompts == 1)
                && c.f.state(id) == Some(SessionState::Idle)
        })
        .await;

        let next = Message::new(follow_up_line(3), "the second turn".to_owned());
        let sent_after = c.f.sessions.send_factory(id, next, None).await.unwrap();
        assert_eq!(sent_after, 1, "sent before the first prompt was taken");

        let folder = messages(&c, id);
        assert!(folder.starts_with(real.canonicalize().unwrap()));
        let sent = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|file| std::fs::read_to_string(file).unwrap() == "the second turn")
            .unwrap();
        let seen = seen(&c.f, id).await;
        let typed = seen
            .lines()
            .filter_map(|line| line.trim_end().split_once("PROMPT="))
            .map(|(_, prompt)| serde_json::from_str::<String>(prompt).unwrap())
            .next_back()
            .unwrap();
        assert_eq!(
            typed,
            follow_up_line(3).replace("{body}", &sent.to_string_lossy())
        );
    }

    #[tokio::test]
    async fn a_seat_with_no_message_still_has_its_folder_to_start_in() {
        let c = Codex::new().await;
        c.hold(Some(&key(None)));

        let id = start_seat(&c, line_only()).await.unwrap();

        let folder = messages(&c, id);
        assert!(folder.is_dir());
        assert!(bodies(&folder).is_empty());
        let trusted = c.table(id)["projects"].as_table().unwrap().clone();
        assert_eq!(
            trusted.keys().collect::<Vec<_>>(),
            [&*folder.to_string_lossy()]
        );
    }

    #[tokio::test]
    async fn a_seat_is_paid_by_a_chatgpt_plan_with_no_key_and_the_sandbox_of_any_seat() {
        let c = Codex::new().await;
        c.hold(Some(&key(None)));
        let keyed = start_seat(&c, brief()).await.unwrap();
        seen(&c.f, keyed).await;
        c.hold(None);

        let id = start_seat(&c, brief()).await.unwrap();

        is_on_the_plan(&c, id, &seen(&c.f, id).await);
        assert_eq!(sandbox_of(&c, id), sandbox_of(&c, keyed));
    }

    #[tokio::test]
    async fn a_seats_tool_hooks_are_not_counted_as_refused_reads() {
        let c = Codex::new().await;
        c.hold(Some(&key(None)));
        let id = start_seat(&c, brief()).await.unwrap();
        seen(&c.f, id).await;

        let body = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cat /etc/passwd"}}"#;
        assert!(loopback_hook(&c.f, id, body).await.is_success());

        assert_eq!(c.f.sessions.seat_reads_refused(id), 0);
    }

    fn stand(c: &Codex) -> ProjectId {
        let project = ProjectId::random();
        let owner = c.f.me;
        let write = |version| {
            AnyRecord::Workspace(Record {
                owner,
                version,
                deleted: false,
                body: Workspace {
                    id: c.workspace,
                    project,
                    name: "w".into(),
                    branch: "feature".into(),
                    base: "main".into(),
                    setup: None,
                },
            })
        };
        c.f.store.lock().unwrap().write_own(write).unwrap();
        project
    }

    async fn ended_seat(c: &Codex) -> SessionId {
        c.hold(Some(&key(None)));
        let id = start_seat(c, brief()).await.unwrap();
        seen(&c.f, id).await;
        until("the conversation to be recorded", || {
            c.f.record(id).unwrap().body.conversation.is_some()
        })
        .await;
        c.f.enter(id).await;
        c.f.until_state(id, SessionState::Finished).await;
        until("the seat's files to go", || c.f.files_gone(id)).await;
        c.rewrite(id, |body| body.transcript = None);
        id
    }

    fn assert_is_a_seat(c: &Codex, id: SessionId, project: ProjectId) {
        let folder = messages(c, id);
        assert!(folder.is_dir());
        assert!(bodies(&folder).is_empty());
        let program = codex::program_folder(
            &c.f.sessions.inner.config.codex,
            std::env::var_os("PATH").as_deref(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(c.profile(id)).unwrap(),
            codex::tests::seat_profile(
                &c.f.worktree.path().canonicalize().unwrap(),
                &folder,
                &program,
                &c.f.curl_file(id),
            )
        );
        assert!(!crate::skills::folder(c.f.data.path(), id).exists());
        assert!(c.f.sessions.is_gate_session(id));
        assert_eq!(c.f.sessions.is_factory(id), Some(project));
        assert!(lock(&c.f.sessions.inner.factory).seats.contains_key(&id));
    }

    #[tokio::test]
    async fn a_resumed_seat_is_a_seat_again_in_its_new_sessions_own_folder() {
        let c = Codex::acting(TOKENS_SCRIPT).await;
        let project = stand(&c);
        let old = ended_seat(&c).await;
        let before = c.f.record(old).unwrap().body;
        assert!(before.folder.is_some(), "{before:?}");

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = c.replacement(old);
        assert_eq!(new.provider, Provider::Codex);
        assert_eq!(new.account, before.account);
        let seen = seen(&c.f, new.id).await;
        let profile = format!("foundry-{}", new.id);
        assert_eq!(
            args(&seen),
            [
                "resume",
                "-p",
                &profile,
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
                &before.conversation.unwrap(),
            ]
        );
        assert_ne!(messages(&c, new.id), messages(&c, old));
        assert_is_a_seat(&c, new.id, project);
        assert_blank_github_tokens(&seen);
    }

    #[tokio::test]
    async fn a_seat_is_resumed_after_its_workspaces_factory_sessions_were_ended() {
        let c = Codex::new().await;
        let project = stand(&c);
        let old = ended_seat(&c).await;
        c.f.sessions.end_factory(c.workspace).await.unwrap();
        assert_eq!(c.f.sessions.factory_ends(c.workspace), 1);

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        assert_is_a_seat(&c, c.replacement(old).id, project);
    }

    #[tokio::test]
    async fn a_seat_whose_old_folder_is_swept_is_resumed_as_a_seat() {
        let c = Codex::new().await;
        let project = stand(&c);
        let old = ended_seat(&c).await;
        std::fs::remove_dir_all(messages(&c, old).parent().unwrap()).unwrap();

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        assert_is_a_seat(&c, c.replacement(old).id, project);
    }

    #[tokio::test]
    async fn a_resumed_seat_runs_in_its_new_messages_folder() {
        let c = Codex::acting(
                "- hook: {event: SessionStart}\n- first_prompt\n- print_cwd\n- print_env: DONE_PRINTING\n- wait_input\n- exit: 0\n",
            )
            .await;
        stand(&c);
        let old = ended_seat(&c).await;

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = c.replacement(old).id;
        let seen = seen(&c.f, new).await;
        let cwd = seen
            .lines()
            .find_map(|line| line.trim_end().strip_prefix("CWD="))
            .unwrap_or_else(|| panic!("{seen}"));
        assert_eq!(Path::new(cwd), messages(&c, new));
    }

    fn mark(c: &Codex, id: SessionId) {
        let sessions = c.f.curl_file(id).parent().unwrap().to_path_buf();
        let folder = sessions.join(id.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let project = ProjectId::random().to_string();
        std::fs::write(folder.join(crate::sessions::factory::MARK), project).unwrap();
    }

    #[tokio::test]
    async fn a_seat_whose_workspace_has_no_record_is_not_resumed_as_a_persons_session() {
        let c = Codex::new().await;
        let (old, resume) = c.ended_with_profile(|_| ());
        mark(&c, old.id);

        let refused =
            c.f.sessions
                .start_resumed(c.f.worktree.path(), &resume)
                .await;

        assert!(
            matches!(refused, Err(SessionError::Refused(_))),
            "{refused:?}"
        );
        c.assert_left_alone(&old);
    }

    #[tokio::test]
    async fn a_seat_is_not_resumed_when_a_netrc_entry_holds_a_github_login() {
        let c = Codex::new().await;
        stand(&c);
        let (old, resume) = c.ended_with_profile(|_| ());
        mark(&c, old.id);
        let home = c.f.home.path().to_path_buf();
        std::fs::write(
            home.join(".netrc"),
            format!("machine github.com login x password {SECRET}\n"),
        )
        .unwrap();
        c.f.sessions.inner.git_home.set(home).unwrap();

        let refused =
            c.f.sessions
                .start_resumed(c.f.worktree.path(), &resume)
                .await;

        assert!(
            matches!(refused, Err(SessionError::GitSetup(_))),
            "{refused:?}"
        );
        let said = format!("{refused:?}");
        assert!(said.contains(".netrc"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
        c.assert_left_alone(&old);
    }

    #[tokio::test]
    async fn a_seat_whose_profile_is_gone_is_not_resumed_as_a_persons_session() {
        let c = Codex::new().await;
        stand(&c);
        let (old, resume) = c.ended_with_profile(|_| ());
        mark(&c, old.id);
        std::fs::remove_file(c.profile(old.id)).unwrap();

        let refused =
            c.f.sessions
                .start_resumed(c.f.worktree.path(), &resume)
                .await;

        assert!(
            matches!(refused, Err(SessionError::Refused(_))),
            "{refused:?}"
        );
        assert_eq!(c.profiles(), 0);
        assert_eq!(c.f.record(old.id).unwrap().body, old);
        assert!(lock(&c.f.sessions.inner.live).is_empty());
    }
}

#[tokio::test]
async fn a_start_runs_codex_on_its_account_and_records_what_it_is() {
    let c = Codex::new().await;

    let id = c.start_as(Some("  review\n"), None).await.unwrap();

    let seen = seen(&c.f, id).await;
    let profile = format!("foundry-{id}");
    assert_eq!(
        args(&seen),
        [
            "-p",
            &profile,
            "-m",
            MODEL,
            "--no-daemon",
            "--dangerously-bypass-hook-trust",
            "--",
            "review",
        ]
    );
    let home = c.home.path().display();
    assert!(seen.contains(&format!("CODEX_HOME={home}")), "{seen}");
    for name in [
        "FOUNDRY_PROVIDER_KEY",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CONFIG_DIR",
    ] {
        assert!(seen.contains(&format!("{name} unset")), "{name}: {seen}");
    }
    let body = c.f.record(id).unwrap().body;
    assert_eq!(body.provider, Provider::Codex);
    assert_eq!(body.workspace, c.workspace);
    assert_eq!(body.account, Some(c.account(None)));
    assert!(
        c.command(id)
            .starts_with("/usr/bin/env -u OPENAI_API_KEY -u CODEX_API_KEY "),
        "{}",
        c.command(id)
    );
}

#[tokio::test]
async fn its_hooks_reach_the_daemon_and_name_its_conversation() {
    let c = Codex::new().await;

    let id = c.start_as(Some("fix it"), None).await.unwrap();

    c.f.until_state(id, SessionState::Working).await;
    until("the conversation to be recorded", || {
        c.f.record(id).unwrap().body.conversation.is_some()
    })
    .await;
}

#[tokio::test]
async fn a_start_leaves_claudes_own_files_alone() {
    let c = Codex::new().await;

    let id = c.start().await;

    assert!(!c.f.settings_file(id).exists());
    assert!(!c.f.claude_json().exists());
    let own = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let name = format!("foundry-{id}.config.toml");
    assert!(!own.join(".codex").join(name).exists());
}

#[tokio::test]
async fn the_profile_trusts_the_resolved_worktree_and_no_other_folder() {
    let c = Codex::new().await;
    let link = c.f.data.path().join("link");
    std::os::unix::fs::symlink(c.f.worktree.path(), &link).unwrap();

    let id = c.start_in(&link, None, None, None).await.unwrap();

    let table = c.table(id);
    let resolved = c.f.worktree.path().canonicalize().unwrap();
    let mut trusted = toml::Table::new();
    trusted.insert("trust_level".into(), "trusted".into());
    let mut projects = toml::Table::new();
    projects.insert(resolved.to_string_lossy().into_owned(), trusted.into());
    assert_eq!(table["projects"], projects.into());
    assert!(!table.contains_key("model_reasoning_effort"));
}

#[tokio::test]
async fn the_profile_is_private_and_holds_the_effort_and_the_sessions_hooks() {
    let c = Codex::new().await;

    let id = c.start().await;

    let mode = std::fs::metadata(c.profile(id))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let table = c.table(id);
    assert_eq!(table["model_reasoning_effort"].as_str(), Some("high"));
    assert_eq!(table["approval_policy"].as_str(), Some("never"));
    assert_eq!(table["sandbox_mode"].as_str(), Some("danger-full-access"));
    let stop = table["hooks"]["Stop"][0]["hooks"][0]["command"].as_str();
    assert!(
        stop.unwrap()
            .contains(&*c.f.curl_file(id).to_string_lossy())
    );
}

#[tokio::test]
async fn the_instructions_are_the_lessons_of_the_machines_skills() {
    let c = Codex::new().await;
    let skill = c.f.home.path().join(".claude/skills/release-check");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: release-check\ndescription: d\n---\n",
    )
    .unwrap();
    let home = c.f.home.path().to_path_buf();
    let _ = c.f.sessions.inner.git_home.set(home);

    let id = c.start().await;

    let folder = crate::skills::folder(c.f.data.path(), id);
    let wanted = crate::lessons::lessons_prompt(&folder.canonicalize().unwrap());
    assert_eq!(
        c.table(id)["developer_instructions"].as_str(),
        Some(wanted.as_str())
    );
    let seen = seen(&c.f, id).await;
    assert!(!args(&seen).contains(&"--add-dir"), "{seen}");
}

#[tokio::test]
async fn a_long_first_message_is_read_from_a_private_file() {
    let c = Codex::new().await;

    let id = c.start_as(Some("one\ntwo"), None).await.unwrap();

    let seen = seen(&c.f, id).await;
    let last = *args(&seen).last().unwrap();
    let file = last
        .strip_prefix("Read the file ")
        .and_then(|rest| rest.strip_suffix(" and follow it."))
        .unwrap_or_else(|| panic!("{seen}"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "one\ntwo");
    let mode = std::fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(seen.matches("PROMPT=").count(), 1, "{seen}");
}

#[tokio::test]
async fn a_key_is_in_the_environment_and_the_given_file_only() {
    for (url, base_url) in [
        (None, "https://api.openai.com/v1"),
        (Some("https://own.example/v1"), "https://own.example/v1"),
    ] {
        let c = Codex::new().await;

        let id = c.start_as(Some("fix it"), Some(key(url))).await.unwrap();

        let seen = seen(&c.f, id).await;
        assert!(
            seen.contains(&format!("FOUNDRY_PROVIDER_KEY={SECRET}")),
            "{seen}"
        );
        let given = std::fs::read_to_string(c.f.given_file(id)).unwrap();
        assert!(given.contains(SECRET), "{given}");
        assert!(!given.contains(&c.f.key));
        let profile = std::fs::read_to_string(c.profile(id)).unwrap();
        assert!(!profile.contains(SECRET));
        assert!(!c.command(id).contains(SECRET));
        let table = c.table(id);
        assert_eq!(table["model_provider"].as_str(), Some("foundry"));
        assert_eq!(
            table["model_providers"]["foundry"]["base_url"].as_str(),
            Some(base_url)
        );
        let record = c.f.record(id).unwrap().body;
        assert!(!serde_json::to_string(&record).unwrap().contains(SECRET));
    }
}

#[tokio::test]
async fn a_key_is_hidden_from_the_start_and_after_a_restart() {
    let c = Codex::new().await;
    let id = c.start_as(None, Some(key(None))).await.unwrap();
    assert_eq!(c.held(id), [SECRET]);
    assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
    let account = AccountId(ACCOUNT.parse().unwrap());
    c.f.inner.remove(&key_name(account)).unwrap();
    assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
    c.f.sessions.inner.live.lock().unwrap().remove(&id);
    c.f.secrets.release(&id.to_string());
    assert!(!c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));

    c.f.sessions.adopt().await;

    assert_eq!(c.held(id), [SECRET]);
    assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
}

#[tokio::test]
async fn a_start_whose_profile_cannot_be_written_never_runs_codex() {
    let c = Codex::new().await;
    std::fs::set_permissions(c.home.path(), std::fs::Permissions::from_mode(0o500)).unwrap();

    let refused = c.start_as(None, Some(key(None))).await;

    std::fs::set_permissions(c.home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let said = refused.unwrap_err().to_string();
    assert!(said.contains("config.toml"), "{said}");
    assert!(!said.contains(SECRET));
    assert_eq!(session_records(&c.f.store, c.f.me), 0);
    let left = std::fs::read_dir(c.f.data.path().join("sessions"))
        .unwrap()
        .count();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_start_whose_profile_is_gone_at_the_launch_never_runs_codex() {
    let c = Arc::new(Codex::new().await);
    let held = c.f.sessions.inner.launch_gate.lock().await;
    let started = tokio::spawn({
        let c = c.clone();
        async move { c.start_as(None, None).await }
    });
    until("the profile to be written", || c.profiles() == 1).await;
    for entry in std::fs::read_dir(c.home.path()).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }

    drop(held);

    let said = started.await.unwrap().unwrap_err().to_string();
    assert!(said.contains("config.toml"), "{said}");
    assert_eq!(session_records(&c.f.store, c.f.me), 0);
    assert!(lock(&c.f.sessions.inner.live).is_empty());
}

#[tokio::test]
async fn a_start_that_fails_at_the_launch_leaves_no_profile() {
    let c = Arc::new(Codex::new().await);
    let held = c.f.sessions.inner.launch_gate.lock().await;
    let started = tokio::spawn({
        let c = c.clone();
        async move { c.start_as(None, None).await }
    });
    until("the profile to be written", || c.profiles() == 1).await;
    std::fs::remove_dir_all(c.f.worktree.path()).unwrap();

    drop(held);

    started.await.unwrap().unwrap_err();
    assert_eq!(c.profiles(), 0);
}

#[tokio::test]
async fn the_profile_outlives_its_session_and_goes_when_the_session_is_forgotten() {
    let c = Codex::new().await;

    let id = c.settled(None).await;

    assert!(c.profile(id).exists());
    let forgot = c.f.sessions.forget_settled(id).await.unwrap();
    assert_eq!(forgot, Forgot::Done);
    assert!(!c.profile(id).exists());
}

#[tokio::test]
async fn the_profile_stays_while_its_settled_record_is_only_cleared() {
    let c = Codex::new().await;
    let id = c.settled(None).await;
    let missing = c.f.data.path().join("gone.jsonl");
    c.rewrite(id, |body| {
        body.transcript = Some(missing.to_string_lossy().into_owned());
    });

    let outcome = c.resumed(id).await;

    assert!(matches!(outcome, Ok(Unsettled::Gone)), "{outcome:?}");
    let record = c.f.record(id).unwrap();
    assert!(!record.deleted);
    assert_eq!(record.body.conversation, None);
    assert!(c.profile(id).exists());
}

#[tokio::test]
async fn the_profile_outlives_a_session_that_had_no_conversation() {
    let c = Codex::new().await;
    let id = c.start().await;
    seen(&c.f, id).await;
    assert!(c.profile(id).exists());

    c.f.enter(id).await;

    c.f.until_state(id, SessionState::Finished).await;
    until("the session's files to go", || c.f.files_gone(id)).await;
    let record = c.f.record(id).unwrap();
    assert!(!record.deleted);
    assert_eq!(record.body.conversation, None);
    assert!(c.profile(id).exists());
}

#[tokio::test]
async fn a_restarted_daemon_removes_only_the_profiles_with_no_record() {
    let c = Codex::new().await;
    let account = c.f.data.path().join("accounts").join("one");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(c.f.data.path().join("accounts").join("a file"), "").unwrap();
    let write = |name: String| {
        let path = account.join(name);
        std::fs::write(&path, PROFILE).unwrap();
        path
    };
    let of = |id: SessionId| write(format!("foundry-{id}.config.toml"));
    let kept = c.ended();
    let forgotten = c.ended();
    let unprompted = Session {
        conversation: None,
        ..c.ended()
    };
    let [starting, idle] = [SessionState::Starting, SessionState::Idle].map(|state| Session {
        conversation: None,
        state,
        terminal: c.running_terminal(),
        ..c.ended()
    });
    let removed = [of(SessionId::random()), of(forgotten.id)];
    let left = [
        of(kept.id),
        of(unprompted.id),
        of(starting.id),
        of(idle.id),
        write("config.toml".into()),
        write("foundry-mine.config.toml".into()),
        write(format!("{}.config.toml", SessionId::random())),
    ];
    super::unsettle::put(&c.f, c.f.me, true, forgotten);
    for body in [kept, unprompted, starting, idle] {
        super::unsettle::put(&c.f, c.f.me, false, body);
    }

    c.f.sessions.adopt().await;

    for path in removed {
        assert!(!path.exists(), "{} is left", path.display());
    }
    for path in left {
        assert!(path.exists(), "{} is gone", path.display());
    }
}

#[tokio::test]
async fn a_restarted_daemon_keeps_the_profile_of_a_session_it_cannot_read() {
    let c = Codex::new().await;
    let account = c.f.data.path().join("accounts").join("one");
    std::fs::create_dir_all(&account).unwrap();
    let [unread, orphan] = [(); 2].map(|()| {
        let id = SessionId::random();
        let path = account.join(format!("foundry-{id}.config.toml"));
        std::fs::write(&path, PROFILE).unwrap();
        (id, path)
    });
    super::unsettle::put(
        &c.f,
        c.f.me,
        false,
        Session {
            id: unread.0,
            ..c.ended()
        },
    );
    let db = rusqlite::Connection::open(c.f.data.path().join("foundry.db")).unwrap();
    let spoilt = db
        .execute(
            "UPDATE records SET record = json_set(record, '$.body.state', 'a-newer-builds') \
                 WHERE kind = 'session' AND id = ?1",
            [unread.0.to_string()],
        )
        .unwrap();
    assert_eq!(spoilt, 1);

    c.f.sessions.adopt().await;

    assert!(unread.1.exists());
    assert!(!orphan.1.exists());
}

#[tokio::test]
async fn a_started_session_reads_its_hooks_as_codexs_before_any_restart() {
    use super::codex_hooks::{INTERRUPT, PERMISSION, PROMPT, SESSION_END, payload, post};

    let c = Codex::new().await;
    let id = c.start().await;
    seen(&c.f, id).await;

    for (fixture, state) in [
        (PROMPT, SessionState::Working),
        (PERMISSION, SessionState::WaitingForYou),
        (INTERRUPT, SessionState::Idle),
        (SESSION_END, SessionState::Idle),
    ] {
        assert_eq!(post(&c.f, id, &payload(fixture)).await, state, "{fixture}");
    }
}

#[tokio::test]
async fn the_profile_goes_when_its_settled_record_expires() {
    let c = Codex::new().await;
    let id = c.settled(None).await;
    let terminal = c.f.record(id).unwrap().body.terminal;
    c.f.terminals.close(terminal).await.unwrap();
    c.f.sessions.expire_settled().await;
    assert!(c.profile(id).exists());
    c.rewrite(id, |body| body.since = Some(1));

    c.f.sessions.expire_settled().await;

    assert!(c.f.record(id).unwrap().deleted);
    assert!(!c.profile(id).exists());
}

#[tokio::test]
async fn a_resume_stays_on_codex_on_its_account_with_its_profile_written_again() {
    let c = Codex::new().await;
    let old = c.settled(None).await;
    c.rewrite(old, |body| body.transcript = None);
    let conversation = c.f.record(old).unwrap().body.conversation.unwrap();

    let outcome = c.resumed(old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = c.replacement(old);
    assert_eq!(new.provider, Provider::Codex);
    assert_eq!(new.account, Some(c.account(None)));
    let seen = seen(&c.f, new.id).await;
    let profile = format!("foundry-{}", new.id);
    assert_eq!(
        args(&seen),
        [
            "resume",
            "-p",
            &profile,
            "-m",
            MODEL,
            "--no-daemon",
            "--dangerously-bypass-hook-trust",
            &conversation,
        ]
    );
    assert_eq!(
        c.table(new.id)["model_reasoning_effort"].as_str(),
        Some("high")
    );
    assert!(!c.profile(old).exists());
}

mod unasked {
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::units::EpochMs;

    use super::*;

    async fn assert_never_asks(c: &Codex, id: SessionId) {
        let table = c.table(id);
        assert_eq!(table["approval_policy"].as_str(), Some("never"));
        assert_eq!(table["sandbox_mode"].as_str(), Some("danger-full-access"));
        assert!(!table.contains_key("default_permissions"));
        let seen = seen(&c.f, id).await;
        assert!(
            seen.contains("ARG=--dangerously-bypass-hook-trust"),
            "{seen}"
        );
        assert!(!seen.contains("ARG=--sandbox"), "{seen}");
        assert!(
            !seen.contains("ARG=--dangerously-bypass-approvals-and-sandbox"),
            "{seen}"
        );
    }

    async fn assert_start_and_resume_never_ask(key: Option<codex::Key>) {
        let c = Codex::new().await;
        let old = c.settled(key).await;
        assert_never_asks(&c, old).await;
        c.rewrite(old, |body| body.transcript = None);

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        assert_never_asks(&c, c.replacement(old).id).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_a_subscription_never_ask() {
        assert_start_and_resume_never_ask(None).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_a_key_never_ask() {
        assert_start_and_resume_never_ask(Some(key(None))).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_an_endpoint_never_ask() {
        assert_start_and_resume_never_ask(Some(key(Some("https://own.example/v1")))).await;
    }

    #[tokio::test]
    async fn a_start_from_a_schedule_is_refused_before_it_writes_a_profile() {
        let c = Codex::new().await;
        let choice = StartChoice {
            provider: Provider::Codex,
            account: Some(c.account(None).identity),
            origin: Some(Origin::Scheduled {
                schedule: ScheduleId(uuid::Uuid::from_u128(0xc0de_c5e6)),
                slot: EpochMs(1_766_400_000_000),
            }),
            ..StartChoice::default()
        };

        let refused =
            c.f.sessions
                .start_chosen(c.workspace, c.f.worktree.path(), MODEL, None, &choice)
                .await;

        match refused {
            Err(SessionError::Refused(why)) => {
                assert_eq!(why, "A Codex session cannot start from a schedule.");
            }
            other => panic!("not refused: {other:?}"),
        }
        assert_eq!(c.profiles(), 0);
        assert_eq!(session_records(&c.f.store, c.f.me), 0);
    }
}

#[tokio::test]
async fn a_key_sessions_resume_needs_its_key() {
    let c = Codex::new().await;
    let old = c.settled(Some(key(None))).await;
    c.rewrite(old, |body| body.transcript = None);

    let secret = key_name(AccountId(ACCOUNT.parse().unwrap()));
    c.f.inner.remove(&secret).unwrap();

    let refused = c.resumed(old).await;
    assert!(
        matches!(
            refused,
            Err(SessionError::Account {
                reason: "account_removed",
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(c.profiles(), 1);
    c.f.inner.set(&secret, SECRET).unwrap();
    let outcome = c.resumed(old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let seen = seen(&c.f, c.replacement(old).id).await;
    assert!(seen.contains(&format!("FOUNDRY_PROVIDER_KEY={SECRET}")));
}

#[tokio::test]
async fn a_codex_session_with_no_account_is_not_resumed() {
    let c = Codex::new().await;
    let (old, resume) = c.ended_with_profile(|body| body.account = None);

    let refused =
        c.f.sessions
            .start_resumed(c.f.worktree.path(), &resume)
            .await;

    assert!(
        matches!(refused, Err(SessionError::Refused(_))),
        "{refused:?}"
    );
    c.assert_left_alone(&old);
}

#[tokio::test]
async fn a_factory_resume_reads_the_provider_from_the_old_session() {
    let c = Codex::new().await;
    let old = c.settled(None).await;
    c.rewrite(old, |body| {
        body.transcript = None;
        body.run = Some(RunId::new("acme/web", 7, 1).unwrap());
    });
    let again = RunId::new("acme/web", 7, 2).unwrap();
    let given = Arc::new(Mutex::new(None));
    let kept = given.clone();

    let outcome =
        c.f.sessions
            .resume_factory(old, again, no_restore, |resume| async move {
                *kept.lock().unwrap() = Some(resume.provider);
                Err::<(SessionId, TerminalId), _>(SessionError::Ended)
            })
            .await;

    assert!(outcome.is_err());
    assert_eq!(*given.lock().unwrap(), Some(Provider::Codex));
}

#[tokio::test]
async fn a_restarted_daemon_gives_a_codex_session_no_gateway_key() {
    let c = Codex::new().await;
    let id = c.start().await;
    std::fs::remove_file(c.f.given_file(id)).unwrap();
    c.f.sessions.inner.live.lock().unwrap().remove(&id);

    c.f.sessions.adopt().await;

    let given = std::fs::read_to_string(c.f.given_file(id)).unwrap_or_default();
    assert!(!given.contains(&c.f.key), "{given}");
    assert!(c.f.sessions.inner.live(id).is_some());
}
