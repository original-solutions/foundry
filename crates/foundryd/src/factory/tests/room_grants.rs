use super::*;
use crate::coordinator::Coordinator;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_acting_coordinator_grants_room_each_scan_and_drops_its_asks_when_it_stops_acting() {
    let (_dir, store) = open_store();
    let host = fake_host();
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store, me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let seen = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a grant pass", || !seen.grants.lock().unwrap().is_empty());
    })
    .await
    .unwrap();
    assert_eq!(host.drops.load(Ordering::SeqCst), 0);
    clock.advance(SCAN);
    let seen = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a grant pass on the next scan", || {
            seen.grants.lock().unwrap().len() >= 2
        });
    })
    .await
    .unwrap();
    assert_eq!(
        host.grants.lock().unwrap()[1],
        SCAN,
        "on the sleep-counting clock"
    );
    host.acting.store(false, Ordering::SeqCst);
    clock.advance(SCAN);
    let seen = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the asks are dropped", || {
            seen.drops.load(Ordering::SeqCst) > 0
        });
    })
    .await
    .unwrap();
    let granted = host.grants.lock().unwrap().len();
    clock.advance(SCAN);
    a_while().await;
    assert_eq!(
        host.grants.lock().unwrap().len(),
        granted,
        "a machine that does not act grants nothing"
    );
    running.abort();
}

struct NoDial;

impl crate::sync::Dialer for NoDial {
    fn dial(
        &self,
        _: &foundry_proto::settings::Machine,
    ) -> futures::future::BoxFuture<'static, std::io::Result<crate::sync::Conn>> {
        Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
    }
}

pub(super) fn daemon(data: &std::path::Path) -> Daemon {
    let me = me();
    let store = Arc::new(Mutex::new(Store::open(data.join("foundry.db")).unwrap()));
    let peers = crate::sync::Peers::new(me, store.clone(), Arc::new(NoDial));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    let terminals = Arc::new(crate::terminals::Terminals::new(
        me,
        store.clone(),
        data,
        "foundry-holder".into(),
    ));
    let workspaces = Arc::new(crate::workspaces::Workspaces::new(
        me,
        store.clone(),
        data,
        terminals.clone(),
    ));
    let sessions = Arc::new(crate::sessions::Sessions::new(
        me,
        store.clone(),
        terminals.clone(),
        data,
        crate::sessions::Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["claude".into()],
            claude_json: data.join(".claude.json"),
            hook_port: 9,
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        },
    ));
    let coordinator: Arc<dyn ActingCoordinator> = coordinator;
    let asker = crate::api::factory::room_asker(
        peers.clone(),
        coordinator.clone(),
        tokio::runtime::Handle::current(),
    );
    let api = crate::api::Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
    let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::MemorySecrets::default());
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
    Daemon {
        reach: crate::api::factory::reach(&api),
        asker,
        coordinator,
        secrets: secrets.clone(),
        clock: clock.clone(),
        trackers: Trackers::new(secrets, clock),
        home: data.to_path_buf(),
        runtime: tokio::runtime::Handle::current(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_daemons_tracker_names_the_projects_login_to_post_a_review() {
    let dir = tempfile::tempdir().unwrap();
    let host = daemon(dir.path());
    host.secrets
        .set("github:softfac-bot", "ghp_loginTokenValue0123456789")
        .unwrap();
    let watched = Watched {
        project: project(1),
        repo: "rawphp/softfac".into(),
        login: "softfac-bot".into(),
        logins: vec!["softfac-bot".into()],
        host: None,
        host_login: None,
        director: String::new(),
    };
    tokio::task::spawn_blocking(move || {
        let (tracker, _) = host
            .tracker(&watched)
            .expect("a tracker for the held login");
        let poster = tracker.review_poster().unwrap();
        assert_eq!(poster.login, "softfac-bot");
        assert_eq!(poster.token, "ghp_loginTokenValue0123456789");
    })
    .await
    .unwrap();
}

fn director_watched(director: &str) -> Watched {
    Watched {
        project: project(1),
        repo: "rawphp/softfac".into(),
        login: "softfac-bot".into(),
        logins: vec!["softfac-bot".into()],
        host: None,
        host_login: None,
        director: director.into(),
    }
}

fn holding_three_logins(data: &std::path::Path) -> Daemon {
    let host = daemon(data);
    for (login, token) in [
        ("softfac-bot", "ghp_loginTokenValue0123456789"),
        ("foundry-arbiter", "ghp_arbiterTokenValue012345678"),
        ("other-bot", "ghp_otherTokenValue0123456789a"),
    ] {
        host.secrets.set(&format!("github:{login}"), token).unwrap();
    }
    host
}

mod a_ruling_under_the_director_login {
    use super::*;

    fn posts_as_the_director(watched: Watched) {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        host.secrets
            .set("github:foundry-director", "ghp_directorTokenValue01234567")
            .unwrap();
        let (tracker, _) = host
            .tracker(&watched)
            .expect("a tracker for the held login");
        let poster = tracker.arbiter_poster().unwrap();
        assert_eq!(poster.login, "foundry-director");
        assert_eq!(poster.token, "ghp_directorTokenValue01234567");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fleet_projects_tracker_posts_a_ruling_as_the_director_with_its_token() {
        tokio::task::spawn_blocking(|| {
            posts_as_the_director(director_watched("foundry-director"));
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_projects_tracker_posts_a_ruling_as_the_director_with_its_token() {
        tokio::task::spawn_blocking(|| {
            posts_as_the_director(Watched {
                host: Some(vims_host("softfac-bot")),
                host_login: Some("softfac-bot".into()),
                ..director_watched("foundry-director")
            });
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_naming_no_director_posts_a_ruling_as_its_own_login() {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        tokio::task::spawn_blocking(move || {
            let (tracker, _) = host
                .tracker(&director_watched(""))
                .expect("a tracker for the held login");
            let poster = tracker.arbiter_poster().unwrap();
            assert_eq!(
                (poster.login.as_str(), poster.token.as_str()),
                ("softfac-bot", "ghp_loginTokenValue0123456789")
            );
        })
        .await
        .unwrap();
    }
}

mod the_director_poster {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemons_tracker_posts_as_the_projects_login_and_shows_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        host.secrets
            .set("github:foundry-director", "ghp_directorTokenValue01234567")
            .unwrap();
        tokio::task::spawn_blocking(move || {
            let (tracker, _) = host
                .tracker(&director_watched("foundry-director"))
                .expect("a tracker for the held login");
            let poster = tracker.director_poster().unwrap();
            assert_eq!(poster.login(), "softfac-bot");
            let shown = format!("{poster:?}");
            assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemons_tracker_posts_a_kept_ruling_as_the_director_login() {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        host.secrets
            .set("github:foundry-director", "ghp_directorTokenValue01234567")
            .unwrap();
        tokio::task::spawn_blocking(move || {
            let (tracker, _) = host
                .tracker(&director_watched("foundry-director"))
                .expect("a tracker for the held login");
            let poster = tracker.ruling_poster().unwrap();
            assert_eq!(poster.login(), "foundry-director");
            let shown = format!("{poster:?}");
            assert!(!shown.contains("ghp_directorTokenValue01234567"), "{shown}");
            let (tracker, _) = host
                .tracker(&director_watched(""))
                .expect("a tracker for the held login");
            let poster = tracker.ruling_poster().unwrap();
            assert_eq!(poster.login(), "softfac-bot");
            let shown = format!("{poster:?}");
            assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemons_tracker_posts_a_council_record_as_the_review_poster() {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        tokio::task::spawn_blocking(move || {
            let (tracker, _) = host
                .tracker(&director_watched(""))
                .expect("a tracker for the held login");
            let poster = tracker.council_poster().unwrap();
            assert_eq!(poster.login(), tracker.review_poster().unwrap().login);
            let shown = format!("{poster:?}");
            assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemons_tracker_for_a_project_naming_no_director_posts_as_its_login() {
        let dir = tempfile::tempdir().unwrap();
        let host = holding_three_logins(dir.path());
        tokio::task::spawn_blocking(move || {
            let (tracker, _) = host
                .tracker(&director_watched(""))
                .expect("a tracker for the held login");
            assert_eq!(tracker.director_poster().unwrap().login(), "softfac-bot");
        })
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_daemon_asks_its_acting_coordinator_for_room_and_grants_and_drops_it_there() {
    use vims::admission::{Admitted, AskKind, RoomAsk};
    let dir = tempfile::tempdir().unwrap();
    let host = daemon(dir.path());
    tokio::task::spawn_blocking(move || {
        let asker = host
            .asker()
            .expect("the daemon asks the acting coordinator");
        let wake = || RoomAsk {
            key: "foundry:rawphp__softfac__8__1:build:start:1:1".into(),
            kind: AskKind::Wake,
            vcpu: 4,
        };
        assert!(matches!(asker.ask(wake()), Admitted::Waiting(_)));
        host.grant_room(Duration::from_secs(10));
        assert!(matches!(asker.ask(wake()), Admitted::Granted));
        host.drop_room();
        assert!(matches!(asker.ask(wake()), Admitted::Waiting(_)));
    })
    .await
    .unwrap();
}
