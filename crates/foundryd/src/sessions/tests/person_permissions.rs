use foundry_proto::factory::{AccountKind, AccountStatus};
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;
use serde_json::{Value, json};

use super::resume_on_its_account::{bound, replacement, resumed, settled};
use super::start_on_an_account::{Held, SCRIPT, account, chosen, key, seen};
use super::*;

const FLAG: &str = "--dangerously-skip-permissions";
const KEY: &str = "skipDangerousModePermissionPrompt";
const GATEWAY: &str = "http://127.0.0.1:9/gateway";

fn with_no_hub(f: &mut Fixture, gateway_url: Option<&str>) -> Held {
    let held = super::start_on_an_account::held_login(f, gateway_url);
    let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
    held
}

fn origin() -> Origin {
    Origin::Scheduled {
        schedule: ScheduleId(uuid::Uuid::from_u128(0x5c4e_d01e)),
        slot: EpochMs(1_766_400_000_000),
    }
}

async fn args(f: &Fixture, id: SessionId) -> Vec<String> {
    let settings = f.settings_file(id).display().to_string();
    let script = f.data.path().join("script.yaml").display().to_string();
    let text = seen(f, id).await;
    let shown = Shown { text }.args();
    let (fixture, given) = shown.split_at(2);
    assert_eq!(fixture, ["--script".to_string(), script]);
    given
        .iter()
        .cloned()
        .map(|arg| {
            if arg == settings {
                "SETTINGS".into()
            } else {
                arg
            }
        })
        .collect()
}

fn settings(f: &Fixture, id: SessionId) -> Value {
    serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
}

fn unasked(f: &Fixture, id: SessionId) -> Value {
    let mut expected = claude::settings_json(&f.curl_file(id));
    expected[KEY] = json!(true);
    expected
}

async fn assert_unasked_start_and_resume(f: &Fixture, account: Option<SessionAccount>) {
    let started = chosen(f, StartChoice::default()).await.unwrap();
    let old = settled(f, account);
    let outcome = resumed(f, old).await;
    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let again = replacement(f, old).unwrap().body.id;

    assert_eq!(
        args(f, started).await,
        ["--settings", "SETTINGS", FLAG, "--model", MODEL]
    );
    assert_eq!(
        args(f, again).await,
        [
            "--settings",
            "SETTINGS",
            FLAG,
            "--model",
            "old-model",
            "--resume",
            "conv-a"
        ]
    );
    assert_eq!(settings(f, started), unasked(f, started));
    assert_eq!(settings(f, again), unasked(f, again));
}

#[tokio::test]
async fn a_start_and_a_resume_on_a_subscription_skip_permissions() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);

    assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
}

#[tokio::test]
async fn a_start_and_a_resume_on_the_gateway_skip_permissions() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, Some(GATEWAY));

    assert_unasked_start_and_resume(&f, None).await;
}

#[tokio::test]
async fn a_start_and_a_resume_on_an_api_key_skip_permissions() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, None);
    let record = key(&f, AccountKind::ApiKey, AccountStatus::Ready);

    assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
}

#[tokio::test]
async fn a_start_and_a_resume_on_an_endpoint_skip_permissions() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, None);
    let record = key(&f, AccountKind::Endpoint, AccountStatus::Ready);

    assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
}

#[tokio::test]
async fn a_scheduled_start_skips_permissions_and_refuses_what_is_still_asked() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(
        &f,
        StartChoice {
            origin: Some(origin()),
            ..StartChoice::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(
        args(&f, id).await,
        ["--settings", "SETTINGS", FLAG, "--model", MODEL]
    );
    let mut settings = settings(&f, id);
    assert_eq!(settings[KEY], true);
    let hooks = settings["hooks"].as_object_mut().unwrap();
    assert!(hooks.remove("PermissionRequest").is_some());
    assert_eq!(
        settings,
        unasked(&f, id),
        "the hook is all a scheduled session has that a person's does not"
    );
}

#[tokio::test]
async fn a_scheduled_session_a_person_resumes_skips_permissions() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, Some(GATEWAY));
    let old = settled(&f, None);
    {
        let mut store = f.store.lock().unwrap();
        let mut record = store.session(old).unwrap().unwrap();
        record.body.origin = Some(origin());
        record.version = store.own_next_version().unwrap();
        store.apply(&AnyRecord::Session(record), f.me).unwrap();
    }

    let outcome = resumed(&f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let again = replacement(&f, old).unwrap().body.id;
    let args = args(&f, again).await;
    assert_eq!(args.iter().filter(|a| *a == FLAG).count(), 1, "{args:?}");
    assert_eq!(settings(&f, again), unasked(&f, again));
    assert_eq!(settings(&f, again)["hooks"].get("PermissionRequest"), None);
}

#[tokio::test]
async fn a_person_s_session_has_nothing_else_a_factory_session_has() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let args = args(&f, id).await;
    assert!(args.iter().any(|a| a == FLAG), "{args:?}");
    for factory in [
        "--setting-sources",
        "--strict-mcp-config",
        "--autocompact",
        "--permission-mode",
        "--tools",
    ] {
        assert!(!args.iter().any(|a| a == factory), "{factory}: {args:?}");
    }
    let settings = settings(&f, id);
    assert!(settings.get("sandbox").is_none(), "{settings}");
    assert!(settings.get("permissions").is_none(), "{settings}");
    let hooks = settings["hooks"].as_object().unwrap();
    let report = &hooks["Stop"][0]["hooks"][0]["command"];
    for (event, entries) in hooks {
        for entry in entries.as_array().unwrap() {
            for hook in entry["hooks"].as_array().unwrap() {
                assert_eq!(&hook["command"], report, "{event} only reports");
            }
        }
    }
    let refusing = claude::factory_settings_json(&f.curl_file(id), None);
    assert_ne!(
        settings["hooks"].get("PermissionRequest"),
        refusing["hooks"].get("PermissionRequest")
    );
    assert_eq!(hooks.get("PermissionRequest"), None);
}

#[tokio::test]
async fn nothing_is_written_into_the_person_s_own_claude_folder() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = with_no_hub(&mut f, None);
    let status = super::start_on_an_account::signed_in("d@example.com");
    std::fs::write(held.default.join("status.json"), status).unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    assert_eq!(settings(&f, id)[KEY], true);
    let kept: Vec<_> = std::fs::read_dir(&held.default)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(kept, ["status.json"]);
    assert!(!f.home.path().join(".claude").exists());
    let state = std::fs::read_to_string(f.claude_json()).unwrap();
    assert!(!state.contains("ermissions"), "{state}");
}

#[tokio::test]
async fn every_factory_kind_still_has_the_flag_once() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, Some(GATEWAY));
    for args in [
        factory::FactoryArgs::Local,
        factory::FactoryArgs::Watching,
        factory::FactoryArgs::Arbiter,
        factory::FactoryArgs::Council,
        factory::FactoryArgs::Thread,
    ] {
        let id = SessionId::random();
        let launch = factory::FactoryLaunch {
            checks: None,
            builder: String::new(),
            provider: Provider::Claude,
            id,
            mark: factory::Mark {
                owner: factory::MarkOwner::Director,
                kind: Some(factory::MarkKind::Conversation),
            },
            effort: "high".into(),
            env: vec![],
            generation: 0,
            first_body: None,
            comment: None,
            args,
            hub: None,
            run: None,
            suite_elsewhere: false,
            account: None,
            review: None,
            gate: None,
        };
        let prepared = f
            .sessions
            .inner
            .prepare_claude(
                id,
                WorkspaceId::random(),
                f.worktree.path(),
                None,
                Kind::Factory(&launch).parts(),
            )
            .await
            .unwrap();
        let Agent::Claude(prepared) = prepared.agent else {
            panic!("a factory launch prepares Claude");
        };

        let (argv, _) = prepared.command(&[], MODEL, Some(&launch));

        assert_eq!(argv.iter().filter(|a| *a == FLAG).count(), 1, "{argv:?}");
        let refusing = claude::factory_settings_json(&f.curl_file(id), None);
        assert_eq!(settings(&f, id)[KEY], true);
        assert_eq!(
            settings(&f, id)["hooks"]["PermissionRequest"],
            refusing["hooks"]["PermissionRequest"]
        );
    }
}

#[tokio::test]
async fn what_claude_code_still_asks_shows_as_waiting_for_the_person() {
    let mut f = Fixture::new(SCRIPT).await;
    with_no_hub(&mut f, Some(GATEWAY));
    let id = chosen(&f, StartChoice::default()).await.unwrap();
    let shown = args(&f, id).await;
    assert!(shown.iter().any(|a| a == FLAG), "{shown:?}");

    let asked = loopback_hook(
            &f,
            id,
            r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#,
        )
        .await;

    assert_eq!(asked, StatusCode::NO_CONTENT);
    f.until_state(id, SessionState::WaitingForYou).await;
}
