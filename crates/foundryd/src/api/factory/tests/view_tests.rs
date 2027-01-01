use foundry_proto::hex::Hex;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, FactorySettings, FactoryStatus, NotHolding, Priority,
    ProjectFactory, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{Edit, Machine, Project, SharedSettings};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::task::JoinHandle;

use super::{ApiError, CODEX_FOR_BUILDS, Github, View, codex_sent, view_router};
use crate::coordinator::Coordinator;
use crate::factory::github::{CodeHost, FakeGitHub, Hosts, IssueHost};
use crate::factory::lease::LeaseState;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Cause, CauseStep, Event};
use crate::factory::lifecycle::State;
use crate::factory::runs::answering;
use crate::factory::runs::stop::{already_requested_message, requested_message};
use crate::factory::testing::Fixed;
use crate::factory::worker::{AlwaysHeld, Guard};
use crate::factory::{Leased, Leases, Leasing};
use crate::secrets::{GITHUB_DEFAULT, Secrets};
use crate::store::Store;
use crate::sync::call::CARRIED;
use crate::sync::{Conn, Dialer, Peers};

const WAIT: Duration = Duration::from_secs(20);
const REPO: &str = "rawphp/softfac";
const APP_BOT: &str = "softfac-app[bot]";
const TOKEN: &str = "ghp_view0test0token0that0must0never0show";

#[derive(Default)]
struct Net(Mutex<BTreeMap<MachineId, Peers>>);

struct NetDial(Arc<Net>);

impl Dialer for NetDial {
    fn dial(&self, peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        let target = self.0.0.lock().unwrap().get(&peer.id).cloned();
        Box::pin(async move {
            let target = target.ok_or_else(|| std::io::Error::other("no such machine"))?;
            let (ours, theirs) = Conn::pair();
            tokio::spawn(async move { target.accept(theirs).await });
            Ok(ours)
        })
    }
}

use crate::api::test_secrets::Switch;

struct Served {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    coordinator: Arc<Coordinator>,
    secrets: Arc<Switch>,
    leases: Arc<Leases>,
    hub: Arc<FakeGitHub>,
    asked: Asked,
    pooled: Pooled,
    tracker: Lent,
    heard: Heard,
    arrives: Arrives,
    addr: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
    _dir: TempDir,
}

type Heard = Arc<Mutex<Vec<(String, bool, Option<String>)>>>;

type Arrives = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

type Asked = Arc<Mutex<Vec<(String, Vec<String>)>>>;

type Lent = Arc<Mutex<Option<Hosts>>>;

type Pooled = Arc<Mutex<Vec<bool>>>;

fn off_the_async_workers() -> bool {
    tokio::runtime::Handle::try_current().is_err()
        || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tokio::runtime::Handle::current().block_on(async {})
        }))
        .is_ok()
}

impl Drop for Served {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn posting_as_director(hub: Arc<FakeGitHub>, lent: Lent) -> answering::Reach {
    use crate::factory::github::{Commenting, Hiding, NoPoster, Poster};

    Arc::new(move |_: &crate::factory::Watched, hide| {
        lent.lock().unwrap().as_ref()?;
        let (named, posting) = (hub.clone(), hub.clone());
        let tracker: Arc<dyn Commenting> = Arc::new(
            Hiding::new(hub.clone(), hide)
                .with_arbiter_poster(Arc::new(move || match named.director_poster() {
                    Ok(director) => Ok(Poster {
                        login: director.login().to_owned(),
                        token: TOKEN.to_owned(),
                    }),
                    Err(later @ NoPoster::Later(_)) => Err(later),
                    Err(_) => Err(NoPoster::Missing(
                        "no token is stored for the Director login".into(),
                    )),
                }))
                .with_ruling_poster(Arc::new(move |_| posting.director_poster().unwrap())),
        );
        Some(tracker)
    })
}

fn project_id() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x77))
}

fn run_id() -> RunId {
    RunId::new(REPO, 8, 1).unwrap()
}

async fn fleet(n: usize, repo: &str, factory: Option<ProjectFactory>) -> Vec<Served> {
    fleet_of(n, &[(project_id(), repo, factory)]).await
}

fn other_project() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x78))
}

async fn fleet_of(n: usize, projects: &[(ProjectId, &str, Option<ProjectFactory>)]) -> Vec<Served> {
    fleet_asking(n, projects, None).await
}

async fn fleet_asking(
    n: usize,
    projects: &[(ProjectId, &str, Option<ProjectFactory>)],
    vims: Option<Arc<dyn crate::factory::vims::Vims>>,
) -> Vec<Served> {
    let ids: Vec<MachineId> = (0..n).map(|_| MachineId::random()).collect();
    let mut settings = SharedSettings {
        seq: 1,
        machines: ids
            .iter()
            .enumerate()
            .map(|(i, id)| Machine {
                id: *id,
                name: format!("machine-{i}"),
                address: format!("100.64.0.{}", i + 1),
                key: Hex::default(),
            })
            .collect(),
        priority: ids.clone(),
        ..SharedSettings::default()
    };
    for (i, (id, repo, factory)) in projects.iter().enumerate() {
        settings.projects.push(Project {
            id: *id,
            name: format!("softfac{i}"),
            repo: (*repo).into(),
            login: None,
        });
        if let Some(factory) = factory {
            settings.project_factory.insert(*id, factory.clone());
        }
    }
    let net = Arc::new(Net::default());
    let mut fleet = Vec::new();
    for me in &ids {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        store.apply_settings(settings.clone()).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(*me, store.clone(), Arc::new(NetDial(net.clone())));
        let mut made = Coordinator::new(*me, store.clone(), peers.clone());
        if let Some(vims) = &vims {
            made = made.with_vims(vims.clone());
        }
        let coordinator = Arc::new(made);
        peers.coordinate(coordinator.clone());
        let secrets = Arc::new(Switch::default());
        secrets.set("github:softfac-bot", TOKEN).unwrap();
        let leases = Arc::new(Leases::default());
        let hub = Arc::new(FakeGitHub::new(
            "softfac-bot",
            Arc::new(|text: &str| text.to_owned()),
        ));
        hub.add_repo(REPO, "main");
        let asked: Asked = Arc::default();
        let pooled: Pooled = Arc::default();
        let tracker: Lent = Arc::new(Mutex::new(Some(hub.clone().into())));
        let github: Github = {
            let (tracker, asked, pooled) = (tracker.clone(), asked.clone(), pooled.clone());
            Arc::new(move |repo: &str, logins: &[String]| {
                pooled.lock().unwrap().push(off_the_async_workers());
                asked
                    .lock()
                    .unwrap()
                    .push((repo.to_owned(), logins.to_vec()));
                tracker.lock().unwrap().clone()
            })
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        peers.serve_calls(addr, crate::api::carries);
        let heard: Heard = Arc::default();
        let arrives: Arrives = Arc::default();
        let app = view_router(View {
            store: store.clone(),
            peers: peers.clone(),
            coordinator: coordinator.clone(),
            secrets: secrets.clone(),
            leases: leases.clone(),
            relay: None,
            github: Some(github),
            bot: Some(Arc::new(|owner: &str| {
                assert!(
                    off_the_async_workers(),
                    "the bot's login is read off the workers"
                );
                (Some(owner) == REPO.split('/').next()).then(|| APP_BOT.to_owned())
            })),
            answering: Some(Arc::new(answering::Answering::new(posting_as_director(
                hub.clone(),
                tracker.clone(),
            )))),
        })
        .layer(axum::middleware::from_fn({
            let (heard, arrives) = (heard.clone(), arrives.clone());
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let (heard, arrives) = (heard.clone(), arrives.clone());
                async move {
                    let content_type = request
                        .headers()
                        .get(axum::http::header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    let carried = request.headers().contains_key(CARRIED);
                    heard.lock().unwrap().push((
                        request.uri().path().to_owned(),
                        carried,
                        content_type,
                    ));
                    let happens = arrives.lock().unwrap().take_if(|_| carried);
                    if let Some(happens) = happens {
                        happens();
                    }
                    next.run(request).await
                }
            }
        }));
        let mut tasks = vec![tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        })];
        let running = peers.clone();
        tasks.push(tokio::spawn(async move { running.run().await }));
        let keep = coordinator.clone();
        tasks.push(tokio::spawn(async move {
            let _coordinator = keep;
            std::future::pending::<()>().await;
        }));
        net.0.lock().unwrap().insert(*me, peers.clone());
        fleet.push(Served {
            me: *me,
            store,
            peers,
            coordinator,
            secrets,
            leases,
            hub,
            asked,
            pooled,
            tracker,
            heard,
            arrives,
            addr,
            tasks,
            _dir: dir,
        });
    }
    for machine in &fleet {
        until(|| ids.iter().all(|id| machine.peers.online().contains(id))).await;
    }
    fleet
}

async fn until(mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "not in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl Served {
    async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let headers: String = extra
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{headers}\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
            .await
            .expect("the routes answer in time")
            .unwrap();
        let response = String::from_utf8(response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let body = if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            body.split_once("\r\n")
                .map(|(_, rest)| rest.rsplit_once("\r\n0\r\n").map_or(rest, |(b, _)| b))
                .unwrap_or(body)
                .trim_end_matches("\r\n")
                .to_owned()
        } else {
            body.to_owned()
        };
        (status, body)
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let (status, body) = self.send("GET", path, None, &[]).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, body) = self.send("POST", path, body, &[]).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn settings(&self) -> SharedSettings {
        self.store.lock().unwrap().settings().unwrap()
    }

    fn write_status(&self, status: FactoryStatus) {
        let mut store = self.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: self.me,
            version,
            body: FactoryBody::Status(status),
        };
        store.apply_factory(&record, self.me).unwrap();
    }

    fn statuses(&self) -> Vec<(MachineId, FactoryStatus)> {
        self.store.lock().unwrap().statuses(project_id()).unwrap()
    }

    fn statuses_of(&self, project: ProjectId) -> Vec<(MachineId, FactoryStatus)> {
        self.store.lock().unwrap().statuses(project).unwrap()
    }

    fn ledger(&self, generation: u64) -> Ledger {
        Ledger::new(
            self.store.clone(),
            self.me,
            generation,
            Arc::new(|text: &str| text.to_owned()),
        )
    }

    fn hold(&self, state: LeaseState, guard: Arc<dyn Guard>) {
        self.hold_of(project_id(), REPO, state, guard);
    }

    fn hold_of(&self, project: ProjectId, repo: &str, state: LeaseState, guard: Arc<dyn Guard>) {
        let lease: Arc<dyn Leasing> = Arc::new(Fixed {
            state: state.clone(),
            guard,
        });
        self.leases.put(
            project,
            Leased {
                repo: repo.into(),
                lease,
                state: Arc::new(Mutex::new(Some(state))),
                issues: crate::factory::pass::IssuesRead::default(),
            },
        );
    }
}

fn on() -> Option<ProjectFactory> {
    Some(ProjectFactory {
        on: true,
        logins: vec!["softfac-bot".into()],
        paused: false,
        ..Default::default()
    })
}

fn holding(generation: u64, pass: u64) -> FactoryStatus {
    FactoryStatus {
        project: project_id(),
        pass,
        holds: true,
        generation,
        not_holding: None,
        idle: None,
        owner_ignored: false,
        ready: Vec::new(),
        feedback_waiting: Vec::new(),
        runs: Vec::new(),
        held_up: Vec::new(),
        gate_infra: Vec::new(),
        finished: Vec::new(),
        foreign: Vec::new(),
        to_remove: Vec::new(),
        credential: None,
        pool: None,
        typical_minutes: None,
        typical_build_minutes: None,
        typical_ready_minutes: None,
        unreadable: vec![],
        gate_infra_detail: vec![],
        director_token_missing: vec![],
        app_to_install: None,
        council: None,
        config_unread: false,
        runs_unlisted: false,
        config_missing: false,
        queue: None,
    }
}

fn not_holding(holder: MachineId, generation: u64) -> FactoryStatus {
    FactoryStatus {
        holds: false,
        not_holding: Some(NotHolding::HeldBy {
            machine: holder,
            generation,
        }),
        ..holding(generation, 1)
    }
}

fn building_run(machine: &Served, generation: u64) {
    let ledger = machine.ledger(generation);
    let cause = Cause::new(CauseStep::Pass, "claimed");
    for event in [
        Event::Claimed {
            machine: "machine-0".into(),
            github_user: "softfac-bot".into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
    ] {
        ledger.write(&run_id(), &event, &cause).unwrap();
    }
}

fn stop_path() -> String {
    format!("/api/factory/runs/{}/stop", run_id())
}

fn stops_held(machine: &Served) -> usize {
    machine
        .store
        .lock()
        .unwrap()
        .run_events(&run_id())
        .unwrap()
        .iter()
        .filter(|event| event.event == "stop_requested")
        .count()
}

fn stops_written_by(machine: &Served, writer: MachineId) -> usize {
    machine
        .store
        .lock()
        .unwrap()
        .run_events_by(&run_id(), writer, None)
        .unwrap()
        .iter()
        .filter(|(_, event)| event.event == "stop_requested")
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_view_on_a_machine_that_is_not_the_coordinator_gives_the_holders_status() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    other.write_status(holding(3, 9));
    coordinator.write_status(not_holding(other.me, 3));
    until(|| coordinator.statuses().len() == 2 && other.statuses().len() == 2).await;

    for asked in [coordinator, other] {
        let (status, view) = asked.get("/api/factory").await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(
            view["settings"],
            serde_json::to_value(FactorySettings::default()).unwrap(),
            "the fleet's settings, default while unset"
        );
        let projects = view["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1, "{view}");
        let project = &projects[0];
        assert_eq!(project["id"], json!(project_id()));
        assert_eq!(
            project["factory"],
            serde_json::to_value(on().unwrap().with_legacy_login()).unwrap()
        );
        assert_eq!(project["factory"]["login"], "softfac-bot", "{view}");
        assert_eq!(project["writer"], json!(other.me), "{view}");
        assert_eq!(
            project["status"],
            serde_json::to_value(holding(3, 9)).unwrap(),
            "{view}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_view_and_a_project_edit_have_exactly_their_documented_keys() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
    let (_, view) = alone.get("/api/factory").await;
    let mut keys: Vec<&String> = view.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["projects", "settings"], "{view}");
    let mut keys: Vec<&String> = view["projects"][0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["factory", "id", "name", "status", "writer"],
        "{view}"
    );
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let mut keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["default_login", "factory", "unreadable"], "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_view_believes_the_coordinator_when_no_online_writer_holds() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    let gone = MachineId::random();
    {
        let mut store = alone.store.lock().unwrap();
        let record = FactoryRecord {
            owner: gone,
            version: 1,
            body: FactoryBody::Status(holding(5, 40)),
        };
        store.apply_factory(&record, gone).unwrap();
    }
    let (_, view) = alone.get("/api/factory").await;
    assert_eq!(view["projects"][0]["status"], Value::Null, "{view}");
    assert_eq!(view["projects"][0]["writer"], Value::Null, "{view}");
    let said = FactoryStatus {
        holds: false,
        not_holding: Some(NotHolding::NoToken {
            login: "softfac-bot".into(),
        }),
        ..holding(5, 2)
    };
    alone.write_status(said.clone());
    let (_, view) = alone.get("/api/factory").await;
    assert_eq!(view["projects"][0]["writer"], json!(alone.me), "{view}");
    assert_eq!(
        view["projects"][0]["status"],
        serde_json::to_value(said).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_runs_events_come_in_order_and_an_unknown_run_is_not_found() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    building_run(alone, 2);
    alone
        .ledger(1)
        .write(
            &run_id(),
            &Event::StepChanged {
                step: "earlier".into(),
            },
            &Cause::new(CauseStep::Pass, "test"),
        )
        .unwrap();
    let (status, run) = alone.get(&format!("/api/factory/runs/{}", run_id())).await;
    assert_eq!(status, 200, "{run}");
    assert_eq!(run["run"], json!(run_id().to_string()));
    let names: Vec<&str> = run["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["step_changed", "claimed", "state_changed", "state_changed"],
        "generation 1 before generation 2"
    );
    let unknown = RunId::new(REPO, 9, 1).unwrap();
    let (status, _) = alone.get(&format!("/api/factory/runs/{unknown}")).await;
    assert_eq!(status, 404);
    let (status, said) = alone.get("/api/factory/runs/not-a-run").await;
    assert_eq!(status, 404, "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_sent_to_a_machine_that_is_not_the_holder_reaches_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    holder.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
    holder.write_status(holding(3, 4));
    building_run(holder, 3);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other.post(&stop_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["stopped"], json!(true), "{answer}");
    assert_eq!(answer["already"], json!(false), "{answer}");
    assert_eq!(
        answer["message"],
        json!(requested_message(&run_id().to_string()))
    );
    let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.event, "stop_requested");
    assert_eq!(stop.generation, 3, "written at the holder's generation");
    assert_eq!(
        stops_written_by(other, other.me),
        0,
        "the machine asked writes nothing itself"
    );

    let (status, answer) = other.post(&stop_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["already"], json!(true), "{answer}");
    assert_eq!(
        answer["message"],
        json!(already_requested_message(&run_id().to_string()))
    );
    assert_eq!(stops_held(holder), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_on_the_holder_itself_is_written_there() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    holder.hold(LeaseState::Held { generation: 2 }, Arc::new(AlwaysHeld(2)));
    building_run(holder, 2);
    let (status, answer) = holder.post(&stop_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(stops_held(holder), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_where_no_lease_is_held_is_refused_with_the_reason_and_writes_nothing() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    building_run(first, 1);
    let (status, answer) = second.post(&stop_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("lease"),
        "{answer}"
    );
    second.write_status(holding(1, 1));
    second.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    until(|| first.statuses().len() == 1).await;
    let (status, body) = first
        .send("POST", &stop_path(), None, &[(CARRIED, "1")])
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");
    assert_eq!(stops_held(second), 0, "the carried stop went no further");
    first.hold(
        LeaseState::HeldBy {
            machine: second.me,
            generation: 1,
        },
        Arc::new(AlwaysHeld(1)),
    );
    let (status, _) = first
        .send("POST", &stop_path(), None, &[(CARRIED, "1")])
        .await;
    assert_eq!(status, 409);
    first.hold(
        LeaseState::Held { generation: 1 },
        Arc::new(crate::factory::worker::Lost),
    );
    let (status, _) = first
        .send("POST", &stop_path(), None, &[(CARRIED, "1")])
        .await;
    assert_eq!(status, 409);
    assert_eq!(stops_held(first), 0);
    assert_eq!(stops_held(second), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_is_never_carried_to_a_machine_whose_status_does_not_hold() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (coordinator, asked) = (&fleet[0], &fleet[1]);
    building_run(coordinator, 1);
    coordinator.write_status(not_holding(MachineId::random(), 4));
    until(|| asked.statuses().len() == 1).await;
    let (status, answer) = asked.post(&stop_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("no machine is known to hold the lease"),
        "{answer}"
    );
    assert_eq!(stops_held(coordinator), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_of_a_run_that_is_not_building_or_has_no_ledger_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    holder.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    let (status, answer) = holder.post(&stop_path(), None).await;
    assert_eq!(status, 404, "no ledger: {answer}");
    holder
        .ledger(1)
        .write(
            &run_id(),
            &Event::Claimed {
                machine: "machine-0".into(),
                github_user: "softfac-bot".into(),
            },
            &Cause::new(CauseStep::Pass, "claimed"),
        )
        .unwrap();
    let (status, answer) = holder.post(&stop_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("is not building"),
        "{answer}"
    );
    let (status, _) = holder.post("/api/factory/runs/nonsense/stop", None).await;
    assert_eq!(status, 404);
    assert_eq!(stops_held(holder), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_reaches_the_holder_of_its_runs_repo_and_not_the_coordinator_or_another_projects_holder()
 {
    let projects = [
        (other_project(), "https://github.com/rawphp/other", on()),
        (project_id(), "https://github.com/rawphp/softfac", on()),
    ];
    let fleet = fleet_of(3, &projects).await;
    let (coordinator, asked, holder) = (&fleet[0], &fleet[1], &fleet[2]);
    coordinator.hold_of(
        other_project(),
        "rawphp/other",
        LeaseState::Held { generation: 7 },
        Arc::new(AlwaysHeld(7)),
    );
    coordinator.write_status(FactoryStatus {
        project: other_project(),
        ..holding(7, 1)
    });
    holder.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
    holder.write_status(holding(3, 1));
    building_run(holder, 3);
    until(|| asked.statuses().len() == 1 && asked.statuses_of(other_project()).len() == 1).await;
    let (status, answer) = asked.post(&stop_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.event, "stop_requested");
    assert_eq!(stop.generation, 3, "written by the run's holder");
    assert_eq!(stops_held(holder), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_finds_the_lease_of_a_repo_whose_url_has_capitals() {
    let fleet = fleet(2, "https://github.com/RawPHP/Softfac", on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    holder.hold_of(
        project_id(),
        "RawPHP/Softfac",
        LeaseState::Held { generation: 2 },
        Arc::new(AlwaysHeld(2)),
    );
    holder.write_status(holding(2, 1));
    building_run(holder, 2);
    until(|| other.statuses().len() == 1).await;
    let (status, answer) = other.post(&stop_path(), None).await;
    assert_eq!(status, 200, "carried to the holder: {answer}");
    let (status, answer) = holder.post(&stop_path(), None).await;
    assert_eq!(status, 200, "on the holder: {answer}");
    assert_eq!(answer["already"], json!(true), "{answer}");
    assert_eq!(stops_held(holder), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_on_a_machine_whose_own_status_holds_but_whose_lease_lapsed_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    alone.write_status(holding(1, 1));
    building_run(alone, 1);
    let (status, answer) = alone.post(&stop_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("no longer"),
        "{answer}"
    );
    assert_eq!(stops_held(alone), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_a_project_on_again_with_no_login_takes_the_coordinators_default_now() {
    let held = ProjectFactory {
        on: false,
        logins: vec!["old-bot".into()],
        paused: false,
        ..Default::default()
    };
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(held)).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectFactory {
        on: true,
        logins: vec!["coord-bot".into()],
        paused: false,
        ..Default::default()
    };
    until(|| factory_of(other).as_ref() == Some(&wanted)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_already_on_keeps_taking_edits_and_only_turning_on_checks_its_url() {
    let ssh = fleet(1, "git@github.com:rawphp/softfac.git", on()).await;
    let alone = &ssh[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "softfac-bot" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        factory_of(alone),
        Some(ProjectFactory {
            paused: true,
            ..on().unwrap()
        })
    );
    let bare = fleet(1, "https://github.com/", None).await;
    let (status, answer) = bare[0]
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_carried_to_a_machine_that_does_not_act_is_refused_and_sent_nowhere() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
    let (status, said) = other
        .send(
            "POST",
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
            &[(CARRIED, "1")],
        )
        .await;
    assert_eq!(status, 503, "{said}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    for machine in [coordinator, other] {
        assert_eq!(factory_of(machine), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_is_refused_before_it_is_made_when_the_secret_store_cannot_be_read() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    building_run(alone, 1);
    alone.secrets.readable(false);
    let (status, said) = alone
        .post("/api/factory/settings", Some(fleet_body(|_| {})))
        .await;
    assert_eq!(status, 503, "{said}");
    let (status, said) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "softfac-bot" })),
        )
        .await;
    assert_eq!(status, 503, "{said}");
    let (status, said) = alone.post(&stop_path(), None).await;
    assert_eq!(status, 503, "{said}");
    assert_eq!(alone.settings().factory, None);
    assert_eq!(factory_of(alone), on());
    assert_eq!(stops_held(alone), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_that_needs_the_default_is_503_while_the_coordinators_store_cannot_be_read() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    coordinator.secrets.readable(false);
    for asked in [other, coordinator] {
        let (status, answer) = asked
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 503, "{answer}");
    }
    coordinator.secrets.readable_for(0);
    let (status, answer) = coordinator
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 503, "{answer}");
    assert_eq!(factory_of(coordinator), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_made_before_the_store_stopped_reading_is_200_with_its_strings_unreadable() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let body = fleet_body(|body| {
        body.insert("model".into(), json!(TOKEN));
    });
    alone.secrets.readable_for(1);
    let (status, said) = alone
        .send("POST", "/api/factory/settings", Some(body), &[])
        .await;
    assert_eq!(status, 200, "{said}");
    assert!(!said.contains(TOKEN), "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(
        answer["settings"]["model"],
        json!(crate::secrets::HIDDEN_UNREADABLE)
    );
    assert_eq!(
        alone.settings().factory.map(|f| f.model),
        Some(TOKEN.to_owned()),
        "the edit was made"
    );
    alone.secrets.readable_for(1);
    let (status, said) = alone
        .send(
            "POST",
            &project_path(),
            Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
            &[],
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(
        answer["factory"]["logins"],
        json!([crate::secrets::HIDDEN_UNREADABLE])
    );
    assert_eq!(
        answer["factory"]["login"],
        json!(crate::secrets::HIDDEN_UNREADABLE)
    );
    assert_eq!(
        factory_of(alone).map(|f| f.first_login().to_owned()),
        Some("softfac-bot".into())
    );

    alone.secrets.readable_for(1);
    let (status, said) = alone
        .send(
            "POST",
            "/api/factory/hosts/vims",
            Some(json!({ "login": "softfac-bot", "vcpu_limit": 2 })),
            &[],
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(
        answer["settings"]["login"],
        json!(crate::secrets::HIDDEN_UNREADABLE),
        "{answer}"
    );
    alone.secrets.readable_for(1);
    let (status, said) = alone
        .send(
            "POST",
            &host_path(),
            Some(host_body(false, true, "portal", "")),
            &[],
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(
        answer["host"]["template"],
        json!(crate::secrets::HIDDEN_UNREADABLE),
        "{answer}"
    );
    assert_eq!(
        host_of(alone).map(|host| host.paused),
        Some(true),
        "the edit was made"
    );

    alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    building_run(alone, 1);
    alone.secrets.readable_for(1);
    let (status, said) = alone.send("POST", &stop_path(), None, &[]).await;
    assert_eq!(status, 200, "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["stopped"], json!(true), "{answer}");
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(answer["message"], json!(crate::secrets::HIDDEN_UNREADABLE));
    assert_eq!(stops_held(alone), 1, "the stop was recorded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_made_while_the_store_reads_answers_unreadable_false() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            "/api/factory/settings",
            Some(fleet_body(|body| {
                body.insert("model".into(), json!("opus"));
            })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    assert_eq!(answer["settings"]["model"], json!("opus"));
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    let (status, answer) = alone
        .post(
            "/api/factory/hosts/vims",
            Some(json!({ "login": "softfac-bot", "vcpu_limit": 2 })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    let (status, answer) = alone
        .post(&host_path(), Some(host_body(false, true, "portal", "")))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    building_run(alone, 1);
    let (status, answer) = alone.post(&stop_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_is_refused_whole_when_the_secret_store_cannot_be_read() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    alone.write_status(holding(1, 1));
    building_run(alone, 1);
    alone.secrets.readable(false);
    for path in [
        "/api/factory".to_owned(),
        format!("/api/factory/runs/{}", run_id()),
    ] {
        let (status, body) = alone.send("GET", &path, None, &[]).await;
        assert_eq!(status, 503, "{path}: {body}");
        assert!(!body.contains(&project_id().to_string()), "{body}");
    }
}

fn project_path() -> String {
    format!("/api/projects/{}/factory", project_id())
}

fn factory_of(machine: &Served) -> Option<ProjectFactory> {
    machine
        .settings()
        .project_factory
        .get(&project_id())
        .cloned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_on_a_project_whose_repo_is_not_on_github_over_https_is_422_with_the_reason() {
    for repo in [
        "git@github.com:rawphp/softfac.git",
        "ssh://git@github.com/rawphp/softfac.git",
        "https://gitlab.com/rawphp/softfac",
        "http://github.com/rawphp/softfac",
    ] {
        let fleet = fleet(2, repo, None).await;
        let (alone, other) = (&fleet[0], &fleet[1]);
        alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
        for (asked, body) in [
            (
                alone,
                json!({ "on": true, "paused": false, "login": "softfac-bot" }),
            ),
            (alone, json!({ "on": true, "paused": false })),
            (other, json!({ "on": true, "paused": false })),
        ] {
            let (status, answer) = asked.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 422, "{repo} {body}: {answer}");
            let said = answer["error"].as_str().unwrap();
            assert!(said.contains("https://github.com/"), "{said}");
        }
        assert_eq!(factory_of(alone), None, "{repo}: nothing was sent");
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": true })),
            )
            .await;
        assert_eq!(status, 200, "{repo}: {answer}");
        assert_eq!(
            factory_of(alone),
            Some(ProjectFactory {
                on: false,
                logins: vec![],
                paused: true,
                ..Default::default()
            })
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_on_with_no_login_takes_the_acting_coordinators_default() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectFactory {
        on: true,
        logins: vec!["coord-bot".into()],
        paused: false,
        ..Default::default()
    };
    assert_eq!(
        answer["factory"],
        serde_json::to_value(wanted.with_legacy_login()).unwrap()
    );
    assert_eq!(answer["factory"]["login"], "coord-bot", "{answer}");
    until(|| factory_of(other).as_ref() == Some(&wanted)).await;
    assert_eq!(factory_of(coordinator), Some(wanted));

    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "named-bot" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectFactory {
        on: true,
        logins: vec!["named-bot".into()],
        paused: true,
        ..Default::default()
    };
    until(|| factory_of(coordinator).as_ref() == Some(&wanted)).await;
    for login in [json!(null), json!(""), json!("  ")] {
        for asked in [other, coordinator] {
            let (status, answer) = asked
                .post(
                    &project_path(),
                    Some(json!({ "on": true, "paused": false, "login": login })),
                )
                .await;
            assert_eq!(status, 422, "{login}: {answer}");
            assert!(
                answer["error"].as_str().unwrap().contains("login"),
                "{answer}"
            );
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(factory_of(coordinator), Some(wanted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blank_login_names_none_and_takes_the_default_when_turning_on() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "login": "  " })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectFactory {
        on: true,
        logins: vec!["coord-bot".into()],
        paused: false,
        ..Default::default()
    };
    until(|| factory_of(other).as_ref() == Some(&wanted)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_edit_stores_its_logins_in_order_without_duplicates() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({
                "on": true, "paused": false,
                "logins": ["tomkaczocha", " rawphp ", "", "TomKaczocha", "rawphp", "other-bot"],
            })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectFactory {
        on: true,
        logins: vec!["tomkaczocha".into(), "rawphp".into(), "other-bot".into()],
        ..Default::default()
    };
    assert_eq!(factory_of(alone), Some(wanted));
    assert_eq!(answer["factory"]["login"], "tomkaczocha");
    assert_eq!(
        answer["factory"]["logins"],
        json!(["tomkaczocha", "rawphp", "other-bot"])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_login_only_edit_naming_the_stored_first_login_keeps_the_stored_list() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "logins": ["tomkaczocha", "rawphp"] })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "TomKaczocha" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let kept = ProjectFactory {
        on: true,
        logins: vec!["tomkaczocha".into(), "rawphp".into()],
        paused: true,
        ..Default::default()
    };
    assert_eq!(factory_of(alone), Some(kept));
    assert_eq!(
        answer["factory"]["logins"],
        json!(["tomkaczocha", "rawphp"])
    );
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "rawphp" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        factory_of(alone).map(|factory| factory.logins),
        Some(vec!["rawphp".to_owned()])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_edit_with_a_bad_login_in_its_list_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "logins": ["rawphp", "bad/login"] })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains(crate::secrets::LOGIN_RULE),
        "{answer}"
    );
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_edit_naming_both_login_and_logins_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({
                "on": true, "paused": false, "login": "rawphp", "logins": ["rawphp"],
            })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("logins"),
        "{answer}"
    );
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_empty_list_of_logins_names_none() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "logins": [] })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        factory_of(alone).map(|f| f.logins),
        Some(vec!["coord-bot".to_owned()])
    );
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false, "logins": [" "] })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": false, "logins": [] })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        factory_of(alone).map(|f| (f.on, f.logins)),
        Some((false, vec![]))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_on_with_no_login_where_the_coordinator_has_no_default_is_refused() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("login"),
        "{answer}"
    );
    assert_eq!(factory_of(coordinator), None);
    assert_eq!(factory_of(other), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_on_with_no_login_where_the_coordinators_default_is_no_login_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.set(GITHUB_DEFAULT, "not a/login").unwrap();
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("the coordinator names no default login"),
        "{answer}"
    );
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_with_no_login_answers_the_default_login_it_chose_and_one_that_named_a_login_answers_none()
 {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["default_login"], json!("coord-bot"), "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "login": "named-bot" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer.get("default_login").is_none(), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_default_login_is_hidden_like_any_string_when_the_store_reads() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
    alone.secrets.set("github:someone", "coord-bot").unwrap();
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(false), "{answer}");
    assert!(!answer.to_string().contains("coord-bot"), "{answer}");
    assert_eq!(answer["default_login"], json!("***"), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_default_login_is_answered_in_the_clear_when_the_store_stops_reading_after_the_check() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
    alone.secrets.readable_for(2);
    let (status, said) = alone
        .send(
            "POST",
            &project_path(),
            Some(json!({ "on": true, "paused": false })),
            &[],
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    assert_eq!(
        answer["factory"]["logins"],
        json!([crate::secrets::HIDDEN_UNREADABLE]),
        "{answer}"
    );
    assert_eq!(
        answer["factory"]["login"],
        json!(crate::secrets::HIDDEN_UNREADABLE),
        "{answer}"
    );
    assert_eq!(answer["default_login"], json!("coord-bot"), "{answer}");
    let mut keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["default_login", "factory", "unreadable"], "{answer}");
    assert_eq!(
        factory_of(alone).map(|f| f.logins),
        Some(vec!["coord-bot".to_owned()])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_factory_edit_names_the_field_it_refuses() {
    let github = format!("https://github.com/{REPO}");
    let fleet_on = fleet(2, &github, on()).await;
    let fleet_off = fleet(2, &github, None).await;
    let fleet_ssh = fleet(2, "git@github.com:rawphp/softfac.git", None).await;
    let (alone, other) = (&fleet_off[0], &fleet_off[1]);
    for (asked, body, field) in [
        (
            alone,
            json!({ "on": true, "paused": false, "login": "a", "logins": ["a"] }),
            "logins",
        ),
        (
            alone,
            json!({ "on": true, "paused": false, "logins": ["bad/login"] }),
            "logins",
        ),
        (
            alone,
            json!({ "on": true, "paused": false, "login": "bad/login" }),
            "logins",
        ),
        (alone, json!({ "on": true, "paused": false }), "logins"),
        (other, json!({ "on": true, "paused": false }), "logins"),
        (
            &fleet_on[0],
            json!({ "on": true, "paused": false }),
            "logins",
        ),
        (
            &fleet_on[1],
            json!({ "on": true, "paused": true }),
            "logins",
        ),
        (
            &fleet_ssh[0],
            json!({ "on": true, "paused": false, "login": "softfac-bot" }),
            "on",
        ),
        (&fleet_ssh[0], json!({ "on": true, "paused": false }), "on"),
        (&fleet_ssh[1], json!({ "on": true, "paused": false }), "on"),
    ] {
        let (status, answer) = asked.post(&project_path(), Some(body.clone())).await;
        assert_eq!(status, 422, "{body}: {answer}");
        assert_eq!(answer["field"], json!(field), "{body}: {answer}");
        assert!(answer["error"].is_string(), "{answer}");
    }
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": "yes", "paused": false })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(answer.get("field").is_none(), "{answer}");
    let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
    let (status, answer) = alone
        .post(
            &format!("/api/projects/{unknown}/factory"),
            Some(json!({ "on": false, "paused": false })),
        )
        .await;
    assert_eq!(status, 404, "{answer}");
    assert!(answer.get("field").is_none(), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_edit_that_is_not_what_the_route_takes_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    for (body, status) in [
        (
            json!({ "on": true, "paused": false, "login": "bad/login" }),
            422,
        ),
        (
            json!({ "on": true, "paused": false, "login": "x".repeat(40) }),
            422,
        ),
        (json!({ "on": true, "paused": false, "login": 7 }), 422),
        (json!({ "on": "yes", "paused": false }), 422),
        (json!({ "on": true }), 422),
        (json!({ "paused": true }), 422),
        (
            json!({ "on": false, "paused": false, "colour": "red" }),
            422,
        ),
        (json!(["on"]), 422),
    ] {
        let (said, answer) = alone.post(&project_path(), Some(body.clone())).await;
        assert_eq!(said, status, "{body}: {answer}");
    }
    let (status, _) = alone.send("POST", &project_path(), None, &[]).await;
    assert_eq!(status, 400, "no JSON");
    let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
    let (status, _) = alone
        .post(
            &format!("/api/projects/{unknown}/factory"),
            Some(json!({ "on": false, "paused": false })),
        )
        .await;
    assert_eq!(status, 404);
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_may_name_a_priority_and_one_that_leaves_it_out_keeps_the_stored_one() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": false, "priority": "high" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["priority"], "high");
    until(|| factory_of(alone).is_some_and(|f| f.priority == Priority::High)).await;

    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["priority"], "high");
    until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
    assert_eq!(factory_of(alone).unwrap().priority, Priority::High);

    let (_, view) = alone.get("/api/factory").await;
    for project in view["projects"].as_array().unwrap() {
        assert!(project["factory"]["priority"].is_string(), "{project}");
    }
    assert_eq!(view["projects"][0]["factory"]["priority"], "high");

    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true, "priority": "low" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| factory_of(alone).is_some_and(|f| f.priority == Priority::Low)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_priority_is_refused_and_changes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true, "priority": "high" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let stored = ProjectFactory {
        paused: true,
        priority: Priority::High,
        ..Default::default()
    };
    until(|| factory_of(alone).as_ref() == Some(&stored)).await;
    for priority in [json!("urgent"), json!("High")] {
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": false, "priority": priority })),
            )
            .await;
        assert_eq!(status, 422, "{priority}: {answer}");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(factory_of(alone), Some(stored.clone()));
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true, "priority": null })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["priority"], "high");
}

mod declared_answers {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_recorded_stop_answers_with_exactly_its_declared_keys() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        holder.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        building_run(holder, 1);

        let (status, answer) = holder.post(&stop_path(), None).await;

        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer,
            json!({
                "already": false,
                "message": requested_message(&run_id().to_string()),
                "stopped": true,
                "unreadable": false,
            })
        );
    }
}

mod the_arbiter_login {
    use super::*;

    const ARB: &str = "foundry-arbiter";

    fn held_arbiter(machine: &Served, arbiter: &str) -> ProjectFactory {
        let stored = ProjectFactory {
            arbiter: arbiter.into(),
            ..ProjectFactory::default()
        };
        let mut store = machine.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .project_factory
            .insert(project_id(), stored.clone());
        assert!(store.apply_settings(settings).unwrap());
        stored
    }

    async fn saved(machine: &Served, body: Value) -> Value {
        let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
        assert_eq!(status, 200, "{body}: {answer}");
        answer
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_naming_an_arbiter_saves_and_keeps_the_held_arbiter_unchanged() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        held_arbiter(alone, ARB);
        for arbiter in ["someone-else", "", ARB] {
            let answer = saved(
                alone,
                json!({ "on": false, "paused": arbiter.is_empty(), "arbiter": arbiter }),
            )
            .await;
            assert_eq!(answer["factory"]["arbiter"], ARB, "{arbiter}: {answer}");
        }
        let answer = saved(alone, json!({ "on": false, "paused": false })).await;
        assert_eq!(answer["factory"]["arbiter"], ARB, "{answer}");
        until(|| factory_of(alone).is_some_and(|f| !f.paused && f.arbiter == ARB)).await;
        let (_, view) = alone.get("/api/factory").await;
        assert_eq!(view["projects"][0]["factory"]["arbiter"], ARB);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_naming_an_arbiter_with_none_held_stores_none() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let answer = saved(
            alone,
            json!({ "on": false, "paused": true, "arbiter": ARB }),
        )
        .await;
        assert!(answer["factory"].get("arbiter").is_none(), "{answer}");
        until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
        assert_eq!(factory_of(alone).unwrap().arbiter, "");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_arbiter_that_is_no_login_or_equals_a_login_is_not_checked() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for body in [
            json!({ "on": false, "paused": false, "arbiter": "foundry-app[bot]" }),
            json!({ "on": false, "paused": false, "arbiter": "bad/name" }),
            json!({ "on": true, "paused": false, "logins": ["Builder-Bot"], "arbiter": "builder-bot" }),
            json!({ "on": true, "paused": false, "login": "solo-bot", "arbiter": "Solo-Bot" }),
        ] {
            let answer = saved(alone, body.clone()).await;
            assert!(
                answer["factory"].get("arbiter").is_none(),
                "{body}: {answer}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn logins_equal_to_the_held_arbiter_are_saved_and_the_arbiter_is_kept() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        held_arbiter(alone, ARB);
        let answer = saved(
            alone,
            json!({ "on": true, "paused": false, "logins": ["Foundry-Arbiter"] }),
        )
        .await;
        assert_eq!(answer["factory"]["arbiter"], ARB, "{answer}");
        until(|| {
            factory_of(alone).is_some_and(|f| f.logins == ["Foundry-Arbiter"] && f.arbiter == ARB)
        })
        .await;
    }
}

mod allowed_machines {
    use super::*;

    const GONE: MachineId = MachineId(uuid::Uuid::from_u128(0xdead));

    fn limited(machines: &[MachineId]) -> ProjectFactory {
        ProjectFactory {
            machines: machines.iter().copied().collect(),
            ..Default::default()
        }
    }

    async fn saved(machine: &Served, body: Value) -> Value {
        let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
        assert_eq!(status, 200, "{body}: {answer}");
        answer
    }

    async fn holding(machine: &Served, factory: ProjectFactory) {
        until(|| factory_of(machine).as_ref() == Some(&factory)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_naming_machines_stores_them_one_leaving_them_out_keeps_them_and_an_empty_list_clears_them()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (saver, other) = (&fleet[0], &fleet[1]);
        let answer = saved(
            saver,
            json!({ "on": false, "paused": false, "machines": [other.me] }),
        )
        .await;
        assert_eq!(answer["factory"]["machines"], json!([other.me]));
        for machine in &fleet {
            holding(machine, limited(&[other.me])).await;
        }
        let (_, view) = saver.get("/api/factory").await;
        assert_eq!(
            view["projects"][0]["factory"]["machines"],
            json!([other.me])
        );

        for body in [
            json!({ "on": false, "paused": true }),
            json!({ "on": false, "paused": true, "machines": null }),
        ] {
            let answer = saved(saver, body).await;
            assert_eq!(answer["factory"]["machines"], json!([other.me]));
        }
        holding(
            saver,
            ProjectFactory {
                paused: true,
                ..limited(&[other.me])
            },
        )
        .await;

        let answer = saved(
            saver,
            json!({ "on": false, "paused": false, "machines": [] }),
        )
        .await;
        assert_eq!(answer["factory"].get("machines"), None);
        holding(saver, limited(&[])).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_machine_that_is_not_in_the_fleet_is_refused_unless_the_list_already_holds_it() {
        let url = format!("https://github.com/{REPO}");
        let held = fleet(1, &url, Some(limited(&[GONE]))).await;
        let alone = &held[0];
        let answer = saved(
            alone,
            json!({ "on": false, "paused": true, "machines": [GONE, alone.me] }),
        )
        .await;
        assert_eq!(
            answer["factory"]["machines"].as_array().map(Vec::len),
            Some(2),
            "{answer}"
        );

        let fresh = fleet(1, &url, None).await;
        let (status, answer) = fresh[0]
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": false, "machines": [GONE] })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], json!("machines"));
        assert!(
            answer["error"]
                .as_str()
                .is_some_and(|error| error.contains(&GONE.to_string())),
            "{answer}"
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(factory_of(&fresh[0]), None);
    }
}

mod a_projects_own_model {
    use super::*;

    fn on(model: &str, effort: &str) -> ProjectFactory {
        ProjectFactory {
            model: model.into(),
            effort: effort.into(),
            ..Default::default()
        }
    }

    async fn saved(machine: &Served, body: Value) -> Value {
        let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
        assert_eq!(status, 200, "{body}: {answer}");
        answer
    }

    async fn holding(machine: &Served, factory: ProjectFactory) {
        until(|| factory_of(machine).as_ref() == Some(&factory)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_naming_a_model_or_effort_stores_it_one_leaving_it_out_keeps_it_and_an_empty_one_clears_it()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let saver = &fleet[0];
        let answer = saved(
            saver,
            json!({ "on": false, "paused": false, "model": "sonnet", "effort": "low" }),
        )
        .await;
        assert_eq!(answer["factory"]["model"], json!("sonnet"));
        assert_eq!(answer["factory"]["effort"], json!("low"));
        for machine in &fleet {
            holding(machine, on("sonnet", "low")).await;
        }
        let (_, view) = saver.get("/api/factory").await;
        assert_eq!(view["projects"][0]["factory"]["model"], json!("sonnet"));
        assert_eq!(view["projects"][0]["factory"]["effort"], json!("low"));

        for body in [
            json!({ "on": false, "paused": false }),
            json!({ "on": false, "paused": false, "model": null, "effort": null }),
        ] {
            let answer = saved(saver, body).await;
            assert_eq!(answer["factory"]["model"], json!("sonnet"));
            assert_eq!(answer["factory"]["effort"], json!("low"));
        }

        let answer = saved(
            saver,
            json!({ "on": false, "paused": false, "effort": "max" }),
        )
        .await;
        assert_eq!(answer["factory"]["model"], json!("sonnet"));
        assert_eq!(answer["factory"]["effort"], json!("max"));
        holding(saver, on("sonnet", "max")).await;

        let answer = saved(saver, json!({ "on": false, "paused": false, "model": "" })).await;
        assert_eq!(answer["factory"].get("model"), None, "{answer}");
        assert_eq!(answer["factory"]["effort"], json!("max"));
        holding(saver, on("", "max")).await;

        let answer = saved(saver, json!({ "on": false, "paused": false, "effort": "" })).await;
        assert_eq!(answer["factory"].get("effort"), None, "{answer}");
        holding(saver, on("", "")).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_model_that_is_not_one_word_or_an_effort_the_factory_does_not_offer_is_refused_on_its_field()
     {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for (body, field) in [
            (json!({ "model": "two words" }), "model"),
            (json!({ "model": "-x" }), "model"),
            (json!({ "effort": "ultra" }), "effort"),
            (json!({ "model": "opus", "effort": "High" }), "effort"),
        ] {
            let mut sent = json!({ "on": false, "paused": false });
            sent.as_object_mut()
                .unwrap()
                .extend(body.as_object().unwrap().clone());
            let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
            assert_eq!(status, 422, "{sent}: {answer}");
            assert_eq!(answer["field"], json!(field), "{sent}: {answer}");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(factory_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stored_effort_this_build_does_not_offer_is_kept_when_sent_back_beside_another_change()
     {
        let stored = on("", "hihg");
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
        let alone = &fleet[0];
        let sent = |effort: &str| json!({ "on": false, "paused": false, "priority": "high", "effort": effort });
        let answer = saved(alone, sent("hihg")).await;
        assert_eq!(answer["factory"]["effort"], json!("hihg"));
        assert_eq!(answer["factory"]["priority"], json!("high"));
        let (status, answer) = alone.post(&project_path(), Some(sent("ultra"))).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], json!("effort"));
        assert_eq!(factory_of(alone).unwrap().effort, "hihg");
    }
}

mod the_project_defaults;

mod the_council_gate;

mod the_director_responses;

mod the_merge_queue_setting;

mod the_project_builder;

mod the_tracker_setting;

mod the_director_login;

fn fleet_body(change: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Value {
    let mut body = serde_json::to_value(FactorySettings::default()).unwrap();
    change(body.as_object_mut().unwrap());
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fleets_settings_go_through_the_coordinator_whole_and_a_value_out_of_range_is_refused()
{
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let body = fleet_body(|body| {
        body.insert("paused".into(), json!(true));
        body.insert("max_runs".into(), json!(5));
    });
    let (status, answer) = other.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    let wanted = FactorySettings {
        paused: true,
        max_runs: 5,
        ..FactorySettings::default()
    };
    assert_eq!(answer["settings"], serde_json::to_value(&wanted).unwrap());
    until(|| coordinator.settings().factory.as_ref() == Some(&wanted)).await;
    let wanted = FactorySettings {
        poll_seconds: 15,
        ..wanted
    };
    let (status, _) = coordinator
        .post(
            "/api/factory/settings",
            Some(serde_json::to_value(&wanted).unwrap()),
        )
        .await;
    assert_eq!(status, 200);
    until(|| other.settings().factory.as_ref() == Some(&wanted)).await;

    let set = |name: &str, value: Value| {
        let name = name.to_owned();
        fleet_body(move |body| {
            body.insert(name, value);
        })
    };
    for body in [
        set("poll_seconds", json!(5)),
        set("poll_seconds", json!(61)),
        set("max_runs", json!(-1)),
        set("model", json!("-x")),
        set("effort", json!("two words")),
        set("colour", json!("red")),
        fleet_body(|body| {
            body.remove("model");
        }),
        json!({ "paused": true }),
    ] {
        let (status, answer) = other
            .post("/api/factory/settings", Some(body.clone()))
            .await;
        assert_eq!(status, 422, "{body}: {answer}");
    }
    let (_, answer) = other
        .post("/api/factory/settings", Some(set("poll_seconds", json!(5))))
        .await;
    let said = answer["error"].as_str().unwrap();
    assert!(said.contains("10") && said.contains("60"), "{said}");
    let (_, answer) = other
        .post(
            "/api/factory/settings",
            Some(fleet_body(|body| {
                body.remove("model");
            })),
        )
        .await;
    let said = answer["error"].as_str().unwrap();
    assert!(said.contains("model"), "{said}");
    assert_eq!(other.settings().factory, Some(wanted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fleets_pool_setting_is_taken_kept_when_left_out_and_refused_when_unknown() {
    use foundry_proto::factory::PoolMode;
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let pool = |settings: &SharedSettings| settings.factory.as_ref().map(|f| f.pool);

    let body = fleet_body(|body| {
        body.insert("pool".into(), json!("defer_bulk"));
    });
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["settings"]["pool"], "defer_bulk", "{answer}");
    until(|| pool(&alone.settings()) == Some(PoolMode::DeferBulk)).await;

    let body = fleet_body(|body| {
        body.insert("paused".into(), json!(true));
    });
    assert!(body.get("pool").is_none());
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["settings"]["pool"], "defer_bulk", "{answer}");
    until(|| alone.settings().factory.as_ref().is_some_and(|f| f.paused)).await;
    assert_eq!(pool(&alone.settings()), Some(PoolMode::DeferBulk));

    let body = fleet_body(|body| {
        body.insert("pool".into(), json!("ignore"));
    });
    let (status, _) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200);
    until(|| pool(&alone.settings()) == Some(PoolMode::Ignore)).await;

    let body = fleet_body(|body| {
        body.insert("pool".into(), json!("strict"));
    });
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["field"], "pool", "{answer}");
    let said = answer["error"].as_str().unwrap();
    assert!(
        said.contains("ignore") && said.contains("defer_bulk"),
        "{said}"
    );
    assert_eq!(pool(&alone.settings()), Some(PoolMode::Ignore));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_builds_codex_is_stored_kept_when_left_out_and_cleared_by_null() {
    use foundry_proto::factory::AgentModel;
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let codex = |settings: &SharedSettings| settings.factory.as_ref().and_then(|f| f.codex.clone());

    let before = alone.settings();
    for lacking in [
        json!({}),
        json!({ "model": "gpt-5.5" }),
        json!({ "effort": "high" }),
    ] {
        let body = fleet_body(|body| {
            body.insert("codex".into(), lacking.clone());
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 422, "{lacking} {answer}");
        assert_eq!(
            answer["error"],
            "Choose a Codex model and an effort for builds."
        );
        assert_eq!(answer["field"], "codex");
        assert_eq!(alone.settings(), before);
    }

    let held = AgentModel {
        model: "gpt-5.5".into(),
        effort: "high".into(),
    };
    let body = fleet_body(|body| {
        body.insert(
            "codex".into(),
            json!({ "model": "gpt-5.5", "effort": "high" }),
        );
    });
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    until(|| codex(&alone.settings()) == Some(held.clone())).await;

    let body = fleet_body(|body| {
        body.insert("paused".into(), json!(true));
    });
    assert!(body.get("codex").is_none());
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    until(|| alone.settings().factory.as_ref().is_some_and(|f| f.paused)).await;
    assert_eq!(codex(&alone.settings()), Some(held));

    let body = fleet_body(|body| {
        body.insert("codex".into(), Value::Null);
    });
    let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    until(|| codex(&alone.settings()).is_none()).await;
    let kept = alone.settings().factory.unwrap_or_default();
    assert_eq!(
        (kept.model, kept.effort),
        (
            FactorySettings::default().model,
            FactorySettings::default().effort
        )
    );
}

#[test]
fn a_codex_choice_for_builds_needs_a_model_and_an_effort() {
    use foundry_proto::factory::AgentModel;
    let read = |sent: Value| codex_sent(Some(&sent), None, CODEX_FOR_BUILDS, "codex");
    for sent in [
        json!({}),
        json!({ "model": "gpt-5.5" }),
        json!({ "effort": "high" }),
        json!({ "model": "", "effort": "high" }),
    ] {
        match read(sent.clone()) {
            Err(ApiError::Refused { message, field, .. }) => {
                assert_eq!(message, "Choose a Codex model and an effort for builds.");
                assert_eq!(field.as_deref(), Some("codex"));
            }
            _ => panic!("{sent} is not refused with its field"),
        }
    }
    let whole = json!({ "model": "gpt-5.5", "effort": "high" });
    assert_eq!(
        read(whole).ok().unwrap(),
        Some(AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        })
    );
    for sent in [
        json!({ "model": "-m", "effort": "high" }),
        json!({ "model": "gpt-5.5", "effort": "ultra" }),
    ] {
        assert!(read(sent.clone()).is_err(), "{sent}");
    }
}

#[test]
fn a_save_that_sends_the_stored_codex_back_unchanged_is_taken() {
    use foundry_proto::factory::AgentModel;
    let held = AgentModel {
        model: "gpt-5.5".into(),
        effort: "high".into(),
    };
    let sent = serde_json::to_value(&held).unwrap();
    assert_eq!(
        codex_sent(Some(&sent), Some(&held), CODEX_FOR_BUILDS, "codex")
            .ok()
            .unwrap(),
        Some(held)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setting_the_fleet_does_not_take_is_refused_naming_its_field_and_its_range() {
    use foundry_proto::factory::{POLL_SECONDS_MAX, POLL_SECONDS_MIN};
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let poll = format!(
        "the poll interval is a whole number of seconds from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}"
    );
    let feedback = format!(
        "the feedback interval is a whole number of seconds from 0 to {}",
        u64::MAX
    );
    let runs = format!(
        "the number of runs at once is a whole number from 0 to {}",
        u32::MAX
    );
    let gates = format!(
        "the number of gates at once is a whole number from 0 to {}",
        u32::MAX
    );
    let cases: Vec<(&str, Value, String)> = vec![
        ("paused", json!("yes"), "paused is true or false".into()),
        ("paused", json!(null), "paused is true or false".into()),
        ("poll_seconds", json!(5), poll.clone()),
        ("poll_seconds", json!(61), poll.clone()),
        ("poll_seconds", json!(null), poll.clone()),
        ("poll_seconds", json!(20.5), poll),
        ("feedback_seconds", json!(-1), feedback.clone()),
        ("feedback_seconds", json!(null), feedback),
        ("max_runs", json!(-1), runs.clone()),
        ("max_runs", json!(null), runs),
        ("max_gates", json!(4_294_967_296_u64), gates.clone()),
        ("max_gates", json!(null), gates),
        (
            "model",
            json!("-x"),
            "a model is one word that does not start with \"-\"".into(),
        ),
        (
            "effort",
            json!("two words"),
            "an effort is one of low, medium, high, xhigh or max".into(),
        ),
        (
            "effort",
            json!("hihg"),
            "an effort is one of low, medium, high, xhigh or max".into(),
        ),
    ];
    for (key, value, sentence) in cases {
        let body = fleet_body(|body| {
            body.insert(key.into(), value.clone());
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 422, "{key}={value}: {answer}");
        assert_eq!(answer["field"], json!(key), "{key}={value}: {answer}");
        assert_eq!(answer["error"], json!(sentence), "{key}={value}");
    }
    let body = fleet_body(|body| {
        body.insert("max_gates".into(), json!(-1));
        body.insert("poll_seconds".into(), json!(1));
    });
    let (_, answer) = alone.post("/api/factory/settings", Some(body)).await;
    assert_eq!(answer["field"], json!("max_gates"), "{answer}");
    let (status, answer) = alone
        .post("/api/factory/settings", Some(json!({ "paused": true })))
        .await;
    assert_eq!(status, 422, "{answer}");
    assert!(answer.get("field").is_none(), "{answer}");
}

mod effort_on_change {
    use super::*;

    fn holding_effort(served: &Served, effort: &str) {
        let mut store = served.store.lock().unwrap();
        let held = store.settings().unwrap();
        let next = SharedSettings {
            seq: held.seq + 1,
            factory: Some(FactorySettings {
                effort: effort.into(),
                ..FactorySettings::default()
            }),
            ..held
        };
        assert!(store.apply_settings(next).unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_changing_only_runs_at_once_over_a_stored_legacy_effort_succeeds() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        holding_effort(alone, "hihg");
        let body = fleet_body(|body| {
            body.insert("effort".into(), json!("hihg"));
            body.insert("max_runs".into(), json!(7));
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        until(|| {
            alone
                .settings()
                .factory
                .is_some_and(|f| f.max_runs == 7 && f.effort == "hihg")
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_changed_effort_outside_the_list_is_422_naming_the_field_and_the_list() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        holding_effort(alone, "hihg");
        let body = fleet_body(|body| {
            body.insert("effort".into(), json!("ultra"));
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], "effort", "{answer}");
        assert_eq!(
            answer["error"], "an effort is one of low, medium, high, xhigh or max",
            "{answer}"
        );
        assert_eq!(alone.settings().factory.unwrap().effort, "hihg");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn each_listed_effort_is_taken_as_a_change() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for effort in foundry_proto::settings::EFFORTS {
            let body = fleet_body(|body| {
                body.insert("effort".into(), json!(effort));
            });
            let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
            assert_eq!(status, 200, "{effort}: {answer}");
            until(|| alone.settings().factory.is_some_and(|f| f.effort == effort)).await;
        }
    }
}

fn vims_body(login: Value, vcpu_limit: Value) -> Value {
    json!({ "login": login, "vcpu_limit": vcpu_limit })
}

fn host_path() -> String {
    format!("/api/projects/{}/host", project_id())
}

fn host_body(on: bool, paused: bool, template: &str, gate_template: &str) -> Value {
    json!({
        "kind": "vims", "on": on, "paused": paused,
        "template": template, "gate_template": gate_template,
    })
}

fn host_of(machine: &Served) -> Option<foundry_proto::factory::ProjectHost> {
    machine.settings().project_host.get(&project_id()).cloned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_vims_settings_are_trimmed_and_reach_the_shared_settings() {
    use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let body = vims_body(json!(" softfac-bot "), json!(4));
    let (status, answer) = other.post("/api/factory/hosts/vims", Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer,
        json!({ "unreadable": false, "settings": {
                "kind": "vims", "login": "softfac-bot", "vcpu_limit": 4,
            } })
    );
    let wanted = HostSettings::Vims(VimsSettings {
        login: "softfac-bot".into(),
        vcpu_limit: 4,
        relay: false,
    });
    until(|| coordinator.settings().host.get(&HostKind::Vims) == Some(&wanted)).await;
    until(|| other.settings().host.get(&HostKind::Vims) == Some(&wanted)).await;
}

mod relay_edit {
    use super::*;
    use foundry_proto::factory::{HostKind, HostSettings};

    fn relay_of(machine: &Served) -> Option<bool> {
        machine
            .settings()
            .host
            .get(&HostKind::Vims)
            .map(|HostSettings::Vims(vims)| vims.relay)
    }

    fn with_relay(relay: Value) -> Value {
        let mut body = vims_body(json!("softfac-bot"), json!(4));
        body["relay"] = relay;
        body
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_host_settings_edit_turns_relay_on_and_off() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post("/api/factory/hosts/vims", Some(with_relay(json!(true))))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["settings"]["relay"], true, "{answer}");
        until(|| relay_of(alone) == Some(true)).await;
        let (status, answer) = alone
            .post("/api/factory/hosts/vims", Some(with_relay(json!(false))))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert!(answer["settings"].get("relay").is_none(), "{answer}");
        until(|| relay_of(alone) == Some(false)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_that_leaves_relay_out_keeps_what_is_held() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post("/api/factory/hosts/vims", Some(with_relay(json!(true))))
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| relay_of(alone) == Some(true)).await;
        let body = vims_body(json!("softfac-bot"), json!(6));
        let (status, answer) = alone.post("/api/factory/hosts/vims", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["settings"]["relay"], true, "{answer}");
        assert_eq!(answer["settings"]["vcpu_limit"], 6, "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relay_that_is_not_a_boolean_is_422_and_changes_nothing() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for relay in [json!("on"), json!(1)] {
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(with_relay(relay.clone())))
                .await;
            assert_eq!(status, 422, "{relay}: {answer}");
        }
        assert!(alone.settings().host.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vims_settings_edit_that_leaves_a_field_out_or_is_out_of_range_is_422_and_changes_nothing()
 {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let token = "ghp_pasted0in0place0of0a0login0000000000";
    for body in [
        json!({ "login": "bot" }),
        json!({ "vcpu_limit": 2 }),
        json!({ "owners": ["a"], "login": "bot", "vcpu_limit": 2 }),
        json!({ "owners": [], "login": "bot", "vcpu_limit": 2, "relay": false }),
        json!({ "login": "bot", "vcpu_limit": 2, "colour": "red" }),
        vims_body(json!("bad/login"), json!(2)),
        vims_body(json!(token), json!(2)),
        vims_body(json!("bot"), json!(0)),
        vims_body(json!("bot"), json!(-1)),
        vims_body(json!("bot"), json!("2")),
        json!(["owners"]),
    ] {
        let (status, answer) = alone
            .post("/api/factory/hosts/vims", Some(body.clone()))
            .await;
        assert_eq!(status, 422, "{body}: {answer}");
        assert!(!answer.to_string().contains(token), "{answer}");
    }
    let (_, answer) = alone
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("bad/login"), json!(2))),
        )
        .await;
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains(crate::secrets::LOGIN_RULE),
        "{answer}"
    );
    let (status, _) = alone
        .send("POST", "/api/factory/hosts/vims", None, &[])
        .await;
    assert_eq!(status, 400, "no JSON");
    assert!(alone.settings().host.is_empty());
}

mod vims_blank_login {
    use super::*;
    use foundry_proto::factory::{HostKind, HostSettings};

    fn login_of(machine: &Served) -> Option<String> {
        machine
            .settings()
            .host
            .get(&HostKind::Vims)
            .map(|HostSettings::Vims(vims)| vims.login.clone())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_saved_vims_login_cleared_and_saved_again_is_stored_blank() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        for blank in ["", "  "] {
            let (status, answer) = other
                .post(
                    "/api/factory/hosts/vims",
                    Some(vims_body(json!("bot"), json!(2))),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            until(|| login_of(coordinator).as_deref() == Some("bot")).await;
            let (status, answer) = other
                .post(
                    "/api/factory/hosts/vims",
                    Some(vims_body(json!(blank), json!(2))),
                )
                .await;
            assert_eq!(status, 200, "{blank:?}: {answer}");
            assert_eq!(answer["settings"]["login"], json!(""), "{answer}");
            until(|| login_of(coordinator).as_deref() == Some("")).await;
            until(|| login_of(other).as_deref() == Some("")).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_vims_refusals_name_the_setting_in_plain_words_not_its_key() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for (body, wanted) in [
            (
                vims_body(json!("bad/login"), json!(2)),
                format!(
                    "the Vims login is a GitHub login, which is {}; leave it blank for none",
                    crate::secrets::LOGIN_RULE
                ),
            ),
            (
                vims_body(json!("bot"), json!(0)),
                "the Vims vCPU limit is at least 1".to_owned(),
            ),
        ] {
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(body.clone()))
                .await;
            assert_eq!(status, 422, "{body}: {answer}");
            let error = answer["error"].as_str().unwrap();
            assert_eq!(error, wanted, "{body}");
            assert!(!error.contains("host:vims"), "{error}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vims_settings_write_is_refused_while_the_secret_store_cannot_be_read() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.readable(false);
    let (status, said) = alone
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("bot"), json!(2))),
        )
        .await;
    assert_eq!(status, 503, "{said}");
    assert!(alone.settings().host.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_edit_that_is_not_whole_or_names_no_known_kind_is_422_and_an_unheld_project_404()
 {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    for body in [
        json!({ "kind": "nope", "on": false, "paused": false, "template": "", "gate_template": "" }),
        json!({ "on": false, "paused": false, "template": "", "gate_template": "" }),
        json!({ "kind": "vims", "paused": false, "template": "", "gate_template": "" }),
        json!({ "kind": "vims", "on": false, "template": "", "gate_template": "" }),
        json!({ "kind": "vims", "on": false, "paused": false, "gate_template": "" }),
        json!({ "kind": "vims", "on": false, "paused": false, "template": "" }),
        json!({ "kind": "vims", "on": "yes", "paused": false, "template": "", "gate_template": "" }),
        json!({ "kind": 7, "on": false, "paused": false, "template": "", "gate_template": "" }),
        json!({ "kind": "vims", "on": false, "paused": false, "template": "", "gate_template": "", "colour": "red" }),
        json!(["vims"]),
    ] {
        let (status, answer) = alone.post(&host_path(), Some(body.clone())).await;
        assert_eq!(status, 422, "{body}: {answer}");
    }
    let (status, _) = alone.send("POST", &host_path(), None, &[]).await;
    assert_eq!(status, 400, "no JSON");
    let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
    let (status, _) = alone
        .post(
            &format!("/api/projects/{unknown}/host"),
            Some(host_body(false, false, "", "")),
        )
        .await;
    assert_eq!(status, 404);
    assert_eq!(host_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_edit_the_coordinator_refuses_is_409_with_its_reason_and_one_that_holds_is_200()
 {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);

    let (status, answer) = other
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("softfac-bot"), json!(8))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;

    for template in ["", "   "] {
        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, template, "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        let said = answer["error"].as_str().unwrap();
        assert!(
            said.starts_with("the edit breaks a project rule: "),
            "{said}"
        );
        assert!(
            said.ends_with("cannot have vims on with a blank template"),
            "{said}"
        );
    }
    assert_eq!(host_of(coordinator), None);

    let (status, answer) = other
        .post(
            &host_path(),
            Some(host_body(false, true, " portal ", " gate ")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = ProjectHost {
        on: false,
        paused: true,
        login: String::new(),
        options: HostOptions::Vims(VimsOptions {
            template: "portal".into(),
            gate_template: "gate".into(),
        }),
    };
    assert_eq!(answer["host"], serde_json::to_value(&wanted).unwrap());
    until(|| host_of(coordinator).as_ref() == Some(&wanted)).await;
    until(|| host_of(other).as_ref() == Some(&wanted)).await;
    let mut named = host_body(false, true, "portal", "gate");
    named["login"] = json!("someone-else");
    let (status, answer) = other.post(&host_path(), Some(named)).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(host_of(coordinator), Some(wanted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_edit_answers_the_setting_it_wrote_over_an_older_one_from_a_machine_that_does_not_coordinate()
 {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let (status, answer) = other
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("softfac-bot"), json!(8))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| other.settings().host.len() == 1).await;
    for round in 0..6 {
        let paused = round % 2 == 0;
        let template = format!("portal-{round}");
        let (status, answer) = other
            .post(&host_path(), Some(host_body(false, paused, &template, "")))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["host"]["paused"], json!(paused), "round {round}");
        assert_eq!(
            answer["host"]["template"],
            json!(template),
            "round {round}: {answer}"
        );
    }
    until(|| host_of(coordinator).is_some_and(|h| !h.paused)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_turn_on_answers_the_login_the_coordinator_wrote_from_a_machine_that_does_not_coordinate()
 {
    use crate::factory::vims::fake::real;
    use crate::factory::vims::{FakeVims, Reply};
    use foundry_proto::factory::{FactoryBody, FactoryRecord, MachineHeld};
    let vims = Arc::new(FakeVims::new());
    vims.on(
        "github",
        Reply::ok(real::github(&[("rawphp", "fleet-bot")])),
    );
    vims.on(
        "templates show",
        Reply::ok(real::template(
            "portal",
            None,
            &[("rawphp/softfac", "/w/softfac")],
            Some(4),
        )),
    );
    let project = (project_id(), &*format!("https://github.com/{REPO}"), None);
    let fleet = fleet_asking(2, &[project], Some(vims.clone())).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    {
        let mut store = coordinator.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: coordinator.me,
                    version,
                    body: FactoryBody::Held(MachineHeld {
                        agents: Vec::new(),
                        unread_agents: Vec::new(),
                        claude_unnamed: false,
                        writes_lessons: false,
                        sandbox: None,
                        sandbox_reason: None,
                        vims: None,
                        logins: vec!["fleet-bot".to_owned()],
                        skill: false,
                        default: None,
                        gateway: None,
                        review: false,
                        session_keys: None,
                        claude: None,
                        hub: None,
                        skipped: Vec::new(),
                        unheard: Vec::new(),
                        cli_updates: Vec::new(),
                        trackers: None,
                        checks: Vec::new(),
                        checks_unable: None,
                        scripts: Vec::new(),
                        notify_webhook: None,
                    }),
                },
                coordinator.me,
            )
            .unwrap();
    }
    let (status, answer) = other
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("fleet-bot"), json!(8))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| other.settings().host.len() == 1).await;
    {
        let mut store = coordinator.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                logins: vec!["fleet-bot".into()],
                ..ProjectFactory::default()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }
    let (status, answer) = other
        .post(&host_path(), Some(host_body(true, false, "portal", "")))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["host"]["on"], json!(true), "{answer}");
    assert_eq!(answer["host"]["login"], json!("fleet-bot"), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_with_fleet_runs_not_ended_is_not_refused_for_them_and_no_refusal_answers_runs() {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent};
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let (status, answer) = other
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("softfac-bot"), json!(8))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;
    {
        let mut store = coordinator.store.lock().unwrap();
        for (issue, event, data) in [
            (
                915,
                "state_changed",
                json!({"from": "ready", "to": "pr-open"}),
            ),
            (
                5,
                "state_changed",
                json!({"from": "building", "to": "stuck"}),
            ),
            (
                40,
                "state_changed",
                json!({"from": "ready", "to": "building"}),
            ),
            (40, "finished", json!({})),
        ] {
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: coordinator.me,
                        version,
                        body: FactoryBody::RunEvent(RunEvent {
                            run: RunId::new(REPO, issue, 1).unwrap(),
                            generation: 1,
                            ts: "2026-12-07T01:00:00.000Z".into(),
                            ms: 0,
                            event: event.into(),
                            data,
                            cause: None,
                        }),
                    },
                    coordinator.me,
                )
                .unwrap();
        }
    }

    let (status, answer) = other
        .post(&host_path(), Some(host_body(true, false, "portal", "")))
        .await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["field"], json!("on"), "{answer}");
    assert_eq!(
        answer["error"],
        json!(format!(
            "the edit breaks a project rule: {} {}",
            coordinator.me,
            crate::factory::vims::rules::LOGINS_NOT_ALONE
        )),
        "{answer}"
    );
    assert!(answer.get("runs").is_none(), "{answer}");

    let (status, answer) = other
        .post(&host_path(), Some(host_body(true, false, "", "")))
        .await;
    assert_eq!(status, 409, "{answer}");
    assert!(answer.get("runs").is_none(), "{answer}");

    {
        let mut store = coordinator.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                logins: vec!["softfac-bot".into()],
                ..ProjectFactory::default()
            },
        );
        settings.machines.push(Machine {
            id: MachineId::random(),
            name: "machine-new".into(),
            address: "100.64.0.9".into(),
            key: Hex::default(),
        });
        assert!(store.apply_settings(settings).unwrap());
    }
    let (status, answer) = other
        .post(&host_path(), Some(host_body(true, false, "portal", "")))
        .await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["field"], json!("on"), "{answer}");
    assert!(
        answer["error"].as_str().unwrap().ends_with("is not known"),
        "{answer}"
    );
    assert!(answer.get("runs").is_none(), "{answer}");
    assert_eq!(host_of(coordinator), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_edit_carried_to_a_machine_that_does_not_act_is_refused_and_sent_nowhere() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let (status, said) = other
        .send(
            "POST",
            &host_path(),
            Some(host_body(false, true, "portal", "")),
            &[(CARRIED, "1")],
        )
        .await;
    assert_eq!(status, 503, "{said}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    for machine in [coordinator, other] {
        assert_eq!(host_of(machine), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_new_host_routes_never_echo_a_value_sent_in_the_wrong_place() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let token = "ghp_pasted0in0place0of0a0value00000000000";
    let vims = "/api/factory/hosts/vims";
    let host = host_path();
    let whole_vims = vims_body(json!("bot"), json!(2));
    let whole_host = host_body(false, true, "t", "g");
    let mut cases: Vec<(&str, Value)> = Vec::new();
    for (field, value) in [
        ("login", json!(7)),
        ("vcpu_limit", json!(token)),
        (token, json!(1)),
    ] {
        let mut body = whole_vims.clone();
        body[field] = value;
        cases.push((vims, body));
    }
    for (field, value) in [
        ("on", json!(token)),
        ("paused", json!(token)),
        ("template", json!(7)),
        ("kind", json!(7)),
        ("login", json!(7)),
        (token, json!(1)),
    ] {
        let mut body = whole_host.clone();
        body[field] = value;
        cases.push((&host, body));
    }
    let mut number_with_token = whole_host.clone();
    number_with_token["template"] = json!(7);
    number_with_token["gate_template"] = json!(token);
    cases.push((&host, number_with_token));
    for (path, body) in cases {
        let (status, answer) = alone.post(path, Some(body.clone())).await;
        assert_eq!(status, 422, "{path}: {body}: {answer}");
        assert!(
            !answer.to_string().contains(token),
            "{path}: {body}: {answer}"
        );
    }
    for path in [vims, host.as_str()] {
        let (status, answer) = alone.send("POST", path, None, &[]).await;
        assert_eq!(status, 400, "{path}: {answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_write_is_refused_while_the_secret_store_cannot_be_read() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    alone.secrets.readable(false);
    let (status, said) = alone
        .post(&host_path(), Some(host_body(false, true, "t", "")))
        .await;
    assert_eq!(status, 503, "{said}");
    assert_eq!(host_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_host_refusal_names_its_field_answered_here_and_carried_from_another_machine() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    let (status, answer) = other
        .post(
            "/api/factory/hosts/vims",
            Some(vims_body(json!("softfac-bot"), json!(8))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;
    let mut named = host_body(false, true, "portal", "");
    named["login"] = json!("someone-else");
    for machine in [coordinator, other] {
        let (status, answer) = machine
            .post(&host_path(), Some(host_body(true, false, " ", "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["field"], json!("template"), "{answer}");
        let (status, answer) = machine.post(&host_path(), Some(named.clone())).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["field"], json!("login"), "{answer}");
        assert!(answer["error"].as_str().unwrap().contains("login"));
        let mut kind = host_body(false, false, "", "");
        kind["kind"] = json!("nope");
        let (status, answer) = machine.post(&host_path(), Some(kind)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], json!("kind"), "{answer}");
        let (status, answer) = machine
            .post(&host_path(), Some(json!({ "kind": "vims" })))
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(answer.get("field").is_none(), "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vims_settings_422_names_its_field_and_a_body_of_another_shape_names_none() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    for machine in &fleet {
        for (body, field) in [
            (vims_body(json!("bad/login"), json!(2)), "login"),
            (vims_body(json!("bad login"), json!(2)), "login"),
            (vims_body(json!("bot"), json!(0)), "vcpu_limit"),
        ] {
            let (status, answer) = machine
                .post("/api/factory/hosts/vims", Some(body.clone()))
                .await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert_eq!(answer["field"], json!(field), "{body}: {answer}");
        }
        let (status, answer) = machine
            .post("/api/factory/hosts/vims", Some(json!({ "login": "bot" })))
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(answer.get("field").is_none(), "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_answer_holds_a_token() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    other.secrets.set("github:softfac-bot", TOKEN).unwrap();
    holder.write_status(FactoryStatus {
        idle: Some(format!("gh said: bad credentials {TOKEN}")),
        ..holding(1, 1)
    });
    holder.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
    building_run(holder, 1);
    holder
        .ledger(1)
        .write(
            &run_id(),
            &Event::StepChanged {
                step: format!("pushing with {TOKEN}"),
            },
            &Cause::new(CauseStep::Pass, "test"),
        )
        .unwrap();
    until(|| other.statuses().len() == 1).await;
    until(|| {
        other
            .store
            .lock()
            .unwrap()
            .run_events(&run_id())
            .unwrap()
            .len()
            == 4
    })
    .await;
    for machine in [holder, other] {
        let answers = [
            machine.send("GET", "/api/factory", None, &[]).await,
            machine
                .send("GET", &format!("/api/factory/runs/{}", run_id()), None, &[])
                .await,
        ];
        for (status, body) in answers {
            assert_eq!(status, 200, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(body.contains("***"), "{body}");
        }
    }
}

mod room {
    use super::*;
    use crate::factory::vims::admission::{AskKind, ROOM_PATH, RoomAsk};

    fn ask() -> Value {
        json!({ "key": "foundry:rawphp__softfac__8__1:build:start:1:1", "kind": "wake", "vcpu": 4 })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_room_route_answers_only_a_carried_call_on_the_acting_coordinator() {
        let fleet = fleet(2, REPO, None).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        let (status, _) = first.send("POST", ROOM_PATH, Some(ask()), &[]).await;
        assert_eq!(status, 404, "a call no peer carried");
        let (status, _) = first
            .send(
                "POST",
                ROOM_PATH,
                Some(ask()),
                &[(CARRIED, "1"), ("Origin", "http://localhost")],
            )
            .await;
        assert_eq!(status, 404, "a browser's call");
        let (status, body) = first
            .send("POST", ROOM_PATH, Some(ask()), &[(CARRIED, "1")])
            .await;
        assert_eq!(status, 200, "{body}");
        let reply: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(reply["granted"], json!(false), "{body}");
        assert!(reply["reason"].as_str().is_some(), "{body}");
        let (status, body) = first
            .send(
                "POST",
                ROOM_PATH,
                Some(json!({ "key": "k" })),
                &[(CARRIED, "1")],
            )
            .await;
        assert_eq!(status, 422, "{body}");
        let (status, body) = second
            .send("POST", ROOM_PATH, Some(ask()), &[(CARRIED, "1")])
            .await;
        assert_eq!(status, 503, "{body}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_ask_is_answered_alike_on_the_acting_coordinator_and_carried_from_a_peer() {
        let fleet = fleet(2, REPO, None).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        for body in [json!({ "key": "k" }), ask()] {
            let body = body.to_string().into_bytes();
            let here = super::super::ask_room(&first.peers, &*first.coordinator, &body)
                .await
                .unwrap();
            let carried = super::super::ask_room(&second.peers, &*second.coordinator, &body)
                .await
                .unwrap();
            assert_eq!(here.status, carried.status, "{here:?} {carried:?}");
            assert_eq!(here.body, carried.body);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_ask_is_carried_to_the_acting_coordinator_and_a_later_call_sees_its_grant() {
        let fleet = fleet(2, REPO, None).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        let body = ask().to_string().into_bytes();
        let answer = super::super::ask_room(&second.peers, &*second.coordinator, &body)
            .await
            .unwrap();
        assert_eq!(answer.status, 200);
        let reply: Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(reply["granted"], json!(false));
        let given = first
            .coordinator
            .grant_room(&[], None, 8, Duration::from_secs(100));
        assert_eq!(
            given.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(),
            ["foundry:rawphp__softfac__8__1:build:start:1:1"]
        );
        for machine in [second, first] {
            let answer = super::super::ask_room(&machine.peers, &*machine.coordinator, &body)
                .await
                .unwrap();
            let reply: Value = serde_json::from_slice(&answer.body).unwrap();
            assert_eq!(reply["granted"], json!(true), "asked from {}", machine.me);
        }
        assert!(
            !second
                .coordinator
                .room(RoomAsk {
                    key: "never".into(),
                    kind: AskKind::Claim,
                    vcpu: 4,
                })
                .granted,
            "a machine that does not act holds no grant"
        );
    }
}

mod keyboard {
    use super::*;
    use crate::api::ApiError;
    use crate::api::factory::{hand_back_session, take_over_session, view_router};
    use crate::clock::FakeClock;
    use crate::factory::vims::relay::Relay;
    use crate::factory::vims::relay::owner::Plan;
    use crate::factory::vims::relay::schedule::READ_EVERY;
    use crate::factory::vims::relay::scripts::{Kind, Launch};
    use crate::factory::vims::{FakeVims, Vims};
    use axum::extract::{Path, State};
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use foundry_proto::factory::{Power, SessionTask};
    use foundry_proto::ids::{SessionId, WorkspaceId};
    use foundry_proto::state::SessionState;

    const WS: &str = "wsp_keyboard_api";
    const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;

    struct Room;

    impl crate::factory::vims::admission::Carry for Room {
        fn carry(
            &self,
            _body: &[u8],
        ) -> Result<crate::sync::call::Answer, crate::sync::call::CallError> {
            Ok(crate::sync::call::Answer {
                status: 200,
                body: bytes::Bytes::from(json!({"granted": true}).to_string()),
            })
        }
    }

    fn view_of(machine: &Served, relay: Option<Arc<Relay>>) -> Arc<View> {
        Arc::new(View {
            store: machine.store.clone(),
            peers: machine.peers.clone(),
            coordinator: machine.coordinator.clone(),
            secrets: machine.secrets.clone(),
            leases: machine.leases.clone(),
            relay,
            github: None,
            bot: None,
            answering: None,
        })
    }

    struct Rig {
        clock: Arc<FakeClock>,
        vims: Arc<FakeVims>,
        relay: Arc<Relay>,
    }

    fn rig(machine: &Served) -> Rig {
        let vims = Arc::new(FakeVims::new());
        vims.workspace(WS);
        let clock = Arc::new(FakeClock::new());
        let client: Arc<dyn Vims> = vims.clone();
        let relay = Arc::new(Relay::new(
            machine.me,
            machine.store.clone(),
            machine._dir.path().join("relay"),
            clock.clone(),
            Box::new(move || Some(client.clone())),
            Some(crate::factory::vims::admission::Asker::new(Arc::new(Room))),
            Arc::new(|text: &str| text.to_owned()),
        ));
        Rig { clock, vims, relay }
    }

    impl Rig {
        fn ticks(&self, n: usize) {
            for _ in 0..n {
                self.clock.advance(READ_EVERY);
                self.relay.tick();
            }
        }

        fn idle(&self) -> SessionId {
            let session = SessionId::random();
            self.relay.own(Plan {
                session,
                workspace: WorkspaceId(uuid::Uuid::from_u128(77)),
                vims: WS.into(),
                project: project_id(),
                task: SessionTask::Factory { run: run_id() },
                generation: 1,
                vcpu: 4,
                power: Power::Running,
                launch: Some(Launch {
                    checkout: "/workspace/foundry".into(),
                    model: "claude-opus-5-5".into(),
                    resume: None,
                    kind: Kind::Factory {
                        effort: "high".into(),
                        extra: Vec::new(),
                        builder: String::new(),
                    },
                    hooks: "{}".into(),
                }),
                prompt: None,
            });
            self.ticks(2);
            self.vims.append(WS, session, START);
            self.ticks(3);
            session
        }

        fn queue_a_send(&self, session: SessionId) {
            self.relay
                .with(session, |owner, _| owner.send(1, "go".into(), None))
                .unwrap();
        }
    }

    async fn status_of(answer: Result<Response, ApiError>) -> u16 {
        match answer {
            Ok(response) => response.status().as_u16(),
            Err(error) => error.into_response().status().as_u16(),
        }
    }

    async fn take(view: &Arc<View>, id: SessionId) -> Result<Response, ApiError> {
        take_over_session(State(view.clone()), Path(id.0.to_string())).await
    }

    async fn hand(view: &Arc<View>, id: SessionId) -> Result<Response, ApiError> {
        hand_back_session(State(view.clone()), Path(id.0.to_string())).await
    }

    #[tokio::test]
    async fn a_machine_with_no_relay_answers_404_to_take_over_and_hand_back() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let view = view_of(&fleet[0], None);
        let id = SessionId::random();
        assert_eq!(status_of(take(&view, id).await).await, 404);
        assert_eq!(status_of(hand(&view, id).await).await, 404);
    }

    #[tokio::test]
    async fn a_session_no_record_names_is_404_and_a_name_that_is_no_id_is_404() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let rig = rig(&fleet[0]);
        let view = view_of(&fleet[0], Some(rig.relay.clone()));
        let id = SessionId::random();
        assert_eq!(status_of(take(&view, id).await).await, 404);
        assert_eq!(status_of(hand(&view, id).await).await, 404);
        let bad = take_over_session(State(view.clone()), Path("nope".into())).await;
        assert_eq!(status_of(bad).await, 404);
    }

    #[tokio::test]
    async fn take_over_answers_204_and_hand_back_204_and_a_take_over_during_it_409() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let rig = rig(&fleet[0]);
        let view = view_of(&fleet[0], Some(rig.relay.clone()));
        let id = rig.idle();
        let held = fleet[0]
            .store
            .lock()
            .unwrap()
            .newest_host_session(id)
            .unwrap()
            .unwrap();
        assert_eq!(held.state, SessionState::Idle);

        assert_eq!(status_of(hand(&view, id).await).await, 409);
        assert_eq!(status_of(take(&view, id).await).await, 204);
        assert_eq!(status_of(take(&view, id).await).await, 204);
        assert_eq!(status_of(hand(&view, id).await).await, 204);
        assert_eq!(status_of(take(&view, id).await).await, 409);
    }

    async fn post_over_tcp(addr: std::net::SocketAddr, path: &str) -> u16 {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
            .await
            .expect("the routes answer in time")
            .unwrap();
        let response = String::from_utf8(response).unwrap();
        response.split(' ').nth(1).unwrap().parse().unwrap()
    }

    #[tokio::test]
    async fn the_take_over_and_hand_back_routes_answer_204_and_409_over_tcp() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let rig = rig(&fleet[0]);
        let id = rig.idle();
        let view = view_of(&fleet[0], Some(rig.relay.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = view_router(Arc::try_unwrap(view).ok().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let take = format!("/api/sessions/{}/take-over", id.0);
        let hand = format!("/api/sessions/{}/hand-back", id.0);

        assert_eq!(post_over_tcp(addr, &hand).await, 409);
        assert_eq!(post_over_tcp(addr, &take).await, 204);
        assert_eq!(post_over_tcp(addr, &hand).await, 204);
        server.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_take_over_whose_message_never_settles_is_409_after_about_a_minute() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let rig = rig(&fleet[0]);
        let view = view_of(&fleet[0], Some(rig.relay.clone()));
        let id = rig.idle();
        rig.queue_a_send(id);

        let began = tokio::time::Instant::now();
        let answer = take(&view, id).await;
        let waited = began.elapsed();

        let Err(ApiError::Rejected(status, message)) = answer else {
            panic!("expected a refusal");
        };
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            message,
            "a message to the session has not settled yet; try Take over again"
        );
        assert!(waited >= Duration::from_secs(59), "{waited:?}");
        assert!(waited <= Duration::from_secs(61), "{waited:?}");
    }
}

mod resume_route;

mod merge_from_the_board;

mod settle_from_foundry;

mod merge_queue_presses;

mod issue_labels_from_the_board;

mod comment_and_close_for_the_director;

mod state_label_for_the_director;

mod the_director_comments_and_closes;

mod the_director_presses;

mod login_underscore {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn logins_with_an_underscore_are_stored_and_a_sent_arbiter_is_not() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({
                    "on": true, "paused": false,
                    "logins": ["octo_acme"], "arbiter": "rev_bot",
                })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["logins"], json!(["octo_acme"]));
        assert!(answer["factory"].get("arbiter").is_none(), "{answer}");
        until(|| {
            factory_of(alone).is_some_and(|f| f.logins == ["octo_acme"] && f.arbiter.is_empty())
        })
        .await;
    }
}

mod answered_on_the_board;
