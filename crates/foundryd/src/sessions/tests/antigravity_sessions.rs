use foundry_proto::away::TrailEvent;
use foundry_proto::factory::Provider;
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::super::brief::StepKind;
use super::super::told::{Heard, Tell};
use super::unsettle::{ended, put};
use super::*;

const DONE: &str = "script-done";
const SHOWN: &str = "- print_args
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: GEMINI_API_KEY
- print_env: SSH_CONNECTION
- print: script-done
- wait_line: never
";
const APPROVAL: &str = "- wait_prompt
- wait_line: go
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
";
const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0x00a6_7e57));
const SLOT: EpochMs = EpochMs(1_766_400_000_000);

struct Agy {
    f: Fixture,
    held: Option<HeldClock>,
}

struct HeldClock {
    _until_dropped: std::sync::mpsc::Sender<()>,
}

impl HeldClock {
    fn new() -> Self {
        let (sender, dropped) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || dropped.recv_timeout(WAIT * 3));
        Self {
            _until_dropped: sender,
        }
    }
}

impl Agy {
    async fn new(script: &str) -> Self {
        let agy = Agy {
            f: Fixture::new(script).await,
            held: None,
        };
        let auth = agy.f.home.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&auth).unwrap();
        std::fs::write(auth.join("fake-auth-status.json"), r#"{"loggedIn": true}"#).unwrap();
        agy.runs("");
        agy
    }

    async fn on_a_held_clock(script: &str) -> Self {
        let held = HeldClock::new();
        Agy {
            held: Some(held),
            ..Self::new(script).await
        }
    }

    async fn until_state(&self, id: SessionId, want: SessionState) {
        until_paused(&format!("the session to be {want:?}"), || {
            self.f.state(id) == Some(want)
        })
        .await;
    }

    fn runs(&self, before: &str) {
        std::fs::write(
            self.f.data.path().join("agy.sh"),
            format!(
                "{before}\nexec env HOME='{}' '{}' agy --script '{}' \"$@\"\n",
                self.f.home.path().display(),
                fake_agent().display(),
                self.f.data.path().join("script.yaml").display(),
            ),
        )
        .unwrap();
    }

    async fn start(&self, prompt: Option<&str>) -> SessionId {
        self.start_as(prompt, StartChoice::default()).await.unwrap()
    }

    async fn start_as(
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
                &StartChoice {
                    provider: Provider::Antigravity,
                    ..choice
                },
            )
            .await
    }

    fn folder(&self, id: SessionId) -> PathBuf {
        let data = self.f.data.path().canonicalize().unwrap();
        data.join("agy").join(id.to_string())
    }

    fn folders(&self) -> usize {
        std::fs::read_dir(self.f.data.path().join("agy")).map_or(0, Iterator::count)
    }

    fn with_folder(&self, id: SessionId) -> PathBuf {
        let folder = self.folder(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("settings.json"), "{}").unwrap();
        folder
    }

    fn ended(&self) -> Session {
        Session {
            provider: Provider::Antigravity,
            transcript: None,
            ..ended(&self.f)
        }
    }

    fn journal(&self, id: SessionId) -> String {
        std::fs::read_to_string(self.folder(id).join("events.jsonl")).unwrap_or_default()
    }

    async fn journaled(&self, id: SessionId, marker: &str) {
        until_paused(&format!("{marker} in the journal"), || {
            self.journal(id).contains(marker)
        })
        .await;
    }

    async fn types(&self, id: SessionId, line: &str) {
        let terminal = self.f.record(id).unwrap().body.terminal;
        self.f
            .terminals
            .input(terminal, Bytes::from(format!("{line}\n")))
            .await
            .unwrap();
    }

    async fn printed(&self, id: SessionId, marker: &str) -> String {
        let terminal = self.f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = self.f.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, |seen| seen.contains(marker)).await
    }

    async fn loses_posts(&mut self) {
        self.f.server.abort();
        let _ = (&mut self.f.server).await;
    }

    async fn restarted(&mut self) {
        self.stopped();
        self.f.sessions.adopt().await;
    }

    fn stopped(&mut self) {
        let config = self.f.sessions.inner.config.clone();
        let next = Sessions::new(
            self.f.me,
            self.f.store.clone(),
            self.f.terminals.clone(),
            self.f.data.path(),
            config,
        )
        .with_secrets(self.f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        drop(std::mem::replace(&mut self.f.sessions, next));
    }

    fn unwritten(&self) -> usize {
        lock(&self.f.store).failing(Op::Apply("session"))
    }

    fn unreadable_record(&self, id: SessionId) {
        rusqlite::Connection::open(self.f.data.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO records (kind, id, owner, version, record) \
                     VALUES ('session', ?1, ?2, 1000000, '{\"from\":\"a newer build\"}')",
                rusqlite::params![id.to_string(), self.f.me.to_string()],
            )
            .unwrap();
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

    fn events(&self) -> Vec<TrailEvent> {
        lock(&self.f.store)
            .slot_events(SCHEDULE, SLOT)
            .unwrap()
            .into_iter()
            .map(|held| held.body.event)
            .collect()
    }
}

fn arguments(seen: &str) -> Vec<&str> {
    seen.lines()
        .filter_map(|line| line.trim().strip_prefix("ARG="))
        .collect()
}

fn after<'a>(arguments: &[&'a str], flag: &str) -> Option<&'a str> {
    let at = arguments.iter().position(|argument| *argument == flag)?;
    arguments.get(at + 1).copied()
}

async fn a_minute_passes(agy: &Agy, id: SessionId, want: SessionState) {
    assert!(agy.held.is_some());
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(60)).await;
    agy.until_state(id, want).await;
}

mod refusals {
    use super::*;

    const MISSING: &str = "Antigravity is not installed on vps.";
    const OLD: &str = "Antigravity CLI on vps is 1.6.3. Foundry needs 1.6.4 or later. \
                           Run `agy update` there.";
    const SIGNED_OUT: &str = "Antigravity is not signed in on vps.";

    pub(super) const PRINTS_OLD: &str = "[ \"$1\" = --version ] && echo 'agy 1.6.3' && exit 0";
    const IS_SIGNED_OUT: &str = "[ \"$1\" = login ] && exit 1";

    async fn named(script: &str) -> Agy {
        let agy = Agy::new(script).await;
        {
            let mut store = agy.f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines = vec![Machine {
                id: agy.f.me,
                name: "vps".into(),
                address: "127.0.0.1:1".into(),
                key: Default::default(),
            }];
            store.apply_settings(settings).unwrap();
        }
        agy
    }

    pub(super) fn with_no_agy(agy: &mut Agy) {
        let config = Config {
            agy: vec!["agy-that-is-nowhere".into()],
            grok: vec!["grok".into()],
            foundryd: built("foundryd"),
            codex: Vec::new(),
            claude: Vec::new(),
            claude_json: agy.f.claude_json(),
            hook_port: agy.f.port,
            gateway_url: None,
            sandbox: None,
        };
        agy.f.sessions = Sessions::new(
            agy.f.me,
            agy.f.store.clone(),
            agy.f.terminals.clone(),
            agy.f.data.path(),
            config,
        );
    }

    async fn start_refused(agy: &Agy, words: &str) {
        let refused = agy.start_as(Some("fix it"), StartChoice::default()).await;

        match refused {
            Err(SessionError::Refused(said)) => assert_eq!(said, words),
            other => panic!("not refused: {other:?}"),
        }
        assert_eq!(agy.folders(), 0);
        assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
        assert!(lock(&agy.f.sessions.inner.live).is_empty());
        let left = std::fs::read_dir(agy.f.data.path().join("sessions"));
        assert_eq!(left.map_or(0, Iterator::count), 0);
    }

    async fn resume_refused(agy: &Agy, words: &str) {
        let old = agy.ended();
        let folder = agy.with_folder(old.id);
        let old = put(&agy.f, agy.f.me, false, old);

        let refused = super::super::resume_on_its_account::resumed(&agy.f, old).await;

        match refused {
            Err(SessionError::Refused(said)) => assert_eq!(said, words),
            other => panic!("not refused: {other:?}"),
        }
        assert!(super::super::resume_on_its_account::replacement(&agy.f, old).is_none());
        assert!(folder.join("settings.json").is_file());
        assert_eq!(agy.folders(), 1);
    }

    #[tokio::test]
    async fn a_machine_with_no_agy_refuses_a_start_and_a_resume() {
        let mut agy = named(SHOWN).await;
        with_no_agy(&mut agy);
        start_refused(&agy, MISSING).await;
        resume_refused(&agy, MISSING).await;
    }

    #[tokio::test]
    async fn an_older_agy_refuses_a_start_and_a_resume_before_its_sign_in_is_looked_at() {
        let agy = named(SHOWN).await;
        agy.runs(&format!("{PRINTS_OLD}\n{IS_SIGNED_OUT}"));
        start_refused(&agy, OLD).await;
        resume_refused(&agy, OLD).await;
    }

    #[tokio::test]
    async fn a_signed_out_agy_refuses_a_start_and_a_resume() {
        let agy = named(SHOWN).await;
        agy.runs(IS_SIGNED_OUT);
        start_refused(&agy, SIGNED_OUT).await;
        resume_refused(&agy, SIGNED_OUT).await;
    }

    #[tokio::test]
    async fn each_start_asks_again() {
        let agy = named(SHOWN).await;
        agy.runs(IS_SIGNED_OUT);
        start_refused(&agy, SIGNED_OUT).await;

        agy.runs("");
        let id = agy.start(Some("fix it")).await;

        agy.printed(id, DONE).await;
    }

    #[tokio::test]
    async fn a_version_or_a_sign_in_that_is_not_known_refuses_nothing() {
        let unknown = [
            "[ \"$1\" = --version ] && exit 3",
            "[ \"$1\" = --version ] && echo 'agy, built today' && exit 0",
            "[ \"$1\" = login ] && exit 3",
        ];
        for before in unknown {
            let agy = named(SHOWN).await;
            agy.runs(before);

            let id = agy.start(Some("fix it")).await;

            agy.printed(id, DONE).await;
        }
    }

    #[tokio::test]
    async fn a_start_goes_ahead_once_the_version_has_taken_its_ten_seconds() {
        let agy = Agy::on_a_held_clock(SHOWN).await;
        let asked = agy.f.data.path().join("asked");
        agy.runs(&format!(
            "[ \"$1\" = --version ] && touch '{}' && exec sleep 61.358",
            asked.display()
        ));
        tokio::time::pause();
        let ask = async {
            until_paused("the version to be asked", || asked.exists()).await;
            tokio::time::advance(crate::antigravity::VERSION_WITHIN).await;
            tokio::time::resume();
        };

        let start = tokio::time::timeout(WAIT * 2, agy.start(Some("fix it")));
        let (id, ()) = tokio::join!(start, ask);

        agy.printed(id.expect("a start"), DONE).await;
    }
}

#[tokio::test]
async fn a_resume_gets_no_lessons_also_with_a_hub() {
    let agy = Agy::new(SHOWN).await;
    let skill = agy.f.home.path().join(".claude/skills/triage");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
    let home = agy.f.home.path().to_path_buf();
    assert!(agy.f.sessions.inner.git_home.set(home).is_ok());
    let old = put(&agy.f, agy.f.me, false, agy.ended());

    let outcome = super::resume_on_its_account::resumed(&agy.f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = super::resume_on_its_account::replacement(&agy.f, old).unwrap();
    let folder = agy.folder(new.body.id);
    assert!(folder.join("settings.json").is_file());
    assert!(!folder.join("lessons.json").exists());
    assert!(!crate::skills::folder(agy.f.data.path(), new.body.id).exists());
}

#[tokio::test]
async fn a_start_runs_agy_on_its_own_folder_and_names_no_account() {
    let agy = Agy::new(SHOWN).await;

    let id = agy.start(Some("fix it")).await;

    let body = agy.f.record(id).unwrap().body;
    assert_eq!(body.provider, Provider::Antigravity);
    assert_eq!(body.account, None);
    assert_eq!(body.model, MODEL);
    let folder = agy.folder(id);
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let seen = agy.printed(id, DONE).await;
    let arguments = arguments(&seen);
    let path = folder.to_string_lossy();
    assert_eq!(after(&arguments, "--add-dir"), Some(&*path));
    assert_eq!(after(&arguments, "--model"), Some(MODEL));
    assert_eq!(after(&arguments, "--conversation"), None);
    assert_eq!(after(&arguments, "-i"), Some("fix it"));
    assert_eq!(
        after(&arguments, "--settings"),
        Some(&*format!("{path}/settings.json"))
    );
}

#[tokio::test]
async fn on_a_machine_with_a_gateway_nothing_of_it_reaches_the_session() {
    let agy = Agy::new(SHOWN).await;

    let id = agy.start(Some("fix it")).await;

    let seen = agy.printed(id, DONE).await;
    for name in [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "GEMINI_API_KEY",
    ] {
        assert!(seen.contains(&format!("{name} unset")), "{seen}");
    }
    let command = super::key_accounts::command(&agy.f, id);
    assert!(!command.contains(&agy.f.key));
    assert!(!command.contains("127.0.0.1:9/gateway"), "{command}");
    let given = std::fs::read_to_string(agy.f.given_file(id)).unwrap();
    assert!(!given.contains(&agy.f.key));
    let live = agy.f.sessions.inner.live(id).unwrap();
    assert_eq!(live.given, Vec::<String>::new());
    assert!(!agy.f.settings_file(id).exists());
    for file in std::fs::read_dir(agy.folder(id)).unwrap() {
        let path = file.unwrap().path();
        let held = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!held.contains(&agy.f.key), "{}", path.display());
        assert!(!held.contains("127.0.0.1:9"), "{}", path.display());
    }
}

#[tokio::test]
async fn the_ssh_variable_is_set_only_when_agy_is_signed_in_with_it() {
    let agy = Agy::new(SHOWN).await;
    let id = agy.start(Some("fix it")).await;
    let seen = agy.printed(id, DONE).await;
    assert!(seen.contains("SSH_CONNECTION unset"), "{seen}");
    if !cfg!(target_os = "linux") {
        return;
    }

    agy.runs("[ \"$1\" = login ] && [ -z \"$SSH_CONNECTION\" ] && exit 1");
    let id = agy.start(Some("fix it")).await;

    let seen = agy.printed(id, DONE).await;
    assert!(seen.contains("SSH_CONNECTION=1"), "{seen}");
}

#[tokio::test]
async fn the_lessons_of_the_hub_are_given_as_for_a_manual_claude_session() {
    let agy = Agy::new(SHOWN).await;
    let skill = agy.f.home.path().join(".claude/skills/triage");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
    let _ = agy
        .f
        .sessions
        .inner
        .git_home
        .set(agy.f.home.path().to_path_buf());

    let id = agy.start(Some("fix it")).await;

    let skills = crate::skills::folder(agy.f.data.path(), id);
    let wanted = crate::lessons::lessons_prompt(&skills.canonicalize().unwrap());
    let held = std::fs::read_to_string(agy.folder(id).join("lessons.json")).unwrap();
    let held: serde_json::Value = serde_json::from_str(&held).unwrap();
    assert!(
        held.to_string()
            .contains(json!(wanted).to_string().trim_matches('"')),
        "{held}"
    );
}

#[tokio::test]
async fn a_resume_passes_the_conversation_and_gets_a_new_folder_and_no_account() {
    let agy = Agy::new(SHOWN).await;
    let old = agy.ended();
    let old_folder = agy.with_folder(old.id);
    let old = put(&agy.f, agy.f.me, false, old);

    let outcome = super::resume_on_its_account::resumed(&agy.f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = super::resume_on_its_account::replacement(&agy.f, old).unwrap();
    assert_eq!(new.owner, agy.f.me);
    assert_eq!(new.body.provider, Provider::Antigravity);
    assert_eq!(new.body.account, None);
    assert_ne!(new.body.id, old);
    assert!(agy.folder(new.body.id).join("settings.json").is_file());
    assert!(!old_folder.exists());
    let seen = agy.printed(new.body.id, DONE).await;
    let arguments = arguments(&seen);
    assert_eq!(after(&arguments, "--conversation"), Some("conv-a"));
    assert_eq!(after(&arguments, "-i"), None);
    let folder = agy.folder(new.body.id);
    assert_eq!(
        after(&arguments, "--add-dir"),
        Some(&*folder.to_string_lossy())
    );
}

#[tokio::test]
async fn a_start_whose_folder_cannot_be_written_leaves_nothing() {
    let agy = Agy::new(SHOWN).await;
    std::fs::write(agy.f.data.path().join("agy"), "in the way").unwrap();

    let refused = agy.start_as(Some("x"), StartChoice::default()).await;

    assert!(refused.is_err());
    assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
    assert!(lock(&agy.f.sessions.inner.live).is_empty());
    let left = std::fs::read_dir(agy.f.data.path().join("sessions"))
        .unwrap()
        .count();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_start_whose_terminal_cannot_open_leaves_no_folder_and_no_live_session() {
    let agy = Arc::new(Agy::new(SHOWN).await);
    let gate = agy.f.sessions.inner.launch_gate.lock().await;
    let starting = agy.clone();
    let start =
        tokio::spawn(async move { starting.start_as(Some("x"), StartChoice::default()).await });
    until("the session's folder or a refusal", || {
        start.is_finished() || agy.folders() == 1
    })
    .await;
    assert_eq!(agy.folders(), 1);
    std::fs::remove_dir_all(agy.f.worktree.path()).unwrap();
    drop(gate);

    assert!(start.await.unwrap().is_err());

    assert_eq!(agy.folders(), 0);
    assert!(lock(&agy.f.sessions.inner.live).is_empty());
    assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
}

#[tokio::test]
async fn an_ended_session_keeps_its_folder_until_it_is_forgotten() {
    let agy = Agy::new("- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n").await;
    let id = agy.start(Some("fix it")).await;
    agy.f.until_state(id, SessionState::Finished).await;
    until("the session's files to go", || agy.f.files_gone(id)).await;
    assert!(agy.folder(id).is_dir());

    let forgot = agy.f.sessions.forget_settled(id).await.unwrap();

    assert_eq!(forgot, Forgot::Done);
    assert!(!agy.folder(id).exists());
}

#[tokio::test]
async fn an_expired_session_takes_its_folder_with_it() {
    let agy = Agy::new(SHOWN).await;
    let expired = Session {
        since: Some(1),
        ..agy.ended()
    };
    let kept = agy.ended();
    let [gone, left] = [expired.id, kept.id].map(|id| agy.with_folder(id));
    for body in [expired, kept] {
        put(&agy.f, agy.f.me, false, body);
    }

    agy.f.sessions.expire_settled().await;

    assert!(!gone.exists());
    assert!(left.is_dir());
}

#[tokio::test]
async fn a_restarted_daemon_removes_only_the_folders_with_no_record() {
    let mut agy = Agy::new(APPROVAL).await;
    let live = agy.start(Some("fix it")).await;
    agy.journaled(live, "PreInvocation").await;
    let kept = agy.ended();
    let forgotten = agy.ended();
    let left = agy.with_folder(kept.id);
    let gone = [
        agy.with_folder(forgotten.id),
        agy.with_folder(SessionId::random()),
    ];
    let not_ours = agy.f.data.path().join("agy").join("notes");
    std::fs::create_dir_all(&not_ours).unwrap();
    put(&agy.f, agy.f.me, false, kept);
    put(&agy.f, agy.f.me, true, forgotten);

    agy.loses_posts().await;
    agy.restarted().await;

    for folder in gone {
        assert!(!folder.exists(), "{} is left", folder.display());
    }
    for folder in [left, not_ours, agy.folder(live)] {
        assert!(folder.is_dir(), "{} is gone", folder.display());
    }
}

#[tokio::test(start_paused = true)]
async fn an_approval_waits_for_the_person_and_its_answer_works_then_goes_idle() {
    let agy = Agy::on_a_held_clock(
        "- wait_prompt
- approval: touch it
- wait_line: go
- stop: {last_assistant_message: All done.}
- wait_line: never
",
    )
    .await;
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::WaitingForYou).await;
    assert_eq!(agy.said(id), None);

    agy.types(id, "y").await;
    agy.until_state(id, SessionState::Working).await;
    agy.types(id, "go").await;
    agy.until_state(id, SessionState::Idle).await;

    until_paused("the last message", || {
        agy.said(id).as_deref() == Some("All done.")
    })
    .await;
    let brief = agy.f.sessions.briefs().get(&id).cloned().unwrap();
    assert_eq!(brief.title.as_deref(), Some("fix it"));
    assert_eq!(agy.count(id, StepKind::Prompt), 1);
    assert_eq!(agy.count(id, StepKind::Tool), 1);
    assert_eq!(agy.count(id, StepKind::Done), 1);
    let body = agy.f.record(id).unwrap().body;
    let conversation = body.conversation.unwrap();
    assert!(agy.journal(id).contains(&conversation));
    assert_eq!(body.account, None);
}

#[tokio::test(start_paused = true)]
async fn an_approval_whose_post_is_lost_shows_within_a_minute_while_the_terminal_prints() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    agy.runs("[ \"$1\" = login ] || (while kill -0 $$; do echo tick; sleep 0.2; done) &");
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;

    agy.types(id, "go").await;
    agy.journaled(id, r#""tool_confirmation_pending":true"#)
        .await;
    assert_eq!(agy.f.state(id), Some(SessionState::Working));

    a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
    agy.printed(id, "tick").await;
    assert_eq!(agy.f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test(start_paused = true)]
async fn an_idle_whose_post_is_lost_shows_within_a_minute() {
    let mut agy =
        Agy::on_a_held_clock("- wait_prompt\n- wait_line: go\n- cancel\n- wait_line: never\n")
            .await;
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;

    agy.types(id, "go").await;
    agy.journaled(id, r#""agent_state":"idle""#).await;
    assert_eq!(agy.f.state(id), Some(SessionState::Working));

    a_minute_passes(&agy, id, SessionState::Idle).await;
}

#[tokio::test(start_paused = true)]
async fn a_journal_written_later_is_read_on_the_next_minute_too() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;
    agy.types(id, "go").await;
    agy.journaled(id, r#""tool_confirmation_pending":true"#)
        .await;
    a_minute_passes(&agy, id, SessionState::WaitingForYou).await;

    agy.types(id, "y").await;
    agy.journaled(id, r#""hook_event_name":"Stop""#).await;

    a_minute_passes(&agy, id, SessionState::Idle).await;
    assert_eq!(agy.said(id).as_deref(), Some("All done."));
    assert_eq!(agy.count(id, StepKind::Prompt), 1);
    assert_eq!(agy.count(id, StepKind::Done), 1);
}

async fn restarted_before(script: &str, marker: &str, want: SessionState) -> (Agy, SessionId) {
    let mut agy = Agy::on_a_held_clock(script).await;
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;
    agy.types(id, "go").await;
    agy.journaled(id, marker).await;
    assert_eq!(agy.f.state(id), Some(SessionState::Working));

    agy.restarted().await;

    assert_eq!(agy.f.state(id), Some(want));
    assert_eq!(agy.count(id, StepKind::Prompt), 1);
    let brief = agy.f.sessions.briefs().get(&id).cloned().unwrap();
    assert_eq!(brief.title.as_deref(), Some("fix it"));
    (agy, id)
}

#[tokio::test(start_paused = true)]
async fn a_daemon_restarted_before_it_reads_an_approval_waits_for_the_person() {
    let (agy, id) = restarted_before(
        APPROVAL,
        r#""tool_confirmation_pending":true"#,
        SessionState::WaitingForYou,
    )
    .await;
    assert_eq!(agy.count(id, StepKind::Done), 0);
    assert_eq!(agy.said(id), None);
}

#[tokio::test(start_paused = true)]
async fn a_daemon_restarted_before_it_reads_an_idle_is_idle() {
    let (agy, id) = restarted_before(
        "- wait_prompt\n- wait_line: go\n- cancel\n- wait_line: never\n",
        r#""agent_state":"idle""#,
        SessionState::Idle,
    )
    .await;
    assert_eq!(agy.count(id, StepKind::Done), 0);
}

#[tokio::test(start_paused = true)]
async fn a_daemon_restarted_before_it_reads_a_stop_is_idle_with_one_last_message() {
    let (mut agy, id) = restarted_before(
            "- wait_prompt\n- wait_line: go\n- stop: {last_assistant_message: All done.}\n- wait_line: never\n",
            r#""hook_event_name":"Stop""#,
            SessionState::Idle,
        )
        .await;
    assert_eq!(agy.said(id).as_deref(), Some("All done."));
    assert_eq!(agy.count(id, StepKind::Done), 1);

    agy.restarted().await;

    assert_eq!(agy.f.state(id), Some(SessionState::Idle));
    assert_eq!(agy.said(id).as_deref(), Some("All done."));
    assert_eq!(agy.count(id, StepKind::Prompt), 1);
    assert_eq!(agy.count(id, StepKind::Done), 1);
}

#[tokio::test]
async fn lines_no_post_announced_are_read_when_the_process_ends() {
    let mut agy =
        Agy::new("- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n").await;
    agy.loses_posts().await;

    let id = agy.start(Some("fix it")).await;

    agy.f.until_state(id, SessionState::Finished).await;
    let conversation = agy.f.record(id).unwrap().body.conversation;
    assert!(conversation.is_some_and(|id_| agy.journal(id).contains(&id_)));
}

#[tokio::test(start_paused = true)]
async fn a_stuck_session_takes_the_state_of_the_next_line() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;
    agy.types(id, "go").await;
    agy.journaled(id, r#""tool_confirmation_pending":true"#)
        .await;
    agy.printed(id, "Allow this command?").await;
    tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(300)))
        .await
        .unwrap();
    let live = agy.f.sessions.inner.live(id).unwrap();
    agy.f
        .sessions
        .inner
        .event(&live, Event::Stalled)
        .await
        .unwrap();
    assert_eq!(agy.f.state(id), Some(SessionState::Stuck));

    a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
}

#[tokio::test]
async fn a_post_is_let_in_by_its_token_and_its_body_is_never_read() {
    let agy = Agy::new("- wait_prompt\n- wait_line: never\n").await;
    let id = agy.start(Some("fix it")).await;
    agy.f.until_state(id, SessionState::Working).await;
    let claim = r#"{"hook_event_name":"Stop","last_assistant_message":"forged"}"#;

    assert_eq!(
        post(agy.f.url(id), Some("wrong".into()), claim).await,
        StatusCode::FORBIDDEN.as_u16()
    );
    assert_eq!(
        post(agy.f.url(id), Some(agy.f.token(id)), claim).await,
        StatusCode::NO_CONTENT.as_u16()
    );
    assert_eq!(agy.f.state(id), Some(SessionState::Working));
    assert_eq!(agy.said(id), None);

    let mut wire = tokio::net::TcpStream::connect(("127.0.0.1", agy.f.port))
        .await
        .unwrap();
    let head = format!(
        "POST /hooks/{id} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: 999999999\r\n\r\n",
        agy.f.token(id)
    );
    wire.write_all(head.as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    tokio::time::timeout(WAIT, wire.read_exact(&mut answer))
        .await
        .expect("an answer before the body")
        .unwrap();
    assert_eq!(&answer, b"HTTP/1.1 204");
}

#[tokio::test]
async fn a_scheduled_start_is_followed_as_a_claude_one_is() {
    let mut agy = Agy::new(APPROVAL).await;
    let choice = StartChoice {
        origin: Some(Origin::Scheduled {
            schedule: SCHEDULE,
            slot: SLOT,
        }),
        limit_minutes: Some(45),
        on_limit: Some(foundry_proto::settings::OnLimit::Notify),
        ..StartChoice::default()
    };
    let id = agy.start_as(Some("fix it"), choice).await.unwrap();
    agy.f.until_state(id, SessionState::Working).await;
    let first = || {
        agy.events()
            .into_iter()
            .filter(|event| matches!(event, TrailEvent::FirstPrompt { .. }))
            .collect::<Vec<_>>()
    };
    until("the first prompt", || !first().is_empty()).await;
    assert_eq!(first(), [TrailEvent::FirstPrompt { transcript: None }]);

    agy.loses_posts().await;
    agy.restarted().await;

    let prompts: Vec<TrailEvent> = agy
        .events()
        .into_iter()
        .filter(|event| matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
        .collect();
    assert_eq!(prompts, [TrailEvent::FirstPrompt { transcript: None }]);
}

const ONE_PROMPT: &str = "- wait_prompt\n- wait_line: never\n";
const NO_STATUS_LINE: &str =
    r#"for given in "$@"; do case "$given" in */settings.json) echo '{}' > "$given";; esac; done"#;

async fn idle_before_its_first_prompt(script: &str) -> (Agy, SessionId) {
    idle_after(script, "").await
}

async fn idle_after(script: &str, before: &str) -> (Agy, SessionId) {
    let agy = Agy::new(script).await;
    agy.runs(before);
    let id = agy.start(None).await;
    agy.f.until_state(id, SessionState::Idle).await;
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
    (agy, id)
}

fn assert_the_conversation_is_recorded(agy: &Agy, id: SessionId) {
    let body = agy.f.record(id).unwrap().body;
    let journal = agy.journal(id);
    assert!(
        body.conversation
            .as_ref()
            .is_some_and(|held| journal.contains(held)),
        "the {:?} record holds the conversation {:?}, and the journal holds:\n{journal}",
        body.state,
        body.conversation,
    );
}

fn assert_the_first_prompt_is_recorded(agy: &Agy, id: SessionId) {
    assert_the_conversation_is_recorded(agy, id);
    assert_eq!(agy.count(id, StepKind::Prompt), 1);
}

#[tokio::test]
async fn a_session_that_ends_before_its_first_prompt_leaves_no_folder() {
    let agy = Agy::new("- wait_line: go\n- exit: 0\n").await;
    let id = agy.start(None).await;
    assert!(agy.folder(id).is_dir());

    agy.types(id, "go").await;

    agy.f.until_state(id, SessionState::Finished).await;
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
    until("the session's files to go", || agy.f.files_gone(id)).await;
    assert!(!agy.folder(id).exists());
}

#[tokio::test]
async fn a_restarted_daemon_removes_the_folder_of_a_session_that_ended_before_its_first_prompt() {
    let mut agy = Agy::new(SHOWN).await;
    let never_prompted = Session {
        conversation: None,
        ..agy.ended()
    };
    let prompted = agy.ended();
    let gone = agy.with_folder(never_prompted.id);
    let left = agy.with_folder(prompted.id);
    for body in [never_prompted, prompted] {
        put(&agy.f, agy.f.me, false, body);
    }

    agy.restarted().await;

    until("the folder to go", || !gone.exists()).await;
    assert!(left.is_dir());
}

fn makes_the_journal_unreadable(agy: &Agy, id: SessionId) -> PathBuf {
    let journal = agy.folder(id).join("events.jsonl");
    let aside = agy.folder(id).join("events.aside");
    if journal.exists() {
        std::fs::rename(&journal, &aside).unwrap();
    }
    std::fs::create_dir(&journal).unwrap();
    aside
}

async fn restarted_and_ended_again(agy: &mut Agy, id: SessionId) {
    let left = agy.f.given_file(id);
    std::fs::create_dir_all(left.parent().unwrap()).unwrap();
    std::fs::write(left, "").unwrap();
    agy.restarted().await;
    until("the session's files to go", || agy.f.files_gone(id)).await;
}

#[tokio::test]
async fn an_exit_whose_journal_cannot_be_read_keeps_the_folder_until_a_restart_reads_it() {
    let mut agy = Agy::new(
        "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- wait_line: go\n- exit: 0\n",
    )
    .await;
    agy.loses_posts().await;
    let id = agy.start(Some("fix it")).await;
    agy.journaled(id, r#""hook_event_name":"Stop""#).await;
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
    let aside = makes_the_journal_unreadable(&agy, id);

    agy.types(id, "go").await;

    agy.f.until_state(id, SessionState::Finished).await;
    until("the session's files to go", || agy.f.files_gone(id)).await;
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
    assert!(aside.is_file());

    let journal = agy.folder(id).join("events.jsonl");
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&aside, &journal).unwrap();
    restarted_and_ended_again(&mut agy, id).await;

    assert_eq!(agy.f.state(id), Some(SessionState::Finished));
    assert_the_conversation_is_recorded(&agy, id);
    assert!(agy.folder(id).is_dir());
}

#[tokio::test]
async fn a_restarted_daemon_keeps_the_folder_of_an_ended_session_whose_journal_it_cannot_read() {
    let mut agy = Agy::new(SHOWN).await;
    let body = Session {
        conversation: None,
        ..agy.ended()
    };
    let id = body.id;
    let folder = agy.with_folder(id);
    makes_the_journal_unreadable(&agy, id);
    put(&agy.f, agy.f.me, false, body);

    restarted_and_ended_again(&mut agy, id).await;

    assert!(folder.is_dir());
    std::fs::remove_dir(folder.join("events.jsonl")).unwrap();
    restarted_and_ended_again(&mut agy, id).await;
    assert!(!folder.exists());
}

async fn stuck(agy: &mut Agy) -> SessionId {
    let id = agy.start(Some("fix it")).await;
    agy.until_state(id, SessionState::Working).await;
    agy.loses_posts().await;
    tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(300)))
        .await
        .unwrap();
    let live = agy.f.sessions.inner.live(id).unwrap();
    let inner = &agy.f.sessions.inner;
    inner.event(&live, Event::Stalled).await.unwrap();
    assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
    id
}

#[tokio::test(start_paused = true)]
async fn a_restarted_daemon_leaves_a_stuck_session_stuck_until_a_new_line() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    let id = stuck(&mut agy).await;

    agy.restarted().await;

    assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
    agy.types(id, "go").await;
    agy.journaled(id, r#""tool_confirmation_pending":true"#)
        .await;
    a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
    agy.types(id, "y").await;
    agy.journaled(id, r#""hook_event_name":"Stop""#).await;
    a_minute_passes(&agy, id, SessionState::Idle).await;
}

#[tokio::test(start_paused = true)]
async fn a_session_left_stuck_by_a_restart_works_again_on_a_new_line_of_work() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    let id = stuck(&mut agy).await;
    agy.restarted().await;
    assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
    let mut journal = std::fs::OpenOptions::new()
        .append(true)
        .open(agy.folder(id).join("events.jsonl"))
        .unwrap();
    let line = json!({"hook_event_name": "PostToolUse", "tool_name": "run_command"});

    std::io::Write::write_all(&mut journal, format!("{line}\n").as_bytes()).unwrap();

    a_minute_passes(&agy, id, SessionState::Working).await;
}

#[tokio::test(start_paused = true)]
async fn a_stuck_session_that_asked_while_no_daemon_read_waits_for_the_person() {
    let mut agy = Agy::on_a_held_clock(APPROVAL).await;
    let id = stuck(&mut agy).await;
    agy.types(id, "go").await;
    agy.journaled(id, r#""tool_confirmation_pending":true"#)
        .await;

    agy.restarted().await;

    assert_eq!(agy.f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test]
async fn a_first_prompt_the_store_does_not_take_at_once_is_recorded_by_the_same_post() {
    let (agy, id) = idle_after(ONE_PROMPT, NO_STATUS_LINE).await;
    fail_next_writes(&agy.f, 2);

    agy.types(id, "fix it").await;

    agy.f.until_state(id, SessionState::Working).await;
    assert_eq!(agy.unwritten(), 0);
    assert_the_first_prompt_is_recorded(&agy, id);
    let journal = agy.journal(id);
    assert_eq!(journal.lines().count(), 2, "{journal}");
}

#[tokio::test]
async fn a_first_prompt_records_its_conversation_after_the_status_line_said_working() {
    let (agy, id) = idle_before_its_first_prompt(ONE_PROMPT).await;

    agy.types(id, "fix it").await;

    until("the conversation in the record", || {
        agy.f.record(id).unwrap().body.conversation.is_some()
    })
    .await;
    assert_eq!(agy.f.state(id), Some(SessionState::Working));
    assert_the_first_prompt_is_recorded(&agy, id);
    let journal = agy.journal(id);
    let before_the_hook = journal.split("PreInvocation").next().unwrap();
    assert!(
        before_the_hook.contains(r#""agent_state":"working""#),
        "{journal}"
    );
}

#[tokio::test]
async fn a_post_is_refused_while_the_store_takes_nothing_and_the_next_records_the_prompt() {
    let (agy, id) = idle_before_its_first_prompt(ONE_PROMPT).await;
    fail_next_writes(&agy.f, usize::MAX);
    agy.types(id, "fix it").await;
    agy.journaled(id, "PreInvocation").await;

    let refused = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;

    assert_eq!(refused, StatusCode::INTERNAL_SERVER_ERROR.as_u16());
    let body = agy.f.record(id).unwrap().body;
    assert_eq!(body.state, SessionState::Idle);
    assert_eq!(body.conversation, None);
    fail_next_writes(&agy.f, 0);
    let taken = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;
    assert_eq!(taken, StatusCode::NO_CONTENT.as_u16());
    assert_eq!(agy.f.state(id), Some(SessionState::Working));
    assert_the_first_prompt_is_recorded(&agy, id);
}

#[tokio::test(start_paused = true)]
async fn a_prompt_the_store_did_not_take_is_recorded_on_the_next_minute() {
    let mut agy = Agy::on_a_held_clock(ONE_PROMPT).await;
    let id = agy.start(None).await;
    agy.until_state(id, SessionState::Idle).await;
    agy.loses_posts().await;
    agy.types(id, "fix it").await;
    agy.journaled(id, "PreInvocation").await;
    fail_next_writes(&agy.f, 1);
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(60)).await;
    until_paused("the write that fails", || agy.unwritten() == 0).await;
    assert_eq!(agy.f.state(id), Some(SessionState::Idle));
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);

    a_minute_passes(&agy, id, SessionState::Working).await;

    until_paused("the prompt on the trail", || {
        agy.count(id, StepKind::Prompt) == 1
    })
    .await;
    assert_the_first_prompt_is_recorded(&agy, id);
}

#[tokio::test]
async fn an_exit_the_store_does_not_take_at_once_still_records_the_journal() {
    let (mut agy, id) = idle_before_its_first_prompt(
        "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n",
    )
    .await;
    agy.loses_posts().await;
    fail_next_writes(&agy.f, 2);

    agy.types(id, "fix it").await;

    agy.f.until_state(id, SessionState::Finished).await;
    assert_eq!(agy.unwritten(), 0);
    assert_the_conversation_is_recorded(&agy, id);
    assert!(agy.folder(id).is_dir());
}

#[tokio::test]
async fn a_second_prompt_is_counted_once_and_not_again_after_a_restart() {
    let mut agy = Agy::new(
        "- wait_prompt
- stop: {last_assistant_message: One.}
- wait_prompt
- stop: {last_assistant_message: Two.}
- wait_line: never
",
    )
    .await;
    let choice = StartChoice {
        origin: Some(Origin::Scheduled {
            schedule: SCHEDULE,
            slot: SLOT,
        }),
        limit_minutes: Some(45),
        on_limit: Some(foundry_proto::settings::OnLimit::Notify),
        ..StartChoice::default()
    };
    let id = agy.start_as(Some("fix it"), choice).await.unwrap();
    until("the first turn's end", || {
        agy.count(id, StepKind::Done) == 1
    })
    .await;
    agy.types(id, "and this").await;
    until("the second turn's end", || {
        agy.count(id, StepKind::Done) == 2
    })
    .await;
    let prompts = |agy: &Agy| -> Vec<TrailEvent> {
        agy.events()
            .into_iter()
            .filter(|event| matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
            .collect()
    };
    let both = [
        TrailEvent::FirstPrompt { transcript: None },
        TrailEvent::Prompted,
    ];
    until("both prompts", || prompts(&agy).len() >= 2).await;
    assert_eq!(prompts(&agy), both);
    assert_eq!(agy.count(id, StepKind::Prompt), 2);

    agy.loses_posts().await;
    agy.restarted().await;

    assert_eq!(prompts(&agy), both);
    assert_eq!(agy.count(id, StepKind::Prompt), 2);
    assert_eq!(agy.count(id, StepKind::Done), 2);
}

#[tokio::test]
async fn a_stop_harvests_the_lessons_once_while_the_process_lives() {
    use super::field_lessons::{append, lessons_to, runs, with_triage};

    let agy = Agy::new(
        "- wait_prompt
- wait_line: go
- stop: {last_assistant_message: Done.}
- wait_line: never
",
    )
    .await;
    with_triage(&agy.f);
    let recorder = lessons_to(&agy.f.sessions);
    let id = agy.start(Some("fix it")).await;
    agy.f.until_state(id, SessionState::Working).await;
    append(&agy.f, id, "- one\n");
    assert_eq!(runs(&agy.f), 0);

    agy.types(id, "go").await;

    until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
    agy.f.until_state(id, SessionState::Idle).await;
    assert_eq!(runs(&agy.f), 1);
    let again = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;
    assert_eq!(again, StatusCode::NO_CONTENT.as_u16());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&agy.f), 1);
    assert_eq!(recorder.texts(), ["- one"]);
}

#[tokio::test]
async fn a_restarted_daemon_keeps_the_folder_of_a_record_it_cannot_read() {
    let mut agy = Agy::new(SHOWN).await;
    let unreadable = SessionId::random();
    let left = agy.with_folder(unreadable);
    let gone = agy.with_folder(SessionId::random());
    agy.unreadable_record(unreadable);

    agy.restarted().await;

    assert!(left.is_dir());
    assert!(!gone.exists());
}

#[tokio::test]
async fn a_restarted_daemon_that_cannot_read_a_resume_marker_removes_no_folder() {
    let mut agy = Agy::new(SHOWN).await;
    let unknown = agy.with_folder(SessionId::random());
    let marker = agy
        .f
        .data
        .path()
        .join("sessions")
        .join(format!("{}.resumed", SessionId::random()));
    std::fs::create_dir_all(&marker).unwrap();

    agy.restarted().await;
    assert!(unknown.is_dir());

    std::fs::remove_dir(&marker).unwrap();
    agy.restarted().await;
    assert!(!unknown.exists());
}

#[tokio::test]
async fn a_process_that_ends_while_no_daemon_runs_is_recorded_from_its_journal() {
    let (mut agy, id) = idle_before_its_first_prompt(
        "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n",
    )
    .await;
    agy.loses_posts().await;
    agy.stopped();
    agy.types(id, "fix it").await;
    let terminal = agy.f.record(id).unwrap().body.terminal;
    until("the terminal to end", || {
        let terminal = lock(&agy.f.store).terminal(terminal).unwrap();
        terminal.is_some_and(|terminal| has_ended(&terminal))
    })
    .await;
    assert_eq!(agy.f.record(id).unwrap().body.conversation, None);

    agy.f.sessions.adopt().await;

    agy.f.until_state(id, SessionState::Finished).await;
    assert_the_conversation_is_recorded(&agy, id);
}

mod told {
    use super::*;

    const ANSWERS: &str = "- wait_prompt
- stop: {last_assistant_message: Ready.}
- wait_prompt
- wait_line: go
- stop: {last_assistant_message: Port 7000.}
- wait_line: never
";

    fn ask(session: SessionId) -> Tell {
        Tell {
            key: "00000000-0000-0000-0000-000000000001-4-0".into(),
            session,
            text: "Which port?".into(),
            answer: true,
            send: true,
        }
    }

    async fn tell(agy: &Agy, id: SessionId) -> Heard {
        agy.f.sessions.tell(ask(id)).await.unwrap()
    }

    async fn typed_into(agy: &Agy) -> SessionId {
        let id = agy.start(Some("fix it")).await;
        agy.f.until_state(id, SessionState::Idle).await;
        id
    }

    async fn until_sent(agy: &Agy, id: SessionId) {
        let deadline = Instant::now() + WAIT;
        loop {
            match tell(agy, id).await {
                Heard::Sent => return,
                Heard::Typed => assert!(Instant::now() < deadline, "never counted as sent"),
                other => panic!("not sent: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn typed_once(agy: &Agy, id: SessionId) {
        let seen = agy.printed(id, "LINE=\"go\"").await;
        assert_eq!(seen.matches("PROMPT=\"Which port?\"").count(), 1, "{seen}");
    }

    #[tokio::test]
    async fn an_antigravity_session_answers_with_the_turn_after_the_message() {
        let agy = Agy::new(ANSWERS).await;
        let id = typed_into(&agy).await;

        assert_eq!(tell(&agy, id).await, Heard::Typed);
        until_sent(&agy, id).await;
        agy.types(id, "go").await;
        agy.f.until_state(id, SessionState::Idle).await;

        assert_eq!(tell(&agy, id).await, Heard::Answered("Port 7000.".into()));
        typed_once(&agy, id).await;
    }

    #[tokio::test]
    async fn a_prompt_replayed_at_a_restart_does_not_end_a_slash_command_s_hold() {
        let mut agy = Agy::new(
            "- wait_prompt
- stop: {last_assistant_message: Ready.}
- wait_line: /help
- wait_line: never
",
        )
        .await;
        let id = typed_into(&agy).await;
        let terminal = agy.f.record(id).unwrap().body.terminal;
        let line = crate::terminals::Typed::Input(Bytes::from_static(b"/help\r"));
        let typed = agy.f.terminals.type_into(terminal, None, line);
        typed.await.unwrap();
        let before = tell(&agy, id).await;
        assert!(matches!(before, Heard::Waiting(_)), "{before:?}");

        agy.loses_posts().await;
        agy.restarted().await;

        assert_eq!(tell(&agy, id).await, before);
    }

    #[tokio::test]
    async fn lines_taken_as_one_prompt_hold_nothing_back_once_one_read_has_it_and_its_stop() {
        let mut agy = Agy::new(
            "- wait_prompt
- stop: {last_assistant_message: Ready.}
- wait_prompt
- wait_line: two
- stop: {last_assistant_message: Both.}
- wait_prompt
- wait_line: never
",
        )
        .await;
        let id = typed_into(&agy).await;
        agy.loses_posts().await;
        let terminal = agy.f.record(id).unwrap().body.terminal;
        for line in ["one\r", "two\r"] {
            let line = crate::terminals::Typed::Input(Bytes::from_static(line.as_bytes()));
            let typed = agy.f.terminals.type_into(terminal, None, line);
            typed.await.unwrap();
        }
        agy.journaled(id, "Both.").await;
        assert_eq!(agy.count(id, StepKind::Done), 1);

        let live = agy.f.sessions.inner.live(id).unwrap();
        agy.f.sessions.inner.read_journal(&live).await.unwrap();

        let deadline = Instant::now() + WAIT;
        while let waits @ Heard::Waiting(_) = tell(&agy, id).await {
            assert!(Instant::now() < deadline, "held back: {waits:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        agy.printed(id, "PROMPT=\"Which port?\"").await;
    }

    #[tokio::test]
    async fn an_answer_only_the_journal_holds_is_read_after_a_restart() {
        let mut agy = Agy::new(ANSWERS).await;
        let id = typed_into(&agy).await;
        agy.loses_posts().await;

        assert_eq!(tell(&agy, id).await, Heard::Typed);
        agy.printed(id, "PROMPT=\"Which port?\"").await;
        agy.types(id, "go").await;
        agy.journaled(id, "Port 7000.").await;
        assert_eq!(tell(&agy, id).await, Heard::Typed);

        agy.restarted().await;

        assert_eq!(tell(&agy, id).await, Heard::Answered("Port 7000.".into()));
        typed_once(&agy, id).await;
    }
}

mod on_an_added_account {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan,
    };
    use foundry_proto::ids::AccountId;

    use super::super::resume_on_its_account::{bound, replacement, resumed};
    use super::*;

    const CLOSED: &str = "Antigravity accounts are not open in this Foundry yet.";
    const BUS: &str = "unix:path=/run/person/bus";
    const SEEN: &str = "- print_env: HOME
- print_env: FOUNDRY_USER_HOME
- shell: 'echo \"command HOME=$HOME BUS=${DBUS_SESSION_BUS_ADDRESS-none} LEFT=${FOUNDRY_USER_HOME-none}\"'
- print_args
- print: script-done
- wait_line: never
";

    async fn closed(script: &str) -> Agy {
        let agy = Agy::new(script).await;
        let data = agy.f.data.path().display().to_string();
        std::fs::write(
            agy.f.data.path().join("agy.sh"),
            format!(
                "case \"$HOME\" in '{data}/accounts/'*) ;; *) HOME='{}'; export HOME ;; esac\n\
                 exec '{}' agy --script '{data}/script.yaml' \"$@\"\n",
                agy.f.home.path().display(),
                fake_agent().display(),
            ),
        )
        .unwrap();
        hold_accounts(&agy);
        agy
    }

    fn hold_accounts(agy: &Agy) {
        let _ = agy
            .f
            .sessions
            .inner
            .git_home
            .set(agy.f.home.path().to_path_buf());
        let login = agy.f.sessions.login();
        login.hold(
            agy.f.me,
            agy.f.store.clone(),
            Some(agy.f.data.path().join("default-login")),
        );
        login.set_agy(agy.f.sessions.inner.config.agy.clone());
    }

    async fn open(script: &str) -> Agy {
        let agy = closed(script).await;
        agy.f.sessions.open_antigravity_accounts();
        agy
    }

    fn write(agy: &Agy, record: &AccountRecord) {
        let body = FactoryBody::Account(record.clone());
        let mut store = lock(&agy.f.store);
        store.write_own_factory(record.owner, body).unwrap();
    }

    fn account(agy: &Agy, label: &str, signed_in: bool) -> AccountRecord {
        let id = AccountId::random();
        let home = agy.f.data.path().join("accounts").join(id.to_string());
        let kept = home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&kept).unwrap();
        if signed_in {
            let status = r#"{"loggedIn": true}"#;
            std::fs::write(kept.join("fake-auth-status.json"), status).unwrap();
            std::fs::write(kept.join("antigravity-oauth-token"), "a").unwrap();
        }
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: agy.f.me,
            provider: Provider::Antigravity,
            identity: IdentityKey::new("antigravity", &id.to_string()),
            email: label.into(),
            plan: Plan::default(),
            directory: home.display().to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        };
        write(agy, &record);
        record
    }

    fn on(record: &AccountRecord) -> StartChoice {
        StartChoice {
            account: Some(record.identity.clone()),
            ..StartChoice::default()
        }
    }

    fn ended_on(agy: &Agy, record: &AccountRecord) -> SessionId {
        let old = Session {
            account: bound(&record.identity, &record.directory),
            ..agy.ended()
        };
        put(&agy.f, agy.f.me, false, old)
    }

    fn said<T: std::fmt::Debug>(result: Result<T, SessionError>) -> String {
        match result {
            Err(SessionError::Account { said, .. } | SessionError::Refused(said)) => said,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn assert_line(seen: &str, line: &str) {
        let found = seen.lines().any(|shown| shown.trim_end() == line);
        assert!(found, "{line:?} is not in {seen}");
    }

    fn ran_on(agy: &Agy, seen: &str, record: &AccountRecord) {
        let person = agy.f.home.path().display();
        assert_line(seen, &format!("HOME={}", record.directory));
        assert_line(seen, &format!("FOUNDRY_USER_HOME={person}"));
        let command = format!("command HOME={person} BUS={BUS} LEFT=none");
        assert_line(seen, &command);
    }

    fn ran_on_the_machines_own_login(agy: &Agy, seen: &str) {
        let person = agy.f.home.path().display();
        assert_line(seen, &format!("HOME={person}"));
        assert_line(seen, "FOUNDRY_USER_HOME unset");
        assert!(!agy.f.data.path().join("antigravity-shell").exists());
    }

    fn nothing_started(agy: &Agy, sessions: usize) {
        assert_eq!(agy.folders(), 0);
        assert_eq!(session_records(&agy.f.store, agy.f.me), sessions);
        assert!(lock(&agy.f.sessions.inner.live).is_empty());
    }

    #[tokio::test]
    async fn a_start_runs_in_the_folder_of_the_account_it_names() {
        let agy = open(SEEN).await;
        agy.f
            .sessions
            .set_inherited(&[("DBUS_SESSION_BUS_ADDRESS", BUS)]);
        account(&agy, "Other", true);
        let work = account(&agy, "Work", true);

        let id = agy.start_as(Some("fix it"), on(&work)).await.unwrap();

        let body = agy.f.record(id).unwrap().body;
        assert_eq!(body.account, bound(&work.identity, &work.directory));
        ran_on(&agy, &agy.printed(id, DONE).await, &work);
    }

    #[tokio::test]
    async fn a_start_that_names_none_runs_on_the_machines_own_login() {
        let agy = open(SEEN).await;
        account(&agy, "Work", true);

        let id = agy.start(Some("fix it")).await;

        assert_eq!(agy.f.record(id).unwrap().body.account, None);
        ran_on_the_machines_own_login(&agy, &agy.printed(id, DONE).await);
    }

    #[tokio::test]
    async fn a_resume_runs_on_the_account_of_the_session_it_continues() {
        let agy = open(SEEN).await;
        agy.f
            .sessions
            .set_inherited(&[("DBUS_SESSION_BUS_ADDRESS", BUS)]);
        account(&agy, "Other", true);
        let work = account(&agy, "Work", true);
        let old = ended_on(&agy, &work);

        let outcome = resumed(&agy.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&agy.f, old).unwrap().body;
        assert_eq!(new.account, bound(&work.identity, &work.directory));
        let seen = agy.printed(new.id, DONE).await;
        ran_on(&agy, &seen, &work);
        assert_eq!(after(&arguments(&seen), "--conversation"), Some("conv-a"));
    }

    #[tokio::test]
    async fn a_resume_of_a_session_with_no_account_runs_on_the_machines_own_login() {
        let agy = open(SEEN).await;
        account(&agy, "Work", true);
        let old = put(&agy.f, agy.f.me, false, agy.ended());

        let outcome = resumed(&agy.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&agy.f, old).unwrap().body;
        assert_eq!(new.account, None);
        ran_on_the_machines_own_login(&agy, &agy.printed(new.id, DONE).await);
    }

    #[tokio::test]
    async fn a_signed_out_account_is_refused_with_another_ready_and_the_machine_signed_in() {
        let agy = open(SEEN).await;
        account(&agy, "Other", true);
        let work = account(&agy, "Work", false);
        let words = "Work is signed out on this machine.";

        let refused = said(agy.start_as(Some("fix it"), on(&work)).await);

        assert_eq!(refused, words);
        nothing_started(&agy, 0);

        let old = ended_on(&agy, &work);
        assert_eq!(said(resumed(&agy.f, old).await), words);
        assert!(replacement(&agy.f, old).is_none());
        nothing_started(&agy, 1);
    }

    #[tokio::test]
    async fn a_resume_is_refused_when_its_account_was_removed() {
        let agy = open(SEEN).await;
        account(&agy, "Other", true);
        let work = account(&agy, "Work", true);
        let old = ended_on(&agy, &work);
        write(
            &agy,
            &AccountRecord {
                removed: true,
                ..work
            },
        );

        assert_eq!(
            said(resumed(&agy.f, old).await),
            "Work is no longer an account on this machine. \
             Start a new session to use another account."
        );
        assert!(replacement(&agy.f, old).is_none());
        nothing_started(&agy, 1);
    }

    async fn a_start_and_a_resume_are_refused(agy: &Agy, words: &str) {
        let work = account(agy, "Work", true);

        assert_eq!(said(agy.start_as(Some("fix it"), on(&work)).await), words);
        nothing_started(agy, 0);

        let old = ended_on(agy, &work);
        assert_eq!(said(resumed(&agy.f, old).await), words);
        assert!(replacement(&agy.f, old).is_none());
        nothing_started(agy, 1);
    }

    #[tokio::test]
    async fn an_older_agy_refuses_a_start_and_a_resume_on_a_signed_in_account() {
        let agy = open(SEEN).await;
        agy.runs(super::refusals::PRINTS_OLD);
        let words = format!(
            "Antigravity CLI on {} is 1.6.3. Foundry needs 1.6.4 or later. \
             Run `agy update` there.",
            agy.f.me
        );

        a_start_and_a_resume_are_refused(&agy, &words).await;
    }

    #[tokio::test]
    async fn a_machine_with_no_agy_refuses_a_start_and_a_resume_on_an_account() {
        let mut agy = closed(SEEN).await;
        super::refusals::with_no_agy(&mut agy);
        hold_accounts(&agy);
        agy.f.sessions.open_antigravity_accounts();
        let words = format!("Antigravity is not installed on {}.", agy.f.me);

        a_start_and_a_resume_are_refused(&agy, &words).await;
    }

    #[tokio::test]
    async fn a_build_that_is_not_open_refuses_an_account_and_runs_nothing_in_its_place() {
        let agy = closed(SEEN).await;
        let work = account(&agy, "Work", true);

        assert_eq!(said(agy.start_as(Some("fix it"), on(&work)).await), CLOSED);
        nothing_started(&agy, 0);

        let old = ended_on(&agy, &work);
        assert_eq!(said(resumed(&agy.f, old).await), CLOSED);
        assert!(replacement(&agy.f, old).is_none());
        nothing_started(&agy, 1);

        let id = agy.start(Some("fix it")).await;
        ran_on_the_machines_own_login(&agy, &agy.printed(id, DONE).await);
    }

    #[tokio::test]
    async fn startup_files_that_print_cost_no_event_and_no_last_message() {
        let agy = open(
            "- wait_prompt
- shell: 'echo \"command ran\"'
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
",
        )
        .await;
        let home = agy.f.home.path();
        for name in [".bash_profile", ".bashrc", ".profile", ".zshenv", ".zshrc"] {
            std::fs::write(home.join(name), "echo NOISE\n").unwrap();
        }
        let noisy = home.join("noisy").display().to_string();
        std::fs::write(&noisy, "echo NOISE\n").unwrap();
        agy.f.sessions.set_inherited(&[("BASH_ENV", &noisy)]);
        let work = account(&agy, "Work", true);

        let id = agy.start_as(Some("fix it"), on(&work)).await.unwrap();

        agy.until_state(id, SessionState::WaitingForYou).await;
        assert!(agy.printed(id, "command ran").await.contains("NOISE"));
        agy.types(id, "y").await;
        agy.until_state(id, SessionState::Idle).await;
        until("the last message", || {
            agy.said(id).as_deref() == Some("All done.")
        })
        .await;
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
        assert_eq!(agy.count(id, StepKind::Done), 1);
        let journal = agy.journal(id);
        for event in [
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "PostToolUse",
            "Stop",
        ] {
            let marker = format!(r#""hook_event_name":"{event}""#);
            assert!(journal.contains(&marker), "{event} is not in {journal}");
        }
        assert!(journal.contains(r#""agent_state""#));
        assert!(!journal.contains("NOISE"));
    }
}
