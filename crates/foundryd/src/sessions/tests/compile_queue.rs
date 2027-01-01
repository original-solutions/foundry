use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::ids::{ProjectId, ScheduleId};
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;

use super::super::factory::{FactoryArgs, FactoryLaunch, Mark, MarkKind, MarkOwner};
use super::start_on_an_account::{chosen, seen};
use super::*;

const NAMED: &str = "[build]\nrustc-wrapper = \"sccache\"\n";

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn launch(args: FactoryArgs) -> FactoryLaunch {
    FactoryLaunch {
        checks: None,
        builder: String::new(),
        provider: Provider::Claude,
        id: SessionId::random(),
        mark: Mark {
            owner: MarkOwner::Project(ProjectId::random()),
            kind: Some(MarkKind::Build),
        },
        effort: "high".into(),
        env: Vec::new(),
        generation: 0,
        first_body: None,
        comment: None,
        args,
        hub: None,
        run: None,
        suite_elsewhere: false,
        account: None,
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
    }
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

struct Queue {
    f: Fixture,
}

impl Queue {
    async fn new() -> Self {
        Self::started_with(&[]).await
    }

    async fn started_with(named: &[(&str, &str)]) -> Self {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- print_env: RUSTC_WRAPPER
- print_env: FOUNDRY_PLACE
- print_env: DONE_PRINTING
- wait_input
",
        )
        .await;
        let mut inherited = vec![("HOME", f.home.path().to_str().unwrap())];
        inherited.extend(named);
        f.sessions.set_inherited(&inherited);
        put(&f.data.path().join("bin/foundry-hold"), "");
        Self { f }
    }

    async fn given(
        &self,
        provider: Provider,
        kind: Kind<'_>,
        env: &[(String, String)],
    ) -> HashMap<String, String> {
        self.f
            .sessions
            .inner
            .in_the_queue(
                WorkspaceId::random(),
                self.f.worktree.path(),
                provider,
                kind.parts(),
                env.to_vec(),
            )
            .await
            .into_iter()
            .collect()
    }

    fn ours(&self, env: &HashMap<String, String>) -> bool {
        let copy = self.f.data.path().join("bin/foundry-hold");
        env.get("RUSTC_WRAPPER").map(PathBuf::from) == Some(copy)
    }
}

#[tokio::test]
async fn who_started_a_session_says_its_place() {
    let q = Queue::new().await;
    let (factory, resume) = (launch(FactoryArgs::Local), resume());
    for (place, kind) in [
        ("person", Kind::Plain(&StartChoice::default())),
        ("person", Kind::Resume(&resume)),
        ("gate", Kind::Gate(&factory)),
        ("gate", Kind::GateResume(&factory, &resume)),
        ("other", Kind::Plain(&scheduled())),
        ("other", Kind::Factory(&factory)),
        ("other", Kind::FactoryResume(&factory, &resume)),
    ] {
        let env = q.given(Provider::Claude, kind, &[]).await;
        assert_eq!(env["FOUNDRY_PLACE"], place);
        assert_eq!(q.ours(&env), cfg!(target_os = "linux"), "{place}");
    }
}

fn begin_a_run(q: &Queue) -> RunId {
    let run: RunId = "owner__repo__7__1".parse().unwrap();
    let started = RunEvent {
        run: run.clone(),
        generation: 1,
        ts: String::new(),
        ms: 1_234,
        event: "claimed".into(),
        data: serde_json::json!({}),
        cause: None,
    };
    q.f.store
        .lock()
        .unwrap()
        .write_own_run_events(q.f.me, vec![started])
        .unwrap();
    run
}

#[tokio::test]
async fn a_gate_session_waits_from_the_time_its_run_started() {
    let q = Queue::new().await;
    let start = super::super::factory::GateStart {
        project: ProjectId::random(),
        model: MODEL.into(),
        effort: "high".into(),
        run: Some(begin_a_run(&q)),
    };
    let launch = super::super::factory::gate_launch(start);
    assert_eq!(launch.run, None, "its record would call it a build");
    let env = q.given(Provider::Claude, Kind::Gate(&launch), &[]).await;
    assert_eq!(env["FOUNDRY_PLACE"], "gate");
    assert_eq!(env["FOUNDRY_PLACE_SINCE"], "1234");
}

#[tokio::test]
async fn a_session_starts_when_its_runs_first_event_cannot_be_read() {
    let q = Queue::new().await;
    let mut factory = launch(FactoryArgs::Local);
    factory.run = Some(begin_a_run(&q));
    let damaged = rusqlite::Connection::open(q.f.data.path().join("foundry.db"))
        .unwrap()
        .execute(
            "UPDATE factory_records SET record = '{}' WHERE kind = 'run_event'",
            [],
        )
        .unwrap();
    assert_eq!(damaged, 1);
    let before = crate::wall::system_ms();
    let env = q
        .given(Provider::Claude, Kind::Factory(&factory), &[])
        .await;
    assert_eq!(env["FOUNDRY_PLACE"], "other");
    assert!(env["FOUNDRY_PLACE_SINCE"].parse::<u64>().unwrap() >= before);
}

#[tokio::test]
async fn a_resumed_run_keeps_the_time_its_run_started() {
    let q = Queue::new().await;
    let run = begin_a_run(&q);
    let mut factory = launch(FactoryArgs::Local);
    factory.run = Some(run);
    let resume = resume();
    for kind in [
        Kind::Factory(&factory),
        Kind::FactoryResume(&factory, &resume),
    ] {
        let env = q.given(Provider::Claude, kind, &[]).await;
        assert_eq!(env["FOUNDRY_PLACE_SINCE"], "1234");
    }
    let MarkOwner::Project(project) = factory.mark.owner else {
        panic!("the launch is a project's");
    };
    let env = q
        .given(Provider::Claude, Kind::Factory(&factory), &[])
        .await;
    assert_eq!(env["FOUNDRY_PROJECT"], project.to_string());
}

#[tokio::test]
async fn a_codex_session_has_a_place_and_not_the_wrapper() {
    let q = Queue::new().await;
    let factory = launch(FactoryArgs::Local);
    for (place, kind) in [
        ("person", Kind::Plain(&StartChoice::default())),
        ("other", Kind::Factory(&factory)),
    ] {
        let env = q.given(Provider::Codex, kind, &[]).await;
        assert_eq!(env["FOUNDRY_PLACE"], place);
        assert_eq!(env.get("RUSTC_WRAPPER"), None, "{place}");
    }
}

#[tokio::test]
async fn a_session_that_runs_no_command_does_not_have_the_wrapper() {
    let q = Queue::new().await;
    for args in [
        FactoryArgs::Watching,
        FactoryArgs::Arbiter,
        FactoryArgs::Council,
        FactoryArgs::Thread,
    ] {
        let factory = launch(args);
        let env = q
            .given(Provider::Claude, Kind::Factory(&factory), &[])
            .await;
        assert_eq!(env.get("RUSTC_WRAPPER"), None, "{args:?}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_factory_session_is_judged_by_its_own_cargo_home_and_a_persons_by_theirs() {
    let q = Queue::new().await;
    let factory = launch(FactoryArgs::Local);
    let own = q.f.data.path().join("cache/cargo");
    let env = [("CARGO_HOME".to_owned(), own.to_str().unwrap().to_owned())];
    put(&q.f.home.path().join(".cargo/config.toml"), NAMED);

    let person = Kind::Plain(&PLAIN);
    assert!(!q.ours(&q.given(Provider::Claude, person, &[]).await));
    let built = Kind::Factory(&factory);
    assert!(q.ours(&q.given(Provider::Claude, built, &env).await));

    put(&own.join("config.toml"), NAMED);
    assert!(!q.ours(&q.given(Provider::Claude, built, &env).await));
}

#[tokio::test]
async fn a_wrapper_the_daemon_was_started_with_keeps_ours_out() {
    let q = Queue::started_with(&[("RUSTC_WRAPPER", "sccache")]).await;
    let env = q
        .given(Provider::Claude, Kind::Plain(&StartChoice::default()), &[])
        .await;
    assert_eq!(env.get("RUSTC_WRAPPER"), None);
}

#[tokio::test]
async fn the_terminal_of_a_session_has_what_the_queue_gave_it() {
    let q = Queue::new().await;
    let id = chosen(&q.f, StartChoice::default()).await.unwrap();
    let text = seen(&q.f, id).await;
    assert!(text.contains("FOUNDRY_PLACE=person"), "{text}");
    let copy = q.f.data.path().join("bin/foundry-hold");
    #[cfg(target_os = "linux")]
    assert!(
        text.contains(&format!("RUSTC_WRAPPER={}", copy.display())),
        "{text}"
    );
}
