use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
use foundry_proto::ids::{ProjectId, ScheduleId};
use foundry_proto::record::Origin;
use foundry_proto::settings::OnLimit;
use foundry_proto::units::EpochMs;

use super::super::factory::{FactoryArgs, FactoryLaunch, Mark, MarkKind, MarkOwner};
use super::*;

const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0x5c4e_d01e));
const SLOT: EpochMs = EpochMs(1_766_400_000_000);

fn origin() -> Origin {
    Origin::Scheduled {
        schedule: SCHEDULE,
        slot: SLOT,
    }
}

fn scheduled() -> StartChoice {
    StartChoice {
        origin: Some(origin()),
        limit_minutes: Some(45),
        on_limit: Some(OnLimit::Notify),
        ..StartChoice::default()
    }
}

async fn start_scheduled(f: &Fixture) -> SessionId {
    f.sessions
        .start_chosen(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            None,
            &scheduled(),
        )
        .await
        .unwrap()
}

fn trail(f: &Fixture) -> Vec<TrailEvent> {
    f.store
        .lock()
        .unwrap()
        .slot_events(SCHEDULE, SLOT)
        .unwrap()
        .into_iter()
        .map(|held| {
            assert_eq!(held.owner, f.me);
            assert_eq!(held.body.schedule, SCHEDULE);
            assert_eq!(held.body.slot, SLOT);
            assert!(held.body.at.0 > 0);
            held.body.event
        })
        .collect()
}

fn every_event(store: &Mutex<Store>) -> Vec<ScheduleEvent> {
    store
        .lock()
        .unwrap()
        .schedule_events_since(EpochMs(0))
        .unwrap()
        .into_iter()
        .map(|held| held.body)
        .collect()
}

async fn until_trail(f: &Fixture, what: &str, done: impl Fn(&[TrailEvent]) -> bool) {
    until(what, || done(&trail(f))).await;
}

fn launch() -> FactoryLaunch {
    let project = ProjectId::random();
    FactoryLaunch {
        checks: None,
        builder: String::new(),
        provider: Provider::Claude,
        id: SessionId::random(),
        mark: Mark {
            owner: MarkOwner::Project(project),
            kind: Some(MarkKind::Build),
        },
        effort: "high".into(),
        env: Vec::new(),
        generation: 0,
        first_body: None,
        comment: None,
        args: FactoryArgs::Local,
        hub: None,
        run: None,
        suite_elsewhere: false,
        account: None,
        review: None,
        gate: None,
    }
}

fn prompt(conversation: &str, text: &str) -> &'static str {
    let body = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": conversation,
        "transcript_path": format!("/t/{conversation}.jsonl"),
        "prompt": text,
    });
    Box::leak(body.to_string().into_boxed_str())
}

fn tool(command: &str) -> &'static str {
    let body = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": command},
    });
    Box::leak(body.to_string().into_boxed_str())
}

fn question(message: &str) -> &'static str {
    let body = serde_json::json!({
        "hook_event_name": "Notification",
        "message": message,
    });
    Box::leak(body.to_string().into_boxed_str())
}

#[test]
fn a_scheduled_origin_with_factory_options_is_refused_and_every_other_pair_is_not() {
    let factory = launch();
    assert!(refuse_scheduled_factory(None, None).is_ok());
    assert!(refuse_scheduled_factory(Some(origin()), None).is_ok());
    assert!(refuse_scheduled_factory(None, Some(&factory)).is_ok());
    let refused = refuse_scheduled_factory(Some(origin()), Some(&factory)).unwrap_err();
    assert!(
        matches!(refused, SessionError::ScheduledFactory),
        "{refused}"
    );
    assert_eq!(
        refused.to_string(),
        "a scheduled session never starts with factory options"
    );
}

#[tokio::test]
async fn a_scheduled_start_skips_permissions_with_no_factory_options() {
    let f = Fixture::new("- print_args\n- print: ARGS-DONE\n- wait_input\n").await;
    let plain = f.start().await;
    let id = start_scheduled(&f).await;

    let shown = Shown::until(&f, id, |s| s.text.contains("ARGS-DONE")).await;
    let args = shown.args();
    let flags = args
        .iter()
        .filter(|a| *a == "--dangerously-skip-permissions")
        .count();
    assert_eq!(flags, 1, "{args:?}");
    for factory in [
        "--effort",
        "--setting-sources",
        "--strict-mcp-config",
        "--autocompact",
    ] {
        assert!(!args.iter().any(|a| a == factory), "{factory}: {args:?}");
    }
    assert!(args.iter().any(|a| a == "--settings"), "{args:?}");

    let settings_of = |id: SessionId| {
        let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
        text.replace(&f.curl_file(id).display().to_string(), "CURL")
            .replace(&id.to_string(), "ID")
    };
    let mut settings: serde_json::Value = serde_json::from_str(&settings_of(id)).unwrap();
    let persons: serde_json::Value = serde_json::from_str(&settings_of(plain)).unwrap();
    assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
    assert_eq!(settings.get("sandbox"), None);
    let hooks = settings["hooks"].as_object_mut().unwrap();
    assert!(hooks.remove("PermissionRequest").is_some());
    assert_eq!(settings, persons);
}

mod permission_requests {
    use std::process::{Command, Stdio};

    use serde_json::{Value, json};

    use super::*;

    async fn fixture() -> Fixture {
        Fixture::in_dir("- wait_input\n", &std::env::temp_dir()).await
    }

    async fn prepared(f: &Fixture, kind: Kind<'_>) -> (bool, Value) {
        let id = SessionId::random();
        let prepared = f
            .sessions
            .inner
            .clone()
            .prepare_claude(
                id,
                WorkspaceId::random(),
                f.worktree.path(),
                None,
                kind.parts(),
            )
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let Agent::Claude(launch) = prepared.agent else {
            panic!("the session is not a Claude one");
        };
        let settings = std::fs::read(f.settings_file(id)).unwrap();
        (
            launch.skips_permissions,
            serde_json::from_slice(&settings).unwrap(),
        )
    }

    async fn entry(f: &Fixture) -> Value {
        let (_, settings) = prepared(f, Kind::Plain(&scheduled())).await;
        let entries = settings["hooks"]["PermissionRequest"].as_array().cloned();
        let mut entries = entries.expect("a scheduled session has a PermissionRequest hook");
        assert_eq!(entries.len(), 1, "{entries:?}");
        entries.remove(0)
    }

    #[tokio::test]
    async fn a_scheduled_start_has_the_hook_and_one_a_person_starts_or_resumes_has_none() {
        let f = fixture().await;
        let resume = Resume {
            workspace: WorkspaceId::random(),
            model: MODEL.into(),
            from: SessionId::random(),
            name: None,
            folder: None,
            conversation: "conv-1".into(),
            transcript: None,
            account: None,
            provider: Provider::Claude,
            review: None,
            gate: None,
        };

        for (start, kind, refuses) in [
            ("scheduled", Kind::Plain(&scheduled()), true),
            ("a person's", Kind::Plain(&StartChoice::default()), false),
            ("resumed", Kind::Resume(&resume), false),
        ] {
            let (skips, settings) = prepared(&f, kind).await;

            assert!(skips, "{start}");
            assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
            assert_eq!(settings.get("sandbox"), None, "{start}");
            assert_eq!(
                settings["hooks"].get("PermissionRequest").is_some(),
                refuses,
                "{start}"
            );
        }
    }

    fn answered(entry: &Value, payload: &str, posted: bool) -> (String, Value) {
        let dir = tempfile::tempdir().unwrap();
        let body = dir.path().join("body");
        let curl = dir.path().join("curl");
        let exit = if posted { 0 } else { 22 };
        let stub = format!("#!/bin/sh\ncat > '{}'\nexit {exit}\n", body.display());
        std::fs::write(&curl, stub).unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap();
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(entry["hooks"][0]["command"].as_str().unwrap())
            .env("PATH", format!("{}:{path}", dir.path().display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        (
            std::fs::read_to_string(body).unwrap(),
            serde_json::from_slice(&output.stdout).unwrap(),
        )
    }

    #[tokio::test]
    async fn one_is_posted_and_refused_whatever_the_post_did() {
        let f = fixture().await;
        let entry = entry(&f).await;
        let payload = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;

        for posted in [true, false] {
            let (body, answer) = answered(&entry, payload, posted);

            assert_eq!(body, payload);
            let decision = &answer["hookSpecificOutput"]["decision"];
            let message = &decision["message"];
            assert!(message.is_string(), "{answer}");
            assert_eq!(
                answer,
                json!({"hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": {"behavior": "deny", "message": message},
                }})
            );
        }
    }

    #[tokio::test]
    async fn the_refusal_says_nobody_answers_and_what_to_do_instead() {
        let f = fixture().await;
        let (_, answer) = answered(&entry(&f).await, "{}", true);
        let message = answer["hookSpecificOutput"]["decision"]["message"]
            .as_str()
            .unwrap();

        for words in ["nobody", "did not run", "another way", "last message"] {
            assert!(message.contains(words), "{words}: {message}");
        }
        assert!(!message.contains("FACTORY"), "{message}");
    }

    #[tokio::test]
    async fn every_tool_but_the_agent_s_question_is_refused() {
        let f = fixture().await;

        assert_eq!(entry(&f).await["matcher"], "^(?!AskUserQuestion$)");
    }

    #[tokio::test]
    async fn a_question_the_agent_asks_is_waiting_for_you() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        let asks =
            r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{}}"#;

        for body in [
            prompt("conv-1", "go"),
            asks,
            question("Claude needs your attention"),
        ] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }

        f.until_state(id, SessionState::WaitingForYou).await;
    }
}

#[tokio::test]
async fn a_scheduled_session_record_holds_its_origin_and_a_plain_one_holds_none() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    let plain = f.start().await;
    let prompted = start_on(&f, "hello").await;

    assert_eq!(f.record(id).unwrap().body.origin, Some(origin()));
    assert_eq!(f.record(plain).unwrap().body.origin, None);
    assert_eq!(f.record(prompted).unwrap().body.origin, None);
}

#[tokio::test]
async fn a_scheduled_start_writes_started_once_with_its_limit() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    until_trail(&f, "started", |t| !t.is_empty()).await;
    settle().await;
    assert_eq!(
        trail(&f),
        [TrailEvent::Started {
            session: id,
            limit_minutes: 45,
            on_limit: OnLimit::Notify,
        }]
    );
}

#[tokio::test]
async fn the_first_prompt_is_first_prompt_with_its_transcript_and_a_later_one_is_prompted() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    fail_next_writes(&f, 1);
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "second")).await,
        StatusCode::NO_CONTENT
    );

    let firsts: Vec<TrailEvent> = trail(&f)
        .into_iter()
        .filter(|e| matches!(e, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
        .collect();
    assert_eq!(
        firsts,
        [
            TrailEvent::FirstPrompt {
                transcript: Some("/t/conv-1.jsonl".into())
            },
            TrailEvent::Prompted,
        ]
    );
    assert!(trail(&f).contains(&TrailEvent::State {
        to: TrailState::Working,
        waiting_for: None,
    }));
}

#[tokio::test]
async fn a_question_after_a_tool_is_waiting_for_you_naming_that_tool() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    for body in [prompt("conv-1", "go"), tool("ls"), question("May I?")] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }

    let states: Vec<TrailEvent> = trail(&f)
        .into_iter()
        .filter(|e| matches!(e, TrailEvent::State { .. }))
        .collect();
    assert_eq!(
        states.last(),
        Some(&TrailEvent::State {
            to: TrailState::WaitingForYou,
            waiting_for: Some("Bash".into()),
        })
    );
}

#[tokio::test]
async fn a_scheduled_session_that_exits_writes_ended_with_its_code() {
    let f = Fixture::new("- wait_input\n- exit: 3\n").await;
    let id = start_scheduled(&f).await;
    f.enter(id).await;

    until_trail(&f, "ended", |t| {
        t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
    })
    .await;
    let trail = trail(&f);
    assert!(
        trail.contains(&TrailEvent::Ended { code: Some(3) }),
        "{trail:?}"
    );
    assert!(trail.contains(&TrailEvent::State {
        to: TrailState::Failed,
        waiting_for: None,
    }));
}

fn ends(f: &Fixture) -> Vec<TrailEvent> {
    trail(f)
        .into_iter()
        .filter(|e| matches!(e, TrailEvent::Ended { .. }))
        .collect()
}

const ENDS_BY_ITS_HOOK: &str =
    "- wait_input\n- hook: {event: SessionEnd}\n- wait_input\n- exit: 0\n";

#[tokio::test]
async fn a_session_that_finishes_by_its_end_hook_then_exits_writes_ended_once() {
    let f = Fixture::new(ENDS_BY_ITS_HOOK).await;
    let id = start_scheduled(&f).await;
    f.enter(id).await;
    f.until_state(id, SessionState::Finished).await;
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
}

#[tokio::test]
async fn an_exit_applied_again_after_a_restart_writes_no_second_ended() {
    let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);

    std::fs::write(f.settings_file(id), "{}").unwrap();
    restart(&mut f).await;
    until("its files to go again", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
}

#[tokio::test]
async fn a_trail_that_cannot_be_read_at_the_first_prompt_is_read_again_before_it_is_written() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::SlotEvents, 1);
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );

    assert_eq!(f.store.lock().unwrap().failing(Op::SlotEvents), 0);
    assert_eq!(prompts(&f), [first_prompt()]);
}

#[tokio::test]
async fn a_background_tasks_notice_is_no_prompt_and_still_sets_the_session_to_work() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    let stop = r#"{"hook_event_name":"Stop","session_id":"conv-1"}"#;
    for body in [prompt("conv-1", "first"), stop] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }
    f.until_state(id, SessionState::Idle).await;

    let notice = "<task-notification>\n<task-id>bt5c8fuom</task-id>\n</task-notification>";
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", notice)).await,
        StatusCode::NO_CONTENT
    );
    f.until_state(id, SessionState::Working).await;
    assert_eq!(prompts(&f), [first_prompt()]);

    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "mine now")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(prompts(&f), [first_prompt(), TrailEvent::Prompted]);
}

#[tokio::test]
async fn a_slot_with_a_row_this_build_cannot_read_still_takes_its_prompt_and_its_end() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;
    limit::spoil_slot(&f, SCHEDULE, SLOT);

    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );
    f.until_state(id, SessionState::Working).await;
    assert_eq!(readable(&f, prompted_or_first), [first_prompt()]);

    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    let ended = |e: &TrailEvent| matches!(e, TrailEvent::Ended { .. });
    assert_eq!(readable(&f, ended), [TrailEvent::Ended { code: Some(0) }]);
}

fn prompted_or_first(event: &TrailEvent) -> bool {
    matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted)
}

fn readable(f: &Fixture, wanted: impl Fn(&TrailEvent) -> bool) -> Vec<TrailEvent> {
    let store = f.store.lock().unwrap();
    let held = store.readable_slot_events(SCHEDULE, SLOT).unwrap();
    held.into_iter()
        .map(|held| held.body.event)
        .filter(wanted)
        .collect()
}

#[tokio::test]
async fn a_first_prompt_that_cannot_be_written_is_written_once_the_store_answers() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::ApplyFactory, 2);
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );

    assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
    assert_eq!(prompts(&f), [first_prompt()]);
}

fn last_state(f: &Fixture) -> Option<TrailEvent> {
    trail(f)
        .into_iter()
        .rfind(|e| matches!(e, TrailEvent::State { .. }))
}

#[tokio::test]
async fn a_question_names_no_tool_used_before_the_newest_prompt() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    for body in [
        prompt("conv-1", "go"),
        tool("ls"),
        prompt("conv-1", "again"),
        question("May I?"),
    ] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }

    assert_eq!(
        last_state(&f),
        Some(TrailEvent::State {
            to: TrailState::WaitingForYou,
            waiting_for: None,
        })
    );
}

#[tokio::test]
async fn a_question_with_no_tool_since_the_prompt_names_none() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    for body in [prompt("conv-1", "go"), question("May I?")] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }

    assert_eq!(
        last_state(&f),
        Some(TrailEvent::State {
            to: TrailState::WaitingForYou,
            waiting_for: None,
        })
    );
}

fn prompts(f: &Fixture) -> Vec<TrailEvent> {
    trail(f)
        .into_iter()
        .filter(|e| matches!(e, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
        .collect()
}

fn first_prompt() -> TrailEvent {
    TrailEvent::FirstPrompt {
        transcript: Some("/t/conv-1.jsonl".into()),
    }
}

#[tokio::test]
async fn a_retried_first_hook_writes_only_first_prompt() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    fail_next_writes(&f, 2);
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );

    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
    assert_eq!(prompts(&f), [first_prompt()]);
}

async fn restart(f: &mut Fixture) {
    stopped(f).await;
    adopted(f).await;
}

async fn stopped(f: &mut Fixture) {
    f.server.abort();
    let _ = (&mut f.server).await;
    let new = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        f.sessions.inner.config.clone(),
    )
    .with_secrets(f.secrets.clone())
    .with_folders(crate::workspaces::folder_in);
    drop(std::mem::replace(&mut f.sessions, new));
}

async fn adopted(f: &mut Fixture) {
    f.sessions.adopt().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
        .await
        .unwrap();
    let router = f.sessions.router();
    f.server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
}

#[tokio::test]
async fn a_daemon_restart_between_the_first_prompt_and_the_next_still_writes_prompted() {
    let mut f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "first")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(prompts(&f), [first_prompt()]);

    restart(&mut f).await;
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "second")).await,
        StatusCode::NO_CONTENT
    );

    assert_eq!(prompts(&f), [first_prompt(), TrailEvent::Prompted]);
}

async fn no_restore(_: WorkspaceId, _: Option<String>) -> Result<Result<(), String>, SessionError> {
    panic!("nothing is restored");
}

#[tokio::test]
async fn a_resumed_scheduled_session_has_no_origin_and_writes_no_trail() {
    let f = Fixture::new("- wait_input\n").await;
    let transcript = f.data.path().join("conv-a.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let old = SessionId::random();
    {
        let mut store = f.store.lock().unwrap();
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Session {
                id: old,
                workspace: WorkspaceId::random(),
                terminal: foundry_proto::ids::TerminalId::random(),
                model: "old-model".into(),
                state: SessionState::Finished,
                name: Some("kept".into()),
                since: Some(crate::wall::system_ms()),
                folder: Some(f.worktree.path().to_string_lossy().into_owned()),
                conversation: Some("conv-a".into()),
                transcript: Some(transcript.to_string_lossy().into_owned()),
                origin: Some(origin()),
                ..Session::fixture()
            },
        };
        store.apply(&AnyRecord::Session(record), f.me).unwrap();
    }

    let worktree = f.worktree.path().to_path_buf();
    let sessions = &f.sessions;
    let outcome = sessions
        .unsettle(old, no_restore, |resume| async move {
            sessions.start_resumed(&worktree, &resume).await
        })
        .await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new: Vec<Record<Session>> = f
        .store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .filter(|r| r.body.resumed_from == Some(old))
        .collect();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].body.origin, None);
    settle().await;
    assert_eq!(trail(&f), []);
}

#[tokio::test]
async fn an_unscheduled_session_writes_no_trail() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = f.start().await;
    for body in [prompt("conv-1", "go"), tool("ls"), question("May I?")] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }
    f.enter(id).await;
    until("the session to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    settle().await;

    assert_eq!(every_event(&f.store), []);
}

#[tokio::test]
async fn no_trail_record_holds_a_prompt_a_question_or_a_tool_input() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    let markers = [
        "MARKER-FIRST-PROMPT-71",
        "MARKER-LATER-PROMPT-72",
        "MARKER-QUESTION-73",
        "MARKER-TOOL-INPUT-74",
    ];
    for body in [
        prompt("conv-1", markers[0]),
        prompt("conv-1", markers[1]),
        tool(markers[3]),
        question(markers[2]),
    ] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }
    f.enter(id).await;
    until_trail(&f, "ended", |t| {
        t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
    })
    .await;

    let events = every_event(&f.store);
    assert!(events.len() >= 5, "{events:?}");
    let written = serde_json::to_string(&events).unwrap();
    for marker in markers {
        assert!(!written.contains(marker), "{marker} in {written}");
    }
}

#[tokio::test]
async fn a_machine_that_holds_a_scheduled_session_by_sync_writes_no_trail_of_its_own() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "go")).await,
        StatusCode::NO_CONTENT
    );
    until_trail(&f, "prompted", |t| {
        t.iter()
            .any(|e| matches!(e, TrailEvent::FirstPrompt { .. }))
    })
    .await;

    let other = Fixture::new("- wait_input\n").await;
    assert_ne!(other.me, f.me);
    let held = f.store.lock().unwrap().since(f.me, 0).unwrap();
    for record in &held {
        other.store.lock().unwrap().apply(record, f.me).unwrap();
    }
    let factory = f
        .store
        .lock()
        .unwrap()
        .factory_since(f.me, 0, usize::MAX)
        .unwrap();
    for record in &factory {
        other
            .store
            .lock()
            .unwrap()
            .apply_factory(record, f.me)
            .unwrap();
    }
    assert_eq!(
        other
            .store
            .lock()
            .unwrap()
            .session(id)
            .unwrap()
            .unwrap()
            .body
            .origin,
        Some(origin())
    );

    other.sessions.adopt().await;
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
    );
    for body in [prompt("conv-1", "again"), question("May I?")] {
        let _ = hooks::hook(
            State(other.sessions.inner.clone()),
            ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
            UrlPath(id.to_string()),
            headers.clone(),
            Bytes::from_static(body.as_bytes()),
        )
        .await;
    }
    settle().await;

    let theirs: Vec<MachineId> = other
        .store
        .lock()
        .unwrap()
        .schedule_events_since(EpochMs(0))
        .unwrap()
        .into_iter()
        .map(|held| held.owner)
        .collect();
    assert!(!theirs.is_empty());
    assert!(theirs.iter().all(|owner| *owner == f.me), "{theirs:?}");
    assert_eq!(theirs.len(), every_event(&f.store).len());
}

fn started(f: &Fixture) -> Vec<TrailEvent> {
    trail(f)
        .into_iter()
        .filter(|e| matches!(e, TrailEvent::Started { .. }))
        .collect()
}

fn live_session_records(f: &Fixture) -> usize {
    f.store
        .lock()
        .unwrap()
        .since(f.me, 0)
        .unwrap()
        .iter()
        .filter(|record| matches!(record, AnyRecord::Session(held) if !held.deleted))
        .count()
}

fn session_records(f: &Fixture) -> usize {
    f.store
        .lock()
        .unwrap()
        .since(f.me, 0)
        .unwrap()
        .iter()
        .filter(|record| matches!(record, AnyRecord::Session(_)))
        .count()
}

#[tokio::test]
async fn a_started_that_cannot_be_written_fails_the_start_and_leaves_no_session_record() {
    let f = Fixture::new("- wait_input\n").await;
    f.store.lock().unwrap().fail(Op::ApplyFactory, 1);
    let start = f
        .sessions
        .start_chosen(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            None,
            &scheduled(),
        )
        .await;
    settle().await;

    assert!(start.is_err());
    assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
    assert_eq!(live_session_records(&f), 0);
    assert_eq!(session_records(&f), 0);
    assert_eq!(started(&f), []);
}

#[tokio::test]
async fn a_session_record_that_cannot_be_written_writes_no_started() {
    let f = Fixture::new("- wait_input\n").await;
    f.store.lock().unwrap().fail(Op::Apply("session"), 1);
    let start = f
        .sessions
        .start_chosen(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            None,
            &scheduled(),
        )
        .await;
    settle().await;

    assert!(start.is_err());
    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
    assert_eq!(live_session_records(&f), 0);
    assert_eq!(started(&f), []);
}

#[tokio::test]
async fn a_started_is_written_with_the_session_record_that_holds_its_origin() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    assert_eq!(f.record(id).unwrap().body.origin, Some(origin()));
    assert_eq!(
        started(&f),
        [TrailEvent::Started {
            session: id,
            limit_minutes: 45,
            on_limit: OnLimit::Notify,
        }]
    );
    let since = f.record(id).unwrap().body.since.unwrap();
    assert_eq!(
        times_of(&f, |e| matches!(e, TrailEvent::Started { .. })),
        [EpochMs(since)]
    );
}

fn times_of(f: &Fixture, which: impl Fn(&TrailEvent) -> bool) -> Vec<EpochMs> {
    every_event(&f.store)
        .into_iter()
        .filter(|held| which(&held.event))
        .map(|held| held.at)
        .collect()
}

const RETRIED_FOR_MS: u64 = 1_000;

#[tokio::test]
async fn a_prompt_whose_record_is_written_on_a_retry_keeps_the_time_the_hook_arrived() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::Apply("session"), 4);
    let arrived = crate::wall::system_ms();
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "go")).await,
        StatusCode::NO_CONTENT
    );
    until_trail(&f, "the first prompt and its state", |t| {
        t.iter()
            .any(|e| matches!(e, TrailEvent::FirstPrompt { .. }))
            && t.iter().any(|e| matches!(e, TrailEvent::State { .. }))
    })
    .await;

    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
    let since = f.record(id).unwrap().body.since.unwrap();
    assert!(since < arrived + RETRIED_FOR_MS, "{since} {arrived}");
    let first = times_of(&f, |e| matches!(e, TrailEvent::FirstPrompt { .. }));
    let state = times_of(&f, |e| matches!(e, TrailEvent::State { .. }));
    assert_eq!(first, [EpochMs(since)]);
    assert_eq!(state, [EpochMs(since)]);
}

#[tokio::test]
async fn an_exit_whose_record_is_written_on_a_retry_keeps_the_time_of_the_exit() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::Apply("session"), 4);
    let exited = crate::wall::system_ms();
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
    let since = f.record(id).unwrap().body.since.unwrap();
    assert!(since < exited + RETRIED_FOR_MS, "{since} {exited}");
    assert_eq!(
        times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
        [EpochMs(since)]
    );
}

#[tokio::test]
async fn an_exit_after_the_end_hook_is_stamped_with_the_exit_not_the_hook() {
    let f = Fixture::new(ENDS_BY_ITS_HOOK).await;
    let id = start_scheduled(&f).await;
    f.enter(id).await;
    f.until_state(id, SessionState::Finished).await;
    let finished = f.record(id).unwrap().body.since.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let exited = crate::wall::system_ms();
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    let ended = times_of(&f, |e| matches!(e, TrailEvent::Ended { .. }));
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(ended[0].0 >= exited, "{ended:?} {exited} {finished}");
}

#[tokio::test]
async fn an_ended_left_unwritten_at_a_restart_keeps_the_time_the_session_ended() {
    let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);
    f.enter(id).await;
    f.until_state(id, SessionState::Finished).await;
    let finished = f.record(id).unwrap().body.since.unwrap();
    tokio::time::sleep(Duration::from_millis(RETRIED_FOR_MS)).await;
    assert!(!f.files_gone(id));
    assert!(ends(&f).is_empty());

    restart(&mut f).await;
    f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(
        times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
        [EpochMs(finished)]
    );
}

#[tokio::test]
async fn an_exit_read_and_written_after_an_outage_keeps_the_time_of_the_exit() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::Since, 4);
    f.store.lock().unwrap().fail(Op::Apply("session"), 4);
    let exited = crate::wall::system_ms();
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(f.store.lock().unwrap().failing(Op::Since), 0);
    let since = f.record(id).unwrap().body.since.unwrap();
    assert!(since < exited + RETRIED_FOR_MS, "{since} {exited}");
    assert_eq!(
        times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
        [EpochMs(since)]
    );
}

#[tokio::test]
async fn a_working_session_whose_exit_is_found_at_a_restart_ends_when_it_is_found() {
    let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "go")).await,
        StatusCode::NO_CONTENT
    );
    f.until_state(id, SessionState::Working).await;
    let working = f.record(id).unwrap().body.since.unwrap();
    let terminal = f.record(id).unwrap().body.terminal;

    stopped(&mut f).await;
    f.enter(id).await;
    until("the terminal to end", || {
        f.store
            .lock()
            .unwrap()
            .terminal(terminal)
            .unwrap()
            .is_some_and(|t| has_ended(&t))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let found = crate::wall::system_ms();
    adopted(&mut f).await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;

    let since = f.record(id).unwrap().body.since.unwrap();
    assert!(since >= found, "{since} {found} {working}");
    assert_eq!(
        times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
        [EpochMs(since)]
    );
}

async fn working_and_quiet(f: &Fixture) -> SessionId {
    let id = start_scheduled(f).await;
    assert_eq!(
        loopback_hook(f, id, prompt("conv-1", "go")).await,
        StatusCode::NO_CONTENT
    );
    f.until_state(id, SessionState::Working).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    id
}

#[tokio::test]
async fn a_stall_written_on_a_retry_keeps_the_time_the_session_went_quiet() {
    let f = Fixture::new("- wait_input\n").await;
    let id = working_and_quiet(&f).await;

    tokio::time::pause();
    settle().await;
    fail_next_writes(&f, 1);
    let stalled = crate::wall::system_ms();
    tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
    until_paused("the first stall write to fail", || {
        f.store.lock().unwrap().failing(Op::Apply("session")) == 0
    })
    .await;
    std::thread::sleep(Duration::from_millis(RETRIED_FOR_MS));
    for _ in 0..200 {
        if f.state(id) == Some(SessionState::Stuck) {
            break;
        }
        settle().await;
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    assert_eq!(f.state(id), Some(SessionState::Stuck));
    tokio::time::resume();
    until_trail(&f, "the stall", |t| {
        t.iter().any(|e| {
            matches!(
                e,
                TrailEvent::State {
                    to: TrailState::Stuck,
                    ..
                }
            )
        })
    })
    .await;

    let since = f.record(id).unwrap().body.since.unwrap();
    assert!(since < stalled + RETRIED_FOR_MS, "{since} {stalled}");
    assert_eq!(
        times_of(&f, |e| matches!(
            e,
            TrailEvent::State {
                to: TrailState::Stuck,
                ..
            }
        )),
        [EpochMs(since)]
    );
}

#[tokio::test]
async fn a_session_silent_past_the_stuck_wait_writes_one_stuck_state() {
    let f = Fixture::new("- wait_input\n").await;
    let id = working_and_quiet(&f).await;

    tokio::time::pause();
    settle().await;
    tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
    until_paused("the session to be stuck", || {
        f.state(id) == Some(SessionState::Stuck)
    })
    .await;
    tokio::time::resume();
    settle().await;

    let stuck: Vec<_> = trail(&f)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                TrailEvent::State {
                    to: TrailState::Stuck,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(
        stuck,
        [TrailEvent::State {
            to: TrailState::Stuck,
            waiting_for: None,
        }]
    );
}

#[tokio::test]
async fn a_turn_that_ends_writes_an_idle_state() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;

    for body in [prompt("conv-1", "go"), r#"{"hook_event_name":"Stop"}"#] {
        assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    }
    f.until_state(id, SessionState::Idle).await;

    assert_eq!(
        last_state(&f),
        Some(TrailEvent::State {
            to: TrailState::Idle,
            waiting_for: None,
        })
    );
}

#[tokio::test]
async fn an_ended_that_cannot_be_written_is_written_once_the_store_answers() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::ApplyFactory, 2);
    f.enter(id).await;

    until_trail(&f, "ended", |t| {
        t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
    })
    .await;
    until("its files to go", || f.files_gone(id)).await;
    settle().await;
    assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
    let since = f.record(id).unwrap().body.since.unwrap();
    let ended: Vec<EpochMs> = every_event(&f.store)
        .into_iter()
        .filter(|held| matches!(held.event, TrailEvent::Ended { .. }))
        .map(|held| held.at)
        .collect();
    assert_eq!(ended, [EpochMs(since)]);
}

#[tokio::test]
async fn a_state_that_cannot_be_written_still_moves_the_session() {
    let f = Fixture::new("- wait_input\n").await;
    let id = start_scheduled(&f).await;
    until_trail(&f, "started", |t| !t.is_empty()).await;

    f.store.lock().unwrap().fail(Op::ApplyFactory, 1);
    assert_eq!(
        loopback_hook(&f, id, prompt("conv-1", "go")).await,
        StatusCode::NO_CONTENT
    );

    f.until_state(id, SessionState::Working).await;
    assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
}

#[tokio::test]
async fn an_ended_whose_trail_cannot_be_read_is_read_again_before_it_is_written() {
    let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = start_scheduled(&f).await;
    f.enter(id).await;
    until("its files to go", || f.files_gone(id)).await;
    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);

    std::fs::write(f.settings_file(id), "{}").unwrap();
    f.store.lock().unwrap().fail(Op::SlotEvents, 1);
    restart(&mut f).await;
    until("its files to go again", || f.files_gone(id)).await;
    settle().await;

    assert_eq!(f.store.lock().unwrap().failing(Op::SlotEvents), 0);
    assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
}
