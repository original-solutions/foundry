use std::sync::atomic::Ordering::SeqCst;

use foundry_proto::ids::{LessonId, ProjectId};
use foundry_proto::record::Workspace;
use foundry_proto::settings::{Lesson, SettingKey, Stamp, StampKey};

use super::*;
use crate::lessons::Queue;
use crate::lessons::fixture::Recorder;
const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";
const STOP: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#;
const STOP_AWAITING: &str =
    r#"{"hook_event_name":"Stop","background_tasks":[{"type":"subagent","status":"running"}]}"#;

struct Flaky {
    kept: Arc<Kept<Arc<MemorySecrets>>>,
    unreadable: std::sync::atomic::AtomicBool,
}

impl Flaky {
    fn fail_reads(&self, fail: bool) {
        self.unreadable.store(fail, SeqCst);
    }
}

impl Secrets for Flaky {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.kept.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.kept.set(name, value)
    }
    fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        self.kept.update(name, edit)
    }
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.kept.names()
    }
    fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
        self.kept.entries()
    }
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        if self.unreadable.load(SeqCst) {
            return Err(SecretsError::CannotList);
        }
        self.kept.hidden()
    }
    fn hold(&self, holder: &str, values: Vec<String>) {
        self.kept.hold(holder, values);
    }
    fn release(&self, holder: &str) {
        self.kept.release(holder);
    }
}

async fn flaky(script: &str) -> (Fixture, Arc<Flaky>) {
    let made = Arc::new(Mutex::new(None));
    let f = Fixture::build_seen(script, "fs", true, {
        let made = made.clone();
        move |kept| {
            let flaky = Arc::new(Flaky {
                kept,
                unreadable: std::sync::atomic::AtomicBool::new(false),
            });
            *lock(&made) = Some(flaky.clone());
            flaky
        }
    })
    .await;
    let flaky = lock(&made).take().unwrap();
    (f, flaky)
}

pub(super) fn lessons_to(sessions: &Sessions) -> Arc<Recorder> {
    let queue = Queue::new();
    assert!(sessions.inner.lessons.set(queue.sender()).is_ok());
    let recorder = Arc::new(Recorder::default());
    tokio::spawn(queue.run(recorder.clone()));
    recorder
}

fn folder_of(f: &Fixture, id: SessionId) -> PathBuf {
    crate::skills::folder(f.data.path(), id)
}

fn lessons_file(f: &Fixture, id: SessionId) -> PathBuf {
    crate::lessons::lessons_file(&folder_of(f, id), "triage")
}

pub(super) fn append(f: &Fixture, id: SessionId, text: &str) {
    let path = lessons_file(f, id);
    let now = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{now}{text}")).unwrap();
}

pub(super) fn with_triage(f: &Fixture) {
    let skill = f.home.path().join(".claude/skills/triage");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
    let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
}

fn hold_lesson(f: &Fixture, text: &str) {
    let mut store = lock(&f.store);
    let mut settings = store.settings().unwrap();
    let lesson = Lesson {
        id: LessonId([9; 16]),
        skill: "triage".to_owned(),
        text: text.to_owned(),
        session: SessionId::random(),
        project: None,
        at: 1,
        exported: true,
    };
    settings.stamps.insert(
        StampKey::Setting(SettingKey::Lesson(lesson.id)),
        Stamp {
            seq: 2,
            by: MachineId(uuid::Uuid::from_u128(1)),
        },
    );
    settings.lessons.insert(lesson.id, lesson);
    settings.seq += 1;
    assert!(store.apply_settings(settings).unwrap());
}

fn settings_of(f: &Fixture, id: SessionId) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
}

fn edit_rule(folder: &Path) -> String {
    format!("Edit(/{}/lessons/*.md)", folder.display())
}

async fn stop(f: &Fixture, id: SessionId, body: &'static str) {
    assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
}

async fn close(f: &Fixture, id: SessionId) {
    let terminal = f.record(id).unwrap().body.terminal;
    f.terminals.close(terminal).await.unwrap();
}

fn quick_ends(f: &Fixture, wait: Duration) {
    assert!(f.sessions.inner.harvest_wait.set(wait).is_ok());
}

fn slow_next(f: &Fixture, harvests: usize, delay: Duration) {
    let probe = &f.sessions.inner.probe;
    *lock(&probe.delay) = delay;
    probe.slow.store(harvests, SeqCst);
}

pub(super) fn runs(f: &Fixture) -> usize {
    f.sessions.inner.probe.runs.load(SeqCst)
}

#[tokio::test]
async fn a_session_with_a_hub_gets_the_lessons_prompt_naming_its_folder_and_one_edit_rule() {
    let f = Fixture::new(ARGS).await;
    with_triage(&f);

    let id = f.start().await;

    let folder = std::fs::canonicalize(folder_of(&f, id)).unwrap();
    let args = Shown::until(&f, id, |shown| shown.text.contains("args-done"))
        .await
        .args();
    let prompts: Vec<&String> = args
        .windows(2)
        .filter(|pair| pair[0] == "--append-system-prompt")
        .map(|pair| &pair[1])
        .collect();
    assert_eq!(prompts, [&crate::lessons::lessons_prompt(&folder)]);
    assert!(
        prompts[0].contains(&format!("`{}/lessons/<name>.md`", folder.display())),
        "{prompts:?}"
    );
    let settings = settings_of(&f, id);
    let allow: Vec<&str> = settings["permissions"]["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule.as_str().unwrap())
        .collect();
    assert_eq!(
        allow
            .iter()
            .filter(|rule| rule.starts_with("Edit("))
            .collect::<Vec<_>>(),
        [&edit_rule(&folder).as_str()]
    );
    let dirs = settings["permissions"]["additionalDirectories"]
        .as_array()
        .unwrap();
    assert!(dirs.contains(&serde_json::json!(folder.join("lessons").to_string_lossy())));
    assert!(
        !dirs
            .iter()
            .any(|dir| dir.as_str().unwrap().ends_with("/foundry")),
        "{dirs:?}"
    );
}

#[tokio::test]
async fn the_edit_rule_sits_beside_the_read_rule_of_a_long_first_prompt() {
    let f = Fixture::new("- wait_input\n").await;
    with_triage(&f);

    let id = f
        .sessions
        .start_with(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            Some("/triage\nand more lines"),
        )
        .await
        .unwrap();

    let folder = std::fs::canonicalize(folder_of(&f, id)).unwrap();
    let allow = settings_of(&f, id)["permissions"]["allow"].clone();
    let rules: Vec<&str> = allow
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule.as_str().unwrap())
        .collect();
    assert!(rules[0].starts_with("Read(//"), "{rules:?}");
    let edit = rules.iter().position(|rule| *rule == edit_rule(&folder));
    assert!(edit.is_some_and(|at| at > 0), "{rules:?}");
}

#[tokio::test]
async fn with_no_hub_there_is_no_prompt_and_no_rule() {
    let f = Fixture::new(ARGS).await;
    f.sessions
        .inner
        .git_home
        .set(f.home.path().to_path_buf())
        .unwrap();

    let id = f.start().await;

    let args = Shown::until(&f, id, |shown| shown.text.contains("args-done"))
        .await
        .args();
    assert!(
        !args.iter().any(|arg| arg == "--append-system-prompt"),
        "{args:?}"
    );
    assert!(settings_of(&f, id)["permissions"]["allow"].is_null());
}

#[tokio::test]
async fn the_delivered_lessons_file_holds_the_held_lessons_and_has_a_delivered_copy() {
    let f = Fixture::new("- wait_input\n").await;
    with_triage(&f);
    hold_lesson(&f, "- held");

    let id = f.start().await;

    let want = "# triage field lessons\n\n- held\n";
    assert_eq!(std::fs::read_to_string(lessons_file(&f, id)).unwrap(), want);
    assert_eq!(
        std::fs::read_to_string(crate::lessons::delivered_copy(&folder_of(&f, id), "triage"))
            .unwrap(),
        want
    );
}

#[tokio::test]
async fn a_hub_skills_lessons_file_starts_the_sessions_file_and_the_source_stays() {
    let f = Fixture::new("- wait_input\n").await;
    with_triage(&f);
    let source = f
        .home
        .path()
        .join(".claude/skills/triage/references/field-lessons.md");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "# triage field lessons\n- uploaded\n").unwrap();
    hold_lesson(&f, "- held");

    let id = f.start().await;

    let folder = folder_of(&f, id);
    assert_eq!(
        lessons_file(&f, id),
        folder.join("lessons").join("triage.md")
    );
    assert_eq!(
        std::fs::read_to_string(lessons_file(&f, id)).unwrap(),
        "# triage field lessons\n- uploaded\n\n- held\n"
    );
    assert_eq!(
        std::fs::read_to_string(&source).unwrap(),
        "# triage field lessons\n- uploaded\n"
    );
}

#[tokio::test]
async fn a_stop_hook_on_a_manual_session_harvests_what_it_appended() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    {
        let mut store = lock(&f.store);
        let record = AnyRecord::Workspace(Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Workspace {
                id: workspace,
                project,
                name: "w".into(),
                branch: "b".into(),
                base: "main".into(),
                setup: None,
            },
        });
        store.apply(&record, f.me).unwrap();
    }
    let id = f
        .sessions
        .start(workspace, f.worktree.path(), MODEL)
        .await
        .unwrap();
    append(&f, id, "- 2026-12-04: read the labels first\n");

    stop(&f, id, STOP).await;

    until("the lesson to be sent", || !recorder.texts().is_empty()).await;
    let sent = recorder.sent();
    assert_eq!(sent.len(), 1);
    let text = "- 2026-12-04: read the labels first";
    assert_eq!(sent[0].id, crate::lessons::id(id, "triage", text));
    assert_eq!(sent[0].skill, "triage");
    assert_eq!(sent[0].text, text);
    assert_eq!(sent[0].session, id);
    assert_eq!(sent[0].project, Some(project));
    assert!(!sent[0].exported);
}

#[tokio::test]
async fn a_stop_awaiting_background_work_harvests_though_the_state_stays() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    append(&f, id, "- one\n");

    stop(&f, id, STOP_AWAITING).await;

    until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
    assert_eq!(recorder.texts(), ["- one"]);
}

#[tokio::test]
async fn a_lesson_holding_a_known_secret_is_sent_hidden() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    append(&f, id, &format!("- the key was {}\n", f.key));

    stop(&f, id, STOP).await;

    until("the lesson to be sent", || !recorder.texts().is_empty()).await;
    assert_eq!(recorder.texts(), ["- the key was ***"]);
}

#[tokio::test]
async fn a_turn_end_harvest_hides_the_sessions_hook_token() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    let token = f.token(id);
    assert!(!token.is_empty());
    append(
        &f,
        id,
        &format!("- the hook token was {token} and the key {}\n", f.key),
    );

    stop(&f, id, STOP).await;

    until("the lesson to be sent", || !recorder.texts().is_empty()).await;
    assert_eq!(
        recorder.texts(),
        ["- the hook token was *** and the key ***"]
    );
}

#[tokio::test]
async fn a_turn_end_during_a_running_harvest_runs_exactly_one_more() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    slow_next(&f, 1, Duration::from_millis(800));
    append(&f, id, "- one\n");

    stop(&f, id, STOP).await;
    until("the first harvest to start", || runs(&f) == 1).await;
    stop(&f, id, STOP).await;
    stop(&f, id, STOP).await;
    append(&f, id, "- two\n");

    until("one more harvest to run", || runs(&f) == 2).await;
    until("the lessons to be sent", || {
        recorder.texts().contains(&"- two".to_owned())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(runs(&f), 2);
    let sent: std::collections::BTreeSet<String> = recorder.texts().into_iter().collect();
    assert_eq!(
        sent,
        ["- one".to_owned(), "- two".to_owned()]
            .into_iter()
            .collect()
    );
}

#[tokio::test]
async fn an_exit_waits_for_a_running_harvest_harvests_again_then_removes_the_folder() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    slow_next(&f, 1, Duration::from_secs(3));
    append(&f, id, "- one\n");
    stop(&f, id, STOP).await;
    until("the turn-end harvest to start", || runs(&f) == 1).await;
    append(&f, id, "- two\n");

    close(&f, id).await;
    until("the exit to be applied", || {
        f.sessions.inner.live(id).is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        folder_of(&f, id).exists(),
        "the folder went before the running harvest ended"
    );
    assert_eq!(
        runs(&f),
        1,
        "the final harvest ran before the running one ended"
    );

    until("the folder to go", || {
        !folder_of(&f, id).exists() && f.files_gone(id)
    })
    .await;
    assert_eq!(runs(&f), 2);
    let texts = recorder.texts();
    assert!(texts.contains(&"- two".to_owned()), "{texts:?}");
}

#[tokio::test]
async fn a_running_harvest_that_outlasts_its_wait_is_abandoned_and_the_final_harvest_runs() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    quick_ends(&f, Duration::from_millis(200));
    let id = f.start().await;
    slow_next(&f, 1, Duration::from_secs(3));
    stop(&f, id, STOP).await;
    until("the turn-end harvest to start", || runs(&f) == 1).await;
    append(&f, id, "- at the end\n");
    let began = Instant::now();

    close(&f, id).await;

    until("the lesson to be sent", || !recorder.texts().is_empty()).await;
    until("the folder to go", || !folder_of(&f, id).exists()).await;
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(recorder.texts(), ["- at the end"]);
}

#[tokio::test]
async fn the_wait_and_the_final_harvest_each_get_10_seconds() {
    let f = Fixture::new("- wait_input\n").await;

    assert_eq!(f.sessions.inner.harvest_wait(), Duration::from_secs(10));
}

#[tokio::test]
async fn a_lesson_whose_id_the_local_copy_has_stamped_is_not_sent_again() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    append(&f, id, "- one\n");
    stop(&f, id, STOP).await;
    until("the first lesson to be sent", || {
        recorder.texts() == ["- one"]
    })
    .await;
    {
        let mut store = lock(&f.store);
        let mut settings = store.settings().unwrap();
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Lesson(crate::lessons::id(
                id, "triage", "- one",
            ))),
            Stamp {
                seq: 9,
                by: MachineId(uuid::Uuid::from_u128(1)),
            },
        );
        settings.seq += 1;
        assert!(store.apply_settings(settings).unwrap());
    }
    append(&f, id, "- two\n");

    stop(&f, id, STOP).await;

    until("the second lesson to be sent", || {
        recorder.texts().len() == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(recorder.texts(), ["- one", "- two"]);
}

#[tokio::test]
async fn a_turn_end_after_the_end_began_starts_no_harvest_and_none_runs_again() {
    let f = Fixture::new("- wait_input\n").await;
    let _recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    let live = f.sessions.inner.live(id).unwrap();
    let job = || {
        f.sessions
            .inner
            .harvest(id, WorkspaceId::random(), f.sessions.inner.hider())
            .unwrap()
    };
    slow_next(&f, 1, Duration::from_millis(400));
    live.harvesting.turn_ended(job());
    until("the harvest to start", || runs(&f) == 1).await;
    live.harvesting.turn_ended(job());

    live.harvesting.ended(Duration::from_secs(5), id).await;
    live.harvesting.turn_ended(job());

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&f), 1);
}

#[tokio::test]
async fn a_final_harvest_that_outlasts_its_wait_is_abandoned_and_the_folder_still_goes() {
    let f = Fixture::new("- wait_input\n").await;
    let _recorder = lessons_to(&f.sessions);
    with_triage(&f);
    quick_ends(&f, Duration::from_millis(200));
    let id = f.start().await;
    slow_next(&f, 1, Duration::from_secs(2));
    let began = Instant::now();

    close(&f, id).await;

    until("the folder to go", || {
        !folder_of(&f, id).exists() && f.files_gone(id)
    })
    .await;
    assert!(
        began.elapsed() < Duration::from_millis(1500),
        "{:?}",
        began.elapsed()
    );
}

#[tokio::test]
async fn a_failed_end_harvest_still_removes_the_folder_and_adds_nothing() {
    let (f, store) = flaky("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    append(&f, id, "- one\n");
    store.fail_reads(true);

    close(&f, id).await;

    until("the folder to go", || {
        !folder_of(&f, id).exists() && f.files_gone(id)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(recorder.texts().is_empty(), "{:?}", recorder.texts());
}

#[tokio::test]
async fn an_unreadable_store_at_a_turn_end_adds_nothing_and_the_next_turn_end_tries_again() {
    let (f, store) = flaky("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    append(&f, id, "- one\n");
    store.fail_reads(true);

    stop(&f, id, STOP).await;
    until("the harvest to run", || runs(&f) == 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(recorder.texts().is_empty(), "{:?}", recorder.texts());
    store.fail_reads(false);
    stop(&f, id, STOP).await;

    until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
}

#[tokio::test]
async fn the_sessions_token_is_hidden_in_the_end_harvest_after_the_live_entry_is_gone() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    let token = f.token(id);
    append(&f, id, &format!("- the hook token is {token}\n"));

    close(&f, id).await;

    until("the lesson to be sent", || !recorder.texts().is_empty()).await;
    assert!(f.sessions.inner.live(id).is_none());
    assert_eq!(recorder.texts(), ["- the hook token is ***"]);
}

#[tokio::test]
async fn a_turn_end_after_the_exit_starts_nothing() {
    let f = Fixture::new("- wait_input\n").await;
    let _recorder = lessons_to(&f.sessions);
    with_triage(&f);
    let id = f.start().await;
    let token = f.token(id);
    close(&f, id).await;
    until("the folder to go", || !folder_of(&f, id).exists()).await;
    let before = runs(&f);

    let status = post(f.url(id), Some(token), STOP).await;

    assert_eq!(status, 403);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs(&f), before);
}

#[tokio::test]
async fn a_restart_harvests_an_ended_sessions_leftover_lessons_then_removes_its_plugin() {
    let f = Fixture::new("- wait_input\n").await;
    let recorder = lessons_to(&f.sessions);
    let id = SessionId::random();
    {
        let mut store = lock(&f.store);
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Session {
                id,
                workspace: WorkspaceId::random(),
                terminal: TerminalId::random(),
                model: MODEL.into(),
                state: SessionState::Finished,
                ..Session::fixture()
            },
        };
        store.apply(&AnyRecord::Session(record), f.me).unwrap();
    }
    let folder = folder_of(&f, id);
    let plugin = folder
        .join(crate::skills::deliver::PLUGIN)
        .join("skills/triage");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(plugin.join("SKILL.md"), "# Triage").unwrap();
    std::fs::create_dir_all(lessons_file(&f, id).parent().unwrap()).unwrap();
    std::fs::write(
        lessons_file(&f, id),
        "# triage field lessons\n\n- held\n- left\n",
    )
    .unwrap();
    let delivered = crate::lessons::delivered_copy(&folder, "triage");
    std::fs::create_dir_all(delivered.parent().unwrap()).unwrap();
    std::fs::write(&delivered, "# triage field lessons\n\n- held\n").unwrap();

    f.sessions.adopt().await;

    until("the folder to go", || !folder.exists()).await;
    let texts = recorder.texts();
    assert!(texts.contains(&"- left".to_owned()), "{texts:?}");
    assert!(!texts.contains(&"- held".to_owned()), "{texts:?}");
}
