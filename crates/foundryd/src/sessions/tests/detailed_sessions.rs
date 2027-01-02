use foundry_proto::factory::AccountStatus;
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;
use serde_json::{Value, json};

use super::resume_on_its_account::{replacement, resumed, settled};
use super::start_on_an_account::{SCRIPT, account, chosen};
use super::*;

const DETAILS: [&str; 2] = ["verbose", "showThinkingSummaries"];
const GATEWAY: &str = "http://127.0.0.1:9/gateway";

const PERSON: &str =
    "attribution enableAllProjectMcpServers hooks skipDangerousModePermissionPrompt";
const FACTORY: &str =
    "attribution enableAllProjectMcpServers hooks permissions skipDangerousModePermissionPrompt";
const THREAD: &str = "attribution autoCompactEnabled enableAllProjectMcpServers hooks permissions skipDangerousModePermissionPrompt";

const KINDS: [factory::FactoryArgs; 5] = [
    factory::FactoryArgs::Local,
    factory::FactoryArgs::Watching,
    factory::FactoryArgs::Arbiter,
    factory::FactoryArgs::Council,
    factory::FactoryArgs::Thread,
];

fn switch(f: &Fixture, on: bool) {
    let mut store = f.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.detailed_sessions = on;
    store.apply_settings(settings).unwrap();
}

fn bytes(f: &Fixture, id: SessionId) -> Vec<u8> {
    std::fs::read(f.settings_file(id)).unwrap()
}

fn settings(f: &Fixture, id: SessionId) -> Value {
    serde_json::from_slice(&bytes(f, id)).unwrap()
}

fn keys(f: &Fixture, id: SessionId) -> String {
    let settings = settings(f, id);
    let mut keys: Vec<_> = settings.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys.join(" ")
}

fn details(f: &Fixture, id: SessionId) -> [Option<Value>; 2] {
    let settings = settings(f, id);
    DETAILS.map(|key| settings.get(key).cloned())
}

fn shown() -> [Option<Value>; 2] {
    [Some(json!(true)), Some(json!(true))]
}

fn named(f: &Fixture, id: SessionId, mut settings: Value) -> Value {
    for key in DETAILS {
        settings.as_object_mut().unwrap().remove(key);
    }
    let text = settings.to_string().replace(&id.to_string(), "SESSION");
    assert!(text.contains("SESSION"), "{}", f.data.path().display());
    serde_json::from_str(&text).unwrap()
}

fn scheduled() -> StartChoice {
    StartChoice {
        origin: Some(Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(0x5c4e_d01e)),
            slot: EpochMs(1_766_400_000_000),
        }),
        ..StartChoice::default()
    }
}

fn launch(args: factory::FactoryArgs) -> factory::FactoryLaunch {
    factory::FactoryLaunch {
        checks: None,
        builder: String::new(),
        provider: Provider::Claude,
        id: SessionId::random(),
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
    }
}

fn resume() -> Resume {
    Resume {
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
    }
}

async fn prepared(f: &Fixture, kind: Kind<'_>) -> SessionId {
    let id = SessionId::random();
    f.sessions
        .inner
        .prepare_claude(
            id,
            WorkspaceId::random(),
            f.worktree.path(),
            None,
            kind.parts(),
        )
        .await
        .unwrap();
    id
}

async fn fixture() -> Fixture {
    let mut f = Fixture::new(SCRIPT).await;
    super::start_on_an_account::held_login(&mut f, Some(GATEWAY));
    let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
    f
}

#[tokio::test]
async fn every_kind_of_session_holds_both_keys_only_while_the_switch_is_on() {
    let f = fixture().await;
    let (person, scheduled, resume) = (StartChoice::default(), scheduled(), resume());
    let launches = KINDS.map(launch);
    let plain = [
        ("a person's", Kind::Plain(&person), PERSON),
        ("a scheduled one", Kind::Plain(&scheduled), PERSON),
        ("a resumed one", Kind::Resume(&resume), PERSON),
    ];
    let factory = launches.iter().flat_map(|launch| {
        let held = if matches!(launch.args, factory::FactoryArgs::Thread) {
            THREAD
        } else {
            FACTORY
        };
        [
            ("a factory one", Kind::Factory(launch), held),
            (
                "a resumed factory one",
                Kind::FactoryResume(launch, &resume),
                held,
            ),
        ]
    });
    for (number, (name, kind, held)) in plain.into_iter().chain(factory).enumerate() {
        let before = prepared(&f, kind).await;
        switch(&f, true);
        let on = prepared(&f, kind).await;
        switch(&f, false);
        let after = prepared(&f, kind).await;

        assert_eq!(keys(&f, before), held, "{number} {name}");
        assert_eq!(details(&f, on), shown(), "{number} {name}");

        let was = named(&f, before, settings(&f, before));
        assert_eq!(named(&f, on, settings(&f, on)), was, "{number} {name}");

        assert_eq!(keys(&f, after), held, "{number} {name}");
        assert_eq!(
            named(&f, after, settings(&f, after)),
            was,
            "{number} {name}"
        );
    }
}

#[tokio::test]
async fn a_change_leaves_the_file_of_a_running_session_as_it_was() {
    let f = fixture().await;
    account(&f, "a@example.com", AccountStatus::Ready);
    let id = chosen(&f, StartChoice::default()).await.unwrap();
    let held = bytes(&f, id);

    switch(&f, true);
    let next = chosen(&f, StartChoice::default()).await.unwrap();

    assert_eq!(details(&f, next), shown());
    assert_eq!(bytes(&f, id), held);
}

#[tokio::test]
async fn a_resumed_session_follows_the_switch_as_it_is_at_the_resume() {
    for on in [true, false] {
        let f = fixture().await;
        switch(&f, !on);
        let old = settled(&f, None);
        switch(&f, on);

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let again = replacement(&f, old).unwrap().body.id;
        let wanted = if on { shown() } else { [None, None] };
        assert_eq!(details(&f, again), wanted);
    }
}
