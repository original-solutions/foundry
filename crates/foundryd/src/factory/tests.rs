use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, FactoryStatus, NotHolding, ProjectFactory,
};
use foundry_proto::settings::Project;

use super::*;
use crate::clock::FakeClock;
use crate::factory::credential::{Bots, MINT_BACKOFF, REACH_KEPT};
use crate::factory::github::{Gh, Hiding, TrackerError};
use crate::factory::ledger::testing::open_store;
use crate::factory::pass::testing::{Hub, LOGIN};
use crate::factory::worker::{AlwaysHeld, FakeWorker};
use crate::git_auth::usable_token;
use crate::store::Applied;
use foundry_proto::hex::Hex;

fn me() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x1))
}

fn project(n: u128) -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x7000 + n))
}

#[derive(serde::Deserialize)]
struct RepoCase {
    url: String,
    repo: Option<String>,
}

#[derive(serde::Deserialize)]
struct RepoCases {
    cases: Vec<RepoCase>,
}

#[test]
fn every_shared_clone_url_names_the_repo_it_says() {
    let RepoCases { cases } =
        serde_json::from_str(include_str!("../../../../web/src/github_repo_cases.json")).unwrap();
    assert!(!cases.is_empty());
    for RepoCase { url, repo } in cases {
        assert_eq!(github_repo(&url), repo, "{url:?}");
    }
}

#[test]
fn only_projects_whose_factory_is_on_with_a_login_and_a_github_repo_are_watched() {
    let mut settings = SharedSettings::default();
    for (n, repo) in [
        (1, "https://github.com/o/one"),
        (2, "https://github.com/o/two"),
        (3, "https://gitlab.com/o/three"),
        (4, "https://github.com/o/four"),
    ] {
        settings.projects.push(Project {
            id: project(n),
            name: format!("p{n}"),
            repo: repo.into(),
            login: None,
        });
    }
    let on = |login: &str| ProjectFactory {
        on: true,
        logins: vec![login.into()],
        paused: false,
        ..Default::default()
    };
    settings.project_factory.insert(project(1), on("bot"));
    settings.project_factory.insert(
        project(2),
        ProjectFactory {
            on: false,
            ..on("bot")
        },
    );
    settings.project_factory.insert(project(3), on("bot"));
    settings.project_factory.insert(project(4), on(""));
    assert_eq!(
        watched(&settings),
        vec![Watched {
            project: project(1),
            repo: "o/one".into(),
            login: "bot".into(),
            logins: vec!["bot".into()],
            host: None,
            host_login: None,
            director: String::new(),
        }]
    );
}

fn vims_host(login: &str) -> foundry_proto::factory::ProjectHost {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
    ProjectHost {
        on: true,
        paused: false,
        login: login.into(),
        options: HostOptions::Vims(VimsOptions {
            template: "widgets".into(),
            gate_template: String::new(),
        }),
    }
}

fn settings_of(repo: &str) -> SharedSettings {
    let mut settings = SharedSettings::default();
    settings.projects.push(Project {
        id: project(1),
        name: "p1".into(),
        repo: repo.into(),
        login: None,
    });
    settings
}

#[test]
fn a_project_on_vims_with_its_factory_off_is_watched_as_the_hosts_login() {
    for factory in [
        None,
        Some(ProjectFactory {
            on: false,
            logins: vec!["fleet".into()],
            ..Default::default()
        }),
    ] {
        let mut settings = settings_of("https://github.com/o/one");
        settings.project_host.insert(project(1), vims_host("tom"));
        if let Some(factory) = factory {
            settings.project_factory.insert(project(1), factory);
        }
        assert_eq!(
            watched(&settings),
            vec![Watched {
                project: project(1),
                repo: "o/one".into(),
                login: "tom".into(),
                logins: vec!["tom".into()],
                host: Some(vims_host("tom")),
                host_login: Some("tom".into()),
                director: String::new(),
            }]
        );
    }
}

#[test]
fn a_project_with_both_its_factory_and_its_host_on_is_watched_on_the_fleet() {
    let mut settings = settings_of("https://github.com/o/one");
    settings.project_host.insert(project(1), vims_host("tom"));
    settings.project_factory.insert(
        project(1),
        ProjectFactory {
            on: true,
            logins: vec!["fleet".into()],
            ..Default::default()
        },
    );
    assert_eq!(
        watched(&settings),
        vec![Watched {
            project: project(1),
            repo: "o/one".into(),
            login: "fleet".into(),
            logins: vec!["fleet".into()],
            host: None,
            host_login: Some("tom".into()),
            director: String::new(),
        }]
    );
}

#[test]
fn a_host_that_is_off_or_has_no_usable_login_or_a_repo_off_github_is_not_watched() {
    let mut off = vims_host("tom");
    off.on = false;
    for (repo, host) in [
        ("https://github.com/o/one", off),
        ("https://github.com/o/one", vims_host("")),
        ("https://github.com/o/one", vims_host("bad/login")),
        ("https://gitlab.com/o/one", vims_host("tom")),
    ] {
        let mut settings = settings_of(repo);
        settings.project_host.insert(project(1), host);
        assert_eq!(watched(&settings), vec![], "{repo}");
    }
}

#[test]
fn a_passs_project_names_the_kind_of_its_host() {
    let watched = Watched {
        project: project(1),
        repo: "o/one".into(),
        login: "tom".into(),
        logins: vec!["tom".into()],
        host: Some(vims_host("tom")),
        host_login: Some("tom".into()),
        director: String::new(),
    };
    let host = fake_host();
    assert_eq!(
        run_project(&*host, &watched, &SharedSettings::default()).host,
        Some(foundry_proto::factory::HostKind::Vims)
    );
    let fleet = Watched {
        host: None,
        ..watched
    };
    assert_eq!(
        run_project(&*host, &fleet, &SharedSettings::default()).host,
        None
    );
}

mod each_run_as_its_own_hosts_login {
    use super::*;

    fn fleet_on_and_host_off(host_login: &str) -> SharedSettings {
        let mut settings = settings_of("https://github.com/o/one");
        let mut host = vims_host(host_login);
        host.on = false;
        settings.project_host.insert(project(1), host);
        settings.project_factory.insert(
            project(1),
            ProjectFactory {
                on: true,
                logins: vec!["fleet".into(), "spare".into()],
                ..Default::default()
            },
        );
        settings
    }

    #[test]
    fn a_fleet_project_keeps_its_hosts_login_while_the_host_is_off() {
        let found = watched(&fleet_on_and_host_off("tom"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].login, "fleet");
        assert_eq!(
            found[0].logins,
            vec!["fleet".to_owned(), "spare".to_owned()]
        );
        assert_eq!(found[0].host, None);
        assert_eq!(found[0].host_login.as_deref(), Some("tom"));
    }

    #[test]
    fn an_edit_of_the_fleets_logins_leaves_the_hosts_login() {
        let mut settings = fleet_on_and_host_off("tom");
        settings
            .project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins = vec!["other".into()];
        let found = watched(&settings);
        assert_eq!(found[0].login, "other");
        assert_eq!(found[0].host_login.as_deref(), Some("tom"));
    }

    #[test]
    fn a_host_login_that_is_no_login_is_not_read() {
        let found = watched(&fleet_on_and_host_off("bad/login"));
        assert_eq!(found[0].host_login, None);
    }

    #[test]
    fn a_passs_project_carries_the_hosts_login() {
        let settings = fleet_on_and_host_off("tom");
        let found = watched(&settings);
        let host = fake_host();
        let project = run_project(&*host, &found[0], &settings);
        assert_eq!(project.fleet_login, "fleet");
        assert_eq!(project.host_login.as_deref(), Some("tom"));
    }

    #[test]
    fn what_the_host_is_asked_for_is_the_hosts_login_and_else_the_fleets() {
        let found = watched(&fleet_on_and_host_off("tom"));
        assert_eq!(found[0].acting_on_host(), "tom");
        let none = Watched {
            host_login: None,
            ..found[0].clone()
        };
        assert_eq!(none.acting_on_host(), "fleet");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fleet_with_two_logins_acts_as_the_one_with_a_token_whatever_the_hosts_login() {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, "a")]);
        settings
            .project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins = vec!["a".into(), "b".into()];
        let mut host = vims_host("vims-login");
        host.on = false;
        settings.project_host.insert(project(1), host);
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project runs as b", || {
                *host2.made_as.lock().unwrap() == ["b"]
            })
        })
        .await
        .unwrap();
        assert_eq!(*host.made_as.lock().unwrap(), ["b"]);
        running.abort();
    }
}

struct Unreadable;

impl Secrets for Unreadable {
    fn get(&self, _: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
        Err(crate::secrets::SecretsError::Unreadable {
            path: "/secrets".into(),
        })
    }
    fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
        unreachable!("nothing is written")
    }
    fn update(
        &self,
        _: &str,
        _: crate::secrets::Edit<'_>,
    ) -> Result<(), crate::secrets::SecretsError> {
        unreachable!("nothing is written")
    }
}

#[test]
fn a_vims_client_is_made_from_the_machines_token_and_from_nothing_else() {
    let secrets = crate::secrets::MemorySecrets::default();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
    assert!(vims_client(&secrets, clock.clone()).is_none());
    secrets.set(crate::secrets::VIMS, " \n").unwrap();
    assert!(vims_client(&secrets, clock.clone()).is_none());
    secrets
        .set(crate::secrets::VIMS, "vims-token-0123456789\n")
        .unwrap();
    assert!(vims_client(&secrets, clock.clone()).is_some());
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    assert!(vims_client(&Unreadable, clock).is_none());
    let text = logged.text();
    assert!(text.contains("Vims token could not be read"), "{text}");
    assert!(!text.contains("vims-token"), "{text}");
}

#[test]
fn a_host_gives_no_vims_client_unless_it_holds_a_token() {
    let host = fake_host();
    assert!(host.vims().is_none());
}

#[test]
fn a_watched_project_keeps_its_valid_logins_in_order_and_starts_with_the_first() {
    let mut settings = SharedSettings::default();
    settings.projects.push(Project {
        id: project(1),
        name: "p1".into(),
        repo: "https://github.com/o/one".into(),
        login: None,
    });
    let mut factory = ProjectFactory {
        on: true,
        logins: vec!["bad/name".into(), "first".into(), "second".into()],
        ..Default::default()
    };
    settings.project_factory.insert(project(1), factory.clone());
    let found = watched(&settings);
    assert_eq!(found[0].login, "first");
    assert_eq!(found[0].logins, ["first", "second"]);
    factory.logins = vec!["second".into(), "first".into()];
    settings.project_factory.insert(project(1), factory.clone());
    assert_ne!(watched(&settings), found);
    factory.logins = vec!["bad/name".into()];
    settings.project_factory.insert(project(1), factory);
    assert!(watched(&settings).is_empty());
}

mod the_arbiter_login {
    use super::*;

    fn one(arbiter: &str) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.projects.push(Project {
            id: project(1),
            name: "p1".into(),
            repo: "https://github.com/o/one".into(),
            login: None,
        });
        settings.project_factory.insert(
            project(1),
            ProjectFactory {
                on: true,
                logins: vec!["bot".into()],
                arbiter: arbiter.into(),
                director: "foundry-director".into(),
                ..Default::default()
            },
        );
        settings
    }

    #[test]
    fn a_stored_arbiter_login_is_not_read_into_the_watched_project() {
        assert_eq!(watched(&one("foundry-arbiter")), watched(&one("")));
        assert_eq!(watched(&one("foundry-arbiter")), watched(&one("other-bot")));
        assert_eq!(
            watched(&one("foundry-arbiter"))[0].director,
            "foundry-director"
        );
    }
}

mod the_director_login {
    use super::*;

    fn one(director: &str) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.projects.push(Project {
            id: project(1),
            name: "p1".into(),
            repo: "https://github.com/o/one".into(),
            login: None,
        });
        settings.project_factory.insert(
            project(1),
            ProjectFactory {
                on: true,
                logins: vec!["bot".into()],
                director: director.into(),
                ..Default::default()
            },
        );
        settings
    }

    #[test]
    fn a_watched_project_carries_the_director_login_its_setting_names() {
        assert_eq!(
            watched(&one("foundry-director"))[0].director,
            "foundry-director"
        );
        assert_eq!(watched(&one(""))[0].director, "");
    }

    #[test]
    fn a_changed_director_login_is_a_changed_project_the_service_restarts() {
        assert_ne!(
            watched(&one("foundry-director")),
            watched(&one("other-director"))
        );
    }
}

struct FakeLease {
    state: LeaseState,
    released: AtomicBool,
    ticks: AtomicUsize,
    given: Mutex<Vec<u64>>,
}

impl Leasing for FakeLease {
    fn tick(&self, highest: u64) -> LeaseState {
        self.given.lock().unwrap().push(highest);
        self.ticks.fetch_add(1, Ordering::SeqCst);
        self.state.clone()
    }
    fn guard(&self) -> Arc<dyn Guard> {
        Arc::new(AlwaysHeld(1))
    }
    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }
}

struct Slow {
    inner: Arc<Hub>,
    gate: Arc<(Mutex<bool>, Condvar)>,
    entered: AtomicBool,
}

impl crate::factory::github::Gh for Slow {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        self.entered.store(true, Ordering::SeqCst);
        let (open, turned) = &*self.gate;
        let mut open = open.lock().unwrap();
        while !*open {
            open = turned.wait(open).unwrap();
        }
        self.inner.gh(args)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.inner, repo)
    }
}

struct FakeHost {
    acting: AtomicBool,
    acting_unread: AtomicBool,
    ticks_as: Mutex<Option<LeaseState>>,
    trackers: Mutex<BTreeMap<String, Arc<dyn Commenting>>>,
    marks: Mutex<BTreeMap<String, u64>>,
    unreadable: AtomicBool,
    made: Mutex<Vec<(ProjectId, Arc<FakeLease>)>>,
    made_as: Mutex<Vec<String>>,
    leases: Mutex<BTreeMap<ProjectId, Arc<FakeLease>>>,
    worker: Arc<FakeWorker>,
    bots: Mutex<BTreeMap<String, String>>,
    vims: Mutex<Option<Arc<crate::factory::vims::FakeVims>>>,
    passes: Mutex<BTreeMap<String, usize>>,
    worker_dies_once: AtomicBool,
    worker_dies_always: AtomicBool,
    worker_died: AtomicBool,
    hider: Mutex<Option<Hide>>,
    probing: AtomicBool,
    async_calls: AtomicUsize,
    blocking_hides: AtomicUsize,
    async_hidings: Arc<AtomicUsize>,
    grants: Mutex<Vec<Duration>>,
    drops: AtomicUsize,
    peers: Mutex<BTreeSet<MachineId>>,
    to_install: Mutex<Option<String>>,
    acts_as_app: AtomicBool,
    lacks_actions: AtomicBool,
}

impl FakeHost {
    fn mark(&self, login: &str) -> Result<Option<u64>, String> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err("the secret store cannot be read".into());
        }
        let held = self.trackers.lock().unwrap().contains_key(login);
        Ok(held.then(|| self.marks.lock().unwrap().get(login).copied().unwrap_or(1)))
    }
    fn probe_async_call(&self) {
        if self.probing.load(Ordering::SeqCst) && !may_block() {
            self.async_calls.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn passes(&self, login: &str) -> usize {
        self.passes.lock().unwrap().get(login).copied().unwrap_or(0)
    }
    fn ticks(&self, project: ProjectId) -> usize {
        self.leases
            .lock()
            .unwrap()
            .get(&project)
            .map_or(0, |lease| lease.ticks.load(Ordering::SeqCst))
    }
    fn given(&self, project: ProjectId) -> Vec<u64> {
        self.leases
            .lock()
            .unwrap()
            .get(&project)
            .map(|lease| lease.given.lock().unwrap().clone())
            .unwrap_or_default()
    }
}

impl Host for FakeHost {
    fn acting(&self) -> Answering<'_, Option<bool>> {
        let acting = self.acting.load(Ordering::SeqCst);
        let unread = self.acting_unread.load(Ordering::SeqCst);
        Box::pin(async move { (!unread).then_some(acting) })
    }
    fn app_to_install(&self, _: &Watched) -> Option<String> {
        self.to_install.lock().unwrap().clone()
    }
    fn app_lacks_actions(&self, _: &Watched) -> bool {
        self.lacks_actions.load(Ordering::SeqCst)
    }
    fn tracker(&self, watched: &Watched) -> Option<(Arc<dyn Commenting>, ActingAs)> {
        *self
            .passes
            .lock()
            .unwrap()
            .entry(watched.login.clone())
            .or_default() += 1;
        let tracker = self.trackers.lock().unwrap().get(&watched.login).cloned()?;
        let acting = if self.acts_as_app.load(Ordering::SeqCst) {
            ActingAs::App {
                slug: "original-solutions-foundry".into(),
            }
        } else {
            ActingAs::Login {
                login: watched.login.clone(),
            }
        };
        Some((tracker, acting))
    }
    fn acting_login(&self, logins: &[String]) -> Result<Option<String>, String> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err("the secret store cannot be read".into());
        }
        let trackers = self.trackers.lock().unwrap();
        Ok(logins.iter().find(|l| trackers.contains_key(*l)).cloned())
    }
    fn token_mark(&self, login: &str) -> Result<Option<u64>, String> {
        self.probe_async_call();
        self.mark(login)
    }
    fn lease(&self, watched: &Watched) -> Arc<dyn Leasing> {
        self.probe_async_call();
        let held = self.mark(&watched.login).ok().flatten().is_some();
        let lease = Arc::new(FakeLease {
            state: self.ticks_as.lock().unwrap().clone().unwrap_or(if held {
                LeaseState::Held { generation: 1 }
            } else {
                LeaseState::NoToken
            }),
            released: AtomicBool::new(false),
            ticks: AtomicUsize::new(0),
            given: Mutex::new(Vec::new()),
        });
        self.made
            .lock()
            .unwrap()
            .push((watched.project, lease.clone()));
        self.made_as.lock().unwrap().push(watched.login.clone());
        self.leases
            .lock()
            .unwrap()
            .insert(watched.project, lease.clone());
        lease
    }
    fn worker(&self) -> Arc<dyn Worker> {
        if self.worker_dies_once.swap(false, Ordering::SeqCst)
            || self.worker_dies_always.load(Ordering::SeqCst)
        {
            self.worker_died.store(true, Ordering::SeqCst);
            panic!("the host could not make a worker");
        }
        self.worker.clone()
    }
    fn vims(&self) -> Option<Arc<dyn Vims>> {
        let vims = self.vims.lock().unwrap().clone()?;
        Some(vims)
    }
    fn grant_room(&self, now: Duration) {
        self.grants.lock().unwrap().push(now);
    }
    fn drop_room(&self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
    fn online(&self) -> BTreeSet<MachineId> {
        let mut online = self.peers.lock().unwrap().clone();
        online.insert(me());
        online
    }
    fn bot(&self, owner: &str) -> Option<String> {
        self.bots.lock().unwrap().get(owner).cloned()
    }
    fn hide(&self) -> Hide {
        let hider = self
            .hider
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Arc::new(|text: &str| text.to_owned()));
        if !self.probing.load(Ordering::SeqCst) {
            return hider;
        }
        if may_block() {
            self.blocking_hides.fetch_add(1, Ordering::SeqCst);
        }
        let async_hidings = self.async_hidings.clone();
        Arc::new(move |text: &str| {
            if !may_block() {
                async_hidings.fetch_add(1, Ordering::SeqCst);
            }
            hider(text)
        })
    }
}

fn shown() -> github::Hider {
    Arc::new(|text: &str| text.to_owned())
}

fn settings_with(projects: &[(u128, &str)]) -> SharedSettings {
    let mut settings = SharedSettings {
        seq: 1,
        factory: Some(FactorySettings::default()),
        ..SharedSettings::default()
    };
    for (n, login) in projects {
        settings.projects.push(Project {
            id: project(*n),
            name: format!("p{n}"),
            repo: if *login == LOGIN {
                "https://github.com/rawphp/softfac".into()
            } else {
                format!("https://github.com/rawphp/softfac{n}")
            },
            login: None,
        });
        settings.project_factory.insert(
            project(*n),
            ProjectFactory {
                on: true,
                logins: vec![(*login).into()],
                paused: false,
                ..Default::default()
            },
        );
    }
    settings
}

fn status_of(store: &Arc<Mutex<Store>>, project: ProjectId) -> Option<FactoryStatus> {
    store
        .lock()
        .unwrap()
        .statuses(project)
        .unwrap()
        .into_iter()
        .find(|(writer, _)| *writer == me())
        .map(|(_, status)| status)
}

fn came(mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > Duration::from_secs(20) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn wait_for(what: &str, done: impl FnMut() -> bool) {
    assert!(came(done), "{what}");
}

struct Panics;

impl crate::factory::github::Gh for Panics {
    fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
        panic!("an answer of a shape nobody expected");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passes_that_panic_are_counted_and_the_third_makes_the_status_idle() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        LOGIN.into(),
        Arc::new(Hiding::new(Arc::new(Panics), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let said = idle_said(&store, &clock).await;
    running.abort();
    let said = said.expect("three passes that panicked in a row leave the status idle");
    assert!(said.contains("3 passes in a row failed"), "{said}");
}

fn a_run_holding_a_slot(store: &Arc<Mutex<Store>>) {
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    let ledger = ledger::Ledger::new(
        store.clone(),
        me(),
        1,
        Arc::new(|text: &str| text.to_owned()),
    );
    let run = foundry_proto::factory::RunId::new("rawphp/softfac1", 3, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = Event::StepChanged {
        step: "approved 2026-10-04T10:00:00Z".into(),
    };
    ledger.write(&run, &step, &cause).unwrap();
    let claimed = Event::Claimed {
        machine: me().to_string(),
        github_user: LOGIN.into(),
    };
    ledger.write(&run, &claimed, &cause).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_whose_pass_has_not_begun_still_counts_its_runs_and_a_restart_keeps_them() {
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, "slow-bot")]);
    settings.factory.as_mut().unwrap().max_runs = 1;
    store.lock().unwrap().apply_settings(settings).unwrap();
    a_run_holding_a_slot(&store);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let book = service.book.clone();
    let running = tokio::spawn(service.serve());
    let (slow2, book2) = (slow.clone(), book.clone());
    let before_restart = tokio::task::spawn_blocking(move || {
        came(|| slow2.entered.load(Ordering::SeqCst)).then(|| book2.runs_free(1))
    })
    .await
    .unwrap();
    host.marks.lock().unwrap().insert("slow-bot".into(), 2);
    clock.advance(SCAN);
    let (host2, book2) = (host.clone(), book.clone());
    let after_restart = tokio::task::spawn_blocking(move || {
        came(|| host2.made.lock().unwrap().len() == 2).then(|| book2.runs_free(1))
    })
    .await
    .unwrap();
    {
        let (open, turned) = &*gate;
        *open.lock().unwrap() = true;
        turned.notify_all();
    }
    running.abort();
    assert_eq!(
        before_restart,
        Some(0),
        "the run its ledger holds is counted"
    );
    assert_eq!(after_restart, Some(0), "a restart does not drop it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_gh_in_one_project_does_not_hold_up_the_next() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, "slow-bot"), (2, LOGIN)]))
        .unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let quick = Hub::new();
    quick.ready(5);
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(quick.clone(), shown())));
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock);
    let running = tokio::spawn(service.serve());
    let (store2, slow2) = (store.clone(), slow.clone());
    let (entered, quick_done) = tokio::task::spawn_blocking(move || {
        let entered = came(|| slow2.entered.load(Ordering::SeqCst));
        let done = came(|| status_of(&store2, project(2)).is_some_and(|status| status.holds));
        (entered, done)
    })
    .await
    .unwrap();
    let slow_done = status_of(&store, project(1)).is_some();
    {
        let (open, turned) = &*gate;
        *open.lock().unwrap() = true;
        turned.notify_all();
    }
    assert!(entered, "the slow project's gh is called");
    assert!(
        quick_done,
        "the other project's pass ends while the slow one waits"
    );
    assert!(!slow_done, "the slow project's pass waited for its gh");
    let quick_status = status_of(&store, project(2)).unwrap();
    assert_eq!(
        quick_status
            .ready
            .iter()
            .map(|w| w.issue)
            .collect::<Vec<_>>(),
        vec![5]
    );
    let store3 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the slow project's pass ends once gh answers", || {
            status_of(&store3, project(1)).is_some()
        });
    })
    .await
    .unwrap();
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_with_no_token_writes_no_token_and_a_machine_that_stops_acting_releases_its_leases()
 {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, "nobody")]))
        .unwrap();
    let host = fake_host();
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(
        store.clone(),
        me(),
        host.clone(),
        freshness.clone(),
        clock.clone(),
    );
    let running = tokio::spawn(service.serve());
    let store2 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a no-token status", || {
            status_of(&store2, project(1)).is_some()
        });
    })
    .await
    .unwrap();
    let status = status_of(&store, project(1)).unwrap();
    assert!(!status.holds);
    assert_eq!(
        status.not_holding,
        Some(NotHolding::NoToken {
            login: "nobody".into()
        })
    );
    host.acting.store(false, Ordering::SeqCst);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease is released", || {
            host2.leases.lock().unwrap()[&project(1)]
                .released
                .load(Ordering::SeqCst)
        });
    })
    .await
    .unwrap();
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_that_stops_acting_drops_its_snapshot_and_its_first_pass_on_acting_again_searches()
 {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    let hub = Hub::new();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(hub.clone(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let searches = |hub: &Hub| {
        hub.calls()
            .iter()
            .filter(|args| crate::factory::pass::testing::is_search(args))
            .count()
    };
    let hub2 = hub.clone();
    tokio::task::spawn_blocking(move || wait_for("a first search", || searches(&hub2) == 1))
        .await
        .unwrap();
    host.acting.store(false, Ordering::SeqCst);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease is released", || {
            host2.leases.lock().unwrap()[&project(1)]
                .released
                .load(Ordering::SeqCst)
        });
    })
    .await
    .unwrap();
    assert!(clock.now() < pass::SNAPSHOT_EVERY);
    host.acting.store(true, Ordering::SeqCst);
    clock.advance(SCAN);
    let hub2 = hub.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a search on acting again", || searches(&hub2) == 2)
    })
    .await
    .unwrap();
    running.abort();
}

mod the_issues_the_director_is_told {
    use foundry_proto::director_thread::DirectorMessageId;
    use foundry_proto::factory::{
        DirectorRecord, DirectorState, DirectorStop, FactoryBody, FactoryRecord,
    };
    use foundry_proto::settings::NeedsInfoMode;

    use super::*;
    use crate::factory::director_thread::DirectorThread;
    use crate::factory::director_thread::conversation::{Conversation, Issues};
    use crate::factory::director_thread::sessions::{FakeThreads, ThreadCall};
    use crate::factory::director_thread::sight::GitHubReads;

    const REPO: &str = "rawphp/softfac";

    async fn until(what: &'static str, done: impl FnMut() -> bool + Send + 'static) {
        tokio::task::spawn_blocking(move || wait_for(what, done))
            .await
            .unwrap();
    }

    fn left_for_a_person(version: u64, issue: u64) -> FactoryRecord {
        FactoryRecord {
            owner: MachineId::random(),
            version,
            body: FactoryBody::Director(DirectorRecord {
                run: foundry_proto::factory::RunId::new(REPO, issue, 1).unwrap(),
                generation: 1,
                stop: DirectorStop::NeedsInfo {
                    mode: NeedsInfoMode::Draft,
                },
                title_digest: "a".repeat(64),
                body_digest: "b".repeat(64),
                approved_at: ledger::format_ts(0),
                approved_by: "tom".into(),
                state: DirectorState::LeftForPerson,
                reason: None,
                draft: None,
                comment: None,
                decision: None,
                decided: None,
                posted_by: None,
                apps: vec![],
                refused_label: None,
                council: None,
            }),
        }
    }

    fn turn(store: &Arc<Mutex<Store>>, issues: Issues) -> String {
        let wall: ledger::WallClock = Arc::new(|| 1_000);
        DirectorThread::new(store.clone(), me(), shown(), wall.clone())
            .message(DirectorMessageId(uuid::Uuid::from_u128(1)), "What waits?")
            .unwrap();
        let sessions = FakeThreads::default();
        let online = Arc::new(|| BTreeSet::from([me()]));
        Conversation::new(
            store.clone(),
            me(),
            shown(),
            wall,
            issues,
            online,
            GitHubReads {
                github: Arc::new(|_, _| Ok(None)),
                clock: crate::clock::system(),
            },
        )
        .tick(&sessions);
        sessions
            .calls()
            .into_iter()
            .find_map(|call| match call {
                ThreadCall::Start(_, start) => start
                    .files
                    .into_iter()
                    .find(|file| file.name == "projects.md"),
                _ => None,
            })
            .expect("a conversation that started")
            .text
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_reads_the_last_passs_snapshot_and_calls_gh_no_more_than_before() {
        let (_dir, store) = open_store();
        {
            let mut store = store.lock().unwrap();
            store.apply_settings(settings_with(&[(1, LOGIN)])).unwrap();
            for issue in [4, 5] {
                let record = left_for_a_person(1, issue);
                store.apply_factory(&record, record.owner).unwrap();
            }
        }
        let host = fake_host();
        let hub = Hub::new();
        hub.issue(4, &["factory:needs-info"]);
        hub.issue(5, &["postponed"]);
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(hub.clone(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let leases = Arc::new(Leases::default());
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
            .with_leases(leases.clone());
        assert_eq!(leases.issues(REPO), None);
        let running = tokio::spawn(service.serve());
        let (told, passed) = (leases.clone(), store.clone());
        until("a first pass that ended", move || {
            told.issues(REPO).is_some()
                && status_of(&passed, project(1)).is_some_and(|status| status.pass >= 1)
        })
        .await;

        let before = hub.calls().len();
        assert!(before > 0);
        let told = leases.clone();
        let read = store.clone();
        let projects = tokio::task::spawn_blocking(move || {
            turn(&read, Arc::new(move |repo| told.issues(repo)))
        })
        .await
        .unwrap();
        assert_eq!(hub.calls().len(), before);
        assert!(projects.contains("#4, attempt 1"), "{projects}");
        assert!(!projects.contains("#5, attempt 1"), "{projects}");
        assert!(!projects.contains("could not be checked"), "{projects}");

        host.acting.store(false, Ordering::SeqCst);
        clock.advance(SCAN);
        let told = leases.clone();
        until("a machine that stops acting tells none", move || {
            told.issues(REPO).is_none()
        })
        .await;
        running.abort();
    }

    #[test]
    fn are_found_by_the_repo_in_any_case_and_none_before_a_read() {
        let leases = Leases::default();
        let held = leased(None, Arc::new(AlwaysHeld(1)));
        let issues = held.issues.clone();
        leases.put(project(1), held);
        assert_eq!(leases.issues(REPO), None);
        let read = Arc::new(github::IssueSnapshot {
            read_at: Duration::ZERO,
            label_writes: 0,
            issues: vec![],
            cut: false,
        });
        *issues.lock().unwrap() = Some(read.clone());
        assert_eq!(leases.issues("RawPHP/SoftFac"), Some(read));
        assert_eq!(leases.issues("rawphp/other"), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lease_tick_that_holds_counts_as_held_for_the_cut_off() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    clock.advance(Duration::from_secs(300));
    assert_eq!(
        freshness.since_holding(project(1)),
        Duration::from_secs(300)
    );
    let service = Factory::new(
        store.clone(),
        me(),
        host.clone(),
        freshness.clone(),
        clock.clone(),
    );
    let running = tokio::spawn(service.serve());
    let fresh = freshness.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the tick that holds is counted", || {
            fresh.since_holding(project(1)) == Duration::ZERO
        });
    })
    .await
    .unwrap();
    running.abort();
}
fn fake_host() -> Arc<FakeHost> {
    Arc::new(FakeHost {
        acting: AtomicBool::new(true),
        acting_unread: AtomicBool::new(false),
        ticks_as: Mutex::new(None),
        trackers: Mutex::new(BTreeMap::new()),
        marks: Mutex::new(BTreeMap::new()),
        unreadable: AtomicBool::new(false),
        made: Mutex::new(Vec::new()),
        made_as: Mutex::new(Vec::new()),
        leases: Mutex::new(BTreeMap::new()),
        worker: Arc::new(FakeWorker::new()),
        bots: Mutex::new(BTreeMap::new()),
        vims: Mutex::new(None),
        passes: Mutex::new(BTreeMap::new()),
        worker_dies_once: AtomicBool::new(false),
        worker_dies_always: AtomicBool::new(false),
        worker_died: AtomicBool::new(false),
        hider: Mutex::new(None),
        probing: AtomicBool::new(false),
        async_calls: AtomicUsize::new(0),
        blocking_hides: AtomicUsize::new(0),
        async_hidings: Arc::default(),
        grants: Mutex::new(Vec::new()),
        drops: AtomicUsize::new(0),
        peers: Mutex::new(BTreeSet::new()),
        to_install: Mutex::default(),
        acts_as_app: AtomicBool::new(false),
        lacks_actions: AtomicBool::new(false),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lease_is_made_again_when_its_token_is_replaced_or_removed() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let made = |host: &Arc<FakeHost>| host.made.lock().unwrap().len();
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || wait_for("the first lease", || made(&host2) == 1))
        .await
        .unwrap();
    host.marks.lock().unwrap().insert(LOGIN.into(), 2);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || wait_for("a second lease", || made(&host2) == 2))
        .await
        .unwrap();
    assert!(
        host.made.lock().unwrap()[0]
            .1
            .released
            .load(Ordering::SeqCst)
    );
    host.trackers.lock().unwrap().remove(LOGIN);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || wait_for("a third lease", || made(&host2) == 3))
        .await
        .unwrap();
    let leases = host.made.lock().unwrap();
    assert!(leases[1].1.released.load(Ordering::SeqCst));
    assert_eq!(leases[2].1.state, LeaseState::NoToken);
    drop(leases);
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracker_error_in_one_project_ends_its_pass_and_the_next_project_still_runs() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, "failing-bot"), (2, LOGIN)]))
        .unwrap();
    let failing = Hub::new();
    failing.fail("repos/", 1000);
    let quick = Hub::new();
    quick.ready(5);
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "failing-bot".into(),
        Arc::new(Hiding::new(failing, shown())),
    );
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(quick, shown())));
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock);
    let running = tokio::spawn(service.serve());
    let store2 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("both projects wrote a status", || {
            status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
        });
    })
    .await
    .unwrap();
    let quick_status = status_of(&store, project(2)).unwrap();
    assert!(quick_status.holds);
    assert_eq!(
        quick_status
            .ready
            .iter()
            .map(|w| w.issue)
            .collect::<Vec<_>>(),
        vec![5]
    );
    running.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_store_that_cannot_be_read_leaves_the_lease_as_it_is() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    host.unreadable.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        clock.advance(SCAN);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let leases = host.made.lock().unwrap();
    assert_eq!(leases.len(), 1, "no lease was made again");
    assert!(!leases[0].1.released.load(Ordering::SeqCst));
    drop(leases);
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_secret_store_leaves_a_project_running_as_its_second_login() {
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, "a")]);
    settings
        .project_factory
        .get_mut(&project(1))
        .unwrap()
        .logins = vec!["a".into(), "b".into()];
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project runs as b", || {
            *host2.made_as.lock().unwrap() == ["b"]
        })
    })
    .await
    .unwrap();
    host.unreadable.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        clock.advance(SCAN);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(*host.made_as.lock().unwrap(), ["b"], "no restart");
    let leases = host.made.lock().unwrap();
    assert!(!leases[0].1.released.load(Ordering::SeqCst));
    drop(leases);
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trackers_new_token_with_the_acting_logins_mark_unchanged_restarts_nothing() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    let remade = |host: &FakeHost| {
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    };
    remade(&host);
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    for _ in 0..3 {
        remade(&host);
        clock.advance(SCAN);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(host.made.lock().unwrap().len(), 1, "leases made stays 1");
    host.marks.lock().unwrap().insert(LOGIN.into(), 2);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a second lease", || host2.made.lock().unwrap().len() == 2)
    })
    .await
    .unwrap();
    running.abort();
}

#[test]
fn every_gh_of_a_login_shares_the_hosts_budget_for_it() {
    use std::os::unix::fs::PermissionsExt;

    let secrets = crate::secrets::MemorySecrets::default();
    secrets.set("github:tomkaczocha", "ghp_one").unwrap();
    secrets.set("github:rawphp", "ghp_two").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("gh");
    std::fs::write(&program, "#!/bin/sh\necho ok\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let clock = Arc::new(FakeClock::new());
    let trackers = Trackers::new(Arc::new(secrets), clock.clone());
    let call: Vec<String> = ["issue", "view", "1"].map(String::from).to_vec();
    let started = clock.now();
    let first = trackers.gh("tomkaczocha").unwrap().with_program(&program);
    first.gh(&call).unwrap();
    clock.advance(Duration::from_secs(60));
    let second = trackers.gh("tomkaczocha").unwrap().with_program(&program);
    second.gh(&call).unwrap();

    let hosts = trackers.budgets.of("tomkaczocha");
    assert!(Arc::ptr_eq(first.budget(), &hosts));
    assert!(Arc::ptr_eq(second.budget(), &hosts));
    {
        let held = hosts.lock().unwrap();
        assert_eq!(held.counts.values().sum::<u64>(), 2);
        assert_eq!(held.since, Some(started));
    }
    let other = trackers.gh("rawphp").unwrap();
    assert!(!Arc::ptr_eq(other.budget(), &hosts));
    assert!(Arc::ptr_eq(other.budget(), &trackers.budgets.of("rawphp")));
    assert!(trackers.gh("nobody").is_none());
}

#[test]
fn a_clone_of_the_trackers_counts_in_the_same_budget() {
    let secrets = crate::secrets::MemorySecrets::default();
    secrets.set("github:rawphp", "ghp_two").unwrap();
    let trackers = Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()));
    let clone = trackers.clone();
    assert!(Arc::ptr_eq(
        trackers.gh("rawphp").unwrap().budget(),
        clone.gh("rawphp").unwrap().budget()
    ));
}

#[test]
fn every_clone_of_the_trackers_shares_one_app_token_minter() {
    let trackers = Trackers::new(
        Arc::new(crate::secrets::MemorySecrets::default()),
        Arc::new(FakeClock::new()),
    );
    let clone = trackers.clone();
    assert!(Arc::ptr_eq(trackers.app_tokens(), clone.app_tokens()));
    let other = Trackers::new(
        Arc::new(crate::secrets::MemorySecrets::default()),
        Arc::new(FakeClock::new()),
    );
    assert!(!Arc::ptr_eq(trackers.app_tokens(), other.app_tokens()));
}

#[test]
fn trackers_given_a_minter_share_that_one() {
    let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::MemorySecrets::default());
    let given = Arc::new(github::app::AppTokens::for_daemon(secrets.clone()));
    let trackers = Trackers::with_app_tokens(secrets, Arc::new(FakeClock::new()), given.clone());
    assert!(Arc::ptr_eq(trackers.app_tokens(), &given));
    assert!(Arc::ptr_eq(trackers.clone().app_tokens(), &given));
}

fn refused(owner: &str) -> github::app::MintError {
    github::app::MintError::Refused {
        owner: owner.into(),
        call: "reading the App",
        status: 401,
    }
}

#[test]
fn a_bot_that_cannot_be_read_is_none_and_logged_once_per_owner() {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let bots = Bots::default();
    let bot = "original-solutions-foundry[bot]".to_string();
    assert_eq!(
        bots.of("original-solutions", Ok(bot.clone())),
        Some(bot.clone())
    );
    assert!(logged.warnings().is_empty(), "{}", logged.text());

    for _ in 0..3 {
        assert_eq!(bots.of("acme", Err(refused("acme"))), None);
    }
    assert_eq!(bots.of("rawphp", Err(refused("rawphp"))), None);
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("acme"), "{warnings:?}");
    assert!(warnings[0].contains("HTTP 401"), "{warnings:?}");
    assert!(warnings[1].contains("rawphp"), "{warnings:?}");

    assert_eq!(bots.of("acme", Ok(bot.clone())), Some(bot));
    assert_eq!(bots.of("acme", Err(refused("acme"))), None);
    assert_eq!(logged.warnings().len(), 3, "{}", logged.text());
}

#[test]
fn an_owner_found_to_hold_no_app_is_logged_again_when_it_fails_after() {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let bots = Bots::default();
    assert_eq!(bots.of("acme", Err(refused("acme"))), None);
    let none = github::app::MintError::NoApp {
        owner: "acme".into(),
    };
    assert_eq!(bots.of("acme", Err(none)), None);
    assert_eq!(bots.of("acme", Err(refused("acme"))), None);
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
}

#[test]
fn the_trackers_bot_is_the_slug_of_the_app_held_for_the_owner() {
    struct Github;
    impl crate::github_http::Http for Github {
        fn send(
            &self,
            request: &crate::github_http::Request,
        ) -> Result<crate::github_http::Reply, String> {
            assert_eq!(request.path, "/app", "{request:?}");
            Ok(crate::github_http::Reply {
                status: 200,
                body: r#"{"id":5972789,"slug":"original-solutions-foundry"}"#.into(),
                more: false,
            })
        }

        fn api(&self) -> &str {
            "fake"
        }
    }
    let secrets = crate::secrets::MemorySecrets::default();
    secrets
        .set(
            "github-app:original-solutions",
            &format!("5972789\n{}", crate::secrets::test_app_pem()),
        )
        .unwrap();
    let secrets: Arc<dyn Secrets> = Arc::new(secrets);
    let wall: crate::factory::ledger::WallClock = Arc::new(|| 1_795_688_592_000);
    let minter = Arc::new(github::app::AppTokens::new(
        secrets.clone(),
        Arc::new(Github),
        wall,
    ));
    let trackers = Trackers::with_app_tokens(secrets, Arc::new(FakeClock::new()), minter);
    assert_eq!(
        trackers.bot("original-solutions"),
        Some("original-solutions-foundry[bot]".to_string())
    );
    assert_eq!(trackers.bot("acme"), None);
}

#[test]
fn an_owner_with_no_app_held_has_no_bot_and_logs_nothing() {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let bots = Bots::default();
    for _ in 0..2 {
        let none = github::app::MintError::NoApp {
            owner: "acme".into(),
        };
        assert_eq!(bots.of("acme", Err(none)), None);
    }
    assert!(logged.warnings().is_empty(), "{}", logged.text());
}

#[test]
fn a_passs_project_is_the_watched_login_with_the_hosts_bot_for_its_repos_owner() {
    let watched = Watched {
        project: ProjectId(uuid::Uuid::from_u128(7)),
        repo: "original-solutions/foundry".into(),
        login: "tomkaczocha".into(),
        logins: vec!["tomkaczocha".into()],
        host: None,
        host_login: None,
        director: String::new(),
    };
    let host = fake_host();
    host.bots.lock().unwrap().insert(
        "original-solutions".into(),
        "original-solutions-foundry[bot]".into(),
    );
    host.bots
        .lock()
        .unwrap()
        .insert("foundry".into(), "not-the-owner[bot]".into());
    assert_eq!(
        run_project(&*host, &watched, &SharedSettings::default()),
        runs::RunProject {
            id: watched.project,
            repo: "original-solutions/foundry".into(),
            fleet_login: "tomkaczocha".into(),
            logins: vec!["tomkaczocha".into()],
            bot: Some("original-solutions-foundry[bot]".into()),
            host: None,
            finishing: BTreeMap::new(),
            host_login: None,
            overflow: None,
        }
    );
    let elsewhere = Watched {
        repo: "acme/foundry".into(),
        ..watched
    };
    assert_eq!(
        run_project(&*host, &elsewhere, &SharedSettings::default()).bot,
        None
    );
}

#[test]
fn a_token_git_would_refuse_has_no_mark_so_its_lease_is_not_remade_every_scan() {
    let secrets = crate::secrets::MemorySecrets::default();
    secrets.set("github:bot", " ghp_ok ").unwrap();
    secrets.set("github:blank", "  ").unwrap();
    secrets.set("github:pasted", "ghp_a\rb").unwrap();
    let mark = |login: &str| token_mark_in(&secrets, login).unwrap();
    assert!(mark("bot").is_some());
    assert_eq!(mark("blank"), None);
    assert_eq!(mark("pasted"), None);
    assert_eq!(mark("nobody"), None);
    secrets.set("github:other", "ghp_ok").unwrap();
    assert_eq!(mark("other"), mark("bot"));
}

#[test]
fn the_token_the_tracker_uses_is_the_token_git_is_given_for_every_kind_of_token() {
    let secrets = crate::secrets::MemorySecrets::default();
    let tokens = [
        ("good", "ghp_good"),
        ("padded", "  ghp_padded \n"),
        ("blank", ""),
        ("spaces", "   "),
        ("tab", "ghp_a\tb"),
        ("newline", "ghp_a\nb"),
        ("cr", "ghp_a\rb"),
        ("nul", "ghp_a\0b"),
        ("del", "ghp_a\u{7f}b"),
        ("nel", "ghp_a\u{85}b"),
        ("unicode", "ghp_\u{e9}t\u{e9}"),
    ];
    for (login, token) in tokens {
        secrets.set(&format!("github:{login}"), token).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    for login in tokens.iter().map(|(login, _)| *login).chain(["nobody"]) {
        let ours = usable_token(&secrets, login).unwrap();
        let gits = match crate::git_auth::GitAuth::for_login(&secrets, login, dir.path()) {
            Ok(auth) => {
                let mut command = std::process::Command::new("git");
                auth.apply(&mut command);
                command
                    .get_envs()
                    .find(|(name, _)| *name == crate::git_auth::TOKEN_VAR)
                    .and_then(|(_, value)| value)
                    .map(|value| value.to_string_lossy().into_owned())
            }
            Err(crate::git_auth::NoToken::Unset { .. }) => None,
            Err(other) => panic!("{login}: {other}"),
        };
        assert_eq!(ours, gits, "{login}");
    }
}

#[test]
fn projects_that_name_one_repo_are_watched_from_none_and_another_repo_still_is() {
    let mut settings = SharedSettings::default();
    for (n, repo) in [
        (1, "https://github.com/o/r"),
        (2, "git@github.com:O/R.git"),
        (3, "https://github.com/o/other"),
    ] {
        settings.projects.push(Project {
            id: project(n),
            name: format!("p{n}"),
            repo: repo.into(),
            login: None,
        });
        settings.project_factory.insert(
            project(n),
            ProjectFactory {
                on: true,
                logins: vec!["bot".into()],
                paused: false,
                ..Default::default()
            },
        );
    }
    assert_eq!(
        watched(&settings),
        vec![Watched {
            project: project(3),
            repo: "o/other".into(),
            login: "bot".into(),
            logins: vec!["bot".into()],
            host: None,
            host_login: None,
            director: String::new(),
        }]
    );
    settings.project_factory.get_mut(&project(2)).unwrap().on = false;
    assert_eq!(
        watched(&settings)
            .iter()
            .map(|w| w.project)
            .collect::<Vec<_>>(),
        vec![project(1), project(3)]
    );
}

async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_turned_off_releases_its_lease_and_another_projects_is_kept() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN), (2, "other-bot")]))
        .unwrap();
    let host = fake_host();
    for login in [LOGIN, "other-bot"] {
        host.trackers
            .lock()
            .unwrap()
            .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    }
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let vims = service.vims.clone();
    for repo in ["rawphp/softfac", "rawphp/softfac2"] {
        vims.wait_for_test(&foundry_proto::factory::RunId::new(repo, 5, 1).unwrap());
    }
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("both leases", || host2.made.lock().unwrap().len() == 2)
    })
    .await
    .unwrap();
    let mut off = settings_with(&[(1, LOGIN), (2, "other-bot")]);
    off.seq = 2;
    off.project_factory.get_mut(&project(2)).unwrap().on = false;
    store.lock().unwrap().apply_settings(off).unwrap();
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the turned-off project's lease is released", || {
            host2.leases.lock().unwrap()[&project(2)]
                .released
                .load(Ordering::SeqCst)
        })
    })
    .await
    .unwrap();
    a_while().await;
    let leases = host.leases.lock().unwrap();
    assert!(!leases[&project(1)].released.load(Ordering::SeqCst));
    drop(leases);
    assert_eq!(host.made.lock().unwrap().len(), 2, "no lease was remade");
    assert!(!vims.keeps_waits_of("rawphp/softfac2"));
    assert!(vims.keeps_waits_of("rawphp/softfac"));
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_started_again_keeps_its_vims_waits() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let vims = service.vims.clone();
    vims.wait_for_test(&foundry_proto::factory::RunId::new("rawphp/softfac", 5, 1).unwrap());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    let mut more = settings_with(&[(1, LOGIN)]);
    more.seq = 2;
    more.project_factory
        .get_mut(&project(1))
        .unwrap()
        .logins
        .push("second-bot".into());
    store.lock().unwrap().apply_settings(more).unwrap();
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project started again", || {
            host2.made.lock().unwrap().len() == 2
        })
    })
    .await
    .unwrap();
    assert!(vims.keeps_waits_of("rawphp/softfac"));
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lease_ticks_once_every_lease_tick() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first tick", || host2.ticks(project(1)) == 1)
    })
    .await
    .unwrap();
    clock.advance(LEASE_TICK - Duration::from_secs(1));
    a_while().await;
    assert_eq!(host.ticks(project(1)), 1, "no tick before LEASE_TICK");
    clock.advance(Duration::from_secs(1));
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a tick after LEASE_TICK", || host2.ticks(project(1)) == 2)
    })
    .await
    .unwrap();
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pass_runs_every_configured_poll_seconds() {
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, LOGIN)]);
    settings.factory.as_mut().unwrap().poll_seconds = 45;
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let (host2, store2) = (host.clone(), store.clone());
    tokio::task::spawn_blocking(move || {
        wait_for("the first pass", || {
            host2.passes(LOGIN) == 1 && status_of(&store2, project(1)).is_some()
        })
    })
    .await
    .unwrap();
    assert_eq!(
        status_of(&store, project(1)).unwrap().credential,
        Some(ActingAs::Login {
            login: LOGIN.into()
        })
    );
    clock.advance(Duration::from_secs(44));
    a_while().await;
    assert_eq!(host.passes(LOGIN), 1, "no pass before poll_seconds");
    clock.advance(Duration::from_secs(1));
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a pass after poll_seconds", || host2.passes(LOGIN) == 2)
    })
    .await
    .unwrap();
    running.abort();
}

fn a_status_of_another_machine(
    store: &Arc<Mutex<Store>>,
    project: ProjectId,
    generation: u64,
    version: u64,
) {
    let other = MachineId(uuid::Uuid::from_u128(0x2));
    let mut status = status::not_holding(
        project,
        NotHolding::HeldBy {
            machine: other,
            generation,
        },
    );
    status.generation = generation;
    let record = FactoryRecord {
        owner: other,
        version,
        body: FactoryBody::Status(status),
    };
    assert_eq!(
        store.lock().unwrap().apply_factory(&record, other).unwrap(),
        Applied::Stored
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lease_is_given_the_highest_generation_of_the_statuses_and_the_run_events() {
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let run = foundry_proto::factory::RunId::new("rawphp/softfac", 3, 1).unwrap();
    ledger::Ledger::new(store.clone(), me(), 7, Arc::new(|t: &str| t.to_owned()))
        .write(
            &run,
            &Event::StepChanged {
                step: "a step".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    a_status_of_another_machine(&store, project(1), 5, 1);
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first tick", || host2.ticks(project(1)) == 1)
    })
    .await
    .unwrap();
    let first = host.given(project(1));
    a_status_of_another_machine(&store, project(1), 9, 2);
    clock.advance(LEASE_TICK);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || wait_for("a second tick", || host2.ticks(project(1)) == 2))
        .await
        .unwrap();
    running.abort();
    assert_eq!(
        first,
        vec![7],
        "the run events' generation is above the statuses'"
    );
    assert_eq!(host.given(project(1)), vec![7, 9]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lease_waits_while_a_generation_of_the_run_events_cannot_be_read() {
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    let (dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let run = foundry_proto::factory::RunId::new("rawphp/softfac", 3, 1).unwrap();
    ledger::Ledger::new(store.clone(), me(), 7, Arc::new(|t: &str| t.to_owned()))
        .write(
            &run,
            &Event::StepChanged {
                step: "a step".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let newer = foundry_proto::factory::RunId::new("rawphp/softfac", 4, 1).unwrap();
    let other = MachineId(uuid::Uuid::from_u128(0x2));
    let db = dir.path().join("foundry.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![
                format!("{newer}/{other}/1"),
                other.to_string(),
                r#"{"kind":"run_event","later":true}"#
            ],
        )
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    for _ in 0..3 {
        clock.advance(LEASE_TICK);
        a_while().await;
    }
    let while_unread = host.ticks(project(1));
    let host2 = host.clone();
    let passed = tokio::task::spawn_blocking(move || came(|| host2.passes(LOGIN) >= 1))
        .await
        .unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "DELETE FROM factory_records WHERE owner = ?1",
            [other.to_string()],
        )
        .unwrap();
    clock.advance(LEASE_TICK);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a tick once the row is gone", || {
            host2.ticks(project(1)) == 1
        })
    })
    .await
    .unwrap();
    running.abort();
    assert_eq!(while_unread, 0, "no tick while a generation is unread");
    assert!(passed, "the pass does not wait for a first tick for ever");
    assert_eq!(host.given(project(1)), vec![7]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lease_tick_that_does_not_hold_never_counts_as_held_for_the_cut_off() {
    let other = MachineId(uuid::Uuid::from_u128(0x2));
    for ticks_as in [
        LeaseState::HeldBy {
            machine: other,
            generation: 2,
        },
        LeaseState::NoToken,
    ] {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        if ticks_as != LeaseState::NoToken {
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        }
        *host.ticks_as.lock().unwrap() = Some(ticks_as.clone());
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        clock.advance(Duration::from_secs(300));
        let service = Factory::new(
            store.clone(),
            me(),
            host.clone(),
            freshness.clone(),
            clock.clone(),
        );
        let running = tokio::spawn(service.serve());
        for ticks in 1..=3 {
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a tick", || host2.ticks(project(1)) >= ticks)
            })
            .await
            .unwrap();
            clock.advance(LEASE_TICK);
        }
        running.abort();
        assert!(
            freshness.since_holding(project(1)) >= Duration::from_secs(300),
            "{ticks_as:?}: {:?}",
            freshness.since_holding(project(1))
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_read_of_whether_this_machine_acts_keeps_its_projects_running() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    host.acting_unread.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        clock.advance(SCAN);
        a_while().await;
    }
    host.acting_unread.store(false, Ordering::SeqCst);
    clock.advance(SCAN);
    a_while().await;
    running.abort();
    let made = host.made.lock().unwrap();
    assert_eq!(made.len(), 1, "no lease is made again");
    assert!(
        !made[0].1.released.load(Ordering::SeqCst),
        "the lease is kept"
    );
}

fn listed(machines: &[MachineId]) -> SharedSettings {
    SharedSettings {
        machines: machines
            .iter()
            .map(|id| foundry_proto::settings::Machine {
                id: *id,
                name: id.to_string(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect(),
        ..SharedSettings::default()
    }
}

#[test]
fn a_listed_machine_is_unreachable_from_the_first_look_that_finds_it_offline() {
    let (a, b) = (
        MachineId(uuid::Uuid::from_u128(0xa)),
        MachineId(uuid::Uuid::from_u128(0xb)),
    );
    let settings = listed(&[a, b]);
    let mut offline = Offline::default();
    let secs = Duration::from_secs;
    let both = BTreeSet::from([a, b]);
    assert!(offline.update(&settings, &both, secs(100)).is_empty());
    let only_a = BTreeSet::from([a]);
    assert_eq!(
        offline.update(&settings, &only_a, secs(200)),
        BTreeMap::from([(b, secs(0))])
    );
    assert_eq!(
        offline.update(&settings, &only_a, secs(500)),
        BTreeMap::from([(b, secs(300))])
    );
    assert!(offline.update(&settings, &both, secs(600)).is_empty());
    assert_eq!(
        offline.update(&settings, &only_a, secs(700)),
        BTreeMap::from([(b, secs(0))])
    );
    assert_eq!(
        offline.update(&settings, &only_a, secs(1600)),
        BTreeMap::from([(b, secs(900))])
    );
    let c = MachineId(uuid::Uuid::from_u128(0xc));
    assert!(
        offline
            .update(&listed(&[a]), &BTreeSet::from([a]), secs(1700))
            .is_empty()
    );
    assert_eq!(
        offline.update(&listed(&[a, b]), &BTreeSet::from([a, c]), secs(1800)),
        BTreeMap::from([(b, secs(0))]),
        "b listed again counts from now"
    );
}

fn two_projects_on_one_repo_and_a_third() -> SharedSettings {
    let mut settings = settings_with(&[(1, "a-bot"), (2, "b-bot"), (3, "c-bot")]);
    settings.projects[0].repo = "https://github.com/rawphp/shared".into();
    settings.projects[1].repo = "git@github.com:RawPHP/shared.git".into();
    settings
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projects_that_share_a_repo_each_get_a_status_that_names_the_other() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(two_projects_on_one_repo_and_a_third())
        .unwrap();
    let host = fake_host();
    for login in ["a-bot", "b-bot", "c-bot"] {
        host.trackers
            .lock()
            .unwrap()
            .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    }
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let (store2, host2) = (store.clone(), host.clone());
    let said = tokio::task::spawn_blocking(move || {
        let third = came(|| status_of(&store2, project(3)).is_some());
        let both = came(|| {
            status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
        });
        (third && both, host2.made.lock().unwrap().len())
    })
    .await
    .unwrap();
    running.abort();
    assert!(said.0, "each project has a status");
    assert_eq!(said.1, 1, "only the third project has a lease");
    for (mine, other) in [(1, "p2"), (2, "p1")] {
        let status = status_of(&store, project(mine)).unwrap();
        assert!(!status.holds, "{status:?}");
        assert_eq!(status.not_holding, None, "{status:?}");
        let idle = status.idle.clone().unwrap_or_default();
        assert!(idle.contains(other), "the other project is named: {idle}");
        assert!(idle.contains("neither"), "{idle}");
        assert!(!idle.contains(&format!("p{mine}")), "{idle}");
    }
    let third = status_of(&store, project(3)).unwrap();
    assert!(!third.idle.unwrap_or_default().contains("neither"));
}

fn project_two_on_both_switches(shared: bool) -> SharedSettings {
    let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
    if shared {
        settings.projects[1].repo = settings.projects[0].repo.clone();
    }
    settings.project_host.insert(
        project(2),
        foundry_proto::factory::ProjectHost {
            on: true,
            paused: false,
            login: "tomkaczocha".into(),
            options: foundry_proto::factory::HostOptions::Vims(
                foundry_proto::factory::VimsOptions::default(),
            ),
        },
    );
    settings
}

mod overflow {
    use super::*;

    #[test]
    fn a_project_with_both_switches_on_is_watched_on_the_fleet_with_its_vims_login() {
        let mut settings = project_two_on_both_switches(false);
        let (watched, left_out) = watched_and_left_out(&settings);
        let two = watched
            .iter()
            .find(|w| w.project == project(2))
            .expect("project 2 is watched");
        assert_eq!(two.login, "b-bot");
        assert_eq!(two.host, None);
        assert_eq!(two.host_login.as_deref(), Some("tomkaczocha"));
        assert!(!left_out.contains_key(&project(2)), "{left_out:?}");
        settings
            .project_factory
            .get_mut(&project(2))
            .unwrap()
            .logins
            .clear();
        let (watched, left_out) = watched_and_left_out(&settings);
        assert_eq!(
            watched.iter().map(|w| w.project).collect::<Vec<_>>(),
            [project(1)]
        );
        assert_eq!(
            left_out.get(&project(2)),
            Some(&no_login_reason("its fleet switch (factory:<project>)")),
            "{left_out:?}"
        );
        settings.project_factory.get_mut(&project(2)).unwrap().on = false;
        let two = watched_and_left_out(&settings)
            .0
            .into_iter()
            .find(|w| w.project == project(2))
            .expect("only its host on is watched");
        assert_eq!(two.login, "tomkaczocha");
        assert!(two.host.is_some());
    }

    #[test]
    fn a_flip_of_a_fleet_projects_vims_switch_is_no_changed_project_the_service_restarts() {
        let on = project_two_on_both_switches(false);
        let mut off = on.clone();
        off.project_host.get_mut(&project(2)).unwrap().on = false;
        assert_eq!(watched(&on), watched(&off));
    }

    #[test]
    fn a_project_with_both_switches_on_overflows_in_every_pass_it_runs() {
        let settings = project_two_on_both_switches(false);
        let (watched, _) = watched_and_left_out(&settings);
        let two = watched
            .iter()
            .find(|w| w.project == project(2))
            .expect("project 2 is watched");
        let made = run_project(&*fake_host(), two, &settings);
        assert_eq!(made.host, None);
        assert_eq!(made.overflow, Some(foundry_proto::factory::HostKind::Vims));
        assert!(
            made.identity()
                .logins
                .iter()
                .any(|login| login == "tomkaczocha"),
            "{:?}",
            made.identity()
        );
        let one = watched
            .iter()
            .find(|w| w.project == project(1))
            .expect("project 1 is watched");
        assert_eq!(run_project(&*fake_host(), one, &settings).overflow, None);
        let mut off = settings.clone();
        off.project_host.get_mut(&project(2)).unwrap().on = false;
        assert_eq!(run_project(&*fake_host(), two, &off).overflow, None);
    }

    mod allowed_machines {
        use super::*;

        #[test]
        fn a_project_that_names_its_machines_does_not_overflow() {
            let mut settings = project_two_on_both_switches(false);
            let two = |settings: &SharedSettings| {
                let (watched, _) = watched_and_left_out(settings);
                let two = watched
                    .iter()
                    .find(|w| w.project == project(2))
                    .expect("project 2 is watched");
                run_project(&*fake_host(), two, settings).overflow
            };
            assert_eq!(two(&settings), Some(foundry_proto::factory::HostKind::Vims));
            settings
                .project_factory
                .get_mut(&project(2))
                .unwrap()
                .machines
                .insert(MachineId::random());
            assert_eq!(two(&settings), None);
        }
    }

    #[test]
    fn a_pass_that_has_not_begun_overflows_from_the_one_settings_read_its_world_shares() {
        let (_dir, store) = open_store();
        let settings = project_two_on_both_switches(false);
        store
            .lock()
            .unwrap()
            .apply_settings(settings.clone())
            .unwrap();
        let (watched, _) = watched_and_left_out(&settings);
        let two = watched
            .iter()
            .find(|w| w.project == project(2))
            .expect("project 2 is watched");
        let (made, read) = not_begun_project(&*fake_host(), two, &store);
        assert_eq!(made.overflow, Some(foundry_proto::factory::HostKind::Vims));
        assert!(
            made.identity()
                .logins
                .iter()
                .any(|login| login == "tomkaczocha"),
            "{:?}",
            made.identity()
        );
        assert_eq!(
            read.project_host.get(&project(2)),
            settings.project_host.get(&project(2))
        );
    }

    #[test]
    fn a_project_with_both_switches_on_shares_its_repo_as_any_watched_project() {
        let settings = project_two_on_both_switches(true);
        let (watched, left_out) = watched_and_left_out(&settings);
        assert!(watched.is_empty(), "{watched:?}");
        assert!(left_out[&project(1)].contains("p2"), "{left_out:?}");
        assert!(left_out[&project(2)].contains("p1"), "{left_out:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_with_both_switches_on_gets_its_own_lease_and_pass() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(project_two_on_both_switches(false))
            .unwrap();
        let host = fake_host();
        for login in [LOGIN, "b-bot"] {
            host.trackers
                .lock()
                .unwrap()
                .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        }
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        let both =
            tokio::task::spawn_blocking(move || came(|| host2.made.lock().unwrap().len() == 2))
                .await
                .unwrap();
        running.abort();
        assert!(both, "each project has a lease");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_status_of_a_shared_repo_is_written_once_and_not_every_scan() {
    let (_dir, store) = open_store();
    let mut settings = two_projects_on_one_repo_and_a_third();
    settings.projects.truncate(2);
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let store2 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("both statuses", || {
            status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
        })
    })
    .await
    .unwrap();
    let next =
        |store: &Arc<Mutex<Store>>| store.lock().unwrap().own_next_factory_version().unwrap();
    let before = next(&store);
    for _ in 0..3 {
        clock.advance(SCAN);
        a_while().await;
    }
    let after = next(&store);
    running.abort();
    assert_eq!(after, before + 1, "no write in three scans");
}

fn a_run_holding_a_slot_in(store: &Arc<Mutex<Store>>, repo: &str, login: &str) {
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    let ledger = ledger::Ledger::new(
        store.clone(),
        me(),
        1,
        Arc::new(|text: &str| text.to_owned()),
    );
    let run = foundry_proto::factory::RunId::new(repo, 3, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = Event::StepChanged {
        step: "approved 2026-10-04T10:00:00Z".into(),
    };
    ledger.write(&run, &step, &cause).unwrap();
    let claimed = Event::Claimed {
        machine: me().to_string(),
        github_user: login.into(),
    };
    ledger.write(&run, &claimed, &cause).unwrap();
}

fn let_go(gate: &Arc<(Mutex<bool>, Condvar)>) {
    let (open, turned) = &**gate;
    *open.lock().unwrap() = true;
    turned.notify_all();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_turned_off_gives_the_slots_its_runs_held_back_to_the_book() {
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, LOGIN), (2, "slow-bot")]);
    settings.factory.as_mut().unwrap().max_runs = 1;
    store.lock().unwrap().apply_settings(settings).unwrap();
    a_run_holding_a_slot_in(&store, "rawphp/softfac2", "slow-bot");
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let book = service.book.clone();
    let running = tokio::spawn(service.serve());
    let (slow2, book2) = (slow.clone(), book.clone());
    let held = tokio::task::spawn_blocking(move || {
        came(|| slow2.entered.load(Ordering::SeqCst)).then(|| book2.runs_free(1))
    })
    .await
    .unwrap();
    let mut off = settings_with(&[(1, LOGIN), (2, "slow-bot")]);
    off.seq = 2;
    off.factory.as_mut().unwrap().max_runs = 1;
    off.project_factory.get_mut(&project(2)).unwrap().on = false;
    store.lock().unwrap().apply_settings(off).unwrap();
    clock.advance(SCAN);
    let (host2, book2) = (host.clone(), book.clone());
    let freed = tokio::task::spawn_blocking(move || {
        let released = came(|| {
            host2.leases.lock().unwrap()[&project(2)]
                .released
                .load(Ordering::SeqCst)
        });
        released && came(|| book2.runs_free(1) == 1)
    })
    .await
    .unwrap();
    let_go(&gate);
    running.abort();
    assert_eq!(held, Some(0), "the run its ledger holds is counted");
    assert!(freed, "the slot comes back once the project is turned off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_whose_seed_fails_keeps_what_the_book_held() {
    let (dir, store) = open_store();
    let mut settings = settings_with(&[(1, "slow-bot")]);
    settings.factory.as_mut().unwrap().max_runs = 1;
    store.lock().unwrap().apply_settings(settings).unwrap();
    a_run_holding_a_slot(&store);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let book = service.book.clone();
    let running = tokio::spawn(service.serve());
    let slow2 = slow.clone();
    let entered =
        tokio::task::spawn_blocking(move || came(|| slow2.entered.load(Ordering::SeqCst)))
            .await
            .unwrap();
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', 'rawphp__softfac1__bad/x/1', 'x', 1, '{}')",
            [],
        )
        .unwrap();
    host.marks.lock().unwrap().insert("slow-bot".into(), 2);
    clock.advance(SCAN);
    let (host2, book2) = (host.clone(), book.clone());
    let after_restart = tokio::task::spawn_blocking(move || {
        came(|| host2.made.lock().unwrap().len() == 2).then(|| book2.runs_free(1))
    })
    .await
    .unwrap();
    let_go(&gate);
    running.abort();
    assert!(entered, "the first pass is under way");
    assert_eq!(
        after_restart,
        Some(0),
        "the old entry still counts when the new count fails"
    );
}

struct Flaky {
    inner: Arc<Hub>,
    down: AtomicBool,
    refused: AtomicUsize,
}

impl crate::factory::github::Gh for Flaky {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if self.down.load(Ordering::SeqCst) {
            self.refused.fetch_add(1, Ordering::SeqCst);
            return Err(TrackerError::Other {
                kind: github::OtherKind::NotStarted,
                message: "down".into(),
            });
        }
        self.inner.gh(args)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.inner, repo)
    }
}

mod app_lacks_actions {
    use super::*;

    fn serving(
        store: &Arc<Mutex<Store>>,
        clock: &Arc<FakeClock>,
        acts_as_app: bool,
        lacks_actions: bool,
    ) -> Factory<FakeHost> {
        let hub = Hub::new();
        hub.lock().config = format!(
            "{}  gate_in_ci: true\n  required_checks: [test]\n",
            crate::factory::pass::testing::CONFIG
        );
        let host = fake_host();
        host.acts_as_app.store(acts_as_app, Ordering::SeqCst);
        host.lacks_actions.store(lacks_actions, Ordering::SeqCst);
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(hub, shown())));
        let freshness = Arc::new(Freshness::new(clock.clone()));
        Factory::new(store.clone(), me(), host, freshness, clock.clone())
    }

    async fn first_pass(store: &Arc<Mutex<Store>>) {
        let store = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first pass", || {
                status_of(&store, project(1)).is_some_and(|status| status.holds)
            })
        })
        .await
        .unwrap();
    }

    async fn lacks(acts_as_app: bool, lacks_actions: bool) -> bool {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let clock = Arc::new(FakeClock::new());
        let running = tokio::spawn(serving(&store, &clock, acts_as_app, lacks_actions).serve());
        first_pass(&store).await;
        running.abort();
        status_of(&store, project(1)).unwrap().app_lacks_actions
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_later_pass_that_cannot_begin_still_says_it() {
        let (dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let clock = Arc::new(FakeClock::new());
        let service = serving(&store, &clock, true, true);
        let running = tokio::spawn(service.serve());
        first_pass(&store).await;
        store_an_unreadable_record(dir.path());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("passes that could not begin leave the project idle");
        assert!(said.contains("the fleet could not be read"), "{said}");
        assert!(status_of(&store, project(1)).unwrap().app_lacks_actions);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_says_it_only_when_it_acts_as_an_app_that_lacks_actions() {
        assert!(lacks(true, true).await);
        assert!(!lacks(true, false).await);
        assert!(!lacks(false, true).await);
    }
}

mod app_to_install {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_status_of_a_pass_acting_as_a_login_names_the_app_to_install() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        *host.to_install.lock().unwrap() = Some("original-solutions-foundry".into());
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first pass", || {
                status_of(&store2, project(1)).is_some()
            })
        })
        .await
        .unwrap();
        running.abort();
        let status = status_of(&store, project(1)).unwrap();
        assert_eq!(
            (status.credential, status.app_to_install),
            (
                Some(ActingAs::Login {
                    login: LOGIN.into()
                }),
                Some("original-solutions-foundry".into())
            )
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_status_of_a_pass_that_could_not_begin_names_the_app_to_install() {
        let (dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        store_an_unreadable_record(dir.path());
        let host = fake_host();
        *host.to_install.lock().unwrap() = Some("original-solutions-foundry".into());
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("passes that could not begin leave the project idle");
        assert!(said.contains("the fleet could not be read"), "{said}");
        let status = status_of(&store, project(1)).unwrap();
        assert_eq!(
            (status.credential, status.app_to_install),
            (
                Some(ActingAs::Login {
                    login: LOGIN.into()
                }),
                Some("original-solutions-foundry".into())
            )
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_that_dies_outside_the_pass_keeps_the_memo_for_the_next() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let hub = Hub::new();
    hub.ready(5);
    let flaky = Arc::new(Flaky {
        inner: hub,
        down: AtomicBool::new(false),
        refused: AtomicUsize::new(0),
    });
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(flaky.clone(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let (store2, host2, flaky2, clock2) =
        (store.clone(), host.clone(), flaky.clone(), clock.clone());
    let ready_after = tokio::task::spawn_blocking(move || {
        let first =
            came(|| status_of(&store2, project(1)).is_some_and(|status| !status.ready.is_empty()));
        host2.worker_dies_once.store(true, Ordering::SeqCst);
        let died = came(|| {
            clock2.advance(Duration::from_secs(3600));
            host2.worker_died.load(Ordering::SeqCst)
        });
        flaky2.down.store(true, Ordering::SeqCst);
        let failed = came(|| {
            clock2.advance(Duration::from_secs(3600));
            flaky2.refused.load(Ordering::SeqCst) >= 2
        });
        let ready = status_of(&store2, project(1)).map(|status| status.ready.len());
        let credential = status_of(&store2, project(1)).and_then(|status| status.credential);
        (first, died, failed, ready, credential)
    })
    .await
    .unwrap();
    running.abort();
    assert!(ready_after.0, "the first pass queued the ready issue");
    assert!(ready_after.1, "a pass died outside the pass");
    assert!(ready_after.2, "the passes after it ran");
    assert_eq!(
        ready_after.3,
        Some(1),
        "the failed pass wrote the last good results, which the dead pass did not drop"
    );
    assert_eq!(
        ready_after.4,
        Some(ActingAs::Login {
            login: LOGIN.into()
        }),
        "the failed pass names the credential too"
    );
}

fn store_an_unreadable_record(dir: &std::path::Path) {
    rusqlite::Connection::open(dir.join("foundry.db"))
        .unwrap()
        .execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "printer",
                "unreadable",
                me().to_string(),
                1000,
                r#"{"kind":"printer"}"#
            ],
        )
        .unwrap();
}

async fn idle_said(store: &Arc<Mutex<Store>>, clock: &Arc<FakeClock>) -> Option<String> {
    let (store, clock) = (store.clone(), clock.clone());
    tokio::task::spawn_blocking(move || {
        let mut said = None;
        let mut moved_after = 0;
        came(|| {
            let Some(status) = status_of(&store, project(1)) else {
                return false;
            };
            said = status.idle;
            if said.is_none() && status.pass > moved_after {
                moved_after = status.pass;
                clock.advance(Duration::from_secs(3600));
            }
            said.is_some()
        });
        said
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passes_that_cannot_read_the_fleet_are_counted_and_the_third_makes_the_status_idle() {
    let (dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    store_an_unreadable_record(dir.path());
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let said = idle_said(&store, &clock).await;
    running.abort();
    let said = said.expect("three passes that could not read the fleet leave it idle");
    assert!(said.contains("3 passes in a row failed"), "{said}");
    assert!(said.contains("the fleet could not be read"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passes_of_a_vims_project_that_cannot_read_its_host_runs_fail_and_call_no_vims() {
    let (dir, store) = open_store();
    let mut settings = settings_with(&[(1, LOGIN)]);
    settings.project_factory.get_mut(&project(1)).unwrap().on = false;
    settings.project_host.insert(project(1), vims_host(LOGIN));
    store.lock().unwrap().apply_settings(settings).unwrap();
    let run = foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap();
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "host_run",
                format!("{run}/1"),
                me().to_string(),
                1,
                r#"{"kind":"host_run"}"#
            ],
        )
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let vims = Arc::new(crate::factory::vims::FakeVims::new());
    *host.vims.lock().unwrap() = Some(vims.clone());
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let said = idle_said(&store, &clock).await;
    running.abort();
    let said = said.expect("three passes that could not read the host runs leave it idle");
    assert!(said.contains("3 passes in a row failed"), "{said}");
    assert!(
        said.contains("the Vims host runs could not be read"),
        "{said}"
    );
    assert!(said.contains(&format!("{run}/1")), "{said}");
    assert_eq!(vims.calls(), vec![]);
}

mod clock_resume_and_daemon_visibility;

mod lease_tick_reads {
    use foundry_proto::factory::RunId;

    use super::*;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};

    fn a_run_event_of(store: &Arc<Mutex<Store>>, repo: &str, issue: u64, generation: u64) {
        let run = RunId::new(repo, issue, 1).unwrap();
        ledger::Ledger::new(
            store.clone(),
            me(),
            generation,
            Arc::new(|t: &str| t.to_owned()),
        )
        .write(
            &run,
            &Event::StepChanged {
                step: "a step".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    }

    #[test]
    fn a_tick_with_nothing_new_hands_back_no_run_event_row_however_many_runs_the_repo_has() {
        let (_dir, store) = open_store();
        for issue in 1..=50 {
            a_run_event_of(&store, "rawphp/softfac", issue, issue + 3);
        }
        let mut generations = EventGenerations::default();
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 53);
        let before = Store::run_rows_read();
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 53);
        assert_eq!(Store::run_rows_read(), before);
    }

    #[test]
    fn a_run_event_of_a_repo_whose_keys_fall_inside_the_repos_range_does_not_raise_its_generation()
    {
        let (_dir, store) = open_store();
        a_run_event_of(&store, "rawphp/softfac", 3, 7);
        a_run_event_of(&store, "rawphp/softfac__x", 4, 20);
        let mut generations = EventGenerations::default();
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
        a_run_event_of(&store, "rawphp/softfac__x", 5, 30);
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
    }

    fn other() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x2))
    }

    fn third() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn a_run_event_by(
        store: &Arc<Mutex<Store>>,
        writer: MachineId,
        version: u64,
        issue: u64,
        generation: u64,
    ) {
        ledger::testing::put(
            store,
            writer,
            version,
            &RunId::new("rawphp/softfac", issue, 1).unwrap(),
            generation,
            1_000,
            "step_changed",
            serde_json::json!({"step": "a step"}),
            None,
        );
    }

    fn an_unreadable_run_event_by(
        db: &std::path::Path,
        writer: MachineId,
        issue: u64,
        version: u64,
    ) {
        rusqlite::Connection::open(db)
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, ?3, ?4)",
                rusqlite::params![
                    format!(
                        "{}/{writer}/{version}",
                        RunId::new("rawphp/softfac", issue, 1).unwrap()
                    ),
                    writer.to_string(),
                    i64::try_from(version).unwrap(),
                    r#"{"kind":"run_event","later":true}"#
                ],
            )
            .unwrap();
    }

    fn stored_by(store: &Arc<Mutex<Store>>, writer: MachineId) -> u64 {
        store
            .lock()
            .unwrap()
            .highest_factory_version(writer)
            .unwrap()
            .unwrap()
    }

    fn without_unreadable_rows(db: &std::path::Path) {
        rusqlite::Connection::open(db)
            .unwrap()
            .execute(
                "DELETE FROM factory_records WHERE record LIKE '%\"later\":true%'",
                [],
            )
            .unwrap();
    }

    #[test]
    fn a_writer_with_a_run_event_that_cannot_be_read_keeps_its_mark_while_another_writers_mark_rises()
     {
        let (dir, store) = open_store();
        let db = dir.path().join("foundry.db");
        a_run_event_of(&store, "rawphp/softfac", 3, 7);
        a_run_event_by(&store, other(), 1, 4, 8);
        a_run_event_by(&store, third(), 1, 8, 6);
        let mut generations = EventGenerations::default();
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 8);
        assert_eq!(generations.marks.get(&other()), Some(&1));
        an_unreadable_run_event_by(&db, other(), 5, 2);
        a_run_event_by(&store, other(), 3, 6, 15);
        a_run_event_of(&store, "rawphp/softfac", 7, 11);
        a_run_event_by(&store, third(), 2, 9, 12);
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        assert_eq!(generations.marks.get(&other()), Some(&(2 - 1)));
        assert_eq!(generations.marks.get(&me()), Some(&stored_by(&store, me())));
        assert_eq!(generations.marks.get(&third()), Some(&2));
        assert_eq!(generations.highest, 15);
        without_unreadable_rows(&db);
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 15);
        assert_eq!(generations.marks.get(&other()), Some(&3));
    }

    #[test]
    fn a_writer_with_a_run_event_that_cannot_be_read_hands_back_only_that_row_on_the_next_tick() {
        let (dir, store) = open_store();
        let db = dir.path().join("foundry.db");
        for issue in 1..=50 {
            a_run_event_of(&store, "rawphp/softfac", issue, issue + 3);
        }
        an_unreadable_run_event_by(&db, me(), 51, stored_by(&store, me()) + 1);
        let mut generations = EventGenerations::default();
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        let before = Store::run_rows_read();
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        assert_eq!(Store::run_rows_read() - before, 1);
    }

    fn repaired_with_generation(
        db: &std::path::Path,
        writer: MachineId,
        from: u64,
        version: u64,
        generation: u64,
    ) {
        let conn = rusqlite::Connection::open(db).unwrap();
        let json: String = conn
            .query_row(
                "SELECT record FROM factory_records WHERE owner = ?1 AND version = ?2",
                rusqlite::params![writer.to_string(), i64::try_from(from).unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let mut record: FactoryRecord = serde_json::from_str(&json).unwrap();
        record.version = version;
        let FactoryBody::RunEvent(event) = &mut record.body else {
            panic!("not a run event: {json}");
        };
        event.generation = generation;
        conn.execute(
            "UPDATE factory_records SET record = ?1 WHERE owner = ?2 AND version = ?3",
            rusqlite::params![
                serde_json::to_string(&record).unwrap(),
                writer.to_string(),
                i64::try_from(version).unwrap()
            ],
        )
        .unwrap();
    }

    #[test]
    fn a_writer_with_two_run_events_that_cannot_be_read_is_marked_just_below_the_lower_one() {
        let (dir, store) = open_store();
        let db = dir.path().join("foundry.db");
        a_run_event_by(&store, other(), 1, 4, 8);
        an_unreadable_run_event_by(&db, other(), 5, 2);
        a_run_event_by(&store, other(), 3, 6, 9);
        an_unreadable_run_event_by(&db, other(), 7, 4);
        let mut generations = EventGenerations::default();
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        assert_eq!(generations.highest, 9);
        assert_eq!(generations.marks.get(&other()), Some(&(2 - 1)));
        repaired_with_generation(&db, other(), 1, 2, 20);
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        assert_eq!(generations.highest, 20);
        assert_eq!(generations.marks.get(&other()), Some(&(4 - 1)));
        without_unreadable_rows(&db);
        assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 20);
        assert_eq!(generations.marks.get(&other()), Some(&3));
    }
}

mod login_underscore {
    use super::*;

    #[test]
    fn a_fleet_project_whose_login_has_an_underscore_is_watched_as_that_login() {
        let settings = settings_with(&[(1, LOGIN), (2, "octo_acme")]);
        let (watched, left_out) = watched_and_left_out(&settings);
        assert!(left_out.is_empty(), "{left_out:?}");
        let two = watched
            .iter()
            .find(|w| w.project == project(2))
            .expect("project 2 watched");
        assert_eq!(two.login, "octo_acme");
        assert_eq!(two.logins, ["octo_acme"]);
        assert_eq!(two.host, None);
    }

    #[test]
    fn a_host_project_whose_login_has_an_underscore_is_watched_as_that_login() {
        let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
        settings.project_factory.get_mut(&project(2)).unwrap().on = false;
        settings.project_host.insert(
            project(2),
            foundry_proto::factory::ProjectHost {
                on: true,
                paused: false,
                login: "octo_acme".into(),
                options: foundry_proto::factory::HostOptions::Vims(
                    foundry_proto::factory::VimsOptions::default(),
                ),
            },
        );
        let (watched, left_out) = watched_and_left_out(&settings);
        assert!(left_out.is_empty(), "{left_out:?}");
        let two = watched
            .iter()
            .find(|w| w.project == project(2))
            .expect("project 2 watched");
        assert_eq!(two.login, "octo_acme");
        assert_eq!(two.logins, ["octo_acme"]);
        assert_eq!(
            two.host.as_ref().map(|host| host.login.as_str()),
            Some("octo_acme")
        );
    }
}

mod skills {
    use foundry_proto::factory::{HostRun, HostRunBody, RunId, VimsRun, WorkspaceRole};
    use serde_json::json;

    use super::*;
    use crate::factory::vims::{FakeVims, Reply};

    const KEY: &str = "foundry:rawphp__softfac__8__1:build:skills:1";

    fn launched_build(store: &Mutex<Store>) {
        let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
        let entry = serde_json::from_value(json!({
            "role": WorkspaceRole::Build,
            "source": "golden:abc",
            "commit": "1111111111111111111111111111111111111111",
            "vims_id": "wsp_1",
            "model": "opus",
            "effort": "high",
            "launch": {"turn": 1, "line": "go"},
            "attempts": {"skills": 1, "turn:1": 1},
        }))
        .unwrap();
        let mut store = store.lock().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version: store.own_next_factory_version().unwrap(),
            body: FactoryBody::HostRun(HostRun {
                run,
                generation: 1,
                body: HostRunBody::Vims(VimsRun {
                    workspaces: vec![entry],
                    excused: Vec::new(),
                    turn_mode: Default::default(),
                    placed_by: None,
                }),
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    fn refused_lines(logged: &crate::test_log::Logged) -> usize {
        logged
            .warnings()
            .iter()
            .filter(|line| line.contains("this machine has no skills hub"))
            .count()
    }

    async fn sent_skills(with_skills: bool) -> bool {
        let (_dir, store) = open_store();
        let data = tempfile::tempdir().unwrap();
        let hub = data.path().join(".claude").join("skills");
        std::fs::create_dir_all(hub.join("factory-build")).unwrap();
        std::fs::write(
            hub.join("factory-build").join("SKILL.md"),
            "---\nname: factory-build\ndescription: Build one issue.\n---\nbody\n",
        )
        .unwrap();
        let mut settings = settings_with(&[(1, LOGIN)]);
        settings.project_factory.get_mut(&project(1)).unwrap().on = false;
        settings.project_host.insert(project(1), vims_host(LOGIN));
        store.lock().unwrap().apply_settings(settings).unwrap();
        launched_build(&store);
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let vims = Arc::new(FakeVims::new());
        for _ in 0..50 {
            vims.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
        }
        vims.when(
            "exec",
            "foundry:skills",
            Reply::ok(r#"{"id":"op_skills","status":"running"}"#),
        );
        *host.vims.lock().unwrap() = Some(vims.clone());
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
        if with_skills {
            service = service.with_skills(hub);
        }
        let logged = crate::test_log::Logged::everywhere();
        let running = tokio::spawn(service.serve());
        let watched = vims.clone();
        let sent = tokio::task::spawn_blocking(move || {
            let sent = || watched.calls().iter().any(|call| call.key() == Some(KEY));
            let dropped = || {
                store
                    .lock()
                    .unwrap()
                    .host_runs("rawphp/softfac")
                    .unwrap()
                    .iter()
                    .all(|host| {
                        let HostRunBody::Vims(vims) = &host.body;
                        vims.workspaces
                            .iter()
                            .all(|w| !w.attempts.contains_key("skills"))
                    })
            };
            if with_skills {
                assert!(
                    came(|| sent() || dropped()),
                    "the pass carried the launch on"
                );
            } else {
                assert!(
                    came(|| refused_lines(&logged) > 0),
                    "the pass stopped at the missing skills hub"
                );
            }
            sent()
        })
        .await
        .unwrap();
        running.abort();
        sent
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_skills_sends_them() {
        assert!(sent_skills(true).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_no_skills_sends_none() {
        assert!(!sent_skills(false).await);
    }
}

mod lessons {
    use foundry_proto::factory::{HostRun, HostRunBody, RunId, VimsRun, WorkspaceRole};
    use serde_json::json;

    use super::*;
    use crate::factory::vims::{Exec, FakeVims, Reply};
    use crate::lessons::Queue;

    const TURN_KEY: &str = "foundry:rawphp__softfac__8__1:build:turn:1:1";

    fn ended_build(store: &Mutex<Store>) {
        let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
        let entry = serde_json::from_value(json!({
            "role": WorkspaceRole::Build,
            "source": "golden:abc",
            "commit": "1111111111111111111111111111111111111111",
            "vims_id": "wsp_1",
            "model": "opus",
            "effort": "high",
            "attempts": {"turn:1": 1},
        }))
        .unwrap();
        let mut store = store.lock().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version: store.own_next_factory_version().unwrap(),
            body: FactoryBody::HostRun(HostRun {
                run,
                generation: 1,
                body: HostRunBody::Vims(VimsRun {
                    workspaces: vec![entry],
                    excused: Vec::new(),
                    turn_mode: Default::default(),
                    placed_by: None,
                }),
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    fn calls_with(vims: &FakeVims, marker: &str) -> usize {
        vims.calls()
            .iter()
            .filter(|call| call.argv().iter().any(|arg| arg.contains(marker)))
            .count()
    }

    async fn harvested(with_lessons: bool) -> bool {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN)]);
        settings.project_factory.get_mut(&project(1)).unwrap().on = false;
        settings.project_host.insert(project(1), vims_host(LOGIN));
        store.lock().unwrap().apply_settings(settings).unwrap();
        ended_build(&store);
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let vims = Arc::new(FakeVims::new());
        let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"c1"}"#;
        vims.when(
            "exec",
            "foundry:turn",
            Reply::ok(r#"{"id":"op_turn1","status":"running"}"#),
        );
        vims.exec(
            "wsp_1",
            &Exec {
                cwd: None,
                timeout_seconds: None,
                no_wait: true,
                argv: vec!["bash".into(), "-lc".into(), "# foundry:turn".into()],
                stdin: Vec::new(),
            },
            TURN_KEY,
        )
        .unwrap();
        let lessons = concat!(
            "FOUNDRY-LESSONS-BEGIN\nreview 21\n# review\n- from vims\n\nFOUNDRY-LESSONS-END\n",
            "FOUNDRY-DELIVERED-BEGIN\nreview 9\n# review\n\nFOUNDRY-DELIVERED-END\n"
        );
        for _ in 0..200 {
            vims.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
            vims.on(
                "github",
                Reply::ok(crate::factory::vims::fake::real::github(&[(
                    "rawphp", LOGIN,
                )])),
            );
            vims.when(
                "operation show",
                "op_turn1",
                Reply::ok(r#"{"id":"op_turn1","status":"succeeded","exitCode":0}"#),
            );
            vims.when(
                "exec",
                "foundry:probe",
                Reply::ok(r#"{"id":"op_probe","status":"running"}"#),
            );
            vims.when(
                "operation show",
                "op_probe",
                Reply::ok(r#"{"id":"op_probe","status":"succeeded","exitCode":0}"#),
            );
            vims.when(
                "operation logs",
                "op_probe",
                Reply::ok(format!("gone published\n{result}\n")),
            );
            vims.when(
                "exec",
                "foundry:harvest",
                Reply::ok(r#"{"id":"op_h","status":"running"}"#),
            );
            vims.when(
                "operation show",
                "op_h",
                Reply::ok(r#"{"id":"op_h","status":"succeeded","exitCode":0}"#),
            );
            vims.when("operation logs", "op_h", Reply::ok(lessons));
        }
        *host.vims.lock().unwrap() = Some(vims.clone());
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let queue = Queue::new();
        let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
        if with_lessons {
            service = service.with_lessons(queue.sender());
        }
        let running = tokio::spawn(service.serve());
        let watched = vims.clone();
        let sent = tokio::task::spawn_blocking(move || {
            assert!(
                came(|| calls_with(&watched, "foundry:probe") > 0),
                "the pass read the turn"
            );
            if with_lessons {
                assert!(
                    came(|| calls_with(&watched, "foundry:harvest") > 0),
                    "the pass harvested"
                );
            } else {
                std::thread::sleep(Duration::from_millis(500));
            }
            calls_with(&watched, "foundry:harvest") > 0
        })
        .await
        .unwrap();
        running.abort();
        sent
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_lessons_harvests_an_ended_turn() {
        assert!(harvested(true).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_no_lessons_harvests_nothing() {
        assert!(!harvested(false).await);
    }
}

mod each_run_on_its_own_host;

mod relay {
    use foundry_proto::factory::{
        HostRun, HostRunBody, HostSession, Power, RunId, SessionTask, TurnMode, VimsRun,
        WorkspaceRole,
    };
    use foundry_proto::ids::SessionId;
    use foundry_proto::state::SessionState;
    use serde_json::json;

    use super::*;
    use crate::factory::vims::FakeVims;
    use crate::factory::vims::ids::{session_id, workspace_id};
    use crate::factory::vims::relay::Relay;

    fn relay_build(store: &Mutex<Store>) -> SessionId {
        let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
        let entry = serde_json::from_value(json!({
            "role": WorkspaceRole::Build,
            "source": "golden:abc",
            "commit": "1111111111111111111111111111111111111111",
            "vims_id": "wsp_1",
            "model": "opus",
            "effort": "high",
        }))
        .unwrap();
        let session = session_id(&run, WorkspaceRole::Build);
        let mut store = store.lock().unwrap();
        let bodies = [
            FactoryBody::HostRun(HostRun {
                run: run.clone(),
                generation: 1,
                body: HostRunBody::Vims(VimsRun {
                    workspaces: vec![entry],
                    excused: Vec::new(),
                    turn_mode: TurnMode::Relay,
                    placed_by: None,
                }),
            }),
            FactoryBody::HostSession(HostSession {
                session,
                generation: 1,
                owner: me(),
                workspace: workspace_id(&run, WorkspaceRole::Build),
                project: project(1),
                task: SessionTask::Factory { run },
                state: SessionState::Idle,
                since: None,
                offset: 0,
                prompts: 1,
                steps: Default::default(),
                sent: Some(1),
                acted: None,
                keyboard: Default::default(),
                open: None,
                power: Power::Running,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: Default::default(),
            }),
        ];
        for body in bodies {
            let record = FactoryRecord {
                owner: me(),
                version: store.own_next_factory_version().unwrap(),
                body,
            };
            store.apply_factory(&record, me()).unwrap();
        }
        session
    }

    async fn owned(with_relay: bool) -> bool {
        let (dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN)]);
        settings.project_factory.get_mut(&project(1)).unwrap().on = false;
        settings.project_host.insert(project(1), vims_host(LOGIN));
        store.lock().unwrap().apply_settings(settings).unwrap();
        let session = relay_build(&store);
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let vims = Arc::new(FakeVims::new());
        *host.vims.lock().unwrap() = Some(vims.clone());
        let clock = Arc::new(FakeClock::new());
        let client = vims.clone();
        let relay = Arc::new(Relay::new(
            me(),
            store.clone(),
            dir.path().join("relay"),
            clock.clone(),
            Box::new(move || Some(client.clone() as Arc<dyn Vims>)),
            None,
            Arc::new(|text: &str| text.to_owned()),
        ));
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
        if with_relay {
            service = service.with_relay(relay.clone());
        }
        let running = tokio::spawn(service.serve());
        let watched = vims.clone();
        let held = relay.clone();
        let owned = tokio::task::spawn_blocking(move || {
            assert!(came(|| !watched.calls().is_empty()), "the pass read Vims");
            if with_relay {
                assert!(came(|| held.owns(session)), "the pass owned the session");
            } else {
                std::thread::sleep(Duration::from_millis(500));
            }
            held.owns(session)
        })
        .await
        .unwrap();
        running.abort();
        owned
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_a_relay_owns_the_runs_relay_session() {
        assert!(owned(true).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vims_pass_of_a_service_given_no_relay_owns_nothing() {
        assert!(!owned(false).await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passes_that_die_outside_the_pass_are_counted_and_the_third_makes_the_status_idle() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    host.worker_dies_always.store(true, Ordering::SeqCst);
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let said = idle_said(&store, &clock).await;
    running.abort();
    let said = said.expect("three passes that died leave it idle");
    assert!(said.contains("3 passes in a row failed"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_started_again_runs_no_pass_while_its_old_pass_is_still_going() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, "slow-bot")]))
        .unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let slow2 = slow.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the old pass parks in gh", || {
            slow2.entered.load(Ordering::SeqCst)
        })
    })
    .await
    .unwrap();
    host.marks.lock().unwrap().insert("slow-bot".into(), 2);
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project starts again", || {
            host2.made.lock().unwrap().len() == 2
        })
    })
    .await
    .unwrap();
    for _ in 0..3 {
        clock.advance(Duration::from_secs(60));
        a_while().await;
    }
    let while_parked = host.passes("slow-bot");
    let_go(&gate);
    let host2 = host.clone();
    let next = tokio::task::spawn_blocking(move || {
        came(|| {
            clock.advance(Duration::from_secs(60));
            host2.passes("slow-bot") >= 2
        })
    })
    .await
    .unwrap();
    running.abort();
    assert_eq!(
        while_parked, 1,
        "no new pass begins while the old one is in gh"
    );
    assert!(next, "the new pass runs once the old one returned");
}

fn may_block() -> bool {
    let handle = tokio::runtime::Handle::current();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle.block_on(async {}))).is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_seed_and_the_secret_reads_of_a_scan_do_not_run_on_the_async_task() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    host.probing.store(true, Ordering::SeqCst);
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
    })
    .await
    .unwrap();
    clock.advance(SCAN);
    a_while().await;
    running.abort();
    assert_eq!(
        host.async_calls.load(Ordering::SeqCst),
        0,
        "token_mark and lease run on a blocking thread"
    );
    assert!(
        host.blocking_hides.load(Ordering::SeqCst) >= 1,
        "the seed runs on a blocking thread"
    );
    assert_eq!(host.async_hidings.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_idle_text_of_projects_that_share_a_repo_is_hidden_on_a_blocking_thread() {
    let (_dir, store) = open_store();
    let mut settings = two_projects_on_one_repo_and_a_third();
    settings.projects.truncate(2);
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    host.probing.store(true, Ordering::SeqCst);
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let store2 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("both statuses", || {
            status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
        })
    })
    .await
    .unwrap();
    for _ in 0..2 {
        clock.advance(SCAN);
        a_while().await;
    }
    running.abort();
    assert_eq!(
        host.async_hidings.load(Ordering::SeqCst),
        0,
        "the hider reads the secret store, so it runs on a blocking thread"
    );
}

fn share_repo(store: &Arc<Mutex<Store>>, seq: u64, shared: bool, logins: [&str; 2]) {
    let mut settings = settings_with(&[(1, logins[0]), (2, logins[1])]);
    settings.seq = seq;
    if shared {
        settings.projects[1].repo = settings.projects[0].repo.clone();
    }
    store.lock().unwrap().apply_settings(settings).unwrap();
}

fn says_shared(status: &Option<FactoryStatus>) -> bool {
    status
        .as_ref()
        .and_then(|s| s.idle.as_deref())
        .is_some_and(|idle| idle.contains("also named"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_that_was_shared_and_is_watched_again_resumes_its_pass_count() {
    let (_dir, store) = open_store();
    share_repo(&store, 1, false, [LOGIN, "b-bot"]);
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let store2 = store.clone();
    let reached = tokio::task::spawn_blocking(move || {
        wait_for("a pass", || {
            status_of(&store2, project(1)).is_some_and(|s| s.pass >= 1)
        });
        status_of(&store2, project(1)).unwrap().pass
    })
    .await
    .unwrap();
    share_repo(&store, 2, true, [LOGIN, "b-bot"]);
    clock.advance(SCAN);
    let store2 = store.clone();
    let shared = tokio::task::spawn_blocking(move || {
        wait_for("the shared status", || {
            says_shared(&status_of(&store2, project(1)))
        });
        status_of(&store2, project(1)).unwrap()
    })
    .await
    .unwrap();
    share_repo(&store, 3, false, [LOGIN, "b-bot"]);
    clock.advance(SCAN);
    let store2 = store.clone();
    let resumed = tokio::task::spawn_blocking(move || {
        came(|| {
            status_of(&store2, project(1))
                .is_some_and(|s| !says_shared(&Some(s.clone())) && s.pass > reached)
        })
    })
    .await
    .unwrap();
    running.abort();
    assert!(
        shared.pass >= reached,
        "the shared status keeps the count: {} < {reached}",
        shared.pass
    );
    assert!(resumed, "the count goes on above {reached}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_in_flight_when_its_project_becomes_shared_does_not_leave_its_own_status() {
    let (_dir, store) = open_store();
    share_repo(&store, 1, false, ["slow-bot", "b-bot"]);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Arc::new(Slow {
        inner: Hub::new(),
        gate: gate.clone(),
        entered: AtomicBool::new(false),
    });
    let host = fake_host();
    host.trackers.lock().unwrap().insert(
        "slow-bot".into(),
        Arc::new(Hiding::new(slow.clone(), shown())),
    );
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let slow2 = slow.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the pass in flight", || {
            slow2.entered.load(Ordering::SeqCst)
        })
    })
    .await
    .unwrap();
    share_repo(&store, 2, true, ["slow-bot", "b-bot"]);
    clock.advance(SCAN);
    let store2 = store.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the shared status", || {
            says_shared(&status_of(&store2, project(1)))
        })
    })
    .await
    .unwrap();
    let_go(&gate);
    let store2 = store.clone();
    let overwritten =
        tokio::task::spawn_blocking(move || came(|| !says_shared(&status_of(&store2, project(1)))))
            .await
            .unwrap();
    let in_flight = status_of(&store, project(1)).map_or(0, |s| s.pass);
    clock.advance(SCAN);
    let store2 = store.clone();
    let again =
        tokio::task::spawn_blocking(move || came(|| says_shared(&status_of(&store2, project(1)))))
            .await
            .unwrap();
    let last = status_of(&store, project(1));
    running.abort();
    assert!(overwritten, "the pass in flight writes its own status");
    assert!(
        again,
        "the next scan writes the shared status again: {last:?}"
    );
    let last = last.unwrap();
    assert!(!last.holds, "{last:?}");
    assert!(last.pass >= in_flight, "{} < {in_flight}", last.pass);
}

use super::testing::Fixed;

fn leased(state: Option<LeaseState>, guard: Arc<dyn Guard>) -> Leased {
    let lease: Arc<dyn Leasing> = Arc::new(Fixed {
        state: state.clone().unwrap_or(LeaseState::NoToken),
        guard,
    });
    Leased {
        repo: "rawphp/softfac".into(),
        lease,
        state: Arc::new(Mutex::new(state)),
        issues: pass::IssuesRead::default(),
    }
}

#[test]
fn a_lease_holds_for_a_stop_only_when_its_newest_tick_held_and_its_guard_passes() {
    let held = Some(LeaseState::Held { generation: 4 });
    let (guard, generation) = leased(held.clone(), Arc::new(AlwaysHeld(4)))
        .holding()
        .expect("a tick that held and a guard that passes");
    assert_eq!(generation, 4);
    assert_eq!(guard.check().unwrap(), 4);
    let (_, generation) = leased(held.clone(), Arc::new(AlwaysHeld(5)))
        .holding()
        .unwrap();
    assert_eq!(generation, 5);
    let other = MachineId(uuid::Uuid::from_u128(0x2));
    for state in [
        None,
        Some(LeaseState::NoToken),
        Some(LeaseState::HeldBy {
            machine: other,
            generation: 4,
        }),
        Some(LeaseState::Unknown {
            reason: "the lease ref could not be read",
        }),
    ] {
        assert!(
            leased(state.clone(), Arc::new(AlwaysHeld(4)))
                .holding()
                .is_none(),
            "{state:?}"
        );
    }
    assert!(
        leased(held, Arc::new(crate::factory::worker::Lost))
            .holding()
            .is_none(),
        "a guard that fails holds nothing"
    );
}

#[test]
fn the_handle_finds_a_lease_by_its_project_or_its_repo_and_clears_only_its_own() {
    let leases = Leases::default();
    let first = leased(None, Arc::new(AlwaysHeld(1)));
    leases.put(project(1), first.clone());
    assert!(leases.of(project(1)).is_some());
    assert!(leases.of(project(2)).is_none());
    let (found, _) = leases.of_repo("rawphp/softfac").unwrap();
    assert_eq!(found, project(1));
    assert!(leases.of_repo("rawphp/other").is_none());
    let capitals = Leased {
        repo: "RawPHP/Capitals".into(),
        ..leased(None, Arc::new(AlwaysHeld(1)))
    };
    leases.put(project(3), capitals.clone());
    assert_eq!(leases.of_repo("rawphp/capitals").unwrap().0, project(3));
    leases.clear(project(3), &capitals.lease);
    let second = leased(None, Arc::new(AlwaysHeld(2)));
    leases.put(project(1), second.clone());
    leases.clear(project(1), &first.lease);
    let kept = leases.of(project(1)).expect("the new lease is kept");
    assert!(Arc::ptr_eq(&kept.lease, &second.lease));
    leases.clear(project(1), &second.lease);
    assert!(leases.of(project(1)).is_none());
    assert!(leases.projects().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_handle_shows_how_long_each_listed_machine_has_been_offline() {
    let (_dir, store) = open_store();
    let gone = MachineId(uuid::Uuid::from_u128(0x90e));
    let settings = SharedSettings {
        machines: listed(&[me(), gone]).machines,
        ..settings_with(&[(1, LOGIN)])
    };
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let leases = Arc::new(Leases::default());
    let service = Factory::new(store, me(), host.clone(), freshness, clock.clone())
        .with_leases(leases.clone());
    let running = tokio::spawn(service.serve());
    let shows = |what: &'static str, spans: BTreeMap<MachineId, Duration>| {
        let leases = leases.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                wait_for(what, || leases.unreachable() == spans);
            })
            .await
            .unwrap();
        }
    };
    shows(
        "the first look counts from itself",
        BTreeMap::from([(gone, Duration::ZERO)]),
    )
    .await;
    let span = gate::MACHINE_GONE_AFTER;
    clock.advance(span);
    shows("the span grows", BTreeMap::from([(gone, span)])).await;
    host.peers.lock().unwrap().insert(gone);
    clock.advance(span);
    shows("a machine back online leaves the handle", BTreeMap::new()).await;
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_handle_holds_each_project_the_service_runs_and_lets_go_as_each_stops() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN), (2, "other-bot")]))
        .unwrap();
    let host = fake_host();
    for login in [LOGIN, "other-bot"] {
        host.trackers
            .lock()
            .unwrap()
            .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    }
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let leases = Arc::new(Leases::default());
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
        .with_leases(leases.clone());
    let running = tokio::spawn(service.serve());
    let leases2 = leases.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("both projects' leases hold in the handle", || {
            [project(1), project(2)].iter().all(|project| {
                leases2
                    .of(*project)
                    .and_then(|leased| leased.holding())
                    .is_some_and(|(_, generation)| generation == 1)
            })
        })
    })
    .await
    .unwrap();
    let (found, leased) = leases.of_repo("rawphp/softfac").unwrap();
    assert_eq!(found, project(1));
    let made = host.leases.lock().unwrap()[&project(1)].clone();
    let made: Arc<dyn Leasing> = made;
    assert!(
        Arc::ptr_eq(&leased.lease, &made),
        "the lease the service ticks"
    );

    let mut off = settings_with(&[(1, LOGIN), (2, "other-bot")]);
    off.seq = 2;
    off.project_factory.get_mut(&project(2)).unwrap().on = false;
    store.lock().unwrap().apply_settings(off).unwrap();
    clock.advance(SCAN);
    let leases2 = leases.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the turned-off project leaves the handle", || {
            leases2.of(project(2)).is_none()
        })
    })
    .await
    .unwrap();
    assert!(leases.of(project(1)).is_some(), "the other project stays");

    host.acting.store(false, Ordering::SeqCst);
    clock.advance(SCAN);
    let leases2 = leases.clone();
    tokio::task::spawn_blocking(move || {
        wait_for(
            "a machine that stops acting holds no lease in the handle",
            || leases2.projects().is_empty(),
        )
    })
    .await
    .unwrap();
    running.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_that_ends_leaves_no_lease_in_the_handle() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let leases = Arc::new(Leases::default());
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
        .with_leases(leases.clone());
    let running = tokio::spawn(service.serve());
    let leases2 = leases.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project's lease is in the handle", || {
            leases2.of(project(1)).is_some()
        })
    })
    .await
    .unwrap();
    running.abort();
    let _ = running.await;
    assert!(
        leases.projects().is_empty(),
        "a dropped Running clears its lease"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_acts_as_the_first_login_with_a_token_and_restarts_when_an_earlier_one_gains_one()
{
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, "a")]);
    settings
        .project_factory
        .get_mut(&project(1))
        .unwrap()
        .logins = vec!["a".into(), "b".into()];
    store.lock().unwrap().apply_settings(settings).unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project runs as b", || {
            *host2.made_as.lock().unwrap() == ["b"]
        });
    })
    .await
    .unwrap();
    assert_eq!(
        host.made.lock().unwrap()[0].1.state,
        LeaseState::Held { generation: 1 }
    );
    host.trackers
        .lock()
        .unwrap()
        .insert("a".into(), Arc::new(Hiding::new(Hub::new(), shown())));
    clock.advance(SCAN);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the project runs as a", || {
            *host2.made_as.lock().unwrap() == ["b", "a"]
        });
    })
    .await
    .unwrap();
    assert!(
        host.made.lock().unwrap()[0]
            .1
            .released
            .load(Ordering::SeqCst)
    );
    running.abort();
}

mod credentials;
mod vims_room {
    use super::*;
    use crate::factory::vims::room::Sizes;

    #[test]
    fn a_vims_pass_is_paced_by_the_fleets_poll_and_feedback_seconds() {
        let mut settings = SharedSettings::default();
        let ready = Ok(Sizes { build: 4, gate: 2 });
        let room = vims_room(&settings, ready.clone(), Duration::from_secs(7), None);
        let defaults = FactorySettings::default();
        assert_eq!(
            room.poll,
            Duration::from_secs(u64::from(defaults.poll_seconds))
        );
        assert_eq!(
            room.retry_after,
            Duration::from_secs(defaults.feedback_seconds)
        );
        assert_eq!(room.now, Duration::from_secs(7));
        settings.factory = Some(FactorySettings {
            poll_seconds: 45,
            feedback_seconds: 90,
            ..defaults
        });
        let room = vims_room(&settings, ready, Duration::from_secs(7), None);
        assert_eq!(room.poll, Duration::from_secs(45));
        assert_eq!(room.retry_after, Duration::from_secs(90));
    }
}

mod room_grants;
