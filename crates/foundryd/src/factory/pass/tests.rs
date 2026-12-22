use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use foundry_proto::factory::{
    FactorySettings, FactoryStatus, HostKind, HostWorkspace, MachineHeld, NotHolding, PoolMode,
    PoolState, Priority, ProjectFactory, RunId, SessionTurn,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{MachineSample, Record, Session, Workspace};
use foundry_proto::settings::{Limits, Machine, SharedSettings};
use foundry_proto::state::{SessionState, TerminalState};

use super::book::{Claimant, stronger};
use super::*;
use crate::clock::FakeClock;
use crate::factory::github::Hiding;
use crate::factory::lease::LeaseState;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Cause, CauseStep, Event};
use crate::factory::ledger::testing::open_store;
use crate::factory::messages::Message;
use crate::factory::runs::RunProject;
use crate::factory::runs::directing::Sending;
use crate::factory::runs::testing::{HeldFor, Revise, sample, session_record, workspace_record};
use crate::factory::worker::{
    AlwaysHeld, Call, CreateWorkspace, FakeWorker, Guard, HostCall, HostWorker, LeaseLost, Lost,
    StoreView, Target, Worker, WorkerError,
};
use crate::gateway::{Pool, PoolView};
use crate::sessions::factory::{FactoryStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::Store;
use foundry_proto::hex::Hex;
use foundry_proto::units::Bytes;

use super::testing::{CONFIG, Hub, LABELED_AT, LOGIN, REPO, SHA};
const SHA2: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn me() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x1))
}

fn builder_machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x2))
}

fn project_id() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x7001))
}

fn other_project() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x7002))
}

type ArchiveHook = Box<dyn Fn(WorkspaceId) + Send + Sync>;

type PlaceHook = Box<dyn Fn(&RunId) -> Option<crate::factory::worker::HostPlace> + Send + Sync>;

struct Watched {
    inner: FakeWorker,
    lost: Arc<AtomicBool>,
    late: Mutex<Vec<String>>,
    after_archive: Mutex<Option<ArchiveHook>>,
    place_from: Mutex<Option<PlaceHook>>,
    host_create: Mutex<std::collections::VecDeque<Result<WorkspaceId, WorkerError>>>,
    machine_create: Mutex<std::collections::VecDeque<Result<WorkspaceId, WorkerError>>>,
    no_host: AtomicBool,
    director_start: Mutex<std::collections::VecDeque<Result<(), WorkerError>>>,
    director_reads: Mutex<
        std::collections::VecDeque<Result<crate::factory::worker::DirectorRead, WorkerError>>,
    >,
    director_sent: Mutex<Vec<crate::factory::worker::DirectorStart>>,
}

impl Watched {
    fn note(&self, what: &str) {
        if self.lost.load(Ordering::SeqCst) {
            self.late.lock().unwrap().push(what.into());
        }
    }
}

impl Worker for Watched {
    fn create(&self, m: Target, r: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        self.note("create");
        let made = self.inner.create(m, r);
        match m {
            Target::Host(_) => self.host_create.lock().unwrap().pop_front().unwrap_or(made),
            Target::Machine(_) => self
                .machine_create
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(made),
        }
    }
    fn start_session(
        &self,
        w: WorkspaceId,
        s: FactoryStart,
        f: Message,
    ) -> Result<SessionId, WorkerError> {
        self.note("start_session");
        self.inner.start_session(w, s, f)
    }
    fn start_gate_session(
        &self,
        w: WorkspaceId,
        s: crate::sessions::factory::GateStart,
        f: Message,
    ) -> Result<SessionId, WorkerError> {
        self.note("start_gate_session");
        self.inner.start_gate_session(w, s, f)
    }
    fn factory_file(
        &self,
        w: WorkspaceId,
        f: crate::factory::worker::FactoryFile,
        c: &str,
    ) -> Result<crate::factory::worker::FileRead, WorkerError> {
        self.inner.factory_file(w, f, c)
    }
    fn start_review(
        &self,
        w: WorkspaceId,
        s: crate::factory::worker::ReviewStart,
    ) -> Result<(), WorkerError> {
        self.note("start_review");
        self.inner.start_review(w, s)
    }
    fn review_state(
        &self,
        w: WorkspaceId,
        c: &str,
    ) -> Result<crate::factory::worker::ReviewRead, WorkerError> {
        self.inner.review_state(w, c)
    }
    fn start_arbiter(
        &self,
        w: WorkspaceId,
        s: crate::factory::worker::RulingStart,
    ) -> Result<(), WorkerError> {
        self.note("start_arbiter");
        self.inner.start_arbiter(w, s)
    }
    fn arbiter_state(
        &self,
        w: WorkspaceId,
        c: &str,
    ) -> Result<crate::factory::worker::RulingRead, WorkerError> {
        self.inner.arbiter_state(w, c)
    }
    fn stop_arbiter(
        &self,
        w: WorkspaceId,
    ) -> Result<crate::factory::worker::RulingStop, WorkerError> {
        self.inner.stop_arbiter(w)
    }
    fn start_director(
        &self,
        w: WorkspaceId,
        s: crate::factory::worker::DirectorStart,
    ) -> Result<(), WorkerError> {
        self.director_sent.lock().unwrap().push(s.clone());
        let made = self.inner.start_director(w, s);
        self.director_start
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(made)
    }
    fn director_state(
        &self,
        w: WorkspaceId,
        r: &str,
        c: &str,
    ) -> Result<crate::factory::worker::DirectorRead, WorkerError> {
        let made = self.inner.director_state(w, r, c);
        self.director_reads
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(made)
    }
    fn send(&self, s: SessionId, m: Message, o: Option<u64>) -> Result<u64, SendRefused> {
        self.note("send");
        self.inner.send(s, m, o)
    }
    fn resume_session(
        &self,
        s: SessionId,
        st: FactoryStart,
        f: crate::factory::messages::Message,
    ) -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
        self.inner.resume_session(s, st, f)
    }
    fn turn(&self, s: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        self.inner.turn(s, n)
    }
    fn tail(&self, t: TerminalId) -> Result<String, WorkerError> {
        self.inner.tail(t)
    }
    fn end_sessions(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("end_sessions");
        self.inner.end_sessions(w)
    }
    fn archive(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("archive");
        let archived = self.inner.archive(w);
        if let Some(hook) = self.after_archive.lock().unwrap().as_ref() {
            hook(w);
        }
        archived
    }
    fn advance(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("advance");
        self.inner.advance(w)
    }
    fn rest(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("rest");
        self.inner.rest(w)
    }
    fn wake(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("wake");
        self.inner.wake(w)
    }
    fn keep(&self, w: WorkspaceId) -> Result<(), WorkerError> {
        self.note("keep");
        self.inner.keep(w)
    }
    fn host(&self) -> Option<&dyn HostWorker> {
        (!self.no_host.load(Ordering::SeqCst)).then_some(self as &dyn HostWorker)
    }
}

impl HostWorker for Watched {
    fn kind(&self) -> HostKind {
        self.inner.kind()
    }
    fn owns_workspace(&self, id: WorkspaceId) -> bool {
        self.inner.owns_workspace(id)
    }
    fn owns_terminal(&self, id: TerminalId) -> bool {
        self.inner.owns_terminal(id)
    }
    fn owns_session(&self, id: SessionId) -> bool {
        self.inner.owns_session(id)
    }
    fn tidy(&self) {
        self.note("tidy");
        self.inner.tidy();
    }
    fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
        self.inner.to_remove()
    }
    fn room(&self, gate: bool) -> Result<(), String> {
        self.inner.room(gate)
    }
    fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String> {
        self.inner.gate_room(run, k)
    }
    fn host_state(&self) -> Option<crate::factory::worker::HostState> {
        self.inner.host_state()
    }
    fn host_place(&self, run: &RunId) -> Option<crate::factory::worker::HostPlace> {
        match self.place_from.lock().unwrap().as_ref() {
            Some(place) => place(run),
            None => self.inner.host_place(run),
        }
    }
    fn grant(&self, run: &RunId) {
        self.inner.grant(run);
    }
    fn revoke(&self, run: &RunId) {
        self.inner.revoke(run);
    }
    fn ended(&self, run: &RunId) {
        self.inner.ended(run);
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    ledger: Ledger,
    hub: Arc<Hub>,
    tracker: Hiding,
    worker: Watched,
    view: StoreView,
    guard: Box<dyn Guard>,
    lease: LeaseState,
    clock: Arc<FakeClock>,
    project: RunProject,
    shared: SharedSettings,
    book: Arc<Book>,
    memo: Memo,
    credential: Option<ActingAs>,
    host_online: Option<bool>,
    claimed_at: Option<Target>,
    pool: Pool,
    pool_view: Option<Arc<dyn PoolView>>,
    zone: jiff::tz::TimeZone,
    watched_director: Option<String>,
    sending: Sending,
}

struct FlipsToFree(AtomicUsize);

impl PoolView for FlipsToFree {
    fn pool(&self, _now: Duration) -> Pool {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            Pool::Spent {
                horizon: None,
                no_accounts: false,
            }
        } else {
            Pool::Free
        }
    }
}

struct HostOnline<'a>(&'a StoreView, bool);

impl FleetView for HostOnline<'_> {
    fn workspace(&self, id: WorkspaceId) -> Option<&Record<Workspace>> {
        self.0.workspace(id)
    }
    fn workspaces_named(&self, p: ProjectId, n: &str) -> Vec<&Record<Workspace>> {
        self.0.workspaces_named(p, n)
    }
    fn archived(&self, w: WorkspaceId) -> bool {
        self.0.archived(w)
    }
    fn session_of(&self, w: WorkspaceId) -> Option<Record<Session>> {
        self.0.session_of(w)
    }
    fn session_state(&self, s: SessionId) -> Option<SessionState> {
        self.0.session_state(s)
    }
    fn terminal(&self, t: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        self.0.terminal(t)
    }
    fn session_turn(&self, s: SessionId) -> Option<&SessionTurn> {
        self.0.session_turn(s)
    }
    fn online(&self, target: Target) -> bool {
        match target {
            Target::Host(_) => self.1,
            Target::Machine(_) => self.0.online(target),
        }
    }
    fn unreachable_for(&self, target: Target) -> Duration {
        self.0.unreachable_for(target)
    }
    fn samples(&self) -> &[Record<MachineSample>] {
        self.0.samples()
    }
    fn held(&self, target: Target) -> Option<&MachineHeld> {
        self.0.held(target)
    }

    fn protocol(&self, target: Target) -> Option<u16> {
        self.0.protocol(target)
    }
}

fn limits(max_sessions: u32) -> Limits {
    Limits {
        max_sessions,
        max_load_per_core: 1.0,
        min_free_disk: Bytes(10_000_000_000),
    }
}

fn fleet() -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                ..Default::default()
            },
        )
        .build()
}

impl Rig {
    fn new() -> Self {
        let (dir, store) = open_store();
        let ledger = Ledger::new(
            store.clone(),
            me(),
            1,
            crate::factory::ledger::testing::shown(),
        );
        let hub = Hub::new();
        let tracker = Hiding::new(hub.clone(), Arc::new(|text: &str| text.to_string()));
        let lost = hub.lost.clone();
        let mut shared = SharedSettings {
            machines: [(me(), "coordinator"), (builder_machine(), "builder")]
                .into_iter()
                .map(|(id, name)| Machine {
                    id,
                    name: name.into(),
                    address: String::new(),
                    key: Hex::default(),
                })
                .collect(),
            limits: [(me(), limits(0)), (builder_machine(), limits(8))]
                .into_iter()
                .collect(),
            factory: Some(FactorySettings::default()),
            ..SharedSettings::default()
        };
        shared.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                paused: false,
                ..Default::default()
            },
        );
        Self {
            me: me(),
            _dir: dir,
            store,
            ledger,
            hub,
            tracker,
            worker: Watched {
                inner: FakeWorker::new(),
                lost,
                late: Mutex::new(vec![]),
                after_archive: Mutex::new(None),
                place_from: Mutex::new(None),
                host_create: Mutex::default(),
                machine_create: Mutex::default(),
                no_host: AtomicBool::new(false),
                director_start: Mutex::default(),
                director_reads: Mutex::default(),
                director_sent: Mutex::default(),
            },
            view: fleet(),
            guard: Box::new(AlwaysHeld(1)),
            lease: LeaseState::Held { generation: 1 },
            clock: Arc::new(FakeClock::new()),
            project: RunProject {
                id: project_id(),
                repo: REPO.into(),
                fleet_login: LOGIN.into(),
                logins: vec![LOGIN.into()],
                bot: None,
                host: None,
                finishing: BTreeMap::new(),
                host_login: None,
                overflow: None,
            },
            shared,
            book: Arc::new(Book::default()),
            memo: Memo::default(),
            credential: None,
            host_online: None,
            claimed_at: None,
            pool: Pool::NoGateway,
            pool_view: None,
            zone: jiff::tz::TimeZone::UTC,
            watched_director: None,
            sending: Sending::default(),
        }
    }

    fn fleet_settings(&mut self, change: impl FnOnce(&mut FactorySettings)) {
        change(
            self.shared
                .factory
                .get_or_insert_with(FactorySettings::default),
        );
    }

    fn project_settings(&mut self, change: impl FnOnce(&mut ProjectFactory)) {
        change(self.shared.project_factory.get_mut(&project_id()).unwrap());
    }

    fn guard_for(&mut self, checks: usize) {
        self.guard = Box::new(HeldFor::new(checks).telling(self.hub.lost.clone()));
    }

    fn pass(&mut self) -> PassReport {
        self.with_world(run)
    }

    fn with_world<R>(&mut self, act: impl FnOnce(&World<'_>, &mut Memo) -> R) -> R {
        let hosted = HostOnline(&self.view, self.host_online.unwrap_or(false));
        let view: &dyn FleetView = match self.host_online {
            Some(_) => &hosted,
            None => &self.view,
        };
        let director = self.watched_director.clone().unwrap_or_else(|| {
            self.shared
                .project_factory
                .get(&self.project.id)
                .map(|factory| factory.director.clone())
                .unwrap_or_default()
        });
        let world = World {
            director: &director,
            credential: self.credential.clone(),
            project: &self.project,
            lease: &self.lease,
            guard: self.guard.as_ref(),
            tracker: &self.tracker,
            worker: &self.worker,
            view,
            ledger: &self.ledger,
            store: &self.store,
            me: self.me,
            sending: &self.sending,
            shared: &self.shared,
            book: &self.book,
            clock: &*self.clock,
            pool: self.pool_view.as_deref().unwrap_or(&self.pool),
            zone: &self.zone,
        };
        act(&world, &mut self.memo)
    }

    fn status(&self) -> FactoryStatus {
        let statuses = self.store.lock().unwrap().statuses(project_id()).unwrap();
        statuses
            .into_iter()
            .find(|(writer, _)| *writer == self.me)
            .map(|(_, status)| status)
            .expect("a status")
    }

    fn creates(&self) -> Vec<CreateWorkspace> {
        self.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    }

    fn claimed_issues(&self) -> Vec<u64> {
        self.hub
            .writes()
            .iter()
            .filter(|w| w.contains("foundry:claim"))
            .filter_map(|w| w.split_whitespace().nth(2).and_then(|n| n.parse().ok()))
            .collect()
    }

    fn run_in(&self, issue: u64, attempt: u32, state: State) -> RunId {
        let run = RunId::new(REPO, issue, attempt).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        self.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
                &cause,
            )
            .unwrap();
        self.ledger
            .write(
                &run,
                &Event::Claimed {
                    machine: self
                        .claimed_at
                        .unwrap_or(Target::Machine(builder_machine()))
                        .to_string(),
                    github_user: LOGIN.into(),
                },
                &cause,
            )
            .unwrap();
        if state != State::Ready {
            self.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Ready,
                        to: State::Triage,
                    },
                    &cause,
                )
                .unwrap();
        }
        if !matches!(state, State::Ready | State::Triage) {
            self.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Triage,
                        to: state,
                    },
                    &cause,
                )
                .unwrap();
        }
        run
    }
}

fn waiting_reason(report: &PassReport, issue: u64) -> Option<String> {
    report
        .waiting
        .iter()
        .find(|w| w.issue == issue)
        .map(|w| w.reason.clone())
}

mod the_lease {
    use super::*;

    #[test]
    fn a_project_with_no_token_writes_no_token_and_touches_nothing_on_github() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.lease = LeaseState::NoToken;
        rig.guard = Box::new(Lost);
        let report = rig.pass();
        assert!(rig.hub.calls().is_empty(), "{:?}", rig.hub.calls());
        assert!(rig.worker.inner.calls().is_empty());
        let status = rig.status();
        assert!(!status.holds);
        assert_eq!(
            status.not_holding,
            Some(NotHolding::NoToken {
                login: LOGIN.into()
            })
        );
        assert_eq!(report.generation, None);
    }

    #[test]
    fn a_project_whose_lease_another_machine_holds_writes_who_holds_it_and_claims_nothing() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.lease = LeaseState::HeldBy {
            machine: builder_machine(),
            generation: 4,
        };
        rig.guard = Box::new(Lost);
        rig.pass();
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        let status = rig.status();
        assert!(!status.holds);
        assert_eq!(
            status.not_holding,
            Some(NotHolding::HeldBy {
                machine: builder_machine(),
                generation: 4
            })
        );
    }

    #[test]
    fn a_pass_that_holds_the_lease_carries_on_what_its_host_owes_once_and_one_that_does_not_never()
    {
        let tidies = |rig: &Rig| {
            rig.worker
                .inner
                .host_calls()
                .iter()
                .filter(|(_, call)| *call == HostCall::Tidy)
                .count()
        };
        let mut rig = Rig::new();
        rig.pass();
        assert_eq!(tidies(&rig), 1);
        rig.pass();
        assert_eq!(tidies(&rig), 2);
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        assert_eq!(tidies(&rig), 3);
        rig.lease = LeaseState::Unknown { reason: "x" };
        rig.guard = Box::new(Lost);
        rig.pass();
        assert_eq!(tidies(&rig), 3);
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
        rig.pass();
        assert!(rig.status().idle.is_some());
        assert_eq!(tidies(&rig), 1);
    }

    #[test]
    fn the_status_lists_the_workspaces_its_host_still_has_to_remove() {
        let mut rig = Rig::new();
        rig.pass();
        assert!(rig.status().to_remove.is_empty());
        let left = HostWorkspace {
            kind: HostKind::Vims,
            run: RunId::new(REPO, 4, 1).unwrap(),
            name: "fac/4-1".into(),
            waits_on: Some("Vims cannot be reached, so the workspace may still be running".into()),
            on_host: None,
        };
        rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
        rig.pass();
        assert_eq!(rig.status().to_remove, vec![left.clone()]);
        rig.worker.inner.on_to_remove(Some(Vec::new()));
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        assert!(rig.status().holds);
        assert!(rig.status().to_remove.is_empty());
        rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
        rig.pass();
        rig.worker.inner.on_to_remove(None);
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        assert_eq!(rig.status().to_remove, vec![left.clone()]);
        let mut rig = Rig::new();
        rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        assert!(rig.status().holds);
        assert_eq!(rig.status().to_remove, vec![left.clone()]);
        let mut rig = Rig::new();
        rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
        rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
        rig.pass();
        assert!(rig.status().idle.is_some());
        assert_eq!(rig.status().to_remove, vec![left]);
        rig.lease = LeaseState::Unknown { reason: "x" };
        rig.guard = Box::new(Lost);
        rig.pass();
        assert!(rig.status().to_remove.is_empty());
    }

    #[test]
    fn every_status_a_pass_writes_names_the_credential_it_acted_with() {
        let app = ActingAs::App {
            slug: "original-solutions-foundry".into(),
        };
        let login = ActingAs::Login {
            login: LOGIN.into(),
        };
        let mut rig = Rig::new();
        rig.pass();
        assert_eq!(rig.status().credential, None);
        for credential in [app, login] {
            rig.credential = Some(credential.clone());
            rig.pass();
            assert_eq!(rig.status().credential, Some(credential.clone()));
            rig.lease = LeaseState::Unknown { reason: "x" };
            rig.guard = Box::new(Lost);
            rig.pass();
            assert_eq!(rig.status().credential, Some(credential));
            rig.lease = LeaseState::Held { generation: 1 };
            rig.guard = Box::new(AlwaysHeld(1));
        }
    }

    #[test]
    fn a_lease_with_no_known_holder_is_not_holding_with_the_reason_as_idle() {
        let mut rig = Rig::new();
        rig.lease = LeaseState::Unknown {
            reason: "the lease ref could not be read",
        };
        rig.guard = Box::new(Lost);
        rig.pass();
        let status = rig.status();
        assert!(!status.holds);
        assert_eq!(status.not_holding, None);
        assert_eq!(
            status.idle.as_deref(),
            Some("the lease ref could not be read")
        );
    }

    #[test]
    fn a_guard_that_fails_in_the_middle_of_a_pass_stops_every_further_change() {
        let orphaned = |rig: &mut Rig| {
            let run = rig.run_in(4, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .workspace(workspace_record(
                    builder_machine(),
                    WorkspaceId(uuid::Uuid::from_u128(0x44)),
                    "fac/4-1",
                ))
                .build();
        };
        let mut whole = Rig::new();
        for n in [5, 6, 7] {
            whole.hub.ready(n);
        }
        orphaned(&mut whole);
        whole.pass();
        assert!(
            whole
                .worker
                .inner
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Archive { .. })),
            "the whole pass archives the orphan"
        );
        let writes = whole.hub.writes().len();
        assert!(writes > 0);
        for checks in 0..=writes + 20 {
            let mut rig = Rig::new();
            for n in [5, 6, 7] {
                rig.hub.ready(n);
            }
            orphaned(&mut rig);
            rig.guard_for(checks);
            let report = rig.pass();
            assert!(
                rig.hub.late_writes().is_empty(),
                "after {checks} checks: {:?}",
                rig.hub.late_writes()
            );
            assert!(
                rig.worker.late.lock().unwrap().is_empty(),
                "after {checks} checks: {:?}",
                rig.worker.late.lock().unwrap()
            );
            if rig.hub.lost.load(Ordering::SeqCst) {
                assert!(
                    report.lease_lost || report.generation.is_none(),
                    "after {checks} checks"
                );
                assert!(!rig.status().holds, "after {checks} checks");
            }
        }
    }
}

mod claiming_new_issues {
    use super::*;

    #[test]
    fn a_claims_status_comment_names_the_machine_by_the_shared_settings_name() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        let writes = rig.hub.writes();
        assert!(
            writes.iter().any(|w| w.contains("- Machine: builder")),
            "{writes:?}"
        );
    }

    #[test]
    fn ready_issues_are_claimed_oldest_first() {
        let mut rig = Rig::new();
        for n in [9, 5, 7] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 7, 9]);
        assert_eq!(
            report.claimed,
            [5, 7, 9]
                .iter()
                .map(|n| RunId::new(REPO, *n, 1).unwrap())
                .collect::<Vec<_>>()
        );
        for n in [5, 7, 9] {
            assert!(rig.hub.labels(n).contains(&"factory:triage".to_string()));
        }
    }

    #[test]
    fn no_more_issues_are_claimed_than_max_concurrent_runs_allows() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        for n in [5, 6, 7] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 6]);
        assert_eq!(waiting_reason(&report, 7).as_deref(), Some(NO_SLOT));
    }

    #[test]
    fn runs_that_are_already_active_use_up_the_slots() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        rig.hub.issue(3, &["factory:building"]);
        rig.run_in(3, 1, State::Building);
        for n in [5, 6] {
            rig.hub.ready(n);
        }
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_run_in_any_watched_repo_uses_a_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let other = rig.book.ticket(other_project());
        assert!(rig.book.begin(
            other,
            Held {
                runs: 1,
                gates: 0,
                ..Held::default()
            },
        ));
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    }

    #[test]
    fn an_issue_that_was_not_claimed_does_not_use_a_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub
            .edit(5, |issue| issue.assignees = vec!["someone".into()]);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6]);
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
            "{report:?}"
        );
    }

    #[test]
    fn a_claimed_issue_gets_a_line_naming_its_run() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        let report = rig.pass();
        let run = RunId::new(REPO, 5, 1).unwrap();
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("claimed")),
            "{report:?}"
        );
    }

    #[test]
    fn a_claim_refused_for_no_room_says_it_waits_counts_no_error_and_claims_nothing_more_from_that_repo()
     {
        let mut rig = Rig::new();
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 8))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
        for n in [5, 6] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(
            rig.hub
                .writes()
                .iter()
                .all(|w| !w.contains("foundry:claim"))
        );
        assert_eq!(report.failed, None);
        for n in [5, 6] {
            assert!(
                waiting_reason(&report, n).is_some_and(|r| r.contains("no machine")),
                "{report:?}"
            );
        }
    }

    #[test]
    fn a_repo_whose_ready_issues_cannot_be_listed_is_an_error_and_the_others_go_on() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.fail("factory:ready", 1);
        let report = rig.pass();
        assert!(report.failed.is_some());
        assert!(rig.claimed_issues().is_empty());
        let report = rig.pass();
        assert_eq!(report.failed, None);
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_repo_whose_config_cannot_be_loaded_is_reported_and_skipped_while_others_go_on() {
        let mut rig = Rig::new();
        rig.hub.lock().config = "factory: [not, a, map]\n".into();
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(rig.hub.writes().is_empty());
        assert_eq!(report.failed, None);
        let status = rig.status();
        assert!(status.holds);
        assert!(
            status
                .idle
                .as_deref()
                .is_some_and(|i| i.contains(".dw/config.yml")),
            "{status:?}"
        );
    }
}

mod a_repo_whose_config_is_read {
    use super::*;

    #[test]
    fn the_config_is_read_again_only_when_the_default_branch_moved() {
        let mut rig = Rig::new();
        let reads = |rig: &Rig| {
            rig.hub
                .calls()
                .iter()
                .filter(|args| args.iter().any(|a| a.contains("contents/.dw/config.yml")))
                .count()
        };
        rig.pass();
        rig.pass();
        assert_eq!(reads(&rig), 1);
        rig.hub.lock().head = SHA2.into();
        rig.pass();
        assert_eq!(reads(&rig), 2);
    }

    #[test]
    fn three_stale_passes_in_a_row_raise_the_item_and_the_next_good_load_clears_it() {
        let mut rig = Rig::new();
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.hub.fail("git/ref/heads/main", 3);
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None, "two failed passes raise nothing");
        rig.pass();
        assert!(rig.status().holds);
        assert!(
            rig.status().idle.is_some(),
            "the third failed pass sets idle"
        );
        rig.pass();
        assert_eq!(rig.status().idle, None);
    }

    #[test]
    fn a_repo_that_sets_factory_owner_is_claimed_from_and_the_status_says_it_is_ignored() {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  owner: another-machine\n");
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert!(rig.status().owner_ignored);
    }
}

mod the_arbiter {
    use super::*;

    const ON: &str = "  arbiter: true\n";

    fn turned_on(rig: &mut Rig, login: &str) {
        rig.hub.lock().config = format!("{CONFIG}{ON}");
        rig.project_settings(|p| p.arbiter = login.into());
    }

    fn claims(rig: &mut Rig) {
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None);
        assert_eq!(rig.status().idle, None);
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn the_arbiter_on_with_a_settings_login_that_is_no_project_login_loads_and_claims() {
        let mut rig = Rig::new();
        turned_on(&mut rig, "foundry-arbiter");
        claims(&mut rig);
    }

    #[test]
    fn the_key_true_with_no_login_in_settings_claims() {
        let mut rig = Rig::new();
        turned_on(&mut rig, "");
        claims(&mut rig);
    }

    #[test]
    fn the_key_true_with_a_settings_login_equal_to_the_factory_login_in_any_case_claims() {
        let mut rig = Rig::new();
        turned_on(&mut rig, &LOGIN.to_uppercase());
        claims(&mut rig);
    }

    #[test]
    fn the_key_true_with_a_settings_login_equal_to_another_of_the_project_logins_claims() {
        let mut rig = Rig::new();
        rig.project.logins = vec![LOGIN.into(), "Second-Login".into()];
        turned_on(&mut rig, "second-login");
        claims(&mut rig);
    }

    #[test]
    fn a_login_the_project_takes_on_later_leaves_the_key_true_project_not_idle() {
        let mut rig = Rig::new();
        turned_on(&mut rig, "second-login");
        claims(&mut rig);
        rig.project.logins = vec![LOGIN.into(), "second-login".into()];
        let report = rig.pass();
        assert_eq!(report.failed, None);
        assert_eq!(rig.status().idle, None);
    }

    #[test]
    fn a_login_in_the_config_claims_and_asks_for_no_arbiter_token() {
        let mut rig = Rig::new();
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_arbiter_poster(Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Err(crate::factory::github::NoPoster::Never("counted".into()))
            }));
        rig.hub.lock().config = format!("{CONFIG}  arbiter: other-bot\n");
        rig.project_settings(|p| p.arbiter = "foundry-arbiter".into());
        claims(&mut rig);
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_clashing_settings_login_with_the_arbiter_off_is_never_read_and_the_project_claims() {
        let mut rig = Rig::new();
        rig.project_settings(|p| p.arbiter = LOGIN.into());
        claims(&mut rig);
    }
}

mod the_watched_director_login {
    use super::a_dispute_the_arbiter_rules_on::{ARB, arbiter_starts, disputing};
    use super::*;
    use foundry_proto::factory::{HostKind, HostOptions, ProjectHost, VimsOptions};

    fn turned_on(rig: &mut Rig, shared: &str, watched: &str) {
        rig.hub.lock().config = format!("{CONFIG}  arbiter: true\n");
        rig.project_settings(|p| {
            p.director = shared.into();
            p.arbiter = "old-arbiter".into();
        });
        rig.watched_director = Some(watched.into());
    }

    #[test]
    fn a_watched_login_the_shared_copy_lacks_loads_the_config_and_claims() {
        let mut rig = Rig::new();
        turned_on(&mut rig, "", "foundry-director");
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None);
        assert_eq!(rig.status().idle, None);
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_fleet_projects_run_settings_name_the_watched_login() {
        let mut rig = Rig::new();
        turned_on(&mut rig, "old-director", "foundry-director");
        let settings = rig.with_world(|world, _| run_settings(world));
        assert_eq!(settings.project.director, "foundry-director");
        assert!(settings.project.on);
        assert_eq!(settings.project.logins, vec![LOGIN.to_owned()]);
    }

    #[test]
    fn a_host_projects_run_settings_name_the_watched_login_and_its_host_pause() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.shared.project_host.insert(
            project_id(),
            ProjectHost {
                on: true,
                paused: true,
                login: LOGIN.into(),
                options: HostOptions::Vims(VimsOptions::default()),
            },
        );
        turned_on(&mut rig, "old-director", "foundry-director");
        let settings = rig.with_world(|world, _| run_settings(world));
        assert_eq!(settings.project.director, "foundry-director");
        assert!(settings.project.paused);
    }

    #[test]
    fn a_dispute_starts_the_arbiter_for_the_watched_login_after_the_shared_copy_cleared() {
        let mut rig = Rig::new();
        disputing(&mut rig);
        rig.project_settings(|p| p.director = String::new());
        rig.watched_director = Some(ARB.into());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
    }

    #[test]
    fn a_dispute_with_no_watched_director_starts_no_arbiter_though_an_arbiter_is_stored() {
        let mut rig = Rig::new();
        disputing(&mut rig);
        rig.project_settings(|p| {
            p.director = String::new();
            p.arbiter = ARB.into();
        });
        rig.watched_director = Some(String::new());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 0, "{report:?}");
    }
}

mod disputed_finding {
    use super::a_dispute_the_arbiter_rules_on::{arbiter_starts, disputing};
    use super::*;
    use foundry_proto::factory::{HostKind, HostOptions, ProjectHost, VimsOptions};
    use foundry_proto::settings::{
        AnswersPerIssue, DirectorSettings, DisputedFindingMode, NeedsInfoMode, StuckRetryMode,
    };

    fn ruling() -> DirectorSettings {
        DirectorSettings::new(
            NeedsInfoMode::Draft,
            StuckRetryMode::Off,
            AnswersPerIssue::new(2).unwrap(),
            false,
            DisputedFindingMode::Rule,
        )
    }

    #[test]
    fn a_fleet_projects_run_settings_carry_the_shared_director() {
        let mut rig = Rig::new();
        rig.shared.director = ruling();
        let settings = rig.with_world(|world, _| run_settings(world));
        assert_eq!(settings.director, ruling());
    }

    #[test]
    fn a_host_projects_run_settings_carry_the_shared_director() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.shared.project_host.insert(
            project_id(),
            ProjectHost {
                on: true,
                paused: false,
                login: LOGIN.into(),
                options: HostOptions::Vims(VimsOptions::default()),
            },
        );
        rig.shared.director = ruling();
        let settings = rig.with_world(|world, _| run_settings(world));
        assert_eq!(settings.director, ruling());
    }

    #[test]
    fn a_dispute_with_the_mode_off_starts_no_arbiter_though_the_config_key_is_on() {
        let mut rig = Rig::new();
        disputing(&mut rig);
        rig.shared.director.disputed_finding = DisputedFindingMode::Off;
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 0, "{report:?}");
    }

    #[test]
    fn a_dispute_with_the_mode_rule_starts_the_arbiter() {
        let mut rig = Rig::new();
        disputing(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
    }
}

mod each_run_as_its_own_hosts_login {
    use super::*;

    fn arbiter_is_the_hosts_login(finishing: bool) -> Rig {
        let mut rig = Rig::new();
        rig.project.host_login = Some("Vims-Login".into());
        if finishing {
            rig.project.finishing.insert(
                RunId::new(REPO, 9, 1).unwrap(),
                foundry_proto::factory::HostKind::Vims,
            );
        }
        rig.hub.lock().config = format!("{CONFIG}  arbiter: true\n");
        rig.project_settings(|p| p.arbiter = "vims-login".into());
        rig.hub.ready(5);
        rig.pass();
        rig
    }

    fn idle_reason(rig: &Rig) -> String {
        rig.status().idle.unwrap_or_default()
    }

    #[test]
    fn an_arbiter_equal_to_the_hosts_login_with_the_key_true_claims() {
        let rig = arbiter_is_the_hosts_login(true);
        assert!(
            !idle_reason(&rig).contains("factory.arbiter"),
            "{:?}",
            rig.status()
        );
        assert_eq!(rig.status().idle, None);
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn an_arbiter_equal_to_an_off_hosts_login_with_no_run_there_is_not_refused() {
        let rig = arbiter_is_the_hosts_login(false);
        assert_eq!(rig.status().idle, None);
        assert_eq!(rig.claimed_issues(), vec![5]);
    }
}

mod a_ready_issue_whose_older_run_is_gating {
    use super::*;

    #[test]
    fn is_not_claimed_again_says_gate_running_and_is_neither_blocked_nor_held_back() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(GATE_RUNNING));
        assert!(
            !rig.hub
                .calls()
                .iter()
                .any(|args| args.iter().any(|a| a.contains("5/dependencies")))
        );
    }
}

mod claims_that_have_no_run_in_the_ledger {
    use super::*;

    #[test]
    fn a_triage_issue_of_ours_with_no_run_is_resumed_and_is_not_a_new_claim() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(report.claimed.is_empty());
        assert!(report.foreign.is_empty());
        assert!(!rig.ledger.read(&run).unwrap().is_empty());
        assert_eq!(
            rig.creates()
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>(),
            vec!["fac/5-1".to_string()]
        );
    }

    #[test]
    fn a_run_named_by_a_workspace_and_no_event_is_carried_on_by_its_claim() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .workspace(
                workspace_record(
                    builder_machine(),
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    "fac/5-1",
                )
                .with(|w| w.setup = Some(TerminalId(uuid::Uuid::from_u128(0x78)))),
            )
            .build();
        rig.pass();
        assert!(!rig.ledger.read(&run).unwrap().is_empty());
        assert!(
            rig.creates().iter().all(|c| c.name != "fac/5-1"),
            "no second workspace: {:?}",
            rig.creates()
        );
    }
}

mod two_factories_at_once {
    use super::*;

    #[test]
    fn a_foreign_claim_is_listed_and_its_issue_untouched() {
        let mut rig = Rig::new();
        rig.hub.issue(4, &["factory:building"]);
        rig.hub
            .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            4,
            LOGIN,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
        let report = rig.pass();
        assert_eq!(
            report.foreign,
            vec![ForeignClaim {
                issue: 4,
                title: "Issue 4".into(),
                state: "building".into(),
            }]
        );
        assert_eq!(rig.status().foreign, report.foreign);
        assert!(
            rig.hub
                .writes()
                .iter()
                .all(|w| !w.contains(" 4 ") && !w.contains("/4/")),
            "{:?}",
            rig.hub.writes()
        );
        assert!(rig.creates().is_empty());
    }

    #[test]
    fn a_foundry_claim_naming_another_issue_or_repo_is_foreign() {
        for named in [
            RunId::new(REPO, 9, 1).unwrap(),
            RunId::new("rawphp/elsewhere", 5, 1).unwrap(),
        ] {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&named, &Target::Machine(builder_machine())),
            );
            let report = rig.pass();
            assert_eq!(report.failed, None, "{named}: {report:?}");
            assert_eq!(
                report.foreign.iter().map(|c| c.issue).collect::<Vec<_>>(),
                vec![5],
                "{named}"
            );
            assert!(rig.ledger.read(&named).unwrap().is_empty(), "{named}");
            assert!(
                rig.ledger
                    .read(&RunId::new(REPO, 5, 1).unwrap())
                    .unwrap()
                    .is_empty(),
                "{named}"
            );
            assert!(rig.creates().is_empty(), "{named}: {:?}", rig.creates());
            assert!(
                rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
                "{named}: {:?}",
                rig.hub.writes()
            );
        }
    }

    #[test]
    fn a_foundry_claim_at_a_host_is_foreign() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(
                &run,
                &Target::Host(foundry_proto::factory::HostKind::Vims),
            ),
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            report.foreign,
            vec![ForeignClaim {
                issue: 5,
                title: "Issue 5".into(),
                state: "triage".into(),
            }]
        );
        assert!(rig.ledger.read(&run).unwrap().is_empty());
        assert!(rig.creates().is_empty(), "{:?}", rig.creates());
        assert!(
            rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
            "{:?}",
            rig.hub.writes()
        );
    }

    #[test]
    fn a_foundry_claim_at_the_projects_own_host_is_not_foreign() {
        let mut rig = Rig::new();
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(
                &run,
                &Target::Host(foundry_proto::factory::HostKind::Vims),
            ),
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(report.foreign, vec![], "{report:?}");
    }

    #[test]
    fn a_vims_projects_own_claim_at_a_machine_is_its_own_and_carried_on_there() {
        let mut rig = Rig::new();
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        rig.host_online = Some(true);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(report.foreign, vec![], "{report:?}");
        let targets: Vec<Target> = rig
            .worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect();
        assert_eq!(
            targets,
            vec![Target::Machine(builder_machine())],
            "{report:?}"
        );
    }

    #[test]
    fn a_fleet_project_still_reads_a_claim_at_a_host_as_foreign() {
        let mut rig = Rig::new();
        assert_eq!(rig.project.host, None);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(
                &run,
                &Target::Host(foundry_proto::factory::HostKind::Vims),
            ),
        );
        let report = rig.pass();
        assert_eq!(report.foreign.len(), 1, "{report:?}");
    }

    #[test]
    fn an_overflowing_project_with_no_machine_claims_at_vims_with_no_placement() {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{:?}", rig.hub.writes());
        assert_eq!(report.claimed.len(), 1);
        let claim: Vec<String> = rig
            .hub
            .writes()
            .into_iter()
            .filter(|w| w.contains("foundry:claim"))
            .collect();
        assert!(claim.iter().all(|w| w.contains(" vims -->")), "{claim:?}");
        let machine = builder_machine().to_string();
        assert!(
            rig.hub.writes().iter().all(|w| !w.contains(&machine)),
            "{:?}",
            rig.hub.writes()
        );
    }

    #[test]
    fn a_paused_vims_project_claims_nothing_and_says_why() {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
        let mut rig = Rig::new();
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        rig.host_online = Some(true);
        rig.shared.project_host.insert(
            project_id(),
            ProjectHost {
                on: true,
                paused: true,
                login: LOGIN.into(),
                options: HostOptions::Vims(VimsOptions::default()),
            },
        );
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("claims are paused for this project")
        );
    }

    #[test]
    fn a_fleet_project_with_no_machine_still_claims_nothing() {
        let mut rig = Rig::new();
        rig.view = StoreView::default();
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn a_claim_comment_the_projects_app_bot_posted_is_found_as_the_logins_own() {
        const BOT: &str = "original-solutions-foundry[bot]";
        let run = RunId::new(REPO, 5, 1).unwrap();
        let claim = |rig: &Rig| {
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub.issue(4, &["factory:building"]);
            for number in [4, 5] {
                rig.hub
                    .edit(number, |issue| issue.assignees = vec![LOGIN.into()]);
            }
            rig.hub.comment_as(
                5,
                BOT,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.hub.comment_as(
                4,
                BOT,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
        };
        let mut rig = Rig::new();
        rig.project.bot = Some(BOT.into());
        claim(&rig);
        let report = rig.pass();
        assert_eq!(
            report.foreign.iter().map(|f| f.issue).collect::<Vec<_>>(),
            vec![4]
        );
        assert!(!rig.ledger.read(&run).unwrap().is_empty());

        let mut rig = Rig::new();
        claim(&rig);
        let report = rig.pass();
        assert!(report.foreign.is_empty(), "{:?}", report.foreign);
        assert!(rig.ledger.read(&run).unwrap().is_empty());
    }

    #[test]
    fn a_claim_marker_in_another_logins_comment_is_no_claim_of_ours() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 4, 1).unwrap();
        rig.hub.issue(4, &["factory:triage"]);
        rig.hub.comment_as(
            4,
            "mallory",
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        let report = rig.pass();
        assert!(report.foreign.is_empty());
        assert!(rig.ledger.read(&run).unwrap().is_empty());
        assert!(rig.creates().is_empty());
    }
}

mod blockers_kept_between_passes {
    use super::*;
    use crate::factory::runs::testing::any_issue_views;

    const DEPENDS_ON_2: &str = "Do it.\n\n## Depends on\n\n#2\n";

    fn blocker_reads(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| {
                args.iter().any(|a| {
                    a.contains("issues/5/dependencies") || *a == format!("repos/{REPO}/issues/2")
                })
            })
            .count()
    }

    fn rig_waiting_on_its_text() -> Rig {
        let rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
        rig
    }

    #[test]
    fn an_issue_whose_depends_on_names_an_open_issue_waits_with_its_body_from_the_snapshot() {
        let mut rig = rig_waiting_on_its_text();
        let report = rig.pass();
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
            "{report:?}"
        );
        assert_eq!(
            any_issue_views(&rig.hub.calls()),
            0,
            "{:?}",
            rig.hub.calls()
        );
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn its_blockers_are_read_again_only_after_five_minutes_or_when_it_changes() {
        let mut rig = rig_waiting_on_its_text();
        rig.pass();
        let first = blocker_reads(&rig);
        assert_eq!(first, 2, "{:?}", rig.hub.calls());

        for _ in 0..10 {
            rig.clock.advance(Duration::from_secs(29));
            let report = rig.pass();
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
                "{report:?}"
            );
        }
        assert_eq!(blocker_reads(&rig), first);

        rig.clock.advance(Duration::from_secs(301 - 290));
        rig.pass();
        assert_eq!(blocker_reads(&rig), 2 * first);

        rig.hub
            .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(SNAPSHOT_EVERY);
        let report = rig.pass();
        assert_eq!(blocker_reads(&rig), 3 * first);
        assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));
        assert_eq!(any_issue_views(&rig.hub.calls()), 0);
    }

    fn a_lapsed_verdict_releases_it_once_its_blocker_closes(move_on: impl FnOnce(&mut Rig)) {
        let mut rig = rig_waiting_on_its_text();
        let report = rig.pass();
        assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));

        rig.hub.edit(2, |i| i.closed = true);
        move_on(&mut rig);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(waiting_reason(&report, 5), None, "{report:?}");
        assert!(
            rig.memo
                .blockers
                .get(&5)
                .is_some_and(|kept| kept.found.blockers.is_empty()),
            "{:?}",
            rig.memo.blockers
        );
    }

    #[test]
    fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_five_minutes_pass() {
        a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
            rig.clock.advance(Duration::from_secs(301));
        });
    }

    #[test]
    fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_it_changes() {
        a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
            rig.hub
                .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
            rig.clock.advance(SNAPSHOT_EVERY);
        });
    }

    #[test]
    fn an_issue_read_clear_is_read_again_live_before_the_claim() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.view = StoreView::builder().online(me()).build();
        let report = rig.pass();
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
            "{report:?}"
        );
        assert!(
            rig.memo
                .blockers
                .get(&5)
                .is_some_and(|kept| kept.found.blockers.is_empty())
        );

        rig.hub.edit(5, |i| i.linked = vec![2]);
        rig.view = fleet();
        rig.clock.advance(Duration::from_secs(30));
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));

        let reads = blocker_reads(&rig);
        rig.clock.advance(Duration::from_secs(30));
        let report = rig.pass();
        assert_eq!(blocker_reads(&rig), reads);
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));
    }

    #[test]
    fn with_no_slot_free_no_blocker_is_read() {
        let mut rig = rig_waiting_on_its_text();
        rig.fleet_settings(|f| f.max_runs = 0);
        for _ in 0..3 {
            let report = rig.pass();
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
            rig.clock.advance(Duration::from_secs(301));
        }
        assert_eq!(blocker_reads(&rig), 0);
    }

    #[test]
    fn an_issue_that_leaves_the_ready_list_loses_its_kept_verdict() {
        let mut rig = rig_waiting_on_its_text();
        rig.pass();
        assert!(rig.memo.blockers.contains_key(&5));
        rig.hub
            .edit(5, |i| i.labels = vec!["factory:needs-info".into()]);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert!(!rig.memo.blockers.contains_key(&5));
    }
}

mod flow_board_fields {
    use super::*;
    use foundry_proto::factory::IssueRef;

    fn waiting_of(report: &PassReport, issue: u64) -> Waiting {
        report
            .waiting
            .iter()
            .find(|w| w.issue == issue)
            .cloned()
            .unwrap_or_else(|| panic!("{issue} does not wait: {report:?}"))
    }

    fn ours(number: u64) -> IssueRef {
        IssueRef { repo: None, number }
    }

    fn rig_blocked_by_2() -> Rig {
        let rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| i.linked = vec![2]);
        rig
    }

    fn rig_with_no_builder() -> Rig {
        let mut rig = Rig::new();
        rig.view = StoreView::builder().online(me()).build();
        rig
    }

    #[test]
    fn a_blocked_issue_left_for_a_slot_past_blockers_every_still_names_its_blocker() {
        let mut rig = rig_blocked_by_2();
        let report = rig.pass();
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));

        rig.fleet_settings(|f| f.max_runs = 0);
        rig.clock.advance(BLOCKERS_EVERY + Duration::from_secs(1));
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert_eq!(waiting.reason, NO_SLOT, "{report:?}");
        assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
        assert_eq!(rig.status().ready, vec![waiting]);
    }

    #[test]
    fn a_blocked_issue_edited_since_its_read_and_left_for_a_slot_still_names_its_blocker() {
        let mut rig = rig_blocked_by_2();
        rig.pass();

        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub
            .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(SNAPSHOT_EVERY);
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert_eq!(waiting.reason, NO_SLOT, "{report:?}");
        assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
    }

    #[test]
    fn an_issue_read_clear_has_no_blockers_and_says_they_were_read() {
        let mut rig = rig_with_no_builder();
        rig.hub.ready(5);
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert!(waiting.reason.contains("no machine"), "{report:?}");
        assert!(waiting.blocked_by.is_empty(), "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
    }

    #[test]
    fn an_issue_its_claim_finds_blocked_by_a_live_depends_on_names_that_blocker() {
        let mut rig = rig_with_no_builder();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.pass();

        rig.hub
            .edit(5, |i| i.body = "Do it.\n\n## Depends on\n\n#2\n".into());
        rig.view = fleet();
        rig.clock.advance(Duration::from_secs(30));
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        let waiting = waiting_of(&report, 5);
        assert!(waiting.reason.ends_with(FROM_TEXT), "{report:?}");
        assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
    }

    #[test]
    fn an_issue_that_waits_before_any_read_says_its_blockers_were_not_read() {
        let mut rig = rig_blocked_by_2();
        rig.fleet_settings(|f| f.paused = true);
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert!(waiting.reason.contains("paused"), "{report:?}");
        assert!(!waiting.blockers_read, "{report:?}");
        assert!(waiting.blocked_by.is_empty(), "{report:?}");
        assert!(!waiting.high_priority, "{report:?}");
    }

    #[test]
    fn priority_high_in_any_letter_case_marks_the_entry_high() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub.ready(5);
        rig.hub.issue(7, &["factory:ready", "Priority:High"]);
        rig.hub.issue(9, &["factory:ready", PRIORITY_HIGH]);
        rig.hub.issue(11, &["factory:ready", "priority:higher"]);
        let report = rig.pass();
        for (n, high) in [(5, false), (7, true), (9, true), (11, false)] {
            assert_eq!(
                waiting_of(&report, n).high_priority,
                high,
                "{n}: {report:?}"
            );
        }
    }

    #[test]
    fn a_depends_on_blocker_in_another_repo_names_its_repo_and_the_reason_keeps_its_suffix() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| {
            i.body = "Do it.\n\n## Depends on\n\n- #2\n- other/repo#3\n".into()
        });
        for _ in 0..2 {
            let report = rig.pass();
            let waiting = waiting_of(&report, 5);
            assert_eq!(
                waiting.blocked_by,
                vec![
                    ours(2),
                    IssueRef {
                        repo: Some("other/repo".into()),
                        number: 3
                    }
                ],
                "{report:?}"
            );
            assert!(waiting.reason.ends_with(FROM_TEXT), "{report:?}");
            assert!(waiting.blockers_read, "{report:?}");
            rig.clock.advance(Duration::from_secs(30));
        }
    }

    #[test]
    fn a_linked_blocker_in_the_projects_own_repo_in_another_case_names_no_repo() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub
            .edit(5, |i| i.linked_in = vec![(REPO.to_ascii_uppercase(), 4)]);
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert_eq!(waiting.blocked_by, vec![ours(4)], "{report:?}");
        assert_eq!(waiting.reason, "blocked by #4", "{report:?}");
    }

    #[test]
    fn a_later_read_that_finds_it_clear_empties_its_blockers_and_leaving_ready_drops_them() {
        let mut rig = rig_blocked_by_2();
        rig.view = StoreView::builder().online(me()).build();
        let report = rig.pass();
        assert_eq!(waiting_of(&report, 5).blocked_by, vec![ours(2)]);

        rig.hub.edit(5, |i| i.linked = vec![]);
        rig.clock.advance(BLOCKERS_EVERY + Duration::from_secs(1));
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert!(waiting.reason.contains("no machine"), "{report:?}");
        assert!(waiting.blocked_by.is_empty(), "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
        assert!(rig.memo.blockers.contains_key(&5));

        rig.hub
            .edit(5, |i| i.labels = vec!["factory:needs-info".into()]);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert!(!rig.memo.blockers.contains_key(&5));
    }

    mod stage_times {
        use super::*;
        use crate::factory::ledger::events::Outcome;
        use crate::wall::system_ms;

        const BASE: u64 = 10 * 60 * 1000;

        fn wall(rig: &mut Rig, back: u64) {
            let at = system_ms() - back;
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || at));
        }

        fn stamped(rig: &Rig, run: &RunId, event: &Event) -> u64 {
            rig.ledger
                .write(run, event, &Cause::new(CauseStep::Start, "test"))
                .unwrap()
                .ms
        }

        fn claimed_ms(rig: &Rig, run: &RunId) -> u64 {
            let events = rig.store.lock().unwrap().run_events(run).unwrap();
            events
                .iter()
                .find(|e| e.event == "claimed")
                .expect("a claimed event")
                .ms
        }

        fn live_of(rig: &mut Rig, run: &RunId) -> LiveRun {
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let status = rig.status();
            status
                .runs
                .iter()
                .find(|r| r.run == *run)
                .cloned()
                .unwrap_or_else(|| panic!("the run is live: {status:?}"))
        }

        fn building_run(rig: &mut Rig) -> RunId {
            rig.hub.issue(7, &["factory:building"]);
            rig.hub
                .edit(7, |issue| issue.assignees = vec![LOGIN.into()]);
            wall(rig, BASE);
            rig.run_in(7, 1, State::Building)
        }

        fn opened() -> Event {
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            }
        }

        fn adopted() -> Event {
            Event::PrAdopted {
                pr: 12,
                branch: "fac/7-1".into(),
                run: "o/foundry#7/1".into(),
            }
        }

        fn checkout(attempt: u32) -> Event {
            Event::GateCheckout {
                attempt,
                dir: "/d".into(),
                sha: "a1".into(),
                base_sha: "b1".into(),
            }
        }

        #[test]
        fn a_live_run_names_when_it_was_claimed_built_and_gated() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            let claimed = claimed_ms(&rig, &run);
            wall(&mut rig, BASE - 1_000);
            let built = stamped(&rig, &run, &opened());
            wall(&mut rig, BASE - 2_000);
            stamped(&rig, &run, &opened());
            wall(&mut rig, BASE - 3_000);
            stamped(&rig, &run, &checkout(1));
            wall(&mut rig, BASE - 4_000);
            let gated = stamped(&rig, &run, &checkout(2));
            let live = live_of(&mut rig, &run);
            assert_eq!(live.claimed_at, Some(claimed), "{live:?}");
            assert_eq!(live.built_at, Some(built), "the first pr_opened: {live:?}");
            assert_eq!(
                live.gate_at,
                Some(gated),
                "the newest gate_checkout: {live:?}"
            );
        }

        #[test]
        fn a_live_run_that_adopted_a_pull_request_was_built_when_it_adopted_it() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            wall(&mut rig, BASE - 1_000);
            stamped(&rig, &run, &opened());
            wall(&mut rig, BASE - 2_000);
            let adopted_at = stamped(&rig, &run, &adopted());
            let live = live_of(&mut rig, &run);
            assert_eq!(live.built_at, Some(adopted_at), "{live:?}");
        }

        #[test]
        fn a_live_run_with_no_pull_request_or_gate_names_neither() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            let live = live_of(&mut rig, &run);
            assert_eq!(live.built_at, None, "{live:?}");
            assert_eq!(live.gate_at, None, "{live:?}");
            assert!(live.claimed_at.is_some(), "{live:?}");
        }

        mod run_activity {
            use super::*;
            use foundry_proto::factory::RunActivity;

            const SESSION: &str = "5b0f8a52-7c4e-4a8e-9d55-0b5e8f1f6a10";
            const HEAD: &str = "cb6b77800000000000000000000000000000000a";

            fn step(rig: &mut Rig, run: &RunId, back: u64, text: &str) -> u64 {
                wall(rig, back);
                stamped(rig, run, &Event::StepChanged { step: text.into() })
            }

            fn activity_of(live: &LiveRun) -> (Option<RunActivity>, Option<u64>) {
                (live.activity, live.activity_since)
            }

            #[test]
            fn a_ci_attempt_whose_gate_session_passed_its_receipt_is_at_its_checks_since_the_receipt()
             {
                let mut rig = Rig::new();
                let run = building_run(&mut rig);
                step(
                    &mut rig,
                    &run,
                    BASE - 1_000,
                    &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
                );
                step(
                    &mut rig,
                    &run,
                    BASE - 2_000,
                    &format!("gate-session-started 1 {SESSION}"),
                );
                let receipt = step(&mut rig, &run, BASE - 3_000, "gate-receipt-passed 1");
                let live = live_of(&mut rig, &run);
                assert_eq!(
                    activity_of(&live),
                    (Some(RunActivity::Checks), Some(receipt)),
                    "{live:?}"
                );
            }

            #[test]
            fn two_checks_steps_in_a_row_are_at_the_checks_since_the_first() {
                let mut rig = Rig::new();
                let run = building_run(&mut rig);
                let first = step(
                    &mut rig,
                    &run,
                    BASE - 1_000,
                    &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
                );
                step(&mut rig, &run, BASE - 2_000, "checks-waiting 6 3827778");
                let live = live_of(&mut rig, &run);
                assert_eq!(
                    activity_of(&live),
                    (Some(RunActivity::Checks), Some(first)),
                    "{live:?}"
                );
            }

            #[test]
            fn a_run_whose_newest_step_maps_to_nothing_has_no_activity_even_after_a_passed_gate() {
                let mut rig = Rig::new();
                let run = building_run(&mut rig);
                step(
                    &mut rig,
                    &run,
                    BASE - 1_000,
                    &format!("gate-passed {HEAD} 1"),
                );
                step(&mut rig, &run, BASE - 2_000, "feedback-read 6 3827778");
                let live = live_of(&mut rig, &run);
                assert_eq!(activity_of(&live), (None, None), "{live:?}");
            }

            #[test]
            fn a_run_sent_back_by_its_gate_and_typing_again_is_building() {
                let mut rig = Rig::new();
                let run = building_run(&mut rig);
                step(&mut rig, &run, BASE - 1_000, "gate-failing 1 gate");
                let typed = step(
                    &mut rig,
                    &run,
                    BASE - 2_000,
                    &format!("send-typed {SESSION}"),
                );
                let live = live_of(&mut rig, &run);
                assert_eq!(
                    activity_of(&live),
                    (Some(RunActivity::Building), Some(typed)),
                    "{live:?}"
                );
            }
        }

        mod arbiter_ruling {
            use super::*;
            use crate::factory::ledger::steps::Step;

            #[test]
            fn a_live_run_whose_ruling_was_requested_carries_it() {
                let mut rig = Rig::new();
                let run = building_run(&mut rig);
                wall(&mut rig, BASE - 1_000);
                let requested = Step::RulingRequested {
                    k: 1,
                    head: SHA.into(),
                    machine: "forge".into(),
                    ids: vec!["f1".into()],
                };
                stamped(
                    &rig,
                    &run,
                    &Event::StepChanged {
                        step: requested.to_string(),
                    },
                );
                let live = live_of(&mut rig, &run);
                let ruling = live.ruling.as_ref().expect("a ruling");
                assert_eq!(
                    (ruling.k, ruling.ids.clone()),
                    (1, vec!["f1".to_owned()]),
                    "{live:?}"
                );
            }
        }

        fn held_live(rig: &mut Rig, label: &str, to: State, said: &Event) -> (RunId, u64) {
            if !label.is_empty() {
                rig.hub.issue(5, &[label]);
            }
            wall(rig, BASE);
            let run = RunId::new(REPO, 5, 1).unwrap();
            stamped(
                rig,
                &run,
                &Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            for (from, to) in [
                (State::Ready, State::Triage),
                (State::Triage, State::Building),
            ] {
                stamped(rig, &run, &Event::StateChanged { from, to });
            }
            wall(rig, BASE - 1_000);
            stamped(rig, &run, said);
            wall(rig, BASE - 2_000);
            let newest = stamped(rig, &run, said);
            stamped(
                rig,
                &run,
                &Event::StateChanged {
                    from: State::Building,
                    to,
                },
            );
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            (run, newest)
        }

        fn held_of(rig: &mut Rig, run: &RunId) -> HeldUp {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let held = rig.status().held_up;
            held.into_iter()
                .find(|h| h.run == *run)
                .unwrap_or_else(|| panic!("{run} is not held up"))
        }

        #[test]
        fn a_confirmed_stuck_run_the_pass_cannot_finish_is_held_since_its_newest_stuck_and_named_by_its_issue()
         {
            let mut rig = Rig::new();
            let stuck = Event::Stuck {
                reason: "no".into(),
                branch: None,
                commits_ahead: None,
            };
            let (run, newest) = held_live(&mut rig, "factory:stuck", State::Stuck, &stuck);
            stamped(
                &rig,
                &run,
                &Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
            );
            rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER no_finish BEFORE INSERT ON factory_records \
                     WHEN NEW.kind = 'run_event' AND NEW.record LIKE '%finished%' \
                     BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
                )
                .unwrap();
            let report = rig.pass();
            let held = rig
                .status()
                .held_up
                .into_iter()
                .find(|h| h.run == run)
                .unwrap_or_else(|| panic!("{run} is not held up: {report:?}"));
            assert!(
                rig.ledger
                    .read(&run)
                    .unwrap()
                    .iter()
                    .all(|e| e.event != "finished"),
                "{report:?}"
            );
            assert_eq!(held.held_since, Some(newest), "{held:?}");
            assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
        }

        #[test]
        fn a_live_needs_info_run_is_held_since_its_newest_questions() {
            let mut rig = Rig::new();
            let asked = Event::QuestionsPosted {
                questions: "Which login?".into(),
            };
            let (run, newest) = held_live(&mut rig, "factory:needs-info", State::NeedsInfo, &asked);
            let held = held_of(&mut rig, &run);
            assert_eq!(held.held_since, Some(newest), "{held:?}");
            assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
        }

        #[test]
        fn a_live_held_run_whose_issue_title_is_unknown_names_none() {
            let mut rig = Rig::new();
            let asked = Event::QuestionsPosted {
                questions: "Which login?".into(),
            };
            let (run, _) = held_live(&mut rig, "", State::NeedsInfo, &asked);
            let held = held_of(&mut rig, &run);
            assert_eq!(held.title, None, "{held:?}");
        }

        fn finished_held(rig: &mut Rig, title: Option<&str>) -> (RunId, u64) {
            rig.hub.issue(5, &["factory:stuck"]);
            wall(rig, BASE);
            let run = rig.run_in(5, 1, State::Building);
            stamped(
                rig,
                &run,
                &Event::SessionLaunched {
                    thread_id: SessionId(uuid::Uuid::from_u128(0xe5)).to_string(),
                    worktree: None,
                    branch: Some("fac/5-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: title.map(str::to_owned),
                },
            );
            wall(rig, BASE - 1_000);
            let stuck_at = stamped(
                rig,
                &run,
                &Event::Stuck {
                    reason: "the gate failed".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            for event in [
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                Event::Finished {
                    outcome: Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            ] {
                stamped(rig, &run, &event);
            }
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            (run, stuck_at)
        }

        #[test]
        fn a_finished_held_up_run_is_held_since_its_stuck_and_named_by_its_run_title() {
            let mut rig = Rig::new();
            let (run, stuck_at) = finished_held(&mut rig, Some("feat: the clock"));
            let held = held_of(&mut rig, &run);
            assert_eq!(held.held_since, Some(stuck_at), "{held:?}");
            assert_eq!(held.title.as_deref(), Some("feat: the clock"), "{held:?}");
        }

        #[test]
        fn a_finished_held_up_run_with_no_title_is_named_by_its_issue() {
            let mut rig = Rig::new();
            let (run, _) = finished_held(&mut rig, None);
            let held = held_of(&mut rig, &run);
            assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
        }

        #[test]
        fn a_finished_held_up_run_whose_events_cannot_be_read_is_held_since_none() {
            let mut rig = Rig::new();
            let (run, _) = finished_held(&mut rig, Some("feat: the clock"));
            rig.pass();
            super::super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
            let held = held_of(&mut rig, &run);
            assert_eq!(held.held_since, None, "{held:?}");
        }
    }

    mod typical_minutes {
        use super::*;
        use crate::factory::ledger::events::Outcome;
        use crate::wall::system_ms;

        fn at(rig: &mut Rig, ms: u64) {
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || ms));
        }

        fn finished(rig: &mut Rig, issue: u64, outcome: Outcome, total_ms: u64) {
            let begun = system_ms() - 24 * 60 * 60 * 1000;
            at(rig, begun);
            let run = rig.run_in(issue, 1, State::Building);
            let to = match outcome {
                Outcome::Stuck => Some(State::Stuck),
                Outcome::NeedsInfo => Some(State::NeedsInfo),
                _ => None,
            };
            let cause = Cause::new(CauseStep::Start, "test");
            if let Some(to) = to {
                rig.ledger
                    .write(
                        &run,
                        &Event::StateChanged {
                            from: State::Building,
                            to,
                        },
                        &cause,
                    )
                    .unwrap();
            }
            at(rig, begun + total_ms);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &cause,
                )
                .unwrap();
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        }

        fn typical_of(totals: &[u64]) -> Option<u32> {
            let mut rig = Rig::new();
            for (issue, total) in (1..).zip(totals) {
                finished(&mut rig, issue, Outcome::PrOpen, *total);
            }
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            rig.status().typical_minutes
        }

        #[test]
        fn three_runs_give_the_middle_one_rounded_to_the_minute() {
            assert_eq!(typical_of(&[2_400_000, 3_150_000, 3_660_000]), Some(53));
        }

        #[test]
        fn four_runs_give_the_mean_of_the_middle_two_rounded_up() {
            assert_eq!(
                typical_of(&[600_000, 1_200_000, 1_860_000, 2_400_000]),
                Some(26)
            );
        }

        #[test]
        fn fewer_than_three_runs_give_none() {
            assert_eq!(typical_of(&[600_000, 1_200_000]), None);
            assert_eq!(typical_of(&[]), None);
        }

        #[test]
        fn of_twenty_one_runs_the_first_to_finish_is_left_out() {
            let mut totals = vec![60_000];
            totals.extend([600_000; 10]);
            totals.extend([1_200_000; 10]);
            assert_eq!(typical_of(&totals), Some(15));
        }

        #[test]
        fn the_twenty_are_the_newest_to_finish_and_not_the_highest_issues() {
            let mut rig = Rig::new();
            finished(&mut rig, 21, Outcome::PrOpen, 3_600_000);
            for issue in 1..=11 {
                finished(&mut rig, issue, Outcome::PrOpen, 600_000);
            }
            for issue in 12..=20 {
                finished(&mut rig, issue, Outcome::PrOpen, 1_200_000);
            }
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().typical_minutes, Some(10));
        }

        #[test]
        fn the_newest_stuck_runs_take_no_place_among_the_twenty() {
            let mut rig = Rig::new();
            finished(&mut rig, 1, Outcome::PrOpen, 60_000);
            for issue in 2..=11 {
                finished(&mut rig, issue, Outcome::PrOpen, 600_000);
            }
            for issue in 12..=21 {
                finished(&mut rig, issue, Outcome::PrOpen, 1_200_000);
            }
            finished(&mut rig, 22, Outcome::Stuck, 60_000);
            finished(&mut rig, 23, Outcome::Stuck, 60_000);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().typical_minutes, Some(15));
        }

        #[test]
        fn a_stuck_or_needs_info_run_is_never_counted() {
            let mut rig = Rig::new();
            for (issue, total) in [(1, 2_400_000), (2, 3_150_000), (3, 3_660_000)] {
                finished(&mut rig, issue, Outcome::PrOpen, total);
            }
            finished(&mut rig, 4, Outcome::Stuck, 0);
            finished(&mut rig, 5, Outcome::NeedsInfo, 0);
            finished(&mut rig, 6, Outcome::Stuck, 60_000);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().typical_minutes, Some(53));
        }
    }
}

mod issues_labelled_postponed {
    use super::*;

    #[test]
    fn a_ready_issue_labelled_postponed_is_not_claimed_and_its_blockers_are_not_read() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("postponed")));
        assert!(
            !rig.hub
                .calls()
                .iter()
                .any(|args| args.iter().any(|a| a.contains("dependencies")))
        );
    }

    #[test]
    fn the_label_matches_in_any_case_and_only_as_the_whole_name() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:ready", "Postponed"]);
        rig.hub.issue(6, &["factory:ready", "postponed-later"]);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6]);
    }

    #[test]
    fn a_postponed_issue_takes_no_slot_and_is_not_counted_against_the_limit() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.hub.ready(6);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6]);
    }
}

mod up_next_says_postponed {
    use super::*;

    const POSTPONED_REASON: &str = "labelled postponed, so it is not claimed";

    fn ready_of(rig: &Rig, issue: u64) -> Waiting {
        let status = rig.status();
        status
            .ready
            .iter()
            .find(|w| w.issue == issue)
            .cloned()
            .unwrap_or_else(|| panic!("{issue} is not ready: {status:?}"))
    }

    #[test]
    fn a_ready_entry_labelled_postponed_in_any_case_says_so_and_keeps_its_reason() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.hub.issue(6, &["factory:ready", "Postponed"]);
        rig.hub.ready(7);
        rig.pass();
        for (n, postponed) in [(5, true), (6, true), (7, false)] {
            let entry = ready_of(&rig, n);
            assert_eq!(entry.postponed, postponed, "{n}: {entry:?}");
        }
        for n in [5, 6] {
            assert_eq!(ready_of(&rig, n).reason, POSTPONED_REASON);
        }
        assert_ne!(ready_of(&rig, 7).reason, POSTPONED_REASON);
    }

    #[test]
    fn a_postponed_entry_that_waits_for_another_reason_still_says_postponed() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.paused = true);
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.hub.issue(6, &["factory:ready", "postponed-later"]);
        rig.pass();
        let entry = ready_of(&rig, 5);
        assert!(entry.reason.contains("paused"), "{entry:?}");
        assert!(entry.postponed, "{entry:?}");
        assert!(!ready_of(&rig, 6).postponed);
    }
}

mod issues_labelled_priority_high {
    use super::*;

    fn rig_with_seven_labelled(label: &str) -> Rig {
        let mut rig = Rig::new();
        rig.hub.lock().search_newest_first = true;
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub.issue(7, &["factory:ready", label]);
        rig.hub.ready(9);
        rig
    }

    #[test]
    fn a_high_issue_is_claimed_before_the_older_ready_issues_of_its_project() {
        let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![7]);
    }

    #[test]
    fn a_blocked_high_issue_waits_with_its_reason_and_the_oldest_other_is_claimed() {
        let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
        rig.hub.issue(2, &[]);
        rig.hub.edit(7, |issue| issue.linked = vec![2]);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert!(
            waiting_reason(&report, 7).is_some_and(|r| r.contains("#2")),
            "{report:?}"
        );
    }

    #[test]
    fn a_postponed_high_issue_waits_as_postponed_and_the_oldest_other_is_claimed() {
        let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
        rig.hub.edit(7, |issue| issue.labels.push(POSTPONED.into()));
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert!(waiting_reason(&report, 7).is_some_and(|r| r.contains("postponed")));
    }

    #[test]
    fn a_high_issue_whose_older_run_is_gating_waits_for_it_and_the_oldest_other_is_claimed() {
        let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
        rig.fleet_settings(|f| f.max_runs = 2);
        let run = rig.run_in(7, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert_eq!(waiting_reason(&report, 7).as_deref(), Some(GATE_RUNNING));
    }

    #[test]
    fn the_label_matches_in_any_case() {
        let mut rig = rig_with_seven_labelled("Priority:High");
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![7]);
    }

    #[test]
    fn the_label_matches_only_as_the_whole_name() {
        let mut rig = rig_with_seven_labelled("priority:higher");
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn the_status_lists_the_ready_queue_in_claim_order() {
        let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
        rig.hub.issue(3, &["factory:ready", PRIORITY_HIGH]);
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.pass();
        let queue: Vec<u64> = rig.status().ready.iter().map(|w| w.issue).collect();
        assert_eq!(queue, vec![3, 7, 5, 9]);
    }
}

mod issues_blocked_by_an_open_issue {
    use super::*;

    #[test]
    fn an_issue_blocked_by_an_open_issue_is_not_claimed() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| issue.linked = vec![2]);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("#2")),
            "{report:?}"
        );
    }

    #[test]
    fn a_blocked_issue_uses_no_slot_and_the_pass_goes_on_to_the_next() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| issue.linked = vec![2]);
        rig.hub.ready(6);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6]);
    }

    #[test]
    fn with_no_slot_free_no_blockers_are_read_and_every_issue_left_is_counted() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 0);
        for n in [5, 6] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert!(
            !rig.hub
                .calls()
                .iter()
                .any(|args| args.iter().any(|a| a.contains("dependencies")))
        );
        for n in [5, 6] {
            assert_eq!(waiting_reason(&report, n).as_deref(), Some(NO_SLOT));
        }
    }

    #[test]
    fn an_issue_whose_blockers_cannot_be_read_is_not_claimed_and_the_pass_goes_on() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.fail("dependencies", 1);
        let report = rig.pass();
        assert!(report.failed.is_some());
        assert!(rig.claimed_issues().is_empty());
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }
}

mod issues_whose_depends_on_text_names_an_open_issue {
    use super::*;

    #[test]
    fn an_issue_whose_depends_on_names_an_open_issue_is_not_claimed() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| {
            issue.body = "Do it.\n\n## Depends on\n\n#2\n".into()
        });
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty());
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
            "{report:?}"
        );
    }

    #[test]
    fn an_issue_whose_depends_on_names_nothing_open_is_claimed_as_normal() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(2, |issue| issue.closed = true);
        rig.hub.edit(5, |issue| {
            issue.body = "Do it.\n\n## Depends on\n\n#2\n".into()
        });
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn an_issue_blocked_by_a_link_does_not_have_its_depends_on_read() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| issue.linked = vec![2]);
        rig.pass();
        assert!(!rig.hub.calls().iter().any(|args| {
            args.len() == 2 && args[0] == "api" && args[1] == format!("repos/{REPO}/issues/2")
        }));
    }
}

mod the_limit_said_out_loud {
    use super::*;

    #[test]
    fn issues_left_unclaimed_because_the_limit_is_reached_wait_with_why() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        for n in [5, 6, 7] {
            rig.hub.ready(n);
        }
        rig.pass();
        let ready = rig.status().ready;
        assert_eq!(
            ready
                .iter()
                .map(|w| (w.issue, w.reason.as_str()))
                .collect::<Vec<_>>(),
            vec![(6, NO_SLOT), (7, NO_SLOT)]
        );
    }
}

mod the_hand_pause {
    use super::*;

    #[test]
    fn with_the_pause_no_ready_issue_of_any_repo_is_claimed_and_one_line_says_so() {
        for fleet in [true, false] {
            let mut rig = Rig::new();
            if fleet {
                rig.fleet_settings(|f| f.paused = true);
            } else {
                rig.project_settings(|p| p.paused = true);
            }
            for n in [5, 6] {
                rig.hub.ready(n);
            }
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            for n in [5, 6] {
                assert!(
                    waiting_reason(&report, n).is_some_and(|r| r.contains("paused")),
                    "{report:?}"
                );
            }
        }
    }

    #[test]
    fn a_paused_project_claims_nothing_and_its_runs_carry_on() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        let before = rig.creates().len();
        rig.project_settings(|p| p.paused = true);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "nothing more is claimed");
        let run = RunId::new(REPO, 5, 1).unwrap();
        assert!(
            report.runs.iter().any(|(r, _)| *r == run),
            "the run is worked: {report:?}"
        );
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.starts_with("start:")),
            "its start step ran: {report:?}"
        );
        let _ = before;
    }
}

mod runs_that_are_confirmed_and_still_in_triage {
    use super::*;

    #[test]
    fn a_triage_run_is_worked_before_new_issues_are_claimed() {
        let mut rig = Rig::new();
        rig.hub.issue(3, &["factory:triage"]);
        rig.hub
            .edit(3, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.run_in(3, 1, State::Triage);
        rig.hub.ready(5);
        rig.pass();
        let names: Vec<String> = rig.creates().iter().map(|c| c.name.clone()).collect();
        assert_eq!(names, vec!["fac/3-1".to_string(), "fac/5-1".to_string()]);
    }
}

mod following_a_building_run {
    use super::*;

    pub(super) fn building_with_report(rig: &mut Rig) -> RunId {
        building_with_report_on(rig, sample(builder_machine(), 1))
    }

    pub(super) fn building_with_report_on(rig: &mut Rig, builder: Record<MachineSample>) -> RunId {
        let run = rig.run_in(5, 1, State::Building);
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("workspace-created {workspace}"),
                },
                &cause,
            )
            .unwrap();
        rig.ledger
            .write(
                &run,
                &Event::SessionLaunched {
                    thread_id: session.to_string(),
                    worktree: None,
                    branch: Some("fac/5-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Issue 5".into()),
                },
                &cause,
            )
            .unwrap();
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(builder)
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(2),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            })
            .build();
        rig.hub.issue(5, &["factory:building"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        run
    }

    #[test]
    fn a_session_that_reports_its_pull_request_has_its_gate_started_in_the_same_pass() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let report = rig.pass();
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert!(
            said.iter().any(|s| s.contains("gate")),
            "the gate step ran for the run: {report:?}"
        );
    }

    #[test]
    fn a_building_run_is_gating_in_its_status_once_its_session_reports_its_pull_request() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.pass();
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert_eq!(
            live.step, "building",
            "the label stays building through the gate"
        );
        assert!(live.gating, "{live:?}");
        assert_eq!(
            live.pr_url.as_deref(),
            Some(format!("https://github.com/{REPO}/pull/12").as_str()),
            "a live run names the pull request its session reported"
        );
    }

    #[test]
    fn a_run_whose_gate_sent_it_back_is_no_longer_gating_and_still_names_its_pull_request() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.pass();
        let gating = |rig: &Rig| {
            let status = rig.status();
            let live = status.runs.iter().find(|r| r.run == run).cloned();
            live.unwrap_or_else(|| panic!("the run is live: {status:?}"))
        };
        assert!(gating(&rig).gating, "the report puts it at its gate");
        rig.ledger
            .write(
                &run,
                &Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        rig.pass();
        let live = gating(&rig);
        assert_eq!(live.step, "building");
        assert!(
            !live.gating,
            "the session fixes what the gate sent back: {live:?}"
        );
        assert_eq!(
            live.pr_url.as_deref(),
            Some(format!("https://github.com/{REPO}/pull/12").as_str()),
            "the pull request it reported stays named"
        );
    }

    #[test]
    fn a_run_whose_pull_request_is_open_carries_its_issue_title_in_its_status() {
        let mut rig = Rig::new();
        rig.hub.issue(7, &["factory:pr-open"]);
        rig.hub
            .edit(7, |issue| issue.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(7, 1, State::PrOpen);
        rig.pass();
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert_eq!(live.step, "pr-open");
        assert_eq!(live.title, "Issue 7");
    }

    #[test]
    fn a_run_still_in_triage_is_not_gating_in_its_status() {
        let mut rig = Rig::new();
        rig.hub.issue(3, &["factory:triage"]);
        rig.hub
            .edit(3, |issue| issue.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(3, 1, State::Triage);
        rig.pass();
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert_eq!(live.step, "triage");
        assert!(!live.gating, "{live:?}");
    }
}

mod what_a_live_run_holds {
    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::runs::progress::Seen;
    use crate::wall::system_ms;

    #[test]
    fn minutes_used_adds_the_stretch_under_way_to_the_worked_time() {
        const MINUTE: u64 = 60_000;
        let seen = Seen {
            worked_ms: 10 * MINUTE,
            working_since: Some(1_000),
            ..Seen::default()
        };
        let now = 1_000 + 120 * MINUTE;
        assert_eq!(minutes_used(&seen, now, &[]), 130);
        let idle = Seen {
            worked_ms: 10 * MINUTE,
            ..Seen::default()
        };
        assert_eq!(minutes_used(&idle, now, &[]), 10);
        let two_hours = Seen {
            working_since: Some(5_000),
            ..Seen::default()
        };
        assert_eq!(minutes_used(&two_hours, 5_000 + 120 * MINUTE, &[]), 120);
        assert_eq!(
            minutes_used(&two_hours, 1_000, &[]),
            0,
            "a clock behind counts 0"
        );
    }

    #[test]
    fn a_run_building_for_an_hour_with_no_event_since_shows_about_an_hour() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
        building_with_report(&mut rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
        assert!(
            (59..=61).contains(&runs[0].minutes_used),
            "{}",
            runs[0].minutes_used
        );
    }

    mod server_error_retry {
        use super::*;

        #[test]
        fn a_wait_for_a_server_error_retry_is_left_out_of_the_minutes_used() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building"]);
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
            let run = building_with_report(&mut rig);
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - 30 * 60 * 1000));
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: "server-error-retry 7 of 12 turn 1".into(),
                    },
                    &Cause::new(CauseStep::Advance, "test"),
                )
                .unwrap();
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
            assert!(
                (29..=31).contains(&runs[0].minutes_used),
                "{}",
                runs[0].minutes_used
            );
        }
    }

    #[test]
    fn a_review_send_back_spends_no_gate_retry_in_the_live_run() {
        for (kind, used) in [("review", 0), ("command", 1)] {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building"]);
            let run = building_with_report(&mut rig);
            let cause = Cause::new(CauseStep::Start, "test");
            for event in [
                Event::StepChanged {
                    step: format!("gate-failing 1 {kind}"),
                },
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
                api_error: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            let live = runs.iter().find(|r| r.run == run).expect("the run is live");
            assert_eq!(live.gate_retries_used, used, "{kind}");
        }
    }

    #[test]
    fn the_runs_that_hold_a_slot_are_as_many_as_the_book_was_given() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.hub.issue(3, &["factory:building"]);
        rig.run_in(3, 1, State::Building);
        building_with_report(&mut rig);
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        let slots = runs.iter().filter(|r| r.holds_slot).count();
        let gates = runs.iter().filter(|r| r.holds_gate).count();
        let held = rig
            .book
            .lock()
            .held
            .get(&project_id())
            .map(|h| (h.runs, h.gates))
            .expect("the book holds the project");
        assert_eq!(slots, 2, "{runs:?}");
        assert_eq!(slots as u32, held.0, "{runs:?}");
        assert_eq!(gates as u32, held.1, "{runs:?}");
    }

    #[test]
    fn a_run_whose_gate_is_running_holds_a_gate_and_no_run_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.hub.issue(3, &["factory:building"]);
        rig.run_in(3, 1, State::Building);
        let run = super::a_reported_pull_request_cut_off_at_work::gated(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        let gated = runs.iter().find(|r| r.run == run).expect("the gated run");
        assert!(gated.holds_gate && !gated.holds_slot, "{gated:?}");
        let plain = runs.iter().find(|r| r.run != run).expect("the plain run");
        assert!(plain.holds_slot && !plain.holds_gate, "{plain:?}");
        let held = rig
            .book
            .lock()
            .held
            .get(&project_id())
            .map(|h| (h.runs, h.gates))
            .unwrap();
        assert_eq!(held, (1, 1));
    }

    #[test]
    fn a_live_run_in_pr_open_is_listed_and_holds_nothing() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.hub.issue(3, &["factory:pr-open"]);
        let open = rig.run_in(3, 1, State::PrOpen);
        rig.hub.issue(5, &["factory:building"]);
        building_with_report(&mut rig);
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        let listed = runs
            .iter()
            .find(|r| r.run == open)
            .expect("the pr-open run");
        assert_eq!(listed.step, "pr-open", "{listed:?}");
        assert!(!listed.holds_slot && !listed.holds_gate, "{listed:?}");
        let building = runs
            .iter()
            .find(|r| r.run != open)
            .expect("the building run");
        assert!(building.holds_slot, "{building:?}");
        let held = rig.book.lock().held.get(&project_id()).map(|h| h.runs);
        assert_eq!(held, Some(1), "{runs:?}");
    }
}

mod a_run_relaunching {
    use super::*;

    fn write(rig: &Rig, run: &RunId, event: &Event) {
        rig.ledger
            .write(run, event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn launched(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            &Event::SessionLaunched {
                thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                worktree: None,
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
    }

    fn is_relaunching(rig: &Rig, run: &RunId) -> bool {
        let events = rig.ledger.read(run).unwrap();
        relaunching(&read_progress(&events), &events)
    }

    #[test]
    fn is_not_a_run_whose_session_was_lost_at_the_move_to_building() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Triage);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            &Event::StateChanged {
                from: State::Triage,
                to: State::Building,
            },
        );
        assert!(!is_relaunching(&rig, &run));
    }

    #[test]
    fn is_a_run_whose_session_was_interrupted() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            &Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(1),
                branch: Some("fac/5-1".into()),
                t3_error: None,
                ended_in_pass: 1,
            },
        );
        assert!(is_relaunching(&rig, &run));
    }

    #[test]
    fn is_a_run_with_a_feedback_round_and_no_session_launched_for_it() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            &Event::FeedbackRelaunching {
                n: 1,
                branch: "fac/5-1".into(),
                items: vec!["a".into()],
                message: "fix it".into(),
            },
        );
        assert!(is_relaunching(&rig, &run));
        launched(&rig, &run);
        assert!(!is_relaunching(&rig, &run));
    }

    fn interrupted(rig: &Rig, run: &RunId, resumes: u32, relaunch: bool) {
        write(
            rig,
            run,
            &Event::SessionInterrupted {
                resumes,
                relaunch,
                run_ordinal: Some(1),
                branch: Some("fac/5-1".into()),
                t3_error: None,
                ended_in_pass: 1,
            },
        );
    }

    fn step(rig: &Rig, run: &RunId, text: &str) {
        write(rig, run, &Event::StepChanged { step: text.into() });
    }

    #[test]
    fn is_not_a_run_whose_interruption_was_resumed() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        interrupted(&rig, &run, 1, false);
        assert!(is_relaunching(&rig, &run));
        step(&rig, &run, "interruption-sent 1");
        assert!(!is_relaunching(&rig, &run));
    }

    #[test]
    fn is_a_run_with_a_relaunch_decided_until_the_session_is_launched() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        interrupted(&rig, &run, 1, true);
        assert!(is_relaunching(&rig, &run));
        launched(&rig, &run);
        assert!(!is_relaunching(&rig, &run));
        interrupted(&rig, &run, 2, false);
        assert!(is_relaunching(&rig, &run));
        launched(&rig, &run);
        assert!(!is_relaunching(&rig, &run));
    }

    #[test]
    fn is_a_run_rate_limited_until_its_resume_is_sent() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            &Event::SessionRateLimited {
                run_ordinal: 1,
                branch: Some("fac/5-1".into()),
                resumes: 1,
                model: None,
            },
        );
        assert!(is_relaunching(&rig, &run));
        step(&rig, &run, "rate-limited-sent 1");
        assert!(!is_relaunching(&rig, &run));
    }

    #[test]
    fn is_a_run_with_a_regate_relaunch_and_no_launch_after_it() {
        let rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            &Event::RegateRelaunching {
                attempt: 1,
                branch: "fac/5-1".into(),
                message: "fix it".into(),
            },
        );
        assert!(is_relaunching(&rig, &run));
        launched(&rig, &run);
        assert!(!is_relaunching(&rig, &run));
    }

    #[test]
    fn is_listed_so_by_a_pass_for_a_run_owed_a_session_only() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.hub.issue(3, &["factory:building"]);
        let plain = rig.run_in(3, 1, State::Building);
        rig.hub.issue(5, &["factory:building"]);
        let owed = rig.run_in(5, 1, State::Building);
        launched(&rig, &owed);
        write(
            &rig,
            &owed,
            &Event::FeedbackRelaunching {
                n: 1,
                branch: "fac/5-1".into(),
                items: vec!["a".into()],
                message: "fix it".into(),
            },
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        let owed = runs.iter().find(|r| r.run == owed).expect("the owed run");
        assert!(owed.relaunching, "{runs:?}");
        let plain = runs.iter().find(|r| r.run == plain).expect("the plain run");
        assert!(!plain.relaunching, "{runs:?}");
    }
}

mod a_reported_pull_request_cut_off_at_work {
    use std::time::Duration;

    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::runs::progress::{Seen, UNREACHABLE_FOR};

    fn gate_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x6a7))
    }

    pub(super) fn gated(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_create(Ok(gate_workspace()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(seen(rig, &run).pr_reported, "{report:?}");
        assert!(
            gating::gate_running(&rig.ledger.read(&run).unwrap()),
            "{report:?}"
        );
        run
    }

    fn away(rig: &mut Rig, span: Duration, prompts: u64) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        rig.view = StoreView::builder()
            .online(me())
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .workspace(workspace_record(
                builder_machine(),
                gate_workspace(),
                "fac/5-1-g1",
            ))
            .session(
                session_record(
                    builder_machine(),
                    session,
                    workspace,
                    SessionState::Unreachable,
                )
                .at(3),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts,
                question: false,
            })
            .unreachable(builder_machine(), span)
            .build();
    }

    fn seen(rig: &Rig, run: &RunId) -> Seen {
        read_progress(&rig.ledger.read(run).unwrap())
    }

    fn interruptions(rig: &Rig, run: &RunId) -> usize {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter(|event| event.event == "session_interrupted")
            .count()
    }

    fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, s)| s.clone())
            .collect()
    }

    #[test]
    fn is_interrupted_at_15_minutes_with_its_gate_in_flight_marked_could_not_run() {
        let mut rig = Rig::new();
        let run = gated(&mut rig);
        away(&mut rig, UNREACHABLE_FOR, 2);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(
            said.iter().any(|s| s.starts_with("resume: Archiving")),
            "{said:?}"
        );
        assert_eq!(interruptions(&rig, &run), 1);
        let events = rig.ledger.read(&run).unwrap();
        assert!(!gating::gate_running(&events));
        assert!(
            events.iter().any(|event| {
                event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("gate-could-not-run "))
            }),
            "the gate in flight could not run"
        );
        rig.view = fleet();
        rig.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(
            said.iter()
                .any(|s| s.starts_with("resume: ") && !s.contains("Archiving")),
            "{said:?}"
        );
        assert!(
            rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
            "the resume workspace is asked for: {:?}",
            rig.creates()
        );
    }

    #[test]
    fn a_resume_placed_on_the_builder_holds_it_against_another_project_s_claims() {
        let mut rig = Rig::new();
        rig.shared.limits.insert(builder_machine(), limits(1));
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        gated(&mut rig);
        away(&mut rig, UNREACHABLE_FOR, 2);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.view = fleet();
        rig.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
            "the resume workspace is asked for: {:?}",
            rig.creates()
        );
        let mut other = Rig::new();
        other.project.id = other_project();
        other.shared = rig.shared.clone();
        other.book = rig.book.clone();
        other.hub.ready(7);
        let theirs = other.pass();
        assert!(other.claimed_issues().is_empty(), "{theirs:?}");
        let reason = waiting_reason(&theirs, 7).unwrap_or_default();
        assert!(
            reason.starts_with("no machine can take it now")
                && reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn records_nothing_and_stays_building_short_of_15_minutes() {
        let mut rig = Rig::new();
        let run = gated(&mut rig);
        away(&mut rig, UNREACHABLE_FOR - Duration::from_secs(1), 2);
        let before = rig.ledger.read(&run).unwrap().len();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(said, vec!["gate: NotReady".to_string()], "{report:?}");
        assert_eq!(interruptions(&rig, &run), 0);
        assert_eq!(seen(&rig, &run).state, Some(State::Building));
        assert!(gating::gate_running(&rig.ledger.read(&run).unwrap()));
        assert_eq!(rig.ledger.read(&run).unwrap().len(), before, "{report:?}");
    }

    #[test]
    fn a_session_at_rest_when_last_seen_keeps_going_to_the_gate() {
        let mut rig = Rig::new();
        let run = gated(&mut rig);
        away(&mut rig, UNREACHABLE_FOR, 1);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(interruptions(&rig, &run), 0);
        let said = said_of(&report, &run);
        assert!(said.iter().any(|s| s.starts_with("gate: ")), "{said:?}");
        assert!(!said.iter().any(|s| s.starts_with("resume: ")), "{said:?}");
    }
}

mod a_gate_no_machine_can_take {
    use super::following_a_building_run::building_with_report_on;
    use super::*;

    fn ready_for_its_gate_on(change: impl FnOnce(&mut MachineSample)) -> (Vec<String>, Vec<RunId>) {
        let mut rig = Rig::new();
        let run = building_with_report_on(&mut rig, sample(builder_machine(), 1).with(change));
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s.clone())
            .collect();
        (said, rig.status().gate_infra)
    }

    #[test]
    fn only_busy_it_waits_and_raises_no_gate_infra() {
        let (said, gate_infra) = ready_for_its_gate_on(|s| s.load_per_core = 5.0);
        assert!(said.iter().any(|s| s.contains("gate: Waiting")), "{said:?}");
        assert!(gate_infra.is_empty(), "{gate_infra:?}");
    }

    #[test]
    fn over_its_disk_limit_it_could_not_run_and_raises_gate_infra() {
        let (said, gate_infra) = ready_for_its_gate_on(|s| s.free_data_volume = Bytes(1));
        assert!(
            said.iter().any(|s| s.contains("gate: BackingOff")),
            "{said:?}"
        );
        assert_eq!(gate_infra.len(), 1, "{gate_infra:?}");
    }

    mod run_notes_and_gate_detail {
        use super::super::following_a_building_run::building_with_report_on;
        use super::super::*;

        fn ready_for_its_gate(change: impl FnOnce(&mut MachineSample)) -> (Rig, RunId) {
            let mut rig = Rig::new();
            let run = building_with_report_on(&mut rig, sample(builder_machine(), 1).with(change));
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
                api_error: None,
            }));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            (rig, run)
        }

        fn live(rig: &Rig, run: &RunId) -> foundry_proto::factory::LiveRun {
            rig.status()
                .runs
                .into_iter()
                .find(|live| &live.run == run)
                .expect("the run is live")
        }

        #[test]
        fn a_gate_that_waits_puts_its_reason_on_the_live_run() {
            let (rig, run) = ready_for_its_gate(|s| s.load_per_core = 5.0);
            let note = live(&rig, &run).note.unwrap_or_default();
            assert!(!note.is_empty(), "the wait is noted");
            assert!(note.chars().count() <= 200, "{note}");
        }

        #[test]
        fn a_gate_that_could_not_run_lists_its_reason_failures_and_passes_left() {
            let (rig, run) = ready_for_its_gate(|s| s.free_data_volume = Bytes(1));
            let status = rig.status();
            assert_eq!(status.gate_infra, vec![run.clone()]);
            assert_eq!(status.gate_infra_detail.len(), 1, "{status:?}");
            let detail = &status.gate_infra_detail[0];
            assert_eq!(detail.run, run);
            assert!(!detail.reason.is_empty(), "{detail:?}");
            assert!(detail.failures >= 1, "{detail:?}");
            assert!(detail.passes_left >= 1, "{detail:?}");
        }

        #[test]
        fn a_live_run_carries_its_run_limit_in_minutes() {
            let (rig, run) = ready_for_its_gate(|s| s.load_per_core = 5.0);
            let minutes = crate::factory::config::parse(CONFIG)
                .map(|config| config.limits.minutes)
                .ok();
            assert!(minutes.is_some_and(|m| m > 0));
            assert_eq!(live(&rig, &run).limits_minutes, minutes);
        }
    }
}

mod a_comment_made_while_the_gate_waits {
    use std::sync::atomic::AtomicU64;

    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::github::read::{Activity, Comment};
    use crate::wall::system_ms;

    struct Honouring {
        hub: Arc<Hub>,
        comments: Mutex<Vec<Comment>>,
    }

    impl Honouring {
        fn hub(&self) -> &Hub {
            &self.hub
        }
    }

    impl crate::factory::github::Tracker for Honouring {
        crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, open_blockers, text_blockers, pull_request, pull_request_text, open_pull_requests_on_head, open_pull_requests_closing, checks, pull_request_files, actions_checks, default_branch, branch_tip, file_at, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, merge_pull_request, put_file, open_pull_request);

        fn mark_pr_ready(
            &self,
            _: &str,
            _: u64,
        ) -> Result<(), crate::factory::github::TrackerError> {
            Ok(())
        }

        fn mark_pr_draft(
            &self,
            _: &str,
            _: u64,
        ) -> Result<(), crate::factory::github::TrackerError> {
            Ok(())
        }

        fn pr_feedback(
            &self,
            _: &str,
            _: u64,
            since: &str,
            floor: &str,
            _: &[String],
        ) -> Result<Vec<crate::factory::github::read::Feedback>, crate::factory::github::TrackerError>
        {
            assert!(!since.is_empty() && !floor.is_empty());
            Ok(vec![])
        }

        fn activity_since(
            &self,
            _: &str,
            _: u64,
            since: &str,
            _: &[String],
        ) -> Result<Activity, crate::factory::github::TrackerError> {
            let comments = self
                .comments
                .lock()
                .unwrap()
                .iter()
                .filter(|comment| comment.created_at.as_str() > since)
                .cloned()
                .collect();
            Ok(Activity {
                comments,
                body_edit: None,
                dropped: vec![],
            })
        }
    }

    impl crate::factory::github::Commenting for Honouring {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    fn pass_with(rig: &mut Rig, tracker: &Honouring) -> PassReport {
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &rig.book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        run(&world, &mut rig.memo)
    }

    fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, s)| s.clone())
            .collect()
    }

    fn github_time(ms: u64) -> String {
        let text = crate::factory::ledger::format_ts(ms);
        format!("{}Z", &text[..19])
    }

    fn write_at(rig: &Rig, run: &RunId, event: Event) {
        rig.ledger
            .write(run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn events_named(rig: &Rig, run: &RunId, name: &str) -> Vec<serde_json::Value> {
        rig.store
            .lock()
            .unwrap()
            .run_events(run)
            .unwrap()
            .into_iter()
            .filter(|event| event.event == name)
            .map(|event| event.data)
            .collect()
    }

    fn assert_not_forwarded(rig: &Rig, run: &RunId) {
        assert!(events_named(rig, run, "comment_forwarded").is_empty());
        let steps: Vec<String> = events_named(rig, run, "step_changed")
            .iter()
            .filter_map(|data| data["step"].as_str().map(str::to_owned))
            .collect();
        assert!(
            !steps.iter().any(|step| step.contains("forward-comment")),
            "{steps:?}"
        );
    }

    #[test]
    fn is_read_by_the_first_pr_open_read_once_the_gate_has_passed() {
        let t0 = system_ms();
        let now = Arc::new(AtomicU64::new(t0));
        let mut rig = Rig::new();
        let wall = now.clone();
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(move || wall.load(Ordering::SeqCst)));
        rig.fleet_settings(|f| f.max_gates = 1);
        rig.book.seed(
            other_project(),
            Held {
                runs: 0,
                gates: 1,
                ..Held::default()
            },
        );
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let tracker = Honouring {
            hub: rig.hub.clone(),
            comments: Mutex::new(Vec::new()),
        };

        now.store(t0 + 10_000, Ordering::SeqCst);
        let report = pass_with(&mut rig, &tracker);
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            said_of(&report, &run)
                .iter()
                .any(|s| s.contains("gate: Queued")),
            "{report:?}"
        );
        assert_eq!(events_named(&rig, &run, "pr_opened").len(), 1);

        let comment_at = t0 + 40_000;
        tracker.comments.lock().unwrap().push(Comment {
            id: "9001".into(),
            author: "tom".into(),
            created_at: github_time(comment_at),
            body: "please use a better name".into(),
        });
        rig.hub
            .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(crate::factory::pass::SNAPSHOT_EVERY);
        now.store(t0 + 50_000, Ordering::SeqCst);
        let report = pass_with(&mut rig, &tracker);
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            said_of(&report, &run)
                .iter()
                .any(|s| s.contains("gate: Queued")),
            "{report:?}"
        );
        assert_not_forwarded(&rig, &run);

        rig.book.seed(
            other_project(),
            Held {
                runs: 0,
                gates: 0,
                ..Held::default()
            },
        );
        now.store(t0 + 90_000, Ordering::SeqCst);
        let report = pass_with(&mut rig, &tracker);
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(
            said.iter()
                .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
            "{report:?}"
        );
        assert_not_forwarded(&rig, &run);

        now.store(t0 + 95_000, Ordering::SeqCst);
        write_at(
            &rig,
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 1000,
            },
        );
        now.store(t0 + 100_000, Ordering::SeqCst);
        for step in [
            format!("gate-passed {SHA} 1"),
            "gate-archiving 1".to_string(),
            "gate-archived 1".to_string(),
            "build-session-ended".to_string(),
            "build-archiving".to_string(),
            "build-archived".to_string(),
            "gate-results-posted".to_string(),
        ] {
            write_at(&rig, &run, Event::StepChanged { step });
        }
        write_at(
            &rig,
            &run,
            Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            },
        );
        rig.hub
            .edit(5, |issue| issue.labels = vec!["factory:pr-open".into()]);

        now.store(t0 + 110_000, Ordering::SeqCst);
        let report = pass_with(&mut rig, &tracker);
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            said_of(&report, &run)
                .iter()
                .any(|s| s.starts_with("feedback: Decided")),
            "{report:?}"
        );
        let decisions = events_named(&rig, &run, "feedback_relaunching");
        assert!(!decisions.is_empty(), "{report:?}");
        for decision in &decisions {
            assert_eq!(decision["items"], serde_json::json!(["issue-comment:9001"]));
        }
    }
}

mod the_fleets_gate_slots {
    use super::following_a_building_run::building_with_report;
    use super::*;

    fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, s)| s.clone())
            .collect()
    }

    fn ready_for_its_gate_while_another_project_holds(others: u32) -> Vec<String> {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_gates = 1);
        rig.book.seed(
            other_project(),
            Held {
                runs: 0,
                gates: others,
                ..Held::default()
            },
        );
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        said_of(&report, &run)
    }

    #[test]
    fn a_run_ready_for_its_gate_waits_while_another_project_holds_every_gate_slot() {
        let held = ready_for_its_gate_while_another_project_holds(1);
        assert!(
            held.iter().any(|s| s.contains("gate: Queued")),
            "the fleet's one gate slot is another project's: {held:?}"
        );
        let free = ready_for_its_gate_while_another_project_holds(0);
        assert!(
            free.iter()
                .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
            "with the slot free the gate is placed: {free:?}"
        );
    }

    #[test]
    fn two_projects_never_both_take_the_last_gate_slot() {
        let book = Book::default();
        let a = book.ticket(project_id());
        let b = book.ticket(other_project());
        assert!(book.begin(
            a,
            Held {
                runs: 0,
                gates: 0,
                ..Held::default()
            },
        ));
        assert!(book.begin(
            b,
            Held {
                runs: 0,
                gates: 1,
                ..Held::default()
            },
        ));
        assert!(book.take_gate(a, 2, None));
        assert!(!book.take_gate(b, 2, None), "the fleet holds 2 of 2");
        assert!(
            !book.take_gate(a, 2, None),
            "nor the project that took the last"
        );
        book.give_gate(a);
        assert!(
            book.take_gate(b, 2, None),
            "a gate given back is free again"
        );
        book.forget(project_id());
        assert!(
            !book.take_gate(a, 5, None),
            "a pass of a forgotten project takes none"
        );
    }
}

mod orphans {
    use super::*;

    #[test]
    fn a_machine_heard_from_again_has_the_orphans_of_a_run_archived() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &cause,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        let orphan = WorkspaceId(uuid::Uuid::from_u128(0x99));
        let with = |online: bool| {
            let mut view = StoreView::builder().online(me());
            if online {
                view = view.online(builder_machine());
            }
            view.workspace(workspace_record(builder_machine(), orphan, "fac/5-1"))
                .build()
        };
        rig.view = with(false);
        rig.pass();
        rig.view = with(true);
        let report = rig.pass();
        assert_eq!(report.archived, vec![orphan]);
        assert!(
            rig.worker
                .inner
                .calls()
                .contains(&Call::Archive { workspace: orphan })
        );
    }
}

mod the_status {
    use super::*;

    #[test]
    fn a_holding_status_is_written_each_pass_with_a_pass_count_that_only_rises() {
        let mut rig = Rig::new();
        rig.pass();
        let first = rig.status();
        assert!(first.holds);
        assert_eq!(first.generation, 1);
        rig.pass();
        assert!(rig.status().pass > first.pass);
        rig.memo = Memo::default();
        rig.pass();
        assert!(rig.status().pass > first.pass + 1);
    }

    #[test]
    fn the_status_names_the_live_runs_and_the_ready_queue() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub.ready(6);
        rig.pass();
        let status = rig.status();
        assert_eq!(
            status
                .runs
                .iter()
                .map(|r| r.run.clone())
                .collect::<Vec<_>>(),
            vec![RunId::new(REPO, 5, 1).unwrap()]
        );
        assert_eq!(status.ready.len(), 1);
        assert_eq!(status.ready[0].issue, 6);
    }
}

mod claiming_new_issues_more {
    use super::*;

    #[test]
    fn a_building_run_whose_pull_request_waits_for_the_gate_uses_no_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.issue(3, &["factory:building"]);
        let run = rig.run_in(3, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                &Cause::new(CauseStep::Advance, "test"),
            )
            .unwrap();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_failed_start_is_an_error_line_and_the_next_issue_is_tried() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.ready(6);
        rig.worker
            .inner
            .on_create(Err(WorkerError::Failed("disk full".into())));
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 6]);
        let first = RunId::new(REPO, 5, 1).unwrap();
        assert!(
            report.runs.iter().any(|(r, said)| *r == first
                && said.contains("claimed")
                && said.contains("disk full")),
            "the worker's error is on the run's line: {report:?}"
        );
    }
}

mod claims_that_have_no_run_in_the_ledger_more {
    use super::*;

    fn claimed_on_github(rig: &Rig, issue: u64, attempt: u32) -> RunId {
        let run = RunId::new(REPO, issue, attempt).unwrap();
        rig.hub.issue(issue, &["factory:triage"]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            issue,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        run
    }

    fn names(rig: &Rig) -> Vec<String> {
        rig.creates().iter().map(|c| c.name.clone()).collect()
    }

    #[test]
    fn a_triage_issue_that_has_an_unfinished_run_is_resumed_by_the_run_step_alone() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Triage);
        let report = rig.pass();
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert_eq!(said.len(), 1, "{report:?}");
        assert!(said[0].starts_with("start:"), "{report:?}");
        assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
    }

    #[test]
    fn a_triage_issue_whose_only_run_is_not_confirmed_is_resumed_again() {
        let mut rig = Rig::new();
        let run = claimed_on_github(&rig, 5, 1);
        rig.ledger
            .write(
                &run,
                &Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let report = rig.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.starts_with("carried on")),
            "{report:?}"
        );
    }

    #[test]
    fn a_run_that_is_not_confirmed_takes_no_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = RunId::new(REPO, 3, 1).unwrap();
        rig.ledger
            .write(
                &run,
                &Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_triage_issue_with_no_run_is_resumed_even_when_every_slot_is_taken() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 0);
        claimed_on_github(&rig, 5, 1);
        rig.pass();
        assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
    }

    #[test]
    fn a_triage_issue_is_resumed_before_new_issues_are_claimed() {
        let mut rig = Rig::new();
        claimed_on_github(&rig, 5, 1);
        rig.hub.ready(3);
        rig.pass();
        assert_eq!(
            names(&rig),
            vec!["fac/5-1".to_string(), "fac/3-1".to_string()]
        );
    }

    #[test]
    fn a_triage_issue_that_start_leaves_alone_or_fails_on_is_said_so() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:triage"]);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.view = StoreView::builder()
            .online(me())
            .workspace(workspace_record(
                builder_machine(),
                WorkspaceId(uuid::Uuid::from_u128(0x77)),
                "fac/5-1",
            ))
            .build();
        let report = rig.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("Skipped")),
            "{report:?}"
        );
        assert!(report.foreign.is_empty());
    }

    #[test]
    fn triage_issues_that_cannot_be_listed_are_an_error_and_the_others_go_on() {
        let mut rig = Rig::new();
        claimed_on_github(&rig, 5, 1);
        rig.hub.fail("factory:triage", 1);
        let report = rig.pass();
        assert!(report.failed.is_some());
        assert!(rig.creates().is_empty());
        rig.pass();
        assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
    }

    #[test]
    fn a_repo_whose_config_is_broken_has_its_triage_issues_left_alone() {
        let mut rig = Rig::new();
        rig.hub.lock().config = "factory: [not, a, map]\n".into();
        claimed_on_github(&rig, 5, 1);
        rig.pass();
        assert!(rig.creates().is_empty());
        assert!(
            !rig.hub
                .calls()
                .iter()
                .any(|args| args.iter().any(|a| a.contains("/comments")))
        );
    }
}

mod issues_labelled_postponed_more {
    use super::*;

    #[test]
    fn the_same_issue_without_the_label_is_claimed() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_building_run_on_an_issue_that_is_now_postponed_goes_on_as_before() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building", "postponed"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Building);
        let report = rig.pass();
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert_eq!(said.len(), 1, "{report:?}");
        assert!(!said[0].contains("postponed"), "{report:?}");
    }

    #[test]
    fn while_claims_are_paused_a_postponed_issue_gets_no_line_and_no_event_of_its_own() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.paused = true);
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("claims are paused for the fleet")
        );
    }
}

mod pool_pressure {
    use super::following_a_building_run::building_with_report;
    use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
        pass_reviewed, reviewed_pr_open,
    };
    use super::*;
    use crate::factory::worker::HostState;

    const DEPENDS_ON_2: &str = "Do it.\n\n## Depends on\n\n#2\n";

    fn spent() -> Pool {
        Pool::Spent {
            horizon: Some(Duration::from_secs(90 * 60)),
            no_accounts: false,
        }
    }

    fn deferring(pool: Pool) -> Rig {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
        rig.pool = pool;
        rig
    }

    fn held_reason(report: &PassReport, issue: u64) -> String {
        waiting_reason(report, issue).unwrap_or_default()
    }

    fn writes_naming(rig: &Rig, issue: u64) -> Vec<String> {
        rig.hub
            .writes()
            .into_iter()
            .filter(|w| w.contains(&format!("issues/{issue}")))
            .collect()
    }

    fn dependency_reads(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("dependencies")))
            .count()
    }

    fn held_runs(runs: u32) -> Held {
        Held {
            runs,
            gates: 0,
            ..Held::default()
        }
    }

    fn rival_rig(x: &mut Rig) -> Rig {
        x.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        y.book = x.book.clone();
        y
    }

    #[test]
    fn a_priority_high_issue_is_claimed_and_a_plain_one_waits_with_the_pools_reason() {
        let mut rig = deferring(spent());
        rig.hub.ready(5);
        rig.hub.issue(7, &["factory:ready", PRIORITY_HIGH]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![7]);
        let why = held_reason(&report, 5);
        assert!(
            why.starts_with("the model pool is spent; capacity expected around "),
            "{why}"
        );
        assert!(
            why.ends_with("(defer_bulk holds issues without priority:high)"),
            "{why}"
        );
        assert_eq!(writes_naming(&rig, 5), Vec::<String>::new());
        assert!(
            rig.creates().iter().all(|c| !c.name.contains("fac/5-")),
            "{:?}",
            rig.creates()
        );
        assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
    }

    #[test]
    fn a_held_issue_is_written_to_nowhere_and_no_workspace_is_asked_for() {
        let mut rig = deferring(spent());
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert!(rig.creates().is_empty());
        assert!(report.claimed.is_empty());
        assert!(held_reason(&report, 5).contains("model pool is spent"));
        let shown = rig.status().ready;
        assert_eq!(shown.len(), 1);
        assert!(shown[0].reason.contains("model pool is spent"));
    }

    #[test]
    fn the_reason_names_the_time_in_the_zone_and_from_the_wall_time_the_pass_was_given() {
        let mut rig = deferring(spent());
        rig.zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(10));
        let wall = "2026-12-05T12:30:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond() as u64;
        rig.ledger = rig.ledger.with_wall(Arc::new(move || wall));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(
                "the model pool is spent; capacity expected around 00:00 (defer_bulk holds \
                 issues without priority:high)"
            )
        );
        let line = rig.status().pool.expect("a pool line");
        assert_eq!(line.horizon.as_deref(), Some("2026-12-05T14:00:00Z"));
    }

    #[test]
    fn the_pool_is_read_once_a_pass_and_the_status_line_is_that_reading() {
        let mut rig = deferring(Pool::NoGateway);
        rig.pool_view = Some(Arc::new(FlipsToFree(AtomicUsize::new(0))));
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(held_reason(&report, 5).contains("model pool is spent"));
        assert_eq!(
            rig.status().pool.map(|line| line.state),
            Some(PoolState::Spent)
        );
    }

    #[test]
    fn a_pass_that_fails_before_the_claims_still_shows_the_pool_it_reads_for_the_status() {
        let mut rig = deferring(spent());
        rig.hub.ready(5);
        rig.hub.fail("git/ref/heads/main", 1);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        let status = rig.status();
        assert!(status.holds);
        assert_eq!(status.pool.map(|line| line.state), Some(PoolState::Spent));
    }

    #[test]
    fn a_pool_with_no_enabled_accounts_holds_with_its_own_reason() {
        let mut rig = deferring(Pool::Spent {
            horizon: None,
            no_accounts: true,
        });
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(
                "the gateway has no enabled accounts (defer_bulk holds issues without \
                 priority:high)"
            )
        );
    }

    #[test]
    fn under_ignore_a_spent_pool_holds_nothing_back() {
        let mut rig = Rig::new();
        rig.pool = spent();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_held_issue_does_not_make_the_project_wait_in_the_book() {
        let mut rig = deferring(spent());
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.book.seed(other_project(), held_runs(1));
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(held_reason(&report, 5).contains("model pool is spent"));
        assert_eq!(rig.book.waiting_pass(project_id()), None, "{report:?}");

        let mut free = deferring(Pool::Free);
        free.fleet_settings(|f| f.max_runs = 1);
        free.book.seed(other_project(), held_runs(1));
        free.hub.ready(5);
        let report = free.pass();
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(free.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn a_held_issue_with_no_machine_free_does_not_make_the_project_wait_either() {
        let mut rig = deferring(spent());
        rig.view = StoreView::builder().online(me()).build();
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(held_reason(&report, 5).contains("model pool is spent"));
        assert_eq!(rig.book.waiting_pass(project_id()), None, "{report:?}");

        let mut free = deferring(Pool::Free);
        free.view = StoreView::builder().online(me()).build();
        free.hub.ready(5);
        let report = free.pass();
        assert!(held_reason(&report, 5).contains("no machine"), "{report:?}");
        assert!(free.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn another_projects_claim_gets_the_machine_a_held_project_does_not_keep() {
        let mut x = deferring(spent());
        let mut y = rival_rig(&mut x);
        x.hub.ready(9);
        y.hub.ready(5);
        let report = x.pass();
        assert!(held_reason(&report, 9).contains("model pool is spent"));
        assert_eq!(x.book.waiting_pass(project_id()), None);
        let report = y.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(y.claimed_issues(), vec![5]);
        assert_eq!(waiting_reason(&report, 5), None, "{report:?}");
    }

    #[test]
    fn a_postponed_issue_shows_postponed_and_not_the_pools_reason() {
        let mut rig = deferring(spent());
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("labelled postponed, so it is not claimed")
        );
    }

    #[test]
    fn a_held_issue_with_a_kept_blocked_verdict_shows_its_blocked_by_text_and_reads_nothing() {
        let mut rig = deferring(Pool::Free);
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
        let report = rig.pass();
        assert!(held_reason(&report, 5).contains("Depends on"), "{report:?}");
        let reads = dependency_reads(&rig);
        assert!(reads > 0);

        rig.pool = spent();
        rig.clock.advance(Duration::from_secs(29));
        let report = rig.pass();
        assert!(held_reason(&report, 5).contains("Depends on"), "{report:?}");
        assert_eq!(dependency_reads(&rig), reads);
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    }

    #[test]
    fn a_held_issue_with_no_kept_verdict_shows_the_pools_reason_and_reads_no_blockers() {
        let mut rig = deferring(spent());
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
        let report = rig.pass();
        assert!(
            held_reason(&report, 5).contains("model pool is spent"),
            "{report:?}"
        );
        assert_eq!(dependency_reads(&rig), 0, "{:?}", rig.hub.calls());
    }

    #[test]
    fn it_is_claimed_once_the_pool_is_free_again() {
        let mut rig = deferring(spent());
        rig.hub.ready(5);
        rig.pass();
        assert!(rig.claimed_issues().is_empty());
        rig.pool = Pool::Free;
        rig.clock.advance(Duration::from_secs(10));
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn an_unknown_pool_claims_every_issue_a_free_slot_allows() {
        let mut rig = deferring(Pool::Unknown {
            reason: "the gateway does not answer".into(),
        });
        for n in [5, 6, 7] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
    }

    #[test]
    fn no_gateway_claims_as_before_under_defer_bulk() {
        let mut rig = deferring(Pool::NoGateway);
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    fn on_vims(pool: Pool) -> Rig {
        let mut rig = deferring(pool);
        super::overflow::overflowing(&mut rig);
        rig
    }

    #[test]
    fn a_vims_projects_plain_issue_waits_on_a_spent_pool_with_no_room_call_and_its_high_one_is_claimed()
     {
        let mut rig = on_vims(spent());
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(held_reason(&report, 5).contains("model pool is spent"));
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert!(rig.worker.inner.rooms().is_empty());
        assert_eq!(rig.book.waiting_pass(project_id()), None);

        let mut rig = on_vims(spent());
        rig.hub.issue(7, &["factory:ready", PRIORITY_HIGH]);
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![7]);
        assert_eq!(rig.worker.inner.rooms(), [false]);
    }

    #[test]
    fn a_vims_project_is_claimed_as_usual_on_a_free_pool() {
        let mut rig = on_vims(Pool::Free);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
    }

    #[test]
    fn a_feedback_round_goes_ahead_with_a_spent_pool_and_the_ready_issue_still_waits() {
        let mut rig = deferring(spent());
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.ready(5);
        let report = pass_reviewed(&mut rig);
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.starts_with("feedback: Decided")),
            "{report:?}"
        );
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(held_reason(&report, 5).contains("model pool is spent"));
    }

    #[test]
    fn a_gate_goes_ahead_with_a_spent_pool() {
        let mut rig = deferring(spent());
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert!(
            said.iter()
                .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
            "{said:?}"
        );
    }

    #[test]
    fn a_resume_goes_ahead_with_a_spent_pool_even_with_every_slot_taken() {
        let mut rig = deferring(spent());
        rig.fleet_settings(|f| f.max_runs = 0);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.pass();
        assert_eq!(
            rig.creates()
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>(),
            vec!["fac/5-1".to_string()]
        );
    }

    #[test]
    fn the_status_carries_the_pool_line_under_either_setting() {
        for mode in [PoolMode::Ignore, PoolMode::DeferBulk] {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.pool = mode);
            rig.pool = spent();
            rig.hub.ready(5);
            rig.pass();
            let line = rig.status().pool.expect("a pool line");
            assert_eq!(line.state, PoolState::Spent, "{mode:?}");
            assert!(line.horizon.is_some(), "{line:?}");
            assert_eq!(line.reason, None);
        }
    }

    #[test]
    fn the_status_line_follows_each_pool_and_is_none_with_no_gateway() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.status().pool, None);

        rig.pool = Pool::Free;
        rig.pass();
        assert_eq!(
            rig.status().pool.map(|line| line.state),
            Some(PoolState::Free)
        );

        rig.pool = Pool::Spent {
            horizon: None,
            no_accounts: true,
        };
        rig.pass();
        assert_eq!(
            rig.status().pool.map(|line| line.state),
            Some(PoolState::NoAccounts)
        );

        rig.pool = Pool::Unknown {
            reason: "the gateway does not answer".into(),
        };
        rig.pass();
        let line = rig.status().pool.expect("a pool line");
        assert_eq!(line.state, PoolState::Unknown);
        assert_eq!(line.reason.as_deref(), Some("the gateway does not answer"));
    }

    #[test]
    fn a_machine_that_does_not_hold_the_lease_writes_no_pool_line() {
        let mut rig = Rig::new();
        rig.pool = spent();
        rig.lease = LeaseState::HeldBy {
            machine: builder_machine(),
            generation: 4,
        };
        rig.guard = Box::new(Lost);
        rig.pass();
        assert!(!rig.status().holds);
        assert_eq!(rig.status().pool, None);
    }

    #[test]
    fn a_vims_step_that_waits_leaves_the_pools_reason_on_a_plain_issue() {
        let mut rig = on_vims(spent());
        rig.hub.ready(5);
        rig.worker.inner.on_host_state(Some(HostState {
            waits: Some("QUOTA_EXCEEDED".into()),
            ..HostState::default()
        }));
        let report = rig.pass();
        assert!(
            held_reason(&report, 5).contains("model pool is spent"),
            "{report:?}"
        );
        assert!(rig.worker.inner.rooms().is_empty());
    }
}

mod stuck_rounds {
    use std::sync::atomic::AtomicU64;

    use super::*;
    use crate::factory::ledger::events::Outcome;

    const T0: u64 = 1_800_000_000_000;
    const HOUR: u64 = 3_600_000;

    #[derive(Clone, Copy, PartialEq)]
    enum How {
        Stuck,
        NeedsInfo,
        PrOpen,
    }

    fn walled() -> (Rig, Arc<AtomicU64>) {
        let rig = Rig::new();
        let wall = Arc::new(AtomicU64::new(T0));
        let mut rig = rig;
        let read = wall.clone();
        rig.ledger = rig
            .ledger
            .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        (rig, wall)
    }

    fn config(rounds: &str, hours: Option<&str>) -> String {
        let hours = hours.map_or(String::new(), |h| format!(", stuck_window_hours: {h}"));
        CONFIG.replace(
            "interruption_resumes: 2 }",
            &format!("interruption_resumes: 2, stuck_rounds: {rounds}{hours} }}"),
        )
    }

    fn capped(rounds: u64) -> (Rig, Arc<AtomicU64>) {
        let (rig, wall) = walled();
        rig.hub.lock().config = config(&rounds.to_string(), None);
        (rig, wall)
    }

    fn utc(ms: u64) -> String {
        jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap())
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    fn held(count: usize, rounds: u64, from_ms: u64) -> String {
        format!(
            "held: {count} stuck endings in the last 24 hours (cap {rounds}); eligible from {}",
            utc(from_ms)
        )
    }

    fn never(count: usize, rounds: u64) -> String {
        format!(
            "held: {count} stuck endings in the last 24 hours (cap {rounds}); does not age out under the present settings"
        )
    }

    fn end(
        ledger: &Ledger,
        wall: &AtomicU64,
        issue: u64,
        attempt: u32,
        at: u64,
        how: How,
    ) -> RunId {
        wall.store(at, Ordering::SeqCst);
        let run = RunId::new(REPO, issue, attempt).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let write = |event: Event| ledger.write(&run, &event, &cause).unwrap();
        write(Event::StepChanged {
            step: format!("approved {LABELED_AT}"),
        });
        write(Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        });
        write(Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        });
        write(Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        });
        let (to, outcome) = match how {
            How::Stuck => {
                write(Event::Stuck {
                    reason: "the session reported PR #12 but its branch someone/else is not this session's branch\n\nDone.".into(),
                    branch: None,
                    commits_ahead: None,
                });
                (State::Stuck, Outcome::Stuck)
            }
            How::NeedsInfo => {
                write(Event::QuestionsPosted {
                    questions: "which one?".into(),
                });
                (State::NeedsInfo, Outcome::NeedsInfo)
            }
            How::PrOpen => (State::PrOpen, Outcome::PrOpen),
        };
        write(Event::StateChanged {
            from: State::Building,
            to,
        });
        write(Event::Finished {
            outcome,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        });
        run
    }

    fn wedge(rig: &Rig, wall: &AtomicU64, issue: u64, attempt: u32, at: u64) -> RunId {
        end(&rig.ledger, wall, issue, attempt, at, How::Stuck)
    }

    fn wedges(rig: &Rig, wall: &AtomicU64, issue: u64, ages_in_hours: &[u64]) {
        for (i, age) in ages_in_hours.iter().enumerate() {
            wedge(rig, wall, issue, i as u32 + 1, T0 - age * HOUR);
        }
        wall.store(T0, Ordering::SeqCst);
    }

    fn writes_naming(rig: &Rig, issue: u64) -> Vec<String> {
        rig.hub
            .writes()
            .into_iter()
            .filter(|w| w.contains(&format!("issues/{issue}")))
            .collect()
    }

    fn records(rig: &Rig) -> usize {
        let store = rig.store.lock().unwrap();
        let runs = store.runs_of(REPO).unwrap();
        runs.len()
            + runs
                .iter()
                .map(|run| store.run_events(run).unwrap().len())
                .sum::<usize>()
    }

    fn assert_spent_nothing(rig: &Rig, report: &PassReport, issue: u64) {
        assert!(report.claimed.is_empty(), "{report:?}");
        assert!(rig.claimed_issues().is_empty());
        assert!(rig.creates().is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(
            writes_naming(rig, issue).is_empty(),
            "{:?}",
            rig.hub.writes()
        );
        assert_eq!(rig.hub.labels(issue), vec!["factory:ready".to_string()]);
        assert_eq!(rig.book.waiting_pass(project_id()), None);
    }

    fn reread(rig: &Rig, text: String) {
        rig.hub.lock().config = text;
        rig.hub.lock().head = SHA2.into();
    }

    #[test]
    fn an_issue_at_the_cap_is_not_claimed_and_waits_with_when_it_is_eligible() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let before = records(&rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
        assert_eq!(records(&rig), before);
        let shown = rig.status().ready;
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].reason, held(3, 3, T0 - 3 * HOUR + 24 * HOUR));
    }

    #[test]
    fn an_issue_below_the_cap_is_claimed_as_today() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[2, 1]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_held_issue_does_not_keep_a_machine_from_another_project() {
        let (mut x, wall) = capped(3);
        x.hub.ready(5);
        wedges(&x, &wall, 5, &[3, 2, 1]);
        x.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        x.pass();
        assert_eq!(x.book.waiting_pass(project_id()), None);
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        y.book = x.book.clone();
        y.hub.ready(9);
        let report = y.pass();
        assert_eq!(y.claimed_issues(), vec![9], "{report:?}");
    }

    #[test]
    fn a_held_issue_lets_a_later_ready_issue_of_its_project_be_claimed() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        rig.hub.ready(6);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
    }

    #[test]
    fn the_endings_of_other_issues_never_count() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 6, &[3, 2, 1]);
        wedge(&rig, &wall, 5, 1, T0 - HOUR);
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn needs_info_and_pr_open_endings_never_count() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedge(&rig, &wall, 5, 1, T0 - 5 * HOUR);
        end(&rig.ledger, &wall, 5, 2, T0 - 4 * HOUR, How::NeedsInfo);
        end(&rig.ledger, &wall, 5, 3, T0 - 3 * HOUR, How::PrOpen);
        wedge(&rig, &wall, 5, 4, T0 - 2 * HOUR);
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn a_pr_open_between_wedges_does_not_reset_the_count() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedge(&rig, &wall, 5, 1, T0 - 5 * HOUR);
        wedge(&rig, &wall, 5, 2, T0 - 4 * HOUR);
        end(&rig.ledger, &wall, 5, 3, T0 - 3 * HOUR, How::PrOpen);
        wedge(&rig, &wall, 5, 4, T0 - 2 * HOUR);
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 5 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_backlog_over_the_cap_reads_its_count_and_exits_with_the_third_oldest() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[9, 8, 7, 6, 5]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(5, 3, T0 - 7 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_wedge_whose_age_reaches_the_window_drops_out_and_the_next_pass_claims() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let exit = T0 - 3 * HOUR + 24 * HOUR;
        wall.store(exit - 1, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(waiting_reason(&report, 5), Some(held(3, 3, exit)));
        assert_spent_nothing(&rig, &report, 5);
        wall.store(exit, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert_eq!(waiting_reason(&report, 5), None);
    }

    #[test]
    fn a_released_issue_waits_for_capacity_as_any_ready_issue_does() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        rig.fleet_settings(|f| f.max_runs = 0);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        wall.store(T0 + 22 * HOUR, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(writes_naming(&rig, 5).is_empty());
    }

    #[test]
    fn raising_the_cap_past_the_count_releases_the_issue_on_the_next_pass() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        rig.pass();
        assert!(rig.claimed_issues().is_empty());
        reread(&rig, config("4", None));
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn setting_the_cap_to_zero_releases_the_issue_on_the_next_pass() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        rig.pass();
        assert!(rig.claimed_issues().is_empty());
        reread(&rig, config("0", None));
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn shortening_the_window_releases_the_issue_on_the_next_pass() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        rig.pass();
        reread(&rig, config("3", Some("2")));
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn lowering_the_cap_keeps_the_issue_held_and_the_next_reason_names_the_new_cap() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        reread(&rig, config("2", None));
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 2, T0 - 2 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_label_set_again_on_every_pass_starts_no_run_and_writes_no_label() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        for _ in 0..4 {
            rig.hub.issue(5, &["factory:ready"]);
            rig.clock.advance(Duration::from_secs(10));
            let report = rig.pass();
            assert_eq!(
                waiting_reason(&report, 5),
                Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
            );
            assert_spent_nothing(&rig, &report, 5);
        }
        assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
        assert!(
            rig.hub
                .writes()
                .iter()
                .all(|w| w.starts_with("issue comment 5 ")),
            "{:?}",
            rig.hub.writes()
        );
    }

    #[test]
    fn a_cap_of_zero_claims_an_issue_with_many_stuck_endings_as_today() {
        let (mut rig, wall) = walled();
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[5, 4, 3, 2, 1]);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn a_wedge_stamped_in_the_future_counts() {
        let (mut rig, wall) = capped(2);
        rig.hub.ready(5);
        wedge(&rig, &wall, 5, 1, T0 + 40 * HOUR);
        wedge(&rig, &wall, 5, 2, T0 - HOUR);
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(2, 2, T0 - HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_huge_window_saturates_and_the_reason_falls_back() {
        let (mut rig, wall) = walled();
        rig.hub.lock().config = config("2", Some("18446744073709551615"));
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[2, 1]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            waiting_reason(&report, 5),
            Some("held: 2 stuck endings in the last 18446744073709551615 hours (cap 2); does not age out under the present settings".to_string())
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_bad_window_or_cap_idles_the_project_and_claims_nothing() {
        for (rounds, hours) in [("3", Some("0")), ("-1", None), ("3", Some("1.5"))] {
            let (mut rig, wall) = walled();
            rig.hub.lock().config = config(rounds, hours);
            rig.hub.ready(5);
            wedges(&rig, &wall, 5, &[3, 2, 1]);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            assert!(rig.creates().is_empty());
            let idle = rig.status().idle.unwrap_or_default();
            assert!(idle.contains("factory.limits.stuck_"), "{idle}");
        }
    }

    #[test]
    fn the_hold_is_decided_before_the_run_slot_check() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        rig.fleet_settings(|f| f.max_runs = 0);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        let why = waiting_reason(&report, 5).unwrap_or_default();
        assert_eq!(why, held(3, 3, T0 - 3 * HOUR + 24 * HOUR));
        assert_ne!(why, NO_SLOT);
        assert_eq!(rig.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn a_postponed_issue_at_the_cap_shows_postponed_and_not_the_hold() {
        let (mut rig, wall) = capped(3);
        rig.hub.issue(5, &["factory:ready", POSTPONED]);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("labelled postponed, so it is not claimed")
        );
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn the_hold_is_decided_before_a_vims_room_is_asked_for() {
        let (mut rig, wall) = capped(3);
        super::overflow::overflowing(&mut rig);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert!(rig.worker.inner.rooms().is_empty());
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn the_hold_is_decided_before_a_spent_pools_deferral() {
        let (mut rig, wall) = capped(3);
        rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
        rig.pool = Pool::Spent {
            horizon: Some(Duration::from_secs(90 * 60)),
            no_accounts: false,
        };
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    fn sync(from: &Arc<Mutex<Store>>, owner: MachineId, to: &Rig) {
        let records = from
            .lock()
            .unwrap()
            .factory_since(owner, 0, 100_000)
            .unwrap();
        for record in records {
            to.store
                .lock()
                .unwrap()
                .apply_factory(&record, owner)
                .unwrap();
        }
    }

    fn taker() -> (
        tempfile::TempDir,
        Arc<Mutex<Store>>,
        MachineId,
        Ledger,
        Arc<AtomicU64>,
    ) {
        let id = MachineId(uuid::Uuid::from_u128(0x3));
        let (dir, store) = open_store();
        let wall = Arc::new(AtomicU64::new(T0));
        let read = wall.clone();
        let ledger = Ledger::new(
            store.clone(),
            id,
            2,
            crate::factory::ledger::testing::shown(),
        )
        .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        (dir, store, id, ledger, wall)
    }

    #[test]
    fn a_new_holder_with_an_empty_memo_derives_the_same_count_from_synced_records() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        let (_dir, store, id, other, other_wall) = taker();
        for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
            end(&other, &other_wall, 5, attempt, T0 - age * HOUR, How::Stuck);
        }
        sync(&store, id, &rig);
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    #[test]
    fn a_holder_that_regains_the_lease_counts_runs_another_machine_ended_stuck() {
        let (mut rig, wall) = capped(3);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let (_dir, store, id, other, other_wall) = taker();
        for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
            end(&other, &other_wall, 5, attempt, T0 - age * HOUR, How::Stuck);
        }
        sync(&store, id, &rig);
        rig.hub.ready(5);
        rig.clock.advance(Duration::from_secs(61));
        wall.store(T0, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }

    fn spoil(rig: &Rig, run: &RunId) {
        let db = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        db.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             SELECT kind, ?1, owner, 99999, record FROM factory_records \
             WHERE kind = 'run_event' AND id LIKE ?2 ORDER BY version LIMIT 1",
            rusqlite::params![format!("{run}/zzz/1"), format!("{run}/%")],
        )
        .unwrap();
    }

    fn mend(rig: &Rig, run: &RunId) {
        let db = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        db.execute(
            "DELETE FROM factory_records WHERE id = ?1",
            rusqlite::params![format!("{run}/zzz/1")],
        )
        .unwrap();
    }

    fn done_ms(rig: &Rig, run: &RunId) -> Option<u64> {
        rig.memo.finished.get(run).unwrap().as_ref().unwrap().ms
    }

    fn read_warnings(logged: &crate::test_log::Logged, run: &RunId) -> usize {
        logged
            .warnings()
            .iter()
            .filter(|line| line.contains("could not be read") && line.contains(&run.to_string()))
            .count()
    }

    #[test]
    fn finishing_errs_on_an_unreadable_store_and_reads_none_or_the_events_time() {
        let (rig, wall) = capped(1);
        let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
        let unfinished = RunId::new(REPO, 5, 2).unwrap();
        rig.ledger
            .write(
                &unfinished,
                &Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let store = rig.store.lock().unwrap();
        let found = finishing(&store, &run).unwrap().unwrap();
        assert_eq!(found.ms, T0 - 2 * HOUR);
        assert!(finishing(&store, &unfinished).unwrap().is_none());
        drop(store);
        spoil(&rig, &run);
        assert!(finishing(&rig.store.lock().unwrap(), &run).is_err());
    }

    #[test]
    fn a_failed_read_of_a_wedges_time_keeps_the_run_counted_with_its_time_unread_then_reads_it() {
        let (mut rig, wall) = capped(1);
        rig.hub.ready(5);
        let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
        wall.store(T0, Ordering::SeqCst);
        spoil(&rig, &run);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let report = rig.pass();
        assert!(read_warnings(&logged, &run) >= 1, "{}", logged.text());
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(waiting_reason(&report, 5), Some(never(1, 1)));
        assert_eq!(rig.status().finished.len(), 1);
        assert_eq!(done_ms(&rig, &run), None);
        mend(&rig, &run);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(1, 1, T0 - 2 * HOUR + 24 * HOUR))
        );
        assert_eq!(done_ms(&rig, &run), Some(T0 - 2 * HOUR));
        wall.store(T0 + 22 * HOUR, Ordering::SeqCst);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    fn finished_order_after_a_mended_read(rounds: u64) -> Vec<RunId> {
        let (mut rig, wall) = capped(rounds);
        rig.hub.ready(7);
        wedge(&rig, &wall, 6, 1, T0 - 3 * HOUR);
        let newer = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
        wall.store(T0, Ordering::SeqCst);
        spoil(&rig, &newer);
        rig.pass();
        mend(&rig, &newer);
        rig.pass();
        rig.status().finished.into_iter().map(|f| f.run).collect()
    }

    #[test]
    fn a_mended_read_leaves_the_finished_list_in_the_order_a_cap_of_zero_gives() {
        assert_eq!(
            finished_order_after_a_mended_read(3),
            finished_order_after_a_mended_read(0)
        );
    }

    #[test]
    fn a_read_that_fails_every_pass_keeps_the_wedge_counted_each_pass() {
        let (mut rig, wall) = capped(1);
        rig.hub.ready(5);
        let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
        wall.store(T0 + 1000 * HOUR, Ordering::SeqCst);
        spoil(&rig, &run);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let mut seen = 0;
        for _ in 0..3 {
            let report = rig.pass();
            let now = read_warnings(&logged, &run);
            assert!(now > seen, "{}", logged.text());
            seen = now;
            assert_eq!(waiting_reason(&report, 5), Some(never(1, 1)));
            assert_eq!(rig.status().finished.len(), 1);
        }
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn with_a_cap_of_zero_a_failed_read_leaves_the_lists_as_today_and_is_not_read_again() {
        let (mut rig, wall) = walled();
        rig.hub.ready(5);
        let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
        wall.store(T0, Ordering::SeqCst);
        spoil(&rig, &run);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        rig.pass();
        assert_eq!(read_warnings(&logged, &run), 1, "{}", logged.text());
        assert_eq!(rig.status().finished.len(), 1);
        assert_eq!(done_ms(&rig, &run), None);
        mend(&rig, &run);
        rig.pass();
        assert_eq!(read_warnings(&logged, &run), 1, "{}", logged.text());
        assert_eq!(rig.status().finished.len(), 1);
        assert_eq!(done_ms(&rig, &run), None);
    }

    fn comment_reads(rig: &Rig, issue: u64) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.join(" ").contains(&format!("issues/{issue}/comments")))
            .count()
    }

    fn hold_posts(rig: &Rig, issue: u64) -> usize {
        rig.hub
            .writes()
            .iter()
            .filter(|w| w.starts_with(&format!("issue comment {issue} ")))
            .count()
    }

    fn hold_comments(rig: &Rig, issue: u64) -> Vec<String> {
        rig.hub
            .lock()
            .comments
            .iter()
            .filter(|(_, n, author, body)| {
                *n == issue && author == LOGIN && body.contains("foundry:held")
            })
            .map(|(_, _, _, body)| body.clone())
            .collect()
    }

    fn the_hold(rig: &mut Rig, wall: &AtomicU64) -> PassReport {
        rig.hub.ready(5);
        wedges(rig, wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        report
    }

    #[test]
    fn a_held_issue_gets_one_hold_comment_naming_each_wedge_and_the_newest_attempt() {
        let (mut rig, wall) = capped(3);
        let report = the_hold(&mut rig, &wall);
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
        assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
        let bodies = hold_comments(&rig, 5);
        assert_eq!(bodies.len(), 1);
        let body = &bodies[0];
        let t = utc(T0 - 3 * HOUR + 24 * HOUR);
        assert!(
            body.starts_with(&format!(
                "The factory is holding this issue: its runs have ended stuck 3 times in the last 24 \
                 hours, and this project's `stuck_rounds` is 3. It will not be claimed until fewer \
                 than 3 of those endings are inside the window; under the present settings that \
                 happens at {t} (UTC)."
            )),
            "{body}"
        );
        for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
            assert!(
                body.contains(&format!("- attempt {attempt}, {}\n", utc(T0 - age * HOUR))),
                "{body}"
            );
        }
        assert!(!body.contains("someone/else"), "{body}");
        assert!(!body.contains("the session reported"), "{body}");
        assert!(body.contains("\n\n<!-- foundry:held 3 -->"), "{body}");
        assert!(
            !rig.hub
                .writes()
                .iter()
                .any(|w| w.starts_with("api") && w.contains("comments/")),
            "{:?}",
            rig.hub.writes()
        );
    }

    #[test]
    fn a_second_pass_posts_no_second_comment_and_reads_no_comments() {
        let (mut rig, wall) = capped(3);
        the_hold(&mut rig, &wall);
        let reads = comment_reads(&rig, 5);
        assert_eq!(reads, 1);
        for _ in 0..3 {
            rig.clock.advance(Duration::from_secs(61));
            rig.hub.issue(5, &["factory:ready"]);
            let report = rig.pass();
            assert_eq!(
                waiting_reason(&report, 5),
                Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
            );
        }
        assert_eq!(comment_reads(&rig, 5), reads);
        assert_eq!(hold_posts(&rig, 5), 1);
    }

    #[test]
    fn two_held_issues_each_get_their_own_hold_comment_once() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        rig.hub.ready(6);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        wedges(&rig, &wall, 6, &[3, 2, 1]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        for issue in [5, 6] {
            assert_eq!(
                waiting_reason(&report, issue),
                Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
            );
            assert_eq!(
                hold_posts(&rig, issue),
                1,
                "{issue}: {:?}",
                rig.hub.writes()
            );
            let bodies = hold_comments(&rig, issue);
            assert_eq!(bodies.len(), 1, "{issue}: {bodies:?}");
            assert!(
                bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
                "{}",
                bodies[0]
            );
            assert_eq!(comment_reads(&rig, issue), 1, "{issue}");
        }
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        for issue in [5, 6] {
            assert_eq!(comment_reads(&rig, issue), 1, "{issue}");
            assert_eq!(hold_posts(&rig, issue), 1, "{issue}");
        }
    }

    #[test]
    fn a_new_lease_holder_reads_the_comments_once_and_finds_the_marker() {
        let (mut rig, wall) = capped(3);
        the_hold(&mut rig, &wall);
        rig.memo = Memo::default();
        rig.clock.advance(Duration::from_secs(61));
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_posts(&rig, 5), 1);
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_posts(&rig, 5), 1);
    }

    #[test]
    fn a_marker_in_another_logins_comment_does_not_count() {
        let (mut rig, wall) = capped(3);
        rig.hub.comment_as(
            5,
            "mallory",
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 1);
        assert_eq!(hold_comments(&rig, 5).len(), 1);
    }

    #[test]
    fn a_marker_for_attempt_30_is_not_the_marker_for_attempt_3() {
        let (mut rig, wall) = capped(3);
        rig.hub.comment_as(
            5,
            LOGIN,
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 30 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 1);
        assert!(hold_comments(&rig, 5)[1].contains("<!-- foundry:held 3 -->"));
    }

    #[test]
    fn a_marker_in_a_factory_comment_that_is_not_a_hold_comment_does_not_count() {
        let (mut rig, wall) = capped(3);
        rig.hub.comment_as(
            5,
            LOGIN,
            "The run ended stuck: expected foundry:held 3 in the body",
        );
        rig.hub.comment_as(
            5,
            LOGIN,
            "- attempt 2, time unknown: saw <!-- foundry:held 3 --> in a reply",
        );
        rig.hub.comment_as(
            5,
            LOGIN,
            "The factory stopped this run: stuck.\n\n```text\n<!-- foundry:held 3 -->\n```",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
        assert!(hold_comments(&rig, 5)[3].contains("\n\n<!-- foundry:held 3 -->"));
    }

    #[test]
    fn the_factorys_own_marker_for_the_attempt_posts_nothing_and_is_remembered() {
        let (mut rig, wall) = capped(3);
        rig.hub.comment_as(
            5,
            LOGIN,
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 0);
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 1);
        assert_eq!(hold_posts(&rig, 5), 0);
    }

    mod factory_identity {
        use super::*;

        fn fallen_back(rig: &mut Rig) {
            rig.project.fleet_login = "second".into();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
        }

        #[test]
        fn an_earlier_logins_marker_for_the_attempt_posts_nothing_after_a_fallback() {
            let (mut rig, wall) = capped(3);
            fallen_back(&mut rig);
            rig.hub.comment_as(
                5,
                LOGIN,
                "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
            );
            the_hold(&mut rig, &wall);
            assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
        }

        #[test]
        fn a_strangers_marker_for_the_attempt_still_does_not_count_after_a_fallback() {
            let (mut rig, wall) = capped(3);
            fallen_back(&mut rig);
            rig.hub.comment_as(
                5,
                "mallory",
                "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
            );
            the_hold(&mut rig, &wall);
            assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
        }
    }

    #[test]
    fn a_failed_read_stores_nothing_keeps_the_hold_and_the_next_pass_reads_again() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(7);
        rig.hub.fail("issues/5/comments", 1);
        let report = the_hold(&mut rig, &wall);
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
        assert_eq!(comment_reads(&rig, 5), 1);
        assert_eq!(hold_posts(&rig, 5), 0);
        rig.clock.advance(Duration::from_secs(61));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_posts(&rig, 5), 1);
    }

    #[test]
    fn a_failed_post_stores_nothing_keeps_the_hold_and_the_next_pass_reads_and_posts() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(7);
        rig.hub.fail("issue comment 5 ", 1);
        let report = the_hold(&mut rig, &wall);
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
        assert!(hold_comments(&rig, 5).is_empty());
        rig.clock.advance(Duration::from_secs(61));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_comments(&rig, 5).len(), 1);
    }

    #[test]
    fn a_hold_comment_the_hider_would_blank_is_not_posted_and_the_next_pass_tries_again() {
        let (mut rig, wall) = capped(3);
        rig.tracker = Hiding::new(
            rig.hub.clone(),
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_string()),
        );
        let report = the_hold(&mut rig, &wall);
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
        assert_eq!(comment_reads(&rig, 5), 1);
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()));
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_posts(&rig, 5), 1);
        let bodies = hold_comments(&rig, 5);
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        assert!(
            bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
            "{}",
            bodies[0]
        );
    }

    #[test]
    fn a_hold_comment_is_hidden_once_and_posted_as_it_was_checked() {
        let (mut rig, wall) = capped(3);
        let seen = Arc::new(AtomicBool::new(false));
        let hider = {
            let seen = seen.clone();
            move |text: &str| {
                if text.starts_with("The factory is holding this issue:")
                    && seen.swap(true, Ordering::SeqCst)
                {
                    crate::secrets::HIDDEN_UNREADABLE.to_string()
                } else {
                    text.to_string()
                }
            }
        };
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(hider));
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
        let bodies = hold_comments(&rig, 5);
        assert_eq!(bodies.len(), 1, "{:?}", rig.hub.writes());
        assert!(
            bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
            "{}",
            bodies[0]
        );
    }

    #[test]
    fn a_post_whose_response_is_lost_is_found_by_the_next_passs_fresh_read() {
        let (mut rig, wall) = capped(3);
        rig.hub.fail("issue comment 5 ", 1);
        the_hold(&mut rig, &wall);
        rig.hub.comment_as(
            5,
            LOGIN,
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 2);
        assert_eq!(hold_posts(&rig, 5), 1);
        assert_eq!(hold_comments(&rig, 5).len(), 1);
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 2);
    }

    #[test]
    fn a_new_wedge_after_release_makes_a_new_newest_attempt_and_posts_one_new_comment() {
        let (mut rig, wall) = capped(3);
        rig.fleet_settings(|f| f.max_runs = 0);
        the_hold(&mut rig, &wall);
        assert_eq!(hold_comments(&rig, 5).len(), 1);
        wall.store(T0 + 21 * HOUR + HOUR / 2, Ordering::SeqCst);
        rig.clock.advance(Duration::from_secs(61));
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(NO_SLOT),
            "{report:?}"
        );
        wedge(&rig, &wall, 5, 4, T0 + 21 * HOUR + HOUR / 2);
        rig.hub.ready(5);
        rig.clock.advance(Duration::from_secs(61));
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 2 * HOUR + 24 * HOUR))
        );
        let bodies = hold_comments(&rig, 5);
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(
            bodies[1].contains("<!-- foundry:held 4 -->"),
            "{}",
            bodies[1]
        );
        assert!(!bodies[1].contains("- attempt 1,"), "{}", bodies[1]);
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(hold_comments(&rig, 5).len(), 2);
    }

    #[test]
    fn the_comment_lists_wedges_in_attempt_order_with_time_unknown_and_no_reason() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        let first = wedge(&rig, &wall, 5, 1, T0 - 3 * HOUR);
        wedge(&rig, &wall, 5, 2, T0 - 2 * HOUR);
        let third = RunId::new(REPO, 5, 3).unwrap();
        wall.store(T0 - HOUR, Ordering::SeqCst);
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::StepChanged {
                step: format!("approved {LABELED_AT}"),
            },
            Event::Stuck {
                reason: "  ".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
            Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        ] {
            rig.ledger.write(&third, &event, &cause).unwrap();
        }
        wall.store(T0, Ordering::SeqCst);
        spoil(&rig, &first);
        rig.pass();
        let bodies = hold_comments(&rig, 5);
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let lines: Vec<&str> = bodies[0].lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(
            lines,
            [
                "- attempt 1, time unknown".to_string(),
                format!("- attempt 2, {}", utc(T0 - 2 * HOUR)),
                format!("- attempt 3, {}", utc(T0 - HOUR)),
            ]
        );
    }

    #[test]
    fn under_the_cap_or_with_a_cap_of_zero_no_comment_is_read_or_posted() {
        for (rounds, ages) in [(3, &[2, 1][..]), (0, &[3, 2, 1][..])] {
            let (mut rig, wall) = capped(rounds);
            rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
            rig.pool = Pool::Spent {
                horizon: Some(Duration::from_secs(90 * 60)),
                no_accounts: false,
            };
            rig.hub.ready(5);
            wedges(&rig, &wall, 5, ages);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(comment_reads(&rig, 5), 0, "{:?}", rig.hub.calls());
            assert_eq!(hold_posts(&rig, 5), 0);
        }
    }

    struct LostAtTheRead(Arc<Hub>);

    impl Guard for LostAtTheRead {
        fn check(&self) -> Result<u64, LeaseLost> {
            let read = self
                .0
                .calls()
                .iter()
                .any(|call| call.join(" ").contains("issues/5/comments"));
            if read {
                self.0.lost.store(true, Ordering::SeqCst);
                return Err(LeaseLost {
                    reason: "the lease was lost during the comment read".into(),
                });
            }
            Ok(1)
        }
    }

    #[test]
    fn a_lease_lost_during_the_comment_read_posts_no_comment() {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        rig.guard = Box::new(LostAtTheRead(rig.hub.clone()));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 1, "{:?}", rig.hub.calls());
        assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
        assert!(
            rig.hub.late_writes().is_empty(),
            "{:?}",
            rig.hub.late_writes()
        );
    }

    #[test]
    fn the_apps_bot_marker_for_the_attempt_posts_nothing_and_is_remembered() {
        const BOT: &str = "original-solutions-foundry[bot]";
        let (mut rig, wall) = capped(3);
        rig.project.bot = Some(BOT.into());
        rig.hub.ready(5);
        rig.hub.comment_as(
            5,
            BOT,
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(comment_reads(&rig, 5), 1);
        assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
        rig.clock.advance(Duration::from_secs(61));
        rig.pass();
        assert_eq!(comment_reads(&rig, 5), 1);
        assert_eq!(hold_posts(&rig, 5), 0);
    }

    #[test]
    fn a_lease_lost_before_the_post_writes_no_comment() {
        for checks in 0..40 {
            let (mut rig, wall) = capped(3);
            rig.hub.ready(5);
            wedges(&rig, &wall, 5, &[3, 2, 1]);
            rig.guard_for(checks);
            rig.pass();
            assert!(
                rig.hub.late_writes().is_empty(),
                "after {checks} checks: {:?}",
                rig.hub.late_writes()
            );
        }
    }
}

mod issues_blocked_by_an_open_issue_more {
    use super::*;

    fn dependency_reads(rig: &Rig, issue: u64) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| {
                args.iter()
                    .any(|a| a.contains(&format!("issues/{issue}/dependencies")))
            })
            .count()
    }

    #[test]
    fn several_blockers_are_joined_and_one_in_another_repo_names_its_repo() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.issue(3, &[]);
        rig.hub.edit(5, |i| {
            i.linked = vec![2, 3];
            i.linked_in = vec![("other/repo".into(), 9)];
        });
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("blocked by #2, #3, other/repo#9")
        );
    }

    #[test]
    fn blockers_are_read_only_until_the_last_slot_is_taken() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub.ready(6);
        rig.pass();
        assert_eq!(dependency_reads(&rig, 5), 1);
        assert_eq!(dependency_reads(&rig, 6), 0);
    }

    #[test]
    fn blockers_are_read_only_when_an_issue_is_about_to_be_claimed() {
        let mut rig = Rig::new();
        rig.project_settings(|p| p.paused = true);
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(dependency_reads(&rig, 5), 0);
    }
}

mod issues_whose_depends_on_text_names_an_open_issue_more {
    use super::*;

    #[test]
    fn each_blocker_from_the_text_carries_the_suffix_and_one_in_another_repo_names_its_repo() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |i| {
            i.body = "Do it.\n\n## Depends on\n\n- #2\n- other/repo#3\n".into()
        });
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(
                "blocked by #2 (from Depends on, add the GitHub link), other/repo#3 (from \
                     Depends on, add the GitHub link)"
            )
        );
    }

    #[test]
    fn an_issue_whose_depends_on_names_an_issue_github_hides_waits_and_the_next_is_claimed() {
        let mut rig = Rig::new();
        rig.hub
            .lock()
            .hidden
            .push("Trilogy-Care/tc-review-gate".into());
        rig.hub.ready(5);
        rig.hub.edit(5, |i| {
            i.body = "Do it.\n\n## Depends on\n\n- Trilogy-Care/tc-review-gate#42\n".into()
        });
        rig.hub.ready(6);
        let report = rig.pass();
        assert!(report.failed.is_none(), "{report:?}");
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(
                "blocked by Trilogy-Care/tc-review-gate#42 (from Depends on, not readable by the \
                 factory's credential)"
            )
        );
        assert_eq!(rig.claimed_issues(), vec![6]);
    }

    #[test]
    fn an_issue_whose_depends_on_cannot_be_read_is_not_claimed_and_the_pass_goes_on() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(2, |i| i.closed = true);
        rig.hub
            .edit(5, |i| i.body = "Do it.\n\n## Depends on\n\n#2\n".into());
        rig.hub.fail(&format!("api repos/{REPO}/issues/2"), 1);
        let report = rig.pass();
        assert!(report.failed.is_some());
        assert!(rig.claimed_issues().is_empty());
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
    }
}

mod the_hand_pause_more {
    use super::*;

    #[test]
    fn with_the_pause_an_untracked_claim_is_still_handled() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.paused = true);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.pass();
        assert_eq!(
            rig.creates()
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>(),
            vec!["fac/5-1".to_string()]
        );
    }

    #[test]
    fn without_the_pause_the_same_ready_issue_is_claimed_and_nothing_is_said_of_a_pause() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert!(report.waiting.iter().all(|w| !w.reason.contains("paused")));
    }
}

mod a_run_whose_end_is_wound_up {
    use super::*;

    #[test]
    fn a_run_whose_reconcile_waits_on_a_machine_gets_no_other_step() {
        let mut rig = Rig::new();
        let run = super::following_a_building_run::building_with_report(&mut rig);
        rig.hub.edit(5, |issue| issue.closed = true);
        for _ in 0..4 {
            rig.worker
                .inner
                .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
        }
        let report = rig.pass();
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert!(said[0].starts_with("reconcile: Waiting"), "{report:?}");
        assert!(
            said.iter()
                .all(|s| !s.contains("build:") && !s.contains("gate:")),
            "no other step of the run: {report:?}"
        );
    }
}

mod guarding_a_resumed_run {
    use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeFailure, ResumeState};
    use foundry_proto::ids::SessionId;

    use super::*;
    use crate::factory::ledger::testing::put_resume_ask;

    fn ask_for(rig: &Rig, run: &RunId, state: ResumeState) {
        rig.worker.inner.on_resume_session(Err(
            crate::factory::worker::ResumeRefused::Unreachable("no answer".into()),
        ));
        put_resume_ask(
            &rig.ledger,
            me(),
            1,
            ResumeAsk {
                run: run.clone(),
                generation: 1,
                session: SessionId::random(),
                asked_by: ResumeAsker::Card { machine: me() },
                message: None,
                state,
                used: Vec::new(),
            },
        );
    }

    fn stuck_mid_stop(rig: &Rig) -> RunId {
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Stuck);
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        run
    }

    fn reconciled(report: &PassReport, run: &RunId) -> bool {
        report
            .runs
            .iter()
            .any(|(r, said)| r == run && said.starts_with("reconcile:"))
    }

    #[test]
    fn a_run_whose_ask_is_starting_is_not_reconciled() {
        let mut rig = Rig::new();
        let run = stuck_mid_stop(&rig);
        rig.hub.edit(5, |i| i.labels = vec!["factory:stuck".into()]);
        ask_for(&rig, &run, ResumeState::Starting);
        let report = rig.pass();
        assert!(!reconciled(&report, &run), "{report:?}");
    }

    fn failed_ask(rig: &Rig, run: &RunId, state: ResumeState) {
        ask_for(rig, run, state);
    }

    fn card_reason(rig: &mut Rig, run: &RunId) -> String {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.status()
            .held_up
            .into_iter()
            .find(|held| held.run == *run)
            .unwrap_or_else(|| panic!("{run} is not held up"))
            .reason
    }

    #[test]
    fn the_card_reason_of_a_run_whose_ask_failed_says_to_set_ready() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run =
            super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
        failed_ask(
            &rig,
            &run,
            ResumeState::Failed {
                cause: ResumeFailure::Gone,
                reason: Some("The conversation is gone.".into()),
            },
        );
        assert_eq!(
            card_reason(&mut rig, &run),
            crate::factory::messages::resume_failed("gone", "The conversation is gone.")
        );
    }

    #[test]
    fn the_card_reason_of_a_run_whose_ask_is_deleted_or_starting_is_its_own() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run =
            super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
        let own = card_reason(&mut rig, &run);
        failed_ask(&rig, &run, ResumeState::Starting);
        assert_eq!(card_reason(&mut rig, &run), own);
        failed_ask(&rig, &run, ResumeState::Deleted);
        assert_eq!(card_reason(&mut rig, &run), own);
    }

    #[test]
    fn a_run_whose_ask_is_deleted_is_reconciled() {
        let mut rig = Rig::new();
        let run = stuck_mid_stop(&rig);
        ask_for(&rig, &run, ResumeState::Deleted);
        let report = rig.pass();
        assert!(reconciled(&report, &run), "{report:?}");
    }
}

mod stuck_runs_failed_starts_review_rounds_and_the_fleets_slots {
    use super::*;

    fn step(rig: &Rig, run: &RunId, text: &str) {
        rig.ledger
            .write(
                run,
                &Event::StepChanged { step: text.into() },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    }

    fn said(report: &PassReport, run: &RunId) -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .collect()
    }

    #[test]
    fn an_unfinished_stuck_run_is_reconciled_on_every_pass_before_the_stuck_sweep_is_due() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Stuck);
        step(
            &rig,
            &run,
            "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}",
        );
        let report = rig.pass();
        let lines = said(&report, &run);
        assert!(
            lines.iter().any(|l| l.starts_with("reconcile: Stopped")),
            "{report:?}"
        );
    }

    #[test]
    fn a_triage_issue_that_start_fails_on_is_noted_against_its_run_and_the_pass_goes_on() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.hub.ready(6);
        rig.worker
            .inner
            .on_create(Err(WorkerError::Failed("the worker broke".into())));
        let report = rig.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("the worker broke")),
            "{report:?}"
        );
        assert!(report.failed.is_none(), "{report:?}");
        assert!(rig.status().holds);
        assert_eq!(rig.claimed_issues(), vec![6]);
    }

    struct Reviewed(Arc<Hub>, bool);

    impl Reviewed {
        fn hub(&self) -> &Hub {
            &self.0
        }
    }

    impl crate::factory::github::Tracker for Reviewed {
        crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, open_blockers, text_blockers, pull_request, pull_request_text, open_pull_requests_on_head, open_pull_requests_closing, checks, pull_request_files, actions_checks, default_branch, branch_tip, file_at, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, merge_pull_request, put_file, open_pull_request);

        fn mark_pr_ready(
            &self,
            _: &str,
            _: u64,
        ) -> Result<(), crate::factory::github::TrackerError> {
            Ok(())
        }

        fn mark_pr_draft(
            &self,
            _: &str,
            _: u64,
        ) -> Result<(), crate::factory::github::TrackerError> {
            Ok(())
        }

        fn pr_feedback(
            &self,
            _repo: &str,
            _pr: u64,
            _since: &str,
            _floor: &str,
            _instructors: &[String],
        ) -> Result<Vec<crate::factory::github::read::Feedback>, crate::factory::github::TrackerError>
        {
            use crate::factory::github::read::{Feedback, FeedbackKind};
            if !self.1 {
                return Ok(vec![]);
            }
            Ok(vec![Feedback {
                id: "review:11".into(),
                author: "tom".into(),
                kind: FeedbackKind::Review {
                    state: "CHANGES_REQUESTED".into(),
                },
                created_at: "2026-10-04T11:00:00Z".into(),
                body: "Please rename it.".into(),
                inline: vec![],
                inline_unread: 0,
            }])
        }

        fn activity_since(
            &self,
            _repo: &str,
            _issue: u64,
            _since: &str,
            _instructors: &[String],
        ) -> Result<crate::factory::github::read::Activity, crate::factory::github::TrackerError>
        {
            Ok(crate::factory::github::read::Activity {
                comments: vec![],
                body_edit: None,
                dropped: vec![],
            })
        }
    }

    pub(super) fn reviewed_pr_open(rig: &mut Rig, issue: u64) -> RunId {
        let run = RunId::new(REPO, issue, 1).unwrap();
        let write = |event: Event| {
            rig.ledger
                .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        };
        let note = |text: &str| write(Event::StepChanged { step: text.into() });
        let moved = |from, to| write(Event::StateChanged { from, to });
        note(&format!("approved {LABELED_AT}"));
        write(Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        });
        moved(State::Ready, State::Triage);
        note("launch-model opus");
        note(&format!("workspace-requested fac/{issue}-1"));
        let old = uuid::Uuid::from_u128(0xa0);
        note(&format!("workspace-created {old}"));
        note("approval-rechecked");
        write(Event::SessionLaunched {
            thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
            worktree: Some(old.to_string()),
            branch: Some(format!("fac/{issue}-1")),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        });
        moved(State::Triage, State::Building);
        write(Event::PrOpened {
            pr: 12,
            url: "https://github.com/rawphp/softfac/pull/12".into(),
        });
        write(Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        });
        note(&format!("gate-passed {SHA} 1"));
        for text in [
            "build-session-ended",
            "build-archiving",
            "build-archived",
            "gate-results-posted",
        ] {
            note(text);
        }
        moved(State::Building, State::PrOpen);
        rig.hub.issue(issue, &["factory:pr-open"]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.lock().pulls.insert(12, format!("fac/{issue}-1"));
        run
    }

    impl crate::factory::github::Commenting for Reviewed {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    pub(super) fn pass_reviewed(rig: &mut Rig) -> PassReport {
        pass_with(rig, true)
    }

    fn pass_with(rig: &mut Rig, reviewed: bool) -> PassReport {
        let tracker = Reviewed(rig.hub.clone(), reviewed);
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker: &tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &rig.book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        run(&world, &mut rig.memo)
    }

    #[test]
    fn a_pr_open_run_whose_pull_request_conflicts_with_its_base_is_flagged_in_its_status() {
        for (mergeable, flagged) in [
            ("CONFLICTING", true),
            ("MERGEABLE", false),
            ("UNKNOWN", false),
        ] {
            let mut rig = Rig::new();
            let run = reviewed_pr_open(&mut rig, 8);
            rig.hub.lock().mergeable.insert(12, mergeable.into());
            rig.pass();
            let views = rig
                .hub
                .lock()
                .calls
                .iter()
                .filter(|call| call.first().map(String::as_str) == Some("pr"))
                .filter(|call| call.get(1).map(String::as_str) == Some("view"))
                .count();
            assert_eq!(views, 1, "one read of the pull request: {mergeable}");
            let status = rig.status();
            let live = status.runs.iter().find(|r| r.run == run);
            let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
            assert_eq!(live.step, "pr-open", "{mergeable}");
            assert_eq!(live.conflict, flagged, "{mergeable}: {live:?}");
            let json = serde_json::to_value(live).unwrap();
            assert_eq!(
                json.get("conflict").is_some(),
                flagged,
                "{mergeable}: {json}"
            );
        }
    }

    #[test]
    fn a_conflicting_run_sent_back_by_a_round_is_not_flagged_while_building_or_back_at_pr_open() {
        let mut rig = Rig::new();
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.lock().mergeable.insert(12, "CONFLICTING".into());
        let report = pass_reviewed(&mut rig);
        assert!(
            said(&report, &run)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "the round starts: {report:?}"
        );
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert!(!live.conflict, "{live:?}");
        let write = |event: Event| {
            rig.ledger
                .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        };
        write(Event::SessionLaunched {
            thread_id: uuid::Uuid::from_u128(0x5e6).to_string(),
            worktree: Some(uuid::Uuid::from_u128(0xa1).to_string()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        });
        write(Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        });
        rig.hub.lock().mergeable.insert(12, "MERGEABLE".into());
        pass_with(&mut rig, false);
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert_eq!(live.step, "pr-open", "{live:?}");
        assert!(!live.conflict, "back at pr-open: {live:?}");
    }

    fn pr_views(rig: &Rig) -> usize {
        rig.hub
            .lock()
            .calls
            .iter()
            .filter(|call| call.first().map(String::as_str) == Some("pr"))
            .filter(|call| call.get(1).map(String::as_str) == Some("view"))
            .count()
    }

    #[test]
    fn a_request_to_resolve_conflicts_starts_a_round_through_the_pass_with_only_the_merge_item() {
        use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
        let mut reviewed = Rig::new();
        let alone = reviewed_pr_open(&mut reviewed, 8);
        reviewed
            .hub
            .lock()
            .mergeable
            .insert(12, "CONFLICTING".into());
        let report = pass_reviewed(&mut reviewed);
        assert!(
            said(&report, &alone)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "a review round starts: {report:?}"
        );
        let reads = pr_views(&reviewed);

        let mut rig = Rig::new();
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.lock().mergeable.insert(12, "CONFLICTING".into());
        assert_eq!(
            ask_to_resolve_conflicts(&rig.ledger, rig.guard.as_ref(), &run).unwrap(),
            ConflictsAsk::Recorded
        );
        let report = pass_with(&mut rig, false);
        assert!(
            said(&report, &run)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "the round starts: {report:?}"
        );
        let decided: Vec<_> = rig
            .ledger
            .read(&run)
            .unwrap()
            .into_iter()
            .filter(|event| event.event == "feedback_relaunching")
            .map(|event| event.data)
            .collect();
        assert!(!decided.is_empty());
        for round in &decided {
            assert_eq!(round["items"], serde_json::json!(["resolve-conflicts"]));
        }
        assert_eq!(pr_views(&rig), reads, "no read beyond a review round's");
    }

    #[test]
    fn a_round_that_is_due_takes_the_last_slot_before_a_ready_issue_is_claimed() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.ready(5);
        let report = pass_reviewed(&mut rig);
        assert!(
            said(&report, &run)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "the round starts: {report:?}"
        );
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    }

    #[test]
    fn a_round_under_way_takes_no_run_slot_while_it_is_carried_on() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        let run = reviewed_pr_open(&mut rig, 8);
        let first = pass_reviewed(&mut rig);
        assert!(
            said(&first, &run)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "the round is decided: {first:?}"
        );
        rig.hub.ready(5);
        rig.clock.advance(SNAPSHOT_EVERY);
        let second = pass_reviewed(&mut rig);
        assert!(
            said(&second, &run)
                .iter()
                .any(|l| l.starts_with("feedback: Preparing")),
            "{second:?}"
        );
        assert_eq!(rig.claimed_issues(), vec![5], "{second:?}");
    }
}

mod the_book {
    use super::*;

    fn held(runs: u32) -> Held {
        Held {
            runs,
            gates: 0,
            ..Held::default()
        }
    }

    #[test]
    fn two_projects_never_both_take_the_last_run_slot() {
        let book = Book::default();
        let a = book.ticket(project_id());
        let b = book.ticket(other_project());
        assert!(book.begin(a, held(1)));
        assert!(book.begin(b, held(1)));
        assert!(book.take_run(a, 3));
        assert!(!book.take_run(b, 3), "the fleet holds 3 of 3");
        book.give_run(a);
        assert!(book.take_run(b, 3));
    }

    #[test]
    fn a_pass_of_a_project_forgotten_since_it_began_changes_nothing() {
        let book = Book::default();
        let ticket = book.ticket(project_id());
        assert!(book.begin(ticket, held(1)));
        book.forget(project_id());
        book.finish(ticket, held(3));
        assert!(!book.take_run(ticket, 3));
        let booking = Booking {
            book: &book,
            ticket,
            step: None,
        };
        let fleet = fleet();
        let shared = SharedSettings::default();
        let mut reserved = Reserved::sharing(&booking);
        assert!(placing::place_claim(&fleet, &shared, LOGIN, &mut reserved, &[], &[]).is_ok());
        book.claimed(ticket, &RunId::new(REPO, 5, 1).unwrap());
        assert!(
            book.lock().counted(&fleet).is_empty(),
            "the stale pass held nothing"
        );
        assert_eq!(book.runs_free(3), 3);
    }

    fn round_picked(book: &Book, ticket: Ticket) -> MachineId {
        let step = Booking {
            book,
            ticket,
            step: Some(Step {
                run: RunId::new(REPO, 5, 1).unwrap(),
                launches: 1,
                placements: 1,
                state: Some(State::PrOpen),
            }),
        };
        let picked = placing::place_run(
            &fleet(),
            &SharedSettings::default(),
            LOGIN,
            &mut Reserved::sharing(&step),
        );
        match picked {
            Ok(Target::Machine(machine)) => machine,
            other => panic!("{other:?}"),
        }
    }

    fn round_recorded(machine: MachineId, given_up: bool) -> Held {
        Held {
            placing: vec![Placing {
                run: RunId::new(REPO, 5, 1).unwrap(),
                launches: 1,
                session: None,
                record: None,
                state: Some(State::PrOpen),
                placements: 2,
                given_up,
                placed: (!given_up).then_some(machine),
                left: None,
                gate: None,
            }],
            ..Held::default()
        }
    }

    #[test]
    fn a_round_s_machine_given_up_before_its_session_started_is_held_no_more() {
        let book = Book::default();
        let ticket = book.ticket(project_id());
        assert!(book.begin(ticket, Held::default()));
        let machine = round_picked(&book, ticket);
        book.update(ticket, round_recorded(machine, false));
        assert_eq!(
            book.lock().counted(&fleet()).get(&machine),
            Some(&1),
            "the recorded pick is held"
        );
        book.update(ticket, round_recorded(machine, true));
        assert!(book.lock().counted(&fleet()).is_empty());
    }

    #[test]
    fn a_round_s_second_pick_replaces_its_first() {
        let book = Book::default();
        let ticket = book.ticket(project_id());
        assert!(book.begin(ticket, Held::default()));
        round_picked(&book, ticket);
        let machine = round_picked(&book, ticket);
        assert_eq!(book.lock().counted(&fleet()).get(&machine), Some(&1));
    }

    #[test]
    fn a_project_forgotten_between_its_pass_s_ticket_and_its_begin_is_not_written_back() {
        let book = Book::default();
        let ticket = book.ticket(project_id());
        book.forget(project_id());
        assert!(!book.begin(ticket, held(3)));
        assert_eq!(book.runs_free(3), 3);
    }

    #[test]
    fn only_the_passes_that_hold_the_lease_count_toward_idle() {
        let mut rig = Rig::new();
        rig.lease = LeaseState::HeldBy {
            machine: builder_machine(),
            generation: 4,
        };
        rig.guard = Box::new(Lost);
        rig.hub.fail("git/ref/heads/main", 4);
        for _ in 0..3 {
            rig.pass();
        }
        rig.lease = LeaseState::Held { generation: 5 };
        rig.guard = Box::new(AlwaysHeld(5));
        rig.pass();
        let status = rig.status();
        assert!(status.holds);
        assert_eq!(status.idle, None, "one failed pass that held the lease");
    }

    #[test]
    fn an_orphan_whose_archive_failed_is_tried_again_next_pass() {
        let mut rig = Rig::new();
        let run = rig.run_in(4, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let orphan = WorkspaceId(uuid::Uuid::from_u128(0x44));
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .workspace(workspace_record(builder_machine(), orphan, "fac/4-1"))
            .build();
        for _ in 0..2 {
            rig.worker
                .inner
                .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
        }
        let first = rig.pass();
        assert!(first.archived.is_empty());
        let second = rig.pass();
        assert_eq!(second.archived, vec![orphan]);
    }

    #[test]
    fn a_config_that_does_not_load_has_the_known_secrets_hidden_in_its_idle_reason() {
        let mut rig = Rig::new();
        rig.tracker = Hiding::new(
            rig.hub.clone(),
            Arc::new(|text: &str| text.replace("s3cr3t", "***")),
        );
        rig.hub.lock().config = format!("{CONFIG}  autonomy: s3cr3t\n");
        rig.pass();
        let idle = rig.status().idle.unwrap_or_default();
        assert!(!idle.is_empty());
        assert!(!idle.contains("s3cr3t"), "{idle}");
    }

    fn claim_slot(book: &Book, ticket: Ticket, max: u32) -> bool {
        let taken = book.take_run(ticket, max);
        if taken {
            book.grant(ticket);
        }
        taken
    }

    fn pid(n: u128) -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(n))
    }

    fn claimant(n: u128, priority: Priority, runs: u32, granted: Option<u64>) -> Claimant {
        Claimant {
            project: pid(n),
            priority,
            runs,
            granted,
        }
    }

    #[test]
    fn a_project_below_its_share_has_the_stronger_claim() {
        let high = claimant(2, Priority::High, 1, Some(1));
        let normal = claimant(1, Priority::Normal, 1, Some(2));
        assert!(stronger(&high, &normal), "2/4 against 2/2");
        assert!(!stronger(&normal, &high));
        let low = claimant(3, Priority::Low, 0, None);
        assert!(
            stronger(&low, &normal),
            "1/1 against 2/2 ties, fewer runs wins"
        );
        assert!(!stronger(&normal, &low));
    }

    #[test]
    fn a_tie_goes_to_fewer_runs_then_the_least_recently_granted_then_the_lower_id() {
        let high = claimant(1, Priority::High, 1, Some(5));
        let normal = claimant(2, Priority::Normal, 0, Some(9));
        assert!(stronger(&normal, &high));
        assert!(!stronger(&high, &normal));

        let never = claimant(2, Priority::Normal, 1, None);
        let early = claimant(1, Priority::Normal, 1, Some(3));
        let late = claimant(0, Priority::Normal, 1, Some(4));
        assert!(stronger(&never, &early), "never granted is the oldest");
        assert!(stronger(&never, &late));
        assert!(stronger(&early, &late), "the smaller grant is the older");
        assert!(!stronger(&late, &early));

        let low_id = claimant(1, Priority::Normal, 1, Some(3));
        let high_id = claimant(2, Priority::Normal, 1, Some(3));
        assert!(stronger(&low_id, &high_id));
        assert!(!stronger(&high_id, &low_id));
        assert!(!stronger(&low_id, &low_id), "never stronger than itself");
    }

    #[test]
    fn the_score_does_not_overflow_at_the_most_runs() {
        let most = claimant(1, Priority::Low, u32::MAX, None);
        let none = claimant(2, Priority::High, 0, None);
        assert!(stronger(&none, &most));
        assert!(!stronger(&most, &none));
    }

    fn shared_with(list: &[(u128, Priority)]) -> SharedSettings {
        let mut shared = SharedSettings::default();
        for (n, priority) in list {
            shared.project_factory.insert(
                pid(*n),
                ProjectFactory {
                    on: true,
                    logins: vec![format!("login-{n}")],
                    priority: *priority,
                    ..Default::default()
                },
            );
        }
        shared
    }

    fn shares(slots: u32, list: &[(u128, Priority)]) -> Vec<u32> {
        let shared = shared_with(list);
        let book = Book::default();
        let tickets: Vec<Ticket> = list.iter().map(|(n, _)| book.ticket(pid(*n))).collect();
        for ticket in &tickets {
            assert!(book.begin(*ticket, held(0)));
        }
        for _ in 0..slots {
            let at = strongest(&book, &shared, list);
            assert!(claim_slot(&book, tickets[at], slots));
        }
        let state = book.lock();
        list.iter()
            .map(|(n, _)| state.held.get(&pid(*n)).map_or(0, |h| h.runs))
            .collect()
    }

    fn strongest(book: &Book, shared: &SharedSettings, list: &[(u128, Priority)]) -> usize {
        let state = book.lock();
        let all: Vec<Claimant> = list
            .iter()
            .map(|(n, _)| state.claimant(pid(*n), shared))
            .collect();
        let mut best = 0;
        for at in 1..all.len() {
            if stronger(&all[at], &all[best]) {
                best = at;
            }
        }
        best
    }

    #[test]
    fn high_normal_and_low_share_slots_four_to_two_to_one() {
        use Priority::{High, Low, Normal};
        let list = [(1, High), (2, Normal), (3, Low)];
        assert_eq!(shares(3, &list), vec![2, 1, 0]);
        assert_eq!(shares(5, &list), vec![3, 1, 1]);
        assert_eq!(shares(6, &list), vec![3, 2, 1]);
        assert_eq!(shares(10, &list), vec![6, 3, 1]);
    }

    #[test]
    fn a_low_project_with_the_lowest_id_does_not_take_the_first_slot_from_high() {
        use Priority::{High, Low, Normal};
        assert_eq!(
            shares(1, &[(1, Low), (2, High), (3, Normal)]),
            vec![0, 1, 0]
        );
    }

    #[test]
    fn high_two_normals_and_low_share_slots() {
        use Priority::{High, Low, Normal};
        let list = [(1, High), (2, Normal), (3, Normal), (4, Low)];
        assert_eq!(shares(6, &list), vec![3, 1, 1, 1]);
        assert_eq!(shares(10, &list), vec![5, 2, 2, 1]);
        let list = [(4, Low), (3, Normal), (2, Normal), (1, High)];
        assert_eq!(shares(6, &list), vec![1, 1, 1, 3]);
        assert_eq!(shares(10, &list), vec![1, 2, 2, 5]);
    }

    #[test]
    fn four_normals_on_six_slots_give_two_of_them_two_runs_and_two_of_them_one() {
        use Priority::Normal;
        let mut runs = shares(6, &[(1, Normal), (2, Normal), (3, Normal), (4, Normal)]);
        runs.sort_unstable();
        assert_eq!(runs, vec![1, 1, 2, 2]);
    }

    #[test]
    fn the_extra_slot_of_two_normals_alternates_between_them() {
        use Priority::Normal;
        let list = [(1, Normal), (2, Normal)];
        let shared = shared_with(&list);
        let book = Book::default();
        let tickets = [book.ticket(pid(1)), book.ticket(pid(2))];
        for ticket in tickets {
            assert!(book.begin(ticket, held(0)));
        }
        let runs = |n: u128| book.lock().held[&pid(n)].runs;
        for _ in 0..3 {
            let at = strongest(&book, &shared, &list);
            assert!(claim_slot(&book, tickets[at], 3));
        }
        assert_eq!((runs(1), runs(2)), (2, 1));
        let mut extra = vec![];
        for _ in 0..6 {
            let two = if runs(1) == 2 { 0 } else { 1 };
            book.give_run(tickets[two]);
            let at = strongest(&book, &shared, &list);
            assert!(claim_slot(&book, tickets[at], 3));
            extra.push(at);
            assert_eq!(runs(1) + runs(2), 3);
        }
        assert_eq!(extra, vec![1, 0, 1, 0, 1, 0], "{extra:?}");
    }

    #[test]
    fn a_grant_stamps_the_project_and_taking_a_slot_does_not() {
        let book = Book::default();
        let a = book.ticket(pid(1));
        assert!(book.begin(a, held(0)));
        assert!(book.take_run(a, 5));
        assert_eq!(book.lock().granted.get(&pid(1)), None);
        book.grant(a);
        assert_eq!(book.lock().granted.get(&pid(1)), Some(&1));
        book.grant(a);
        assert_eq!(book.lock().granted.get(&pid(1)), Some(&2));
        book.forget(pid(1));
        book.grant(a);
        assert_eq!(book.lock().granted.get(&pid(1)), None);
    }

    fn x_and_a_waiting_y(x_runs: u32) -> (Book, Ticket, Ticket, SharedSettings) {
        let book = Book::default();
        let x = book.ticket(pid(1));
        let y = book.ticket(pid(2));
        assert!(book.begin(x, held(x_runs)));
        assert!(book.begin(y, held(0)));
        book.wait(y, 7, "rawphp", "why");
        let shared = shared_with(&[(1, Priority::Normal), (2, Priority::Normal)]);
        (book, x, y, shared)
    }

    fn names(book: &Book, ticket: Ticket, shared: &SharedSettings) -> Vec<(String, String)> {
        book.stronger_waiting(ticket, shared)
    }

    #[test]
    fn a_waiting_project_is_named_to_a_rival_it_is_stronger_than() {
        let (book, x, y, shared) = x_and_a_waiting_y(2);
        assert_eq!(
            names(&book, x, &shared),
            vec![("rawphp".to_owned(), "why".to_owned())]
        );
        assert!(names(&book, y, &shared).is_empty(), "never itself");
        assert_eq!(book.waiting_pass(pid(2)), Some(7));
    }

    #[test]
    fn a_waiting_project_that_is_not_stronger_is_not_named() {
        let (book, x, _, shared) = x_and_a_waiting_y(0);
        assert!(names(&book, x, &shared).is_empty());
    }

    #[test]
    fn a_priority_decides_who_is_named() {
        let (book, x, _, mut shared) = x_and_a_waiting_y(0);
        shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::Low;
        assert_eq!(names(&book, x, &shared).len(), 0);
        shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::High;
        assert_eq!(names(&book, x, &shared).len(), 1);
    }

    #[test]
    fn a_project_stops_waiting_when_it_says_so_is_forgotten_or_has_a_stale_ticket() {
        let (book, x, y, shared) = x_and_a_waiting_y(2);
        book.stop_waiting(y);
        assert_eq!(book.waiting_pass(pid(2)), None);
        assert!(names(&book, x, &shared).is_empty());

        book.wait(y, 8, "rawphp", "why");
        assert_eq!(book.waiting_pass(pid(2)), Some(8));
        book.forget(pid(2));
        assert_eq!(book.waiting_pass(pid(2)), None);
        book.wait(y, 9, "rawphp", "why");
        assert_eq!(book.waiting_pass(pid(2)), None);
        let fresh = book.ticket(pid(2));
        book.wait(fresh, 10, "rawphp", "why");
        book.stop_waiting(y);
        assert_eq!(
            book.waiting_pass(pid(2)),
            Some(10),
            "a stale stop does nothing"
        );
        assert!(names(&book, y, &shared).is_empty());
    }

    #[test]
    fn forgetting_a_project_drops_its_grant_and_what_others_saw_of_it() {
        let (book, x, y, _) = x_and_a_waiting_y(2);
        assert!(claim_slot(&book, y, 9));
        book.passed(x);
        assert!(book.lock().granted.contains_key(&pid(2)));
        book.forget(pid(2));
        let state = book.lock();
        assert!(!state.granted.contains_key(&pid(2)));
        assert!(state.seen.values().all(|seen| !seen.contains_key(&pid(2))));
        drop(state);
        book.forget(pid(1));
        assert!(book.lock().seen.is_empty());
    }

    #[test]
    fn a_mark_that_stays_the_same_across_two_passes_of_a_rival_stops_counting() {
        let (book, x, y, shared) = x_and_a_waiting_y(2);
        assert_eq!(names(&book, x, &shared).len(), 1);
        book.passed(x);
        assert_eq!(names(&book, x, &shared).len(), 1, "one pass is not enough");
        book.passed(x);
        assert!(
            names(&book, x, &shared).is_empty(),
            "two passes of one mark"
        );
        book.wait(y, 8, "rawphp", "why");
        assert_eq!(names(&book, x, &shared).len(), 1);
        book.passed(x);
        assert_eq!(names(&book, x, &shared).len(), 1);
        book.passed(x);
        assert!(names(&book, x, &shared).is_empty());
    }

    #[test]
    fn an_expired_mark_is_ignored_by_the_rival_that_saw_it_and_not_by_another() {
        let (book, x, _, mut shared) = x_and_a_waiting_y(2);
        let z = book.ticket(pid(3));
        assert!(book.begin(z, held(2)));
        shared
            .project_factory
            .insert(pid(3), shared.project_factory[&pid(1)].clone());
        book.passed(x);
        book.passed(x);
        assert!(names(&book, x, &shared).is_empty());
        assert_eq!(names(&book, z, &shared).len(), 1);
    }
}
mod the_book_and_the_lease {
    use super::*;

    struct ForgetsOnCheck {
        book: Arc<Book>,
        forgot: AtomicBool,
    }

    impl Guard for ForgetsOnCheck {
        fn check(&self) -> Result<u64, LeaseLost> {
            if !self.forgot.swap(true, Ordering::SeqCst) {
                self.book.forget(project_id());
            }
            Ok(1)
        }
    }

    #[test]
    fn a_project_stopped_after_its_pass_checked_the_lease_is_not_written_back_to_the_book() {
        let mut rig = Rig::new();
        rig.run_in(3, 1, State::Building);
        rig.hub.issue(3, &["factory:building"]);
        let book = Arc::new(Book::default());
        let guard = ForgetsOnCheck {
            book: book.clone(),
            forgot: AtomicBool::new(false),
        };
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: &guard,
            tracker: &rig.tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        let report = run(&world, &mut rig.memo);
        assert!(report.lease_lost, "{report:?}");
        assert_eq!(book.runs_free(3), 3, "the stopped project holds nothing");
    }

    #[test]
    fn a_pass_that_does_not_hold_the_lease_starts_the_count_of_failed_passes_again() {
        let mut rig = Rig::new();
        rig.hub.fail("git/ref/heads/main", 2);
        rig.pass();
        rig.pass();
        rig.lease = LeaseState::HeldBy {
            machine: builder_machine(),
            generation: 4,
        };
        rig.guard = Box::new(Lost);
        rig.pass();
        rig.lease = LeaseState::Held { generation: 5 };
        rig.guard = Box::new(AlwaysHeld(5));
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        assert_eq!(
            rig.status().idle,
            None,
            "one failed pass since the not-holding one"
        );
    }
}

mod sharing_the_fleet {
    use super::*;

    const RIVAL: &str = "rawphp";

    fn held(runs: u32) -> Held {
        Held {
            runs,
            gates: 0,
            ..Held::default()
        }
    }

    fn on(login: &str, priority: Priority) -> ProjectFactory {
        ProjectFactory {
            on: true,
            logins: vec![login.into()],
            priority,
            ..Default::default()
        }
    }

    fn builder_holding(rig: &mut Rig, logins: &[&str]) {
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
    }

    fn waits(rig: &mut Rig, project: ProjectId, priority: Priority, runs: u32, name: &str) {
        rig.shared
            .project_factory
            .insert(project, on(RIVAL, priority));
        rig.book.seed(project, held(runs));
        let ticket = rig.book.ticket(project);
        rig.book.wait(ticket, 7, RIVAL, name);
    }

    fn rival_rig(x: &Rig) -> Rig {
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared
            .project_factory
            .insert(other_project(), on(LOGIN, Priority::Normal));
        y.book = x.book.clone();
        y
    }

    fn named(rig: &mut Rig, project: ProjectId, name: &str) {
        rig.shared.projects.push(foundry_proto::settings::Project {
            id: project,
            name: name.into(),
            repo: REPO.into(),
        });
    }

    fn status_pass(rig: &Rig, project: ProjectId) -> u64 {
        rig.store
            .lock()
            .unwrap()
            .statuses(project)
            .unwrap()
            .into_iter()
            .find(|(writer, _)| *writer == me())
            .map(|(_, status)| status.pass)
            .expect("a status")
    }

    fn granted(rig: &Rig, project: ProjectId) -> Option<u64> {
        rig.book.lock().granted.get(&project).copied()
    }

    #[test]
    fn a_run_that_finishes_frees_a_slot_the_waiting_project_claims_and_the_finisher_does_not() {
        let mut x = Rig::new();
        let mut runs = Vec::new();
        for n in [3, 4, 5] {
            runs.push(x.run_in(n, 1, State::Building));
            x.hub.issue(n, &["factory:building"]);
        }
        x.hub.ready(9);
        x.shared
            .project_factory
            .insert(other_project(), on(LOGIN, Priority::Normal));
        let mut y = rival_rig(&x);
        named(&mut y, other_project(), "Y");
        y.hub.ready(5);
        x.pass();
        let report = y.pass();
        assert!(y.claimed_issues().is_empty(), "{report:?}");
        assert!(y.book.waiting_pass(other_project()).is_some());

        x.ledger
            .write(
                &runs[2],
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(x.claimed_issues().is_empty(), "{:?}", x.claimed_issues());
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Y")
        );
        assert_eq!(x.book.runs_free(3), 1, "the slot is still free for Y");

        let report = y.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(y.claimed_issues(), vec![5]);
        assert_eq!(x.book.runs_free(3), 0);
    }

    #[test]
    fn a_claim_that_placement_refuses_stamps_no_grant_and_one_that_is_made_does() {
        let mut x = Rig::new();
        x.hub.ready(5);
        x.view = StoreView::builder().online(me()).build();
        x.pass();
        assert!(x.claimed_issues().is_empty());
        assert_eq!(
            granted(&x, project_id()),
            None,
            "a refused claim is no grant"
        );
        builder_holding(&mut x, &[LOGIN]);
        x.pass();
        assert_eq!(x.claimed_issues(), vec![5]);
        assert_eq!(granted(&x, project_id()), Some(1));
    }

    #[test]
    fn a_claim_that_reuses_its_own_triage_slot_is_not_held_back_for_a_waiting_project() {
        let mut x = Rig::new();
        x.fleet_settings(|f| f.max_runs = 1);
        x.hub.ready(5);
        x.run_in(5, 1, State::Triage);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let reason = waiting_reason(&report, 5).unwrap_or_default();
        assert!(
            !reason.contains("waiting behind") && !reason.contains("kept for"),
            "{report:?}"
        );
    }

    #[test]
    fn a_machine_kept_for_an_earlier_issue_does_not_hold_back_a_claim_that_reuses_its_own_slot() {
        let mut x = Rig::new();
        x.hub.ready(4);
        x.hub.ready(5);
        x.run_in(5, 1, State::Triage);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            waiting_reason(&report, 4).as_deref(),
            Some("waiting behind Y")
        );
        assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn a_refusal_of_a_claim_that_reuses_its_own_slot_does_not_replace_the_reason_kept_for_later_issues()
     {
        let mut x = Rig::new();
        for n in [4, 5, 6] {
            x.hub.ready(n);
        }
        x.run_in(5, 1, State::Triage);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        x.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 8))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into(), RIVAL.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(x.claimed_issues().is_empty(), "{report:?}");
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
            "{report:?}"
        );
        for n in [4, 6] {
            assert_eq!(
                waiting_reason(&report, n).as_deref(),
                Some("waiting behind Y"),
                "{report:?}"
            );
        }
    }

    #[test]
    fn a_refusal_of_a_claim_that_reuses_its_own_slot_that_comes_first_is_not_kept_for_later_issues()
    {
        let mut x = Rig::new();
        for n in [4, 5] {
            x.hub.ready(n);
        }
        x.run_in(4, 1, State::Triage);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        x.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 8))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into(), RIVAL.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            waiting_reason(&report, 4).is_some_and(|r| r.contains("no machine")),
            "{report:?}"
        );
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("waiting behind Y"),
            "{report:?}"
        );
    }

    #[test]
    fn an_issue_kept_as_blocked_from_an_earlier_read_does_not_make_the_project_wait_for_a_slot() {
        let mut x = Rig::new();
        x.fleet_settings(|f| f.max_runs = 1);
        x.hub.ready(5);
        x.hub.issue(2, &[]);
        x.hub.edit(5, |issue| issue.linked = vec![2]);
        x.pass();
        assert!(x.claimed_issues().is_empty());
        assert_eq!(x.book.waiting_pass(project_id()), None);

        x.book.seed(other_project(), held(1));
        x.clock.advance(Duration::from_secs(30));
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
    }

    #[test]
    fn an_issue_edited_since_its_blocked_read_counts_as_unblocked_when_no_slot_is_free() {
        let mut x = Rig::new();
        x.fleet_settings(|f| f.max_runs = 1);
        x.hub.ready(5);
        x.hub.issue(2, &[]);
        x.hub.edit(5, |issue| issue.linked = vec![2]);
        x.pass();
        x.hub
            .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
        x.book.seed(other_project(), held(1));
        x.clock.advance(SNAPSHOT_EVERY);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
    }

    #[test]
    fn an_issue_whose_kept_verdict_has_lapsed_counts_as_unblocked_when_no_slot_is_free() {
        let mut x = Rig::new();
        x.fleet_settings(|f| f.max_runs = 1);
        x.hub.ready(5);
        x.hub.issue(2, &[]);
        x.hub.edit(5, |issue| issue.linked = vec![2]);
        x.pass();
        x.book.seed(other_project(), held(1));
        x.clock.advance(BLOCKERS_EVERY);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
    }

    #[test]
    fn a_claim_that_reuses_its_own_slot_waits_behind_a_refusal_that_kept_no_machine() {
        let mut x = Rig::new();
        x.hub.ready(4);
        x.hub.ready(5);
        x.hub.issue(2, &[]);
        x.hub.edit(5, |issue| issue.linked = vec![2]);
        x.run_in(5, 1, State::Triage);
        x.view = StoreView::builder().online(me()).build();
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(x.claimed_issues().is_empty(), "{report:?}");
        let refused = waiting_reason(&report, 4).unwrap_or_default();
        assert!(refused.contains("no machine"), "{report:?}");
        assert_eq!(waiting_reason(&report, 5), Some(refused), "{report:?}");
    }

    #[test]
    fn a_ready_issue_whose_claim_is_refused_or_fails_does_not_make_the_project_wait() {
        let mut refused = Rig::new();
        refused.hub.ready(5);
        refused.hub.lock().config = CONFIG.replace("[tom]", "[ann]");
        let ticket = refused.book.ticket(project_id());
        refused.book.wait(ticket, 1, LOGIN, "X");
        let report = refused.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(refused.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(refused.book.waiting_pass(project_id()), None, "{report:?}");

        let mut fails = Rig::new();
        let older = fails.run_in(5, 1, State::Building);
        fails
            .ledger
            .write(
                &older,
                &Event::GateCheckout {
                    attempt: 1,
                    dir: "/gate".into(),
                    sha: SHA.into(),
                    base_sha: SHA.into(),
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        fails.hub.ready(5);
        let ticket = fails.book.ticket(project_id());
        fails.book.wait(ticket, 1, LOGIN, "X");
        let report = fails.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(fails.claimed_issues().is_empty(), "{report:?}");
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("is running")),
            "{report:?}"
        );
        assert_eq!(fails.book.waiting_pass(project_id()), None, "{report:?}");
    }

    #[test]
    fn a_ready_issue_whose_claim_is_skipped_does_not_make_the_project_wait() {
        let mut x = Rig::new();
        x.hub.ready(5);
        x.hub
            .edit(5, |issue| issue.assignees = vec!["someone".into()]);
        let ticket = x.book.ticket(project_id());
        x.book.wait(ticket, 1, LOGIN, "X");
        let report = x.pass();
        assert!(x.claimed_issues().is_empty());
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
            "{report:?}"
        );
        assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
    }

    #[test]
    fn the_pass_asks_again_before_each_claim_since_its_own_runs_grow() {
        let mut x = Rig::new();
        x.hub.ready(9);
        x.hub.ready(10);
        waits(&mut x, other_project(), Priority::Normal, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(x.claimed_issues(), vec![9]);
        assert_eq!(
            waiting_reason(&report, 10).as_deref(),
            Some("waiting behind Y")
        );
    }

    #[test]
    fn a_waiting_project_is_named_by_its_name_and_its_mark_is_its_passs_number() {
        let mut x = Rig::new();
        for n in [3, 4] {
            x.run_in(n, 1, State::Building);
            x.hub.issue(n, &["factory:building"]);
        }
        x.hub.ready(9);
        named(&mut x, project_id(), "Xname");
        x.shared
            .project_factory
            .insert(other_project(), on(LOGIN, Priority::Normal));
        let mut y = rival_rig(&x);
        named(&mut y, other_project(), "Yname");
        y.fleet_settings(|f| f.max_runs = 0);
        y.hub.ready(5);

        y.pass();
        let first = y.book.waiting_pass(other_project());
        assert_eq!(first, Some(status_pass(&y, other_project())));
        y.pass();
        let second = y.book.waiting_pass(other_project());
        assert_eq!(second, Some(status_pass(&y, other_project())));
        assert!(second > first, "{first:?} {second:?}");

        let report = x.pass();
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Yname")
        );
        assert_eq!(
            x.book.waiting_pass(project_id()),
            Some(status_pass(&x, project_id()))
        );
        assert_eq!(x.book.lock().waiting[&project_id()].name, "Xname");
        let mut z = Rig::new();
        z.hub.ready(5);
        z.fleet_settings(|f| f.max_runs = 0);
        z.pass();
        assert_eq!(z.book.lock().waiting[&project_id()].name, REPO);
    }

    #[test]
    fn a_machine_that_holds_only_the_claimers_login_is_free_to_it_whoever_waits() {
        let mut x = Rig::new();
        x.hub.ready(9);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN]);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(x.claimed_issues(), vec![9]);
    }

    #[test]
    fn a_mark_that_stops_changing_holds_a_project_back_for_two_of_its_passes() {
        let mut x = Rig::new();
        x.hub.ready(9);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        for _ in 0..2 {
            let report = x.pass();
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Y")
            );
            assert!(x.claimed_issues().is_empty());
        }
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(x.claimed_issues(), vec![9], "the mark no longer holds it");
    }

    #[test]
    fn a_mark_that_is_set_again_holds_a_project_back_again() {
        let mut x = Rig::new();
        x.hub.ready(9);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        x.pass();
        x.pass();
        let ticket = x.book.ticket(other_project());
        x.book.wait(ticket, 8, RIVAL, "Y");
        let report = x.pass();
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Y")
        );
        assert!(x.claimed_issues().is_empty());
    }

    #[test]
    fn every_project_that_is_waited_behind_is_named() {
        let mut x = Rig::new();
        x.hub.ready(9);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        waits(
            &mut x,
            ProjectId(uuid::Uuid::from_u128(0x7003)),
            Priority::High,
            0,
            "Z",
        );
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        let report = x.pass();
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Y, Z")
        );
    }

    #[test]
    fn a_machine_refused_for_another_reason_puts_the_kept_for_in_the_list() {
        let mut x = Rig::new();
        x.hub.ready(9);
        x.hub.ready(10);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        let second = MachineId(uuid::Uuid::from_u128(0x3));
        x.shared.machines.push(Machine {
            id: second,
            name: "second".into(),
            address: String::new(),
            key: Hex::default(),
        });
        x.shared.limits.insert(second, limits(1));
        let held_by = |logins: &[&str]| MachineHeld {
            logins: logins.iter().map(|l| (*l).to_owned()).collect(),
            skill: true,
            ..Default::default()
        };
        x.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .online(second)
            .sample(sample(builder_machine(), 0))
            .sample(sample(second, 1))
            .held(builder_machine(), held_by(&[LOGIN, RIVAL]))
            .held(second, held_by(&[LOGIN]))
            .build();
        let report = x.pass();
        let reason =
            "no machine can take it now: builder: kept for Y; second: sessions 1 at limit 1";
        assert_eq!(waiting_reason(&report, 9).as_deref(), Some(reason));
        assert_eq!(waiting_reason(&report, 10).as_deref(), Some(reason));
        assert!(x.claimed_issues().is_empty());
    }

    #[test]
    fn a_project_with_a_ready_issue_left_for_a_slot_or_a_machine_is_waiting() {
        let mut slot = Rig::new();
        slot.fleet_settings(|f| f.max_runs = 1);
        slot.book.seed(other_project(), held(1));
        slot.hub.ready(5);
        slot.pass();
        assert!(slot.book.waiting_pass(project_id()).is_some());

        let mut machine = Rig::new();
        machine.view = StoreView::builder().online(me()).build();
        machine.hub.ready(5);
        machine.pass();
        assert!(machine.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn a_project_that_claims_all_it_has_is_not_waiting() {
        let mut x = Rig::new();
        x.hub.ready(5);
        let ticket = x.book.ticket(project_id());
        x.book.wait(ticket, 1, LOGIN, "X");
        x.pass();
        assert_eq!(x.claimed_issues(), vec![5]);
        assert_eq!(x.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn a_paused_project_and_a_paused_fleet_are_never_waiting() {
        for fleet in [false, true] {
            let mut x = Rig::new();
            x.hub.ready(5);
            if fleet {
                x.fleet_settings(|f| f.paused = true);
            } else {
                x.project_settings(|p| p.paused = true);
            }
            let ticket = x.book.ticket(project_id());
            x.book.wait(ticket, 1, LOGIN, "X");
            let report = x.pass();
            assert!(x.claimed_issues().is_empty());
            assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
            assert_eq!(x.book.waiting_pass(project_id()), None, "fleet {fleet}");
        }
    }

    #[test]
    fn a_project_whose_ready_issues_are_all_blocked_is_never_waiting() {
        let mut x = Rig::new();
        x.hub.issue(4, &[]);
        x.hub.ready(5);
        x.hub.edit(5, |issue| issue.linked = vec![4]);
        let ticket = x.book.ticket(project_id());
        x.book.wait(ticket, 1, LOGIN, "X");
        x.pass();
        assert!(x.claimed_issues().is_empty());
        assert_eq!(x.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn a_postponed_issue_does_not_make_a_project_wait() {
        let mut x = Rig::new();
        x.hub.issue(5, &["factory:ready", "postponed"]);
        x.pass();
        assert_eq!(x.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn a_pass_that_does_not_hold_the_lease_stops_waiting() {
        for lease in [
            LeaseState::NoToken,
            LeaseState::HeldBy {
                machine: builder_machine(),
                generation: 4,
            },
        ] {
            let mut x = Rig::new();
            x.hub.ready(5);
            let ticket = x.book.ticket(project_id());
            x.book.wait(ticket, 1, LOGIN, "X");
            x.lease = lease;
            x.guard = Box::new(Lost);
            x.pass();
            assert_eq!(x.book.waiting_pass(project_id()), None);
        }
    }

    struct LostOnceWaiting {
        book: Arc<Book>,
    }

    impl Guard for LostOnceWaiting {
        fn check(&self) -> Result<u64, LeaseLost> {
            if self.book.waiting_pass(project_id()).is_some() {
                Err(LeaseLost {
                    reason: "the test's guard lost the lease once the project waited".into(),
                })
            } else {
                Ok(1)
            }
        }
    }

    #[test]
    fn a_pass_that_loses_the_lease_after_its_claims_left_an_issue_stops_waiting() {
        let mut x = Rig::new();
        x.fleet_settings(|f| f.max_runs = 0);
        x.hub.ready(5);
        let run = x.run_in(4, 1, State::Building);
        x.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        x.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .workspace(workspace_record(
                builder_machine(),
                WorkspaceId(uuid::Uuid::from_u128(0x44)),
                "fac/4-1",
            ))
            .build();
        x.guard = Box::new(LostOnceWaiting {
            book: x.book.clone(),
        });
        let report = x.pass();
        assert!(report.lease_lost, "{report:?}");
        assert!(report.archived.is_empty(), "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
    }

    #[test]
    fn a_rival_pass_that_fails_does_not_age_a_waiting_mark() {
        let mut x = Rig::new();
        x.hub.ready(9);
        waits(&mut x, other_project(), Priority::High, 0, "Y");
        builder_holding(&mut x, &[LOGIN, RIVAL]);
        x.hub.fail("search(type: ISSUE", 2);
        for _ in 0..2 {
            let report = x.pass();
            assert!(report.failed.is_some(), "{report:?}");
        }
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Y"),
            "two failed passes are not two passes that saw the mark"
        );
    }

    #[test]
    fn with_every_project_normal_and_nobody_waiting_a_claim_is_as_it_was() {
        let mut x = Rig::new();
        x.hub.ready(5);
        x.hub.ready(6);
        x.shared
            .project_factory
            .insert(other_project(), on(LOGIN, Priority::Normal));
        x.book.seed(other_project(), held(1));
        x.pass();
        assert_eq!(x.claimed_issues(), vec![5, 6]);
    }
}

mod a_run_this_build_cannot_read {
    use super::*;

    pub(super) fn unreadable_row(rig: &Rig, run: &RunId) {
        let owner = MachineId::random();
        let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![
                format!("{run}/{owner}/1"),
                owner.to_string(),
                r#"{"kind":"run_event","later":true}"#
            ],
        )
        .unwrap();
    }

    #[test]
    fn the_sweep_notes_it_and_the_pass_goes_on() {
        let mut rig = Rig::new();
        unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            report
                .runs
                .contains(&(RunId::new(REPO, 5, 1).unwrap(), UNREADABLE_SWEPT.into())),
            "the run is noted: {report:?}"
        );
        assert_eq!(rig.status().idle, None);
        let again = rig.pass();
        assert_eq!(again.failed, None, "{again:?}");
        assert_eq!(rig.status().pass, 2);
    }

    #[test]
    fn its_issue_is_not_claimed_and_does_not_end_the_pass() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        let reason = waiting_reason(&report, 5).unwrap_or_default();
        assert!(reason.contains("cannot be read"), "{reason}");
        assert!(
            rig.status().ready.iter().any(|w| w.issue == 5),
            "the ready queue lists it with the reason"
        );
    }

    #[test]
    fn it_holds_its_slot_and_is_not_counted_as_freed() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
    }
}

mod a_ready_issue_whose_own_run_holds_the_last_slot {
    use super::*;

    fn rig_with(state: State, session: bool) -> (Rig, RunId) {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = rig.run_in(5, 1, state);
        if session {
            rig.ledger
                .write(
                    &run,
                    &Event::SessionLaunched {
                        thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                        worktree: None,
                        branch: Some("fac/5-1".into()),
                        model_instance: None,
                        model: None,
                        model_options: None,
                        resumed_from: None,
                        base: Some("main".into()),
                        title: Some("Issue 5".into()),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }
        rig.hub.ready(5);
        (rig, run)
    }

    #[test]
    fn is_claimed_in_the_slot_of_its_triage_run_that_has_no_session() {
        let (mut rig, _) = rig_with(State::Triage, false);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(rig.book.runs_free(1), 0, "the claim holds the one slot");
    }

    #[test]
    fn is_claimed_again_in_the_slot_of_its_run_whose_claim_lost_the_lease_after_the_comment() {
        let cut = (0..200)
            .map(|checks| {
                let mut rig = Rig::new();
                rig.fleet_settings(|f| f.max_runs = 1);
                rig.hub.ready(5);
                rig.guard_for(checks);
                rig.pass();
                rig
            })
            .find(|rig| rig.claimed_issues() == vec![5]);
        let mut rig = cut.expect("a pass that loses the lease right after the claim's comment");
        let first = RunId::new(REPO, 5, 1).unwrap();
        assert_eq!(rig.hub.labels(5), ["factory:ready"]);
        assert_ne!(
            rig.ledger.read(&first).unwrap().pop().unwrap().event,
            "finished"
        );
        rig.guard = Box::new(AlwaysHeld(1));
        rig.hub.lost.store(false, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5, 5], "{report:?}");
        assert_eq!(report.claimed, vec![RunId::new(REPO, 5, 2).unwrap()]);
        assert_eq!(
            rig.ledger.read(&first).unwrap().pop().unwrap().event,
            "finished"
        );
        assert_eq!(rig.book.runs_free(1), 0, "the claim holds the one slot");
    }

    #[test]
    fn waits_while_its_run_has_a_session_or_is_building() {
        for (state, session) in [(State::Triage, true), (State::Building, false)] {
            let (mut rig, _) = rig_with(state, session);
            let report = rig.pass();
            assert!(
                rig.claimed_issues().is_empty(),
                "{state:?} {session}: {report:?}"
            );
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some(NO_SLOT),
                "{state:?} {session}: {report:?}"
            );
        }
    }
}

mod a_cut_short_claim_whose_issue_left_ready {
    use super::*;

    fn cut(labels: &[&str]) -> Rig {
        (0..200)
            .map(|checks| {
                let mut rig = Rig::new();
                rig.fleet_settings(|f| f.max_runs = 1);
                rig.hub.ready(5);
                rig.hub.ready(6);
                rig.guard_for(checks);
                rig.pass();
                rig
            })
            .find(|rig| {
                rig.claimed_issues() == vec![5]
                    && rig.hub.labels(5) == labels
                    && rig.hub.lock().issues[&5].assignees.is_empty()
            })
            .expect("a pass that loses the lease part way through the claim")
    }

    fn first() -> RunId {
        RunId::new(REPO, 5, 1).unwrap()
    }

    fn finished(rig: &Rig) -> bool {
        rig.ledger
            .read(&first())
            .unwrap()
            .iter()
            .any(|e| e.event == "finished")
    }

    fn held_again(rig: &mut Rig) {
        rig.guard = Box::new(AlwaysHeld(1));
        rig.hub.lost.store(false, Ordering::SeqCst);
    }

    #[test]
    fn moved_to_proposed_is_finished_and_its_slot_goes_to_the_next_ready_issue() {
        for labels in [&["factory:triage"][..], &["factory:ready"][..]] {
            let mut rig = cut(labels);
            assert!(!finished(&rig), "{labels:?}");
            rig.hub
                .edit(5, |issue| issue.labels = vec!["factory:proposed".into()]);
            held_again(&mut rig);
            for _ in 0..2 {
                let report = rig.pass();
                assert_eq!(report.failed, None, "{labels:?}: {report:?}");
            }
            assert!(finished(&rig), "{labels:?}");
            assert_eq!(rig.claimed_issues(), vec![5, 6], "{labels:?}");
            assert_eq!(rig.hub.labels(5), ["factory:proposed"]);
            assert_eq!(
                rig.book.runs_free(1),
                0,
                "the claim of #6 holds the one slot"
            );
        }
    }

    #[test]
    fn left_at_ready_is_claimed_again_and_the_next_ready_issue_waits() {
        let mut rig = cut(&["factory:ready"]);
        held_again(&mut rig);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 5]);
        assert!(finished(&rig));
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 5]);
    }
}

mod a_pass_that_panics {
    use super::*;

    struct Panics;

    impl crate::factory::github::Gh for Panics {
        fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
            panic!("an answer of a shape nobody expected");
        }
    }

    fn panicking(rig: &mut Rig) {
        rig.tracker = Hiding::new(Arc::new(Panics), Arc::new(|text: &str| text.to_string()));
    }

    #[test]
    fn is_counted_as_a_failed_pass_and_says_so() {
        let mut rig = Rig::new();
        panicking(&mut rig);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert_eq!(rig.memo.failures, 1);
        assert_eq!(rig.status().pass, 1, "a status is written");
    }

    #[test]
    fn three_in_a_row_make_the_status_idle() {
        let mut rig = Rig::new();
        panicking(&mut rig);
        for _ in 0..IDLE_AFTER_FAILURES {
            rig.pass();
        }
        let idle = rig.status().idle.unwrap_or_default();
        assert!(idle.contains("3 passes in a row failed"), "{idle}");
    }

    #[test]
    fn keeps_what_the_last_good_pass_found() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.pass();
        assert!(rig.memo.last.is_some());
        panicking(&mut rig);
        rig.pass();
        assert!(rig.memo.last.is_some(), "the memo is not reset");
        assert_eq!(rig.memo.failures, 1);
        assert_eq!(
            rig.status().ready.len(),
            1,
            "the last good results are written again"
        );
    }
}

mod a_project_on_a_host_that_waits {
    use super::*;
    use crate::factory::worker::{HostPlace, HostState};
    use foundry_proto::factory::RunOnHost;

    const REFUSED: &str = "the Vims profile does not hold the factory-build skill";
    const QUOTA: &str = "QUOTA_EXCEEDED: the quota is spent";

    fn on_vims() -> Rig {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig
    }

    fn finishing_on_vims() -> Rig {
        let mut rig = Rig::new();
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.project
            .finishing
            .insert(RunId::new(REPO, 9, 1).unwrap(), HostKind::Vims);
        rig
    }

    fn left_for_no_machine(report: &PassReport, issue: u64) -> bool {
        waiting_reason(report, issue).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED))
    }

    fn waits(why: &str) -> Option<HostState> {
        Some(HostState {
            waits: Some(why.into()),
            ..HostState::default()
        })
    }

    fn place(waits_on: Option<&str>) -> HostPlace {
        HostPlace {
            workspace: "fac/5-1".into(),
            waits_on: waits_on.map(str::to_owned),
            rested: false,
            slotless: false,
            excused: Vec::new(),
            power: None,
            workspaces: Vec::new(),
        }
    }

    fn live(rig: &Rig, issue: u64, state: State) -> RunId {
        let run = rig.run_in(issue, 1, state);
        if state == State::PrOpen {
            for step in ["build-session-ended", "build-archiving", "build-archived"] {
                rig.ledger
                    .write(
                        &run,
                        &Event::StepChanged { step: step.into() },
                        &Cause::new(CauseStep::Start, "test"),
                    )
                    .unwrap();
            }
        }
        rig.hub.issue(issue, &[state.label()]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        run
    }

    fn claim_writes(rig: &Rig) -> usize {
        rig.hub
            .writes()
            .iter()
            .filter(|w| w.contains("foundry:claim"))
            .count()
    }

    #[test]
    fn a_condition_that_fails_rules_vims_out_and_leaves_the_issue_in_ready() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some(REFUSED.into()),
            ..HostState::default()
        }));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(claim_writes(&rig), 0);
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        assert_eq!(rig.status().idle, None);
        assert!(rig.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn a_step_that_waits_on_a_refusal_rules_vims_out_and_keeps_a_ready_issue_in_ready_with_no_comment()
     {
        let mut rig = on_vims();
        rig.hub.ready(5);
        rig.worker.inner.on_host_state(waits(QUOTA));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(rig.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn a_claim_waits_when_the_host_has_no_room_for_its_machine() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        let no_room = "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";
        rig.worker.inner.on_room(Err(no_room.into()));
        let report = rig.pass();
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert!(rig.book.waiting_pass(project_id()).is_some());
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
    }

    #[test]
    fn a_fleet_project_asks_its_worker_for_no_room() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.worker.inner.on_room(Err("no".into()));
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
    }

    #[test]
    fn factory_idle_is_raised_with_vims_s_reason_on_the_third_pass_of_a_wait_and_not_the_second() {
        let mut rig = finishing_on_vims();
        rig.worker.inner.on_host_state(waits(QUOTA));
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        let idle = rig.status().idle.expect("idle on the third pass");
        assert!(idle.contains(QUOTA) && idle.contains("3 passes"), "{idle}");
        rig.worker.inner.on_host_state(None);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.worker.inner.on_host_state(waits(QUOTA));
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None);
    }

    #[test]
    fn the_pass_that_claims_on_vims_is_the_first_pass_of_the_wait_its_create_meets() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        rig.worker.inner.on_host_state_after_create(HostState {
            waits: Some(QUOTA.into()),
            ..HostState::default()
        });
        let report = rig.pass();
        let [run] = report.claimed.as_slice() else {
            panic!("one claim on Vims: {report:?}");
        };
        assert_eq!(rig.status().idle, None);
        rig.project.finishing.insert(run.clone(), HostKind::Vims);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        let idle = rig
            .status()
            .idle
            .expect("idle on the third pass of the wait");
        assert!(idle.contains(QUOTA) && idle.contains("3 passes"), "{idle}");
    }

    #[test]
    fn three_passes_that_could_not_ask_vims_raise_idle_though_its_sign_in_answered() {
        let mut rig = finishing_on_vims();
        rig.worker.inner.on_host_state(Some(HostState {
            unasked: Some("Vims did not answer `templates show`".into()),
            ..HostState::default()
        }));
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        let idle = rig.status().idle.expect("idle on the third pass");
        assert!(
            idle.contains("Vims has not answered for 3 passes"),
            "{idle}"
        );
        rig.worker.inner.on_host_state(None);
        rig.pass();
        assert_eq!(rig.status().idle, None);
    }

    #[test]
    fn a_run_seen_finished_is_told_to_the_worker_once() {
        let mut rig = on_vims();
        let run = rig.run_in(4, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.pass();
        rig.pass();
        assert_eq!(rig.worker.inner.ended_runs(), [run]);
    }

    #[test]
    fn three_passes_on_which_vims_could_not_be_reached_raise_idle_and_two_do_not() {
        let mut rig = finishing_on_vims();
        rig.host_online = Some(false);
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        let idle = rig.status().idle.expect("idle on the third pass");
        assert!(
            idle.contains("Vims has not answered for 3 passes"),
            "{idle}"
        );
        rig.host_online = Some(true);
        rig.pass();
        assert_eq!(rig.status().idle, None);
    }

    #[test]
    fn a_run_whose_create_was_refused_holds_no_slot_and_takes_one_to_send_it_again() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = live(&rig, 5, State::Triage);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&run, slotless);
        rig.pass();
        assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
        assert_eq!(rig.book.runs_free(1), 1);
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(!live.holds_slot, "{live:?}");
    }

    #[test]
    fn a_slotless_run_is_not_granted_a_slot_when_none_is_free() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 0);
        let run = live(&rig, 5, State::Triage);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&run, slotless);
        rig.pass();
        assert!(rig.worker.inner.grants().is_empty());
    }

    #[test]
    fn a_run_with_a_workspace_holds_its_slot_and_is_granted_nothing() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = live(&rig, 5, State::Building);
        rig.worker.inner.on_host_place(&run, place(None));
        rig.pass();
        assert!(rig.worker.inner.grants().is_empty());
        assert_eq!(rig.book.runs_free(1), 0);
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(live.holds_slot, "{live:?}");
    }

    #[test]
    fn a_vims_gate_that_waits_for_room_leaves_the_gate_slot_to_a_fleet_project() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_gates = 1);
        let run = live(&rig, 5, State::Building);
        let sha = "1111111111111111111111111111111111111111";
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {sha} {sha} vims"),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.worker.inner.on_host_place(&run, place(None));
        rig.worker.inner.on_room(Err("no room".into()));
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(!live.holds_gate, "{live:?}");
        let fleet = rig.book.ticket(other_project());
        assert!(rig.book.begin(fleet, Held::default()));
        assert!(
            rig.book.take_gate(fleet, 1, None),
            "the fleet project's gate takes the one slot"
        );
    }

    fn a_vims_gate_requested(rig: &mut Rig) -> RunId {
        let run = super::following_a_building_run::building_with_report(rig);
        let sha = "1111111111111111111111111111111111111111";
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &run,
                &Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                &cause,
            )
            .unwrap();
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {sha} {sha} vims"),
                },
                &cause,
            )
            .unwrap();
        run
    }

    #[test]
    fn a_vims_gate_that_waits_on_its_pause_past_the_time_limit_makes_the_run_stuck() {
        use crate::factory::messages::TIME_LIMIT;
        use crate::wall::system_ms;
        const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
        let mut rig = on_vims();
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
        let run = a_vims_gate_requested(&mut rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
            "the build workspace's pause is under way".into(),
        )));
        let report = rig.pass();
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, said)| said)
            .collect();
        assert_eq!(said, [&format!("stuck: {TIME_LIMIT}")], "{:?}", report.runs);
    }

    #[test]
    fn a_vims_gate_with_room_takes_the_gate_slot_when_it_is_made_or_waits_for_one() {
        use crate::factory::runs::gating::NO_GATE_SLOT;
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_gates = 1);
        a_vims_gate_requested(&mut rig);
        let report = rig.pass();
        assert_eq!(
            rig.creates().len(),
            1,
            "the gate is made: {:?}",
            report.runs
        );
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_gates = 1);
        let run_b = a_vims_gate_requested(&mut rig);
        let fleet = rig.book.ticket(other_project());
        assert!(rig.book.begin(
            fleet,
            Held {
                gates: 1,
                ..Held::default()
            }
        ));
        let report = rig.pass();
        assert!(rig.creates().is_empty(), "{:?}", report.runs);
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run_b)
            .map(|(_, said)| said)
            .collect();
        assert!(said.iter().any(|s| s.contains(NO_GATE_SLOT)), "{said:?}");
    }

    #[test]
    fn room_goes_to_a_wake_then_a_gate_then_the_rest_in_the_order_of_a_pass() {
        let mut rig = on_vims();
        let building = live(&rig, 1, State::Building);
        let gating = live(&rig, 2, State::Building);
        rig.ledger
            .write(
                &gating,
                &Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let rested = live(&rig, 3, State::Building);
        let both = live(&rig, 4, State::Building);
        rig.ledger
            .write(
                &both,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {SHA} {SHA2} vims"),
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        for run in [&rested, &both] {
            let mut at_rest = place(None);
            at_rest.rested = true;
            rig.worker.inner.on_host_place(run, at_rest);
        }
        let report = rig.pass();
        let order: Vec<RunId> = report.runs.iter().map(|(run, _)| run.clone()).collect();
        assert_eq!(order, [rested, gating, both, building], "{:?}", report.runs);
    }

    #[test]
    fn the_slot_taken_for_a_retry_that_stays_held_is_given_back_in_the_same_pass() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let first = live(&rig, 5, State::Triage);
        let second = live(&rig, 6, State::Triage);
        for run in [&first, &second] {
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(run, slotless);
        }
        rig.pass();
        assert_eq!(rig.worker.inner.grants(), [first.clone(), second.clone()]);
        assert_eq!(rig.worker.inner.revokes(), [first, second]);
    }

    #[test]
    fn the_slot_of_a_retry_that_was_sent_stays_taken() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let first = live(&rig, 5, State::Triage);
        let second = live(&rig, 6, State::Triage);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&first, slotless.clone());
        rig.worker.inner.on_host_place(&second, slotless);
        rig.worker.inner.on_place_after_grant(&first, place(None));
        rig.pass();
        assert_eq!(rig.worker.inner.grants(), [first]);
    }

    #[test]
    fn a_claim_whose_create_is_refused_stops_the_next_claim_of_the_pass() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        rig.hub.ready(6);
        rig.worker.inner.on_host_state_after_create(HostState {
            waits: Some(QUOTA.into()),
            ..HostState::default()
        });
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
        assert!(left_for_no_machine(&report, 6), "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn a_feedback_retry_gives_its_slot_to_a_claim_unless_it_was_sent() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = live(&rig, 5, State::PrOpen);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&run, slotless.clone());
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = live(&rig, 5, State::PrOpen);
        rig.worker.inner.on_host_place(&run, slotless);
        rig.worker.inner.on_place_after_grant(&run, place(None));
        rig.hub.ready(6);
        rig.pass();
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn a_feedback_round_whose_create_was_refused_is_granted_a_slot_to_send_it_again() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = live(&rig, 5, State::PrOpen);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&run, slotless);
        rig.pass();
        assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
        assert_eq!(
            rig.book.runs_free(1),
            1,
            "the unsent retry gave its slot back"
        );
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 0);
        let run = live(&rig, 5, State::PrOpen);
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(&run, slotless);
        rig.pass();
        assert!(rig.worker.inner.grants().is_empty());
    }

    #[test]
    fn a_vims_run_shows_where_it_is_and_what_it_waits_on() {
        let mut rig = on_vims();
        let run = live(&rig, 5, State::Building);
        rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert_eq!(
            live.host,
            Some(RunOnHost {
                kind: HostKind::Vims,
                workspace: "fac/5-1".into(),
                unreachable: false,
                waits_on: Some(QUOTA.into()),
                power: None,
                workspaces: Vec::new(),
            })
        );
        rig.host_online = Some(false);
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(live.host.as_ref().is_some_and(|host| host.unreachable));
    }

    fn two_hours_in(rig: &mut Rig) -> RunId {
        use crate::wall::system_ms;
        const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
        let run = super::following_a_building_run::building_with_report(rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        run
    }

    #[test]
    fn a_wait_the_host_excuses_is_left_out_of_the_time_limit() {
        use crate::factory::messages::TIME_LIMIT;
        use crate::wall::system_ms;
        const HOUR_MS: u64 = 60 * 60 * 1000;
        let said = |report: &PassReport, run: &RunId| -> Vec<String> {
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, said)| said.clone())
                .collect()
        };
        let mut rig = on_vims();
        let run = two_hours_in(&mut rig);
        let mut waited = place(Some(QUOTA));
        let now = system_ms();
        waited.excused = vec![(now - HOUR_MS, now)];
        rig.worker.inner.on_host_place(&run, waited);
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let within = said(&report, &run);
        assert!(
            !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
            "{report:?}"
        );
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
        assert!(
            (59..=61).contains(&runs[0].minutes_used),
            "{}",
            runs[0].minutes_used
        );
        let mut rig = on_vims();
        let run = two_hours_in(&mut rig);
        rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
        let report = rig.pass();
        assert_eq!(
            said(&report, &run),
            [format!("stuck: {TIME_LIMIT}")],
            "{report:?}"
        );
    }

    #[test]
    fn an_hour_excused_in_the_host_run_record_keeps_a_restarted_holder_s_run_under_the_time_limit()
    {
        use crate::factory::messages::TIME_LIMIT;
        use crate::factory::vims::worker::{Scope, VimsState, VimsWorker};
        use crate::wall::system_ms;
        use foundry_proto::factory::{
            FactoryBody, FactoryRecord, HostRun, HostRunBody, VimsOptions, VimsRun,
        };
        const HOUR_MS: u64 = 60 * 60 * 1000;
        let restarted = |rig: &Rig| {
            let store = rig.store.clone();
            *rig.worker.place_from.lock().unwrap() = Some(Box::new(move |run: &RunId| {
                let tracker = Hiding::new(Hub::new(), Arc::new(|text: &str| text.to_string()));
                let guard = AlwaysHeld(1);
                let scope = Scope {
                    me: me(),
                    repo: REPO.into(),
                    project: project_id(),
                    login: "tomkaczocha".into(),
                    options: VimsOptions {
                        template: "widgets".into(),
                        gate_template: String::new(),
                    },
                    hide: Arc::new(|text: &str| text.to_string()),
                };
                let state: Arc<VimsState> = Arc::default();
                let worker =
                    VimsWorker::read(None, state, &store, &guard, &tracker, scope).unwrap();
                HostWorker::host_place(&worker, run)
            }));
        };
        let said = |report: &PassReport, run: &RunId| -> Vec<String> {
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, said)| said.clone())
                .collect()
        };
        let mut rig = on_vims();
        let run = two_hours_in(&mut rig);
        let now = system_ms();
        {
            let mut store = rig.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            let record = FactoryRecord {
                owner: me(),
                version,
                body: FactoryBody::HostRun(HostRun {
                    run: run.clone(),
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: Vec::new(),
                        excused: vec![(now - HOUR_MS, now)],
                        turn_mode: Default::default(),
                        placed_by: None,
                    }),
                }),
            };
            store.apply_factory(&record, me()).unwrap();
        }
        restarted(&rig);
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let within = said(&report, &run);
        assert!(
            !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
            "{report:?}"
        );
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
        assert!(
            (59..=61).contains(&runs[0].minutes_used),
            "{}",
            runs[0].minutes_used
        );
        let mut rig = on_vims();
        let run = two_hours_in(&mut rig);
        restarted(&rig);
        let report = rig.pass();
        assert_eq!(
            said(&report, &run),
            [format!("stuck: {TIME_LIMIT}")],
            "{report:?}"
        );
    }

    #[test]
    fn a_triage_run_whose_vims_create_cannot_go_ahead_shows_why_on_its_host() {
        use crate::factory::vims::worker::{Scope, VimsState, VimsWorker};
        use crate::factory::vims::{FakeVims, Reply, Vims};
        use crate::factory::worker::{CreateWorkspace, Target};
        use crate::workspaces::{Checkout, FactoryTag, Setup};
        use foundry_proto::factory::VimsOptions;
        const WHY: &str = "looking up the create of the build workspace: \
             Vims refused it: INVALID_ARGUMENT: idempotencyKey is invalid";
        let mut rig = on_vims();
        let run = live(&rig, 5, State::Triage);
        let state: Arc<VimsState> = Arc::default();
        let worker_on = {
            let store = rig.store.clone();
            let state = state.clone();
            move |vims: Option<Arc<dyn Vims>>, run: &RunId| {
                let tracker = Hiding::new(Hub::new(), Arc::new(|text: &str| text.to_string()));
                let guard = AlwaysHeld(1);
                let scope = Scope {
                    me: me(),
                    repo: REPO.into(),
                    project: project_id(),
                    login: LOGIN.into(),
                    options: VimsOptions {
                        template: "widgets".into(),
                        gate_template: String::new(),
                    },
                    hide: Arc::new(|text: &str| text.to_string()),
                };
                let calls = vims.is_some();
                let worker =
                    VimsWorker::read(vims, state.clone(), &store, &guard, &tracker, scope).unwrap();
                let request = CreateWorkspace {
                    project: project_id(),
                    name: "fac/5-1".into(),
                    checkout: Checkout::NewBranch {
                        base: "main".into(),
                        branch: Some("fac/5-1".into()),
                    },
                    setup: Setup::Own,
                    tag: FactoryTag {
                        project: project_id(),
                        run: run.to_string(),
                    },
                    turn_mode: Default::default(),
                    login: None,
                };
                let created = calls.then(|| worker.create(Target::Host(HostKind::Vims), request));
                (created, HostWorker::host_place(&worker, run))
            }
        };
        let fake = Arc::new(FakeVims::new());
        fake.on(
            "operation list",
            Reply::refused("INVALID_ARGUMENT", "idempotencyKey is invalid"),
        );
        let (created, _) = worker_on(Some(fake), &run);
        assert!(created.is_some_and(|c| c.is_err()));
        *rig.worker.place_from.lock().unwrap() =
            Some(Box::new(move |run: &RunId| worker_on(None, run).1));
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        let host = live.host.as_ref().expect("a place on the host");
        assert_eq!(host.waits_on.as_deref(), Some(WHY));
    }

    #[test]
    fn a_fleet_run_has_no_place_on_a_host() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Building);
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert_eq!(live.host, None);
    }
}

mod room_once_claimable {
    use super::*;

    const NO_ROOM: &str =
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";

    fn on_vims() -> Rig {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.worker.inner.on_room(Err(NO_ROOM.into()));
        rig
    }

    fn left_for_no_machine(report: &PassReport, issue: u64) -> bool {
        waiting_reason(report, issue).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED))
    }

    #[test]
    fn a_vims_project_at_its_run_limit_asks_for_no_room_and_waits_for_the_slot() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn a_ready_issue_whose_blockers_are_open_asks_for_no_room_and_waits_on_its_blocker() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| issue.linked = vec![2]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        let reason = waiting_reason(&report, 5).expect("a reason");
        assert!(reason.contains("blocked by #2"), "{reason}");
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn a_claimable_issue_asks_for_room_and_with_none_waits_with_its_reason_and_takes_no_slot() {
        let mut rig = on_vims();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        assert_eq!(rig.book.runs_free(1), 1);
    }

    fn dependency_reads(rig: &Rig, issue: u64) -> usize {
        let path = format!("issues/{issue}/dependencies");
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains(&path)))
            .count()
    }

    #[test]
    fn once_room_is_refused_the_later_issues_of_the_pass_ask_for_none_and_are_not_read() {
        let mut rig = on_vims();
        for n in [5, 6] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        for n in [5, 6] {
            assert!(left_for_no_machine(&report, n), "{report:?}");
        }
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert_eq!(dependency_reads(&rig, 5), 1, "{:?}", rig.hub.calls());
        assert_eq!(dependency_reads(&rig, 6), 0, "{:?}", rig.hub.calls());
        assert!(rig.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn a_later_issue_kept_as_blocked_is_left_with_no_read_once_neither_host_has_room() {
        let mut rig = on_vims();
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.hub.ready(6);
        rig.hub.issue(2, &[]);
        rig.hub.edit(6, |issue| issue.linked = vec![2]);
        rig.pass();
        assert!(rig.worker.inner.rooms().is_empty());
        rig.hub
            .edit(5, |issue| issue.labels = vec!["factory:ready".into()]);
        rig.clock.advance(SNAPSHOT_EVERY);
        let report = rig.pass();
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        assert!(left_for_no_machine(&report, 6), "{report:?}");
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert_eq!(dependency_reads(&rig, 6), 1, "{:?}", rig.hub.calls());
    }

    #[test]
    fn an_issue_read_clear_and_refused_room_asks_for_none_once_a_blocker_opens() {
        let mut rig = on_vims();
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(left_for_no_machine(&report, 5), "{report:?}");
        rig.hub.issue(2, &[]);
        rig.hub.edit(5, |issue| issue.linked = vec![2]);
        rig.clock.advance(Duration::from_secs(29));
        let report = rig.pass();
        let reason = waiting_reason(&report, 5).expect("a reason");
        assert!(reason.contains("blocked by #2"), "{reason}");
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(rig.worker.inner.rooms(), [false]);
    }
}

mod a_spent_github_limit {
    use super::*;
    use crate::factory::github::gh::testing::{WALL0, calls_in, limit, limiting_gh};
    use crate::factory::github::{Budget, Budgets, Gh, GhCli, budget_of};
    use crate::factory::runs::testing::whole_issue_read;

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    struct Routed {
        hub: Arc<Hub>,
        gh: Arc<GhCli>,
        to_gh: fn(&[String]) -> bool,
    }

    impl crate::factory::github::Gh for Routed {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if (self.to_gh)(args) {
                self.gh.gh(args)
            } else {
                self.hub.gh(args)
            }
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.gh, repo)
                + crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    fn rig_on_gh(dir: &std::path::Path, to_gh: fn(&[String]) -> bool) -> (Rig, Arc<GhCli>) {
        let mut rig = Rig::new();
        let gh = Arc::new(
            GhCli::new(
                LOGIN,
                TOKEN,
                Arc::new(FakeClock::new()),
                Budgets::default().of(LOGIN),
            )
            .with_program(limiting_gh(dir))
            .with_wall(Arc::new(|| WALL0)),
        );
        let routed = Routed {
            hub: rig.hub.clone(),
            gh: gh.clone(),
            to_gh,
        };
        rig.tracker = Hiding::new(Arc::new(routed), Arc::new(|text: &str| text.to_string()));
        (rig, gh)
    }

    fn every_call(_: &[String]) -> bool {
        true
    }

    fn graphql_calls(args: &[String]) -> bool {
        budget_of(args) == Budget::Graphql
    }

    fn ten_passes_inside_the_pause(
        mut rig: Rig,
        dir: &std::path::Path,
        budget: &str,
        start: impl FnOnce(),
    ) {
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        start();
        assert_eq!(calls_in(dir), 1);
        let reason = format!("GitHub's {budget} limit for {LOGIN} is spent until ");
        for _ in 0..10 {
            let report = rig.pass();
            let failed = report.failed.unwrap_or_default();
            assert!(failed.contains(&reason), "{failed}");
        }
        let text = logged.text();
        assert_eq!(logged.warnings().len(), 1, "{text}");
        assert!(!text.contains("the pass ended"), "{text}");
        assert!(!text.contains(TOKEN), "{text}");
        assert_eq!(calls_in(dir), 1, "a refused call starts no gh");
        let status = rig.status();
        let idle = status.idle.unwrap_or_default();
        assert!(idle.contains(&reason), "{idle}");
        assert!(idle.contains("is spent until"), "{idle}");
        assert!(!idle.contains(TOKEN), "{idle}");
        assert_eq!(rig.memo.failures, 10);
    }

    #[test]
    fn ten_passes_inside_one_pause_write_one_warning_and_call_gh_once() {
        let dir = tempfile::tempdir().unwrap();
        let (rig, gh) = rig_on_gh(dir.path(), every_call);
        limit(dir.path(), "rest", true);
        ten_passes_inside_the_pause(rig, dir.path(), "REST", || {
            assert!(gh.gh(&["api".to_string(), "user".to_string()]).is_err());
        });
    }

    #[test]
    fn a_graphql_pause_ends_each_pass_at_its_first_graphql_call_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (rig, gh) = rig_on_gh(dir.path(), graphql_calls);
        limit(dir.path(), "graphql", true);
        ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
            assert!(gh.gh(&["issue".to_string(), "list".to_string()]).is_err());
        });
    }

    #[test]
    fn a_refusal_inside_a_claim_ends_the_pass_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (rig, gh) = rig_on_gh(dir.path(), whole_issue_read);
        rig.hub.ready(5);
        limit(dir.path(), "graphql", true);
        ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
            assert!(
                gh.gh(&["issue".to_string(), "view".to_string(), "1".to_string()])
                    .is_err()
            );
        });
    }

    #[test]
    fn a_rate_limit_answer_from_github_still_ends_the_pass_with_its_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (mut rig, _gh) = rig_on_gh(dir.path(), every_call);
        limit(dir.path(), "rest", true);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let report = rig.pass();
        assert!(report.failed.is_some());
        let ended: Vec<String> = logged
            .warnings()
            .into_iter()
            .filter(|line| line.contains("the pass ended"))
            .collect();
        assert_eq!(ended.len(), 1, "{}", logged.text());
        assert!(ended[0].contains("hit GitHub's rate limit"), "{}", ended[0]);
    }

    mod run_notes_and_gate_detail {
        use super::*;

        #[test]
        fn a_spent_limit_on_the_first_pass_makes_the_factory_idle_at_once() {
            let dir = tempfile::tempdir().unwrap();
            let (mut rig, gh) = rig_on_gh(dir.path(), every_call);
            limit(dir.path(), "rest", true);
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            assert!(gh.gh(&["api".to_string(), "user".to_string()]).is_err());
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert_eq!(rig.memo.failures, 1);
            let idle = rig.status().idle.unwrap_or_default();
            assert!(idle.contains("is spent until"), "{idle}");
            assert!(!idle.contains(TOKEN), "{idle}");
        }
    }
}

mod the_finished_runs_of_the_status {
    use super::*;
    use crate::factory::ledger::events::Outcome;

    fn finish(rig: &Rig, run: &RunId) {
        rig.ledger
            .write(
                run,
                &Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    }

    fn finished_run(rig: &Rig, issue: u64, padding: u32) -> RunId {
        let run = rig.run_in(issue, 1, State::Building);
        for n in 0..padding {
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("padding {n}"),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }
        finish(rig, &run);
        run
    }

    #[test]
    fn are_newest_first_by_when_each_finished_and_not_by_issue_number() {
        let mut rig = Rig::new();
        for issue in 2..=21 {
            finished_run(&rig, issue, 0);
        }
        finished_run(&rig, 1, 0);
        rig.pass();
        let issues: Vec<u64> = rig
            .status()
            .finished
            .iter()
            .map(|finished| finished.run.issue())
            .collect();
        let mut expected = vec![1];
        expected.extend((3..=21).rev());
        assert_eq!(issues, expected, "twenty kept, the oldest cut");
    }

    #[test]
    fn a_second_attempt_that_finishes_last_comes_first() {
        let mut rig = Rig::new();
        for issue in [3, 4] {
            finished_run(&rig, issue, 0);
        }
        let again = rig.run_in(3, 2, State::Building);
        finish(&rig, &again);
        rig.pass();
        let runs: Vec<RunId> = rig
            .status()
            .finished
            .iter()
            .map(|finished| finished.run.clone())
            .collect();
        assert_eq!(
            runs,
            vec![
                again,
                RunId::new(REPO, 4, 1).unwrap(),
                RunId::new(REPO, 3, 1).unwrap()
            ]
        );
    }

    #[test]
    fn a_pass_over_an_unchanged_history_reads_no_finished_runs_events() {
        let mut rig = Rig::new();
        for issue in 1..=4 {
            finished_run(&rig, issue, 10);
        }
        rig.pass();
        let read = Store::run_rows_read;
        let before = read();
        rig.pass();
        assert!(read() - before <= 4 * 4, "{} rows", read() - before);
        assert_eq!(rig.status().finished.len(), 4);
    }

    #[test]
    fn a_pass_after_a_run_finishes_reads_the_events_of_that_run_and_not_the_seen_ones() {
        let mut rig = Rig::new();
        for issue in 1..=4 {
            finished_run(&rig, issue, 10);
        }
        rig.pass();
        let new = finished_run(&rig, 5, 0);
        let its_events = rig.store.lock().unwrap().run_events(&new).unwrap().len();
        let read = Store::run_rows_read;
        let before = read();
        rig.pass();
        let most = 5 * 4 + 3 * its_events;
        assert!(read() - before <= most, "{} rows", read() - before);
        assert_eq!(rig.status().finished.len(), 5);
    }

    #[test]
    fn a_run_that_finishes_later_joins_the_kept_ones_at_the_front() {
        let mut rig = Rig::new();
        finished_run(&rig, 1, 0);
        rig.pass();
        let live = rig.run_in(2, 1, State::Building);
        rig.hub.issue(2, &["factory:building"]);
        rig.pass();
        finish(&rig, &live);
        rig.pass();
        let issues: Vec<u64> = rig
            .status()
            .finished
            .iter()
            .map(|finished| finished.run.issue())
            .collect();
        assert_eq!(issues, vec![2, 1]);
    }

    #[test]
    fn the_sweep_reads_a_finished_run_once_not_twice() {
        let mut rig = Rig::new();
        for issue in 1..=3 {
            finished_run(&rig, issue, 10);
        }
        rig.pass();
        let read = Store::run_rows_read;
        let before = read();
        rig.pass();
        let plain = read() - before;
        rig.clock.advance(STUCK_READ_EVERY);
        let before = read();
        rig.pass();
        let swept = read() - before;
        let reconcile = 3 * 15;
        assert!(swept >= plain + reconcile, "{plain} {swept}");
        assert!(swept <= plain + reconcile + 3, "{plain} {swept}");
    }
}

mod director {
    use super::*;
    use crate::factory::github::{
        DirectorPoster, DirectorPosting, IssueComment, NoPoster, TrackerError,
    };
    use crate::factory::ledger::events::Outcome;
    use foundry_proto::factory::{
        DirectorCitation, DirectorDecision, DirectorDraft, DirectorLearning, DirectorRecord,
        DirectorState, DirectorStop, FactoryBody, FactoryRecord, HeldAnswer, HeldCitation,
        HeldDraft, HeldDraftKind, HeldLearning,
    };
    use foundry_proto::settings::NeedsInfoMode;

    const QUESTIONS: &str = "1. Which login should it use?\n2. And which repo?";
    pub(super) const DIRECTOR: &str = "ada";
    const COMMENT: &str = "https://github.com/rawphp/softfac/issues/5#issuecomment-9";

    #[derive(Debug)]
    struct Poster(Arc<AtomicUsize>);

    impl DirectorPoster for Poster {
        fn login(&self) -> &str {
            DIRECTOR
        }

        fn post_comment(&self, _: &str, _: u64, _: &str) -> Result<String, TrackerError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(COMMENT.into())
        }

        fn issue_comments(&self, _: &str, _: u64) -> Result<Vec<IssueComment>, TrackerError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }

        fn move_label(&self, _: &str, _: u64, _: State, _: State) -> Result<(), TrackerError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    pub(super) fn drafting(rig: &mut Rig) -> Arc<AtomicUsize> {
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        rig.fleet_settings(|f| f.max_gates = 0);
        posting(rig)
    }

    fn posting(rig: &mut Rig) -> Arc<AtomicUsize> {
        let calls = Arc::new(AtomicUsize::new(0));
        let poster = calls.clone();
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_director_poster(DirectorPosting::new(
                || Ok(()),
                move || Ok(Arc::new(Poster(poster.clone())) as Arc<dyn DirectorPoster>),
            ));
        calls
    }

    fn not_posting(rig: &mut Rig, never: bool) {
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_director_poster(DirectorPosting::new(
                move || Err(refused(never)),
                move || Err(refused(never)),
            ));
    }

    fn refused(never: bool) -> NoPoster {
        if never {
            NoPoster::Never("the App is not installed on the repo".into())
        } else {
            NoPoster::Later(TrackerError::Timeout {
                command: "gh api".into(),
                seconds: 30,
            })
        }
    }

    pub(super) fn directed(rig: &mut Rig, director: &str) -> PassReport {
        let world = World {
            director,
            credential: rig.credential.clone(),
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker: &rig.tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &rig.book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        run(&world, &mut rig.memo)
    }

    #[derive(Default)]
    pub(super) struct Stop<'a> {
        unapproved: bool,
        sent_back: Option<&'a str>,
        cause: Option<&'a str>,
        questions: Option<&'a str>,
        before: Vec<Event>,
    }

    pub(super) fn stopped(rig: &Rig, issue: u64, attempt: u32, stop: Stop<'_>) -> RunId {
        let run = RunId::new(REPO, issue, attempt).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let mut events: Vec<(Event, Cause)> = vec![];
        if !stop.unapproved {
            events.push((
                Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
                Cause::new(CauseStep::Start, "test").actor("tom"),
            ));
        }
        events.push((
            Event::Claimed {
                machine: rig
                    .claimed_at
                    .unwrap_or(Target::Machine(builder_machine()))
                    .to_string(),
                github_user: LOGIN.into(),
            },
            cause.clone(),
        ));
        events.push((
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            cause.clone(),
        ));
        events.push((
            Event::StateChanged {
                from: State::Triage,
                to: State::Building,
            },
            cause.clone(),
        ));
        if let Some(kind) = stop.sent_back {
            events.push((
                Event::StepChanged {
                    step: format!("gate-failing 1 {kind}"),
                },
                cause.clone(),
            ));
            events.push((
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
                cause.clone(),
            ));
        }
        for event in stop.before {
            events.push((event, cause.clone()));
        }
        events.push((
            Event::QuestionsPosted {
                questions: stop.questions.unwrap_or(QUESTIONS).into(),
            },
            Cause::new(CauseStep::Watch, stop.cause.unwrap_or("session-stopped")),
        ));
        events.push((
            Event::StateChanged {
                from: State::Building,
                to: State::NeedsInfo,
            },
            cause.clone(),
        ));
        events.push((
            Event::Finished {
                outcome: Outcome::NeedsInfo,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            cause,
        ));
        for (event, cause) in events {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        run
    }

    pub(super) fn record(rig: &Rig, run: &RunId) -> Option<DirectorRecord> {
        rig.store
            .lock()
            .unwrap()
            .director_record(run)
            .unwrap()
            .map(|held| held.record)
    }

    pub(super) fn state_of(rig: &Rig, run: &RunId) -> Option<(&'static str, Option<String>)> {
        record(rig, run).map(|record| (record.state.name(), record.reason))
    }

    fn put(rig: &Rig, owner: MachineId, record: DirectorRecord) {
        let applied = rig
            .store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner,
                    version: 1,
                    body: FactoryBody::Director(record),
                },
                owner,
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
    }

    fn held(run: &RunId, generation: u64, state: DirectorState) -> DirectorRecord {
        DirectorRecord {
            run: run.clone(),
            generation,
            stop: DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            title_digest: crate::factory::text::sha256("Issue 5"),
            body_digest: crate::factory::text::sha256("Do the thing."),
            approved_at: LABELED_AT.into(),
            approved_by: "tom".into(),
            state,
            reason: None,
            draft: None,
            comment: None,
            decision: None,
            decided: None,
        }
    }

    fn shown_draft(rig: &Rig, run: &RunId) -> Option<HeldDraft> {
        rig.status()
            .held_up
            .into_iter()
            .find(|held| held.run == *run)
            .expect("the run is held up")
            .draft
    }

    fn draft_of(rig: &Rig, run: &RunId) -> Option<HeldDraft> {
        shown_draft(rig, run).map(|draft| HeldDraft {
            version: None,
            ..draft
        })
    }

    mod up_next_line {
        use super::*;
        use foundry_proto::factory::WaitingDirector;
        use foundry_proto::settings::StuckRetryMode;

        fn waits_with(rig: &mut Rig, records: Vec<DirectorRecord>) -> Option<WaitingDirector> {
            rig.fleet_settings(|f| f.max_runs = 0);
            for record in records {
                put(rig, me(), record);
            }
            rig.hub.ready(5);
            let report = rig.pass();
            report
                .waiting
                .iter()
                .find(|w| w.issue == 5)
                .expect("the issue waits in Up next")
                .director
        }

        fn retried(run: &RunId, state: DirectorState) -> DirectorRecord {
            DirectorRecord {
                stop: DirectorStop::StuckRetry {
                    mode: StuckRetryMode::Draft,
                },
                ..held(run, 1, state)
            }
        }

        #[test]
        fn an_issue_whose_newest_stopped_run_the_director_readied_is_answered() {
            let mut rig = Rig::new();
            let run = stopped(&rig, 5, 1, Stop::default());
            let director = waits_with(
                &mut rig,
                vec![held(&run, 1, DirectorState::Readied { attempt: 2 })],
            );
            assert_eq!(director, Some(WaitingDirector::Answered));
        }

        #[test]
        fn an_issue_whose_newest_stopped_run_the_director_retried_is_retried() {
            let mut rig = Rig::new();
            let run = stopped(&rig, 5, 1, Stop::default());
            let director = waits_with(
                &mut rig,
                vec![retried(&run, DirectorState::Readied { attempt: 2 })],
            );
            assert_eq!(director, Some(WaitingDirector::Retried));
        }

        #[test]
        fn a_record_that_has_not_readied_the_issue_says_nothing() {
            for state in [
                DirectorState::Drafted,
                DirectorState::Posted,
                DirectorState::LeftForPerson,
                DirectorState::Left,
            ] {
                let mut rig = Rig::new();
                let run = stopped(&rig, 5, 1, Stop::default());
                let director = waits_with(&mut rig, vec![held(&run, 1, state.clone())]);
                assert_eq!(director, None, "{state:?}");
            }
        }

        #[test]
        fn a_readied_record_of_an_older_run_says_nothing_once_a_later_run_stopped() {
            let mut rig = Rig::new();
            let first = stopped(&rig, 5, 1, Stop::default());
            stopped(&rig, 5, 2, Stop::default());
            let director = waits_with(
                &mut rig,
                vec![held(&first, 1, DirectorState::Readied { attempt: 2 })],
            );
            assert_eq!(director, None);
        }

        fn rows_a_pass_reads_with_ready(issues: u64) -> usize {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 0);
            for issue in 1..=issues {
                stopped(&rig, issue, 1, Stop::default());
                rig.hub.ready(issue);
            }
            rig.pass();
            let before = Store::run_rows_read();
            rig.pass();
            Store::run_rows_read() - before
        }

        #[test]
        fn a_pass_reads_no_run_ids_per_ready_issue_the_director_did_not_ready() {
            let three = rows_a_pass_reads_with_ready(3);
            let twelve = rows_a_pass_reads_with_ready(12);
            assert!(
                twelve <= 4 * three,
                "3 issues: {three} rows, 12 issues: {twelve} rows"
            );
        }

        #[test]
        fn an_issue_with_no_record_says_nothing() {
            let mut rig = Rig::new();
            stopped(&rig, 5, 1, Stop::default());
            assert_eq!(waits_with(&mut rig, vec![]), None);
        }
    }

    const NO_CRITERIA: &str =
        "The issue has no acceptance criteria, and a comment cannot add them.";
    const REVIEWED: &str = "The run stopped after a review sent it back.";
    const HELD: &str = "held: 2 stuck endings in the last ";
    const ANSWERED: &str = "The Director has already posted its answers on this issue.";
    const ON_VIMS: &str = "The run was built on a Vims host.";
    const UNAPPROVED: &str = "This run has no recorded approval.";
    const PAUSED: &str = "The Director is paused.";
    pub(super) const LEFT_LABEL: &str =
        "The issue left factory:needs-info before a draft was made.";

    mod session {
        use super::*;
        use crate::factory::gate;
        use crate::factory::worker::{
            DirectorCitation as Cited, DirectorRead, DirectorResult, DirectorState as Seen,
        };
        use foundry_proto::messages::DIRECTOR_SINCE;
        use std::time::Duration;

        const NO_SLOT: &str = "Waits for a free gate slot.";
        const NO_MACHINE: &str = "No machine can run the director session.";
        const NO_ANSWER: &str = "The director session ended with no answer.";
        const TIMED_OUT: &str = "The director session was stopped after 30 minutes.";
        const WROTE: &str = "The director session wrote in its workspace.";
        const LEFT_DRAFTING: &str = "The issue left factory:needs-info before the draft was ready.";
        const GONE: &str = "The director's machine builder was unreachable for 5 minutes.";

        fn fleet_for(
            speaks: Option<u16>,
            workspaces: Vec<Record<Workspace>>,
            gone: Option<Duration>,
        ) -> StoreView {
            let mut builder = StoreView::builder().online(me());
            if gone.is_none() {
                builder = builder.online(builder_machine());
            }
            let mut builder = builder.sample(sample(builder_machine(), 0)).held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            );
            if let Some(since) = speaks {
                builder = builder.speaks(builder_machine(), since);
            }
            for record in workspaces {
                builder = builder.workspace(record);
            }
            if let Some(span) = gone {
                builder = builder.unreachable(builder_machine(), span);
            }
            builder.build()
        }

        fn ready(rig: &mut Rig) -> RunId {
            ready_with(rig, vec![])
        }

        fn ready_with(rig: &mut Rig, before: Vec<Event>) -> RunId {
            drafting(rig);
            rig.fleet_settings(|f| f.max_gates = 2);
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![], None);
            rig.hub.issue(5, &["factory:needs-info"]);
            stopped(
                rig,
                5,
                1,
                Stop {
                    before,
                    ..Stop::default()
                },
            )
        }

        fn started(rig: &mut Rig) -> RunId {
            let run = ready(rig);
            directed(rig, DIRECTOR);
            run
        }

        fn session_of(rig: &Rig, run: &RunId) -> (MachineId, WorkspaceId) {
            match record(rig, run).expect("a record").state {
                DirectorState::Drafting { machine, workspace } => (machine, workspace),
                other => panic!("not drafting: {other:?}"),
            }
        }

        fn show(rig: &mut Rig, run: &RunId, gone: Option<Duration>) {
            let (machine, workspace) = session_of(rig, run);
            let mut workspace = workspace_record(machine, workspace, &gate::director_name(run));
            workspace.body.branch = String::new();
            workspace.body.base = SHA.into();
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![workspace], gone);
        }

        fn script(rig: &Rig, read: Result<DirectorRead, WorkerError>) {
            rig.worker.director_reads.lock().unwrap().push_back(read);
        }

        fn done(result: DirectorResult) -> Result<DirectorRead, WorkerError> {
            Ok(DirectorRead::from(Seen::Done { result }))
        }

        fn answer() -> DirectorResult {
            DirectorResult::Answer {
                text: "Use the shared login.".into(),
                citations: vec![Cited::Issue, Cited::Read("src/lib.rs".into())],
                learnings: Vec::new(),
            }
        }

        fn sends(rig: &Rig) -> Vec<crate::factory::worker::DirectorStart> {
            rig.worker.director_sent.lock().unwrap().clone()
        }

        fn ledger_len(rig: &Rig, run: &RunId) -> usize {
            rig.ledger.read(run).unwrap().len()
        }

        #[test]
        fn a_stop_ready_to_draft_is_driven_through_one_session_and_drafted() {
            let mut rig = Rig::new();
            rig.hub.comment_as(5, "ada", "mine");
            rig.hub.comment_as(5, "tom", "Please be quick.");
            rig.hub.comment_as(5, "zed", "A passing remark.");
            rig.hub
                .comment_as(5, "bot", "<!-- foundry-director run=5-1 -->\nanswers");
            let run = started(&mut rig);
            let before = ledger_len(&rig, &run);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let sent = sends(&rig);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].run, "5-1-d1");
            assert_eq!(sent[0].head, SHA);
            assert_eq!(sent[0].request.issue, 5);
            assert_eq!(sent[0].request.title, "Issue 5");
            assert_eq!(sent[0].request.issue_body, "Do the thing.");
            assert_eq!(sent[0].request.question, QUESTIONS);
            assert!(sent[0].request.learnings.is_empty());
            assert!(
                sent[0]
                    .request
                    .instructor_comments
                    .iter()
                    .all(|c| c.author.eq_ignore_ascii_case("tom"))
            );
            assert_eq!(sent[0].request.instructor_comments.len(), 1);
            assert!(
                sent[0]
                    .request
                    .other_comments
                    .iter()
                    .all(|c| !c.body.contains("foundry-director"))
            );
            assert!(
                sent[0]
                    .request
                    .other_comments
                    .iter()
                    .any(|c| c.author == "zed")
            );
            let creates = rig.creates();
            assert_eq!(creates.len(), 1);
            assert_eq!(creates[0].name, gate::director_name(&run));
            show(&mut rig, &run, None);
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run), Some(("drafted", None)));
            let draft = record(&rig, &run).unwrap().draft;
            assert_eq!(
                draft,
                Some(DirectorDraft::Answer {
                    text: "Use the shared login.".into(),
                    citations: vec![
                        DirectorCitation::Issue,
                        DirectorCitation::Read {
                            path: "src/lib.rs".into()
                        }
                    ],
                    learnings: vec![],
                })
            );
            assert_eq!(ledger_len(&rig, &run), before);
            assert!(rig.hub.writes().iter().all(|w| !w.contains("comment")));
        }

        #[test]
        fn a_session_that_hands_the_stop_to_a_person_leaves_it_with_its_reason() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(
                &rig,
                done(DirectorResult::Person {
                    reason: "Needs a product decision.".into(),
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some("Needs a product decision.".into())))
            );
        }

        #[test]
        fn a_timed_out_session_is_left_for_a_person_and_any_other_failure_says_no_answer() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(
                &rig,
                done(DirectorResult::Failed {
                    code: "timed-out".into(),
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(TIMED_OUT.into())))
            );
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(
                &rig,
                done(DirectorResult::Failed {
                    code: "crashed".into(),
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(NO_ANSWER.into())))
            );
        }

        #[test]
        fn a_session_that_wrote_in_its_workspace_is_left_for_a_person_whatever_it_answered() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(
                &rig,
                Ok(DirectorRead {
                    state: Seen::Done { result: answer() },
                    head: SHA.into(),
                    status: vec!["notes.md".into()],
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(WROTE.into())))
            );
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(
                &rig,
                Ok(DirectorRead {
                    state: Seen::Done { result: answer() },
                    head: "f".repeat(40),
                    status: vec![],
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(WROTE.into())))
            );
        }

        #[test]
        fn a_running_session_changes_nothing_and_a_lost_one_is_sent_its_start_again() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig).len(), 1);
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig).len(), 2);
        }

        #[test]
        fn a_stop_waits_with_a_reason_while_no_gate_slot_is_free_and_starts_when_one_is() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 0);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("waiting", Some(NO_SLOT.into())))
            );
            assert!(sends(&rig).is_empty());
            rig.fleet_settings(|f| f.max_gates = 2);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
        }

        #[test]
        fn with_one_slot_one_ready_stop_drafts_and_the_other_waits() {
            let mut rig = Rig::new();
            let first = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            rig.hub.issue(6, &["factory:needs-info"]);
            let second = stopped(&rig, 6, 1, Stop::default());
            directed(&mut rig, DIRECTOR);
            let states = [state_of(&rig, &first), state_of(&rig, &second)];
            let drafting_count = states
                .iter()
                .filter(|s| s.as_ref().map(|s| s.0) == Some("drafting"))
                .count();
            assert_eq!(drafting_count, 1);
            assert!(states.contains(&Some(("waiting", Some(NO_SLOT.into())))));
        }

        #[test]
        fn a_drafting_stop_holds_its_slot_and_gives_it_back_when_it_ends() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            directed(&mut rig, DIRECTOR);
            assert_eq!(drafting_now(&rig), 1);
            rig.hub.issue(6, &["factory:needs-info"]);
            let other = stopped(&rig, 6, 1, Stop::default());
            rig.clock.advance(SNAPSHOT_EVERY);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &other),
                Some(("waiting", Some(NO_SLOT.into())))
            );
            show(&mut rig, &run, None);
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
            assert_eq!(drafting_now(&rig), 0);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &other).map(|s| s.0), Some("drafting"));
        }

        #[test]
        fn a_machine_that_cannot_run_the_session_leaves_the_stop_for_a_person() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.view = fleet_for(None, vec![], None);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(NO_MACHINE.into())))
            );
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_machine_gone_for_five_minutes_leaves_the_stop_for_a_person() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, Some(Duration::from_secs(60)));
            script(&rig, Err(WorkerError::Unreachable("down".into())));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            show(&mut rig, &run, Some(Duration::from_secs(301)));
            script(&rig, Err(WorkerError::Unreachable("down".into())));
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(GONE.into())))
            );
        }

        #[test]
        fn a_coordinator_that_takes_over_finishes_a_draft_another_machine_began() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 5, 1).unwrap();
            drafting(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 2);
            rig.hub.issue(5, &["factory:needs-info"]);
            let run2 = stopped(&rig, 5, 1, Stop::default());
            assert_eq!(run, run2);
            let workspace = WorkspaceId::random();
            put(
                &rig,
                builder_machine(),
                held(
                    &run,
                    0,
                    DirectorState::Drafting {
                        machine: builder_machine(),
                        workspace,
                    },
                ),
            );
            let mut record =
                workspace_record(builder_machine(), workspace, &gate::director_name(&run));
            record.body.branch = String::new();
            record.body.base = SHA.into();
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![record], None);
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run), Some(("drafted", None)));
        }

        #[test]
        fn an_issue_that_leaves_the_label_mid_draft_dies_and_its_workspace_is_archived() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let (_, workspace) = session_of(&rig, &run);
            show(&mut rig, &run, None);
            rig.hub.issue(5, &[]);
            rig.clock.advance(SNAPSHOT_EVERY);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("dead", Some(LEFT_DRAFTING.into())))
            );
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions { workspace }));
            assert!(calls.contains(&Call::Archive { workspace }));
        }

        #[test]
        fn a_director_workspace_left_behind_by_a_record_that_is_not_drafting_is_archived() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            put(&rig, me(), held(&run, 1, DirectorState::Drafted));
            let workspace = WorkspaceId::random();
            let mut leaked =
                workspace_record(builder_machine(), workspace, &gate::director_name(&run));
            leaked.body.branch = String::new();
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![leaked], None);
            directed(&mut rig, DIRECTOR);
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions { workspace }));
            assert!(calls.contains(&Call::Archive { workspace }));
        }

        fn drafting_now(rig: &Rig) -> u32 {
            super::super::directing::count_drafting(&super::super::directing::records_read(
                &rig.ledger.director_records(),
                REPO,
            ))
        }

        fn archives_of(rig: &Rig, workspace: WorkspaceId) -> usize {
            rig.worker
                .inner
                .calls()
                .iter()
                .filter(|call| **call == Call::Archive { workspace })
                .count()
        }

        fn leaked_into(rig: &mut Rig, run: &RunId) -> WorkspaceId {
            let leaked = stale_workspace(run);
            let workspace = leaked.body.id;
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![leaked], None);
            workspace
        }

        #[test]
        fn a_second_director_workspace_left_behind_after_the_first_was_archived_is_archived_too() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            put(&rig, me(), held(&run, 1, DirectorState::Drafted));
            let first = leaked_into(&mut rig, &run);
            directed(&mut rig, DIRECTOR);
            assert_eq!(archives_of(&rig, first), 1);
            let second = leaked_into(&mut rig, &run);
            directed(&mut rig, DIRECTOR);
            assert_eq!(archives_of(&rig, second), 1);
        }

        #[test]
        fn a_director_workspace_that_shows_up_after_an_empty_lookup_is_archived() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            put(&rig, me(), held(&run, 1, DirectorState::Drafted));
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![], None);
            directed(&mut rig, DIRECTOR);
            let late = leaked_into(&mut rig, &run);
            directed(&mut rig, DIRECTOR);
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions { workspace: late }));
            assert_eq!(archives_of(&rig, late), 1);
        }

        #[test]
        fn a_director_workspace_whose_archive_failed_is_archived_again_next_pass() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            put(&rig, me(), held(&run, 1, DirectorState::Drafted));
            let workspace = leaked_into(&mut rig, &run);
            rig.worker
                .inner
                .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
            directed(&mut rig, DIRECTOR);
            assert_eq!(archives_of(&rig, workspace), 1);
            directed(&mut rig, DIRECTOR);
            assert_eq!(archives_of(&rig, workspace), 2);
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![], None);
            directed(&mut rig, DIRECTOR);
            assert_eq!(archives_of(&rig, workspace), 2);
        }

        #[test]
        fn a_record_checked_while_waiting_has_its_draft_workspace_archived_once_the_draft_ends() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 0);
            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("waiting"));
            rig.fleet_settings(|f| f.max_gates = 2);
            directed(&mut rig, DIRECTOR);
            let (_, workspace) = session_of(&rig, &run);
            show(&mut rig, &run, None);
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
            assert_eq!(archives_of(&rig, workspace), 1);
        }

        #[test]
        fn a_pass_that_loses_the_lease_after_a_draft_began_still_holds_its_gate_slot() {
            let mut hit = 0;
            for checks in 1..60 {
                let mut rig = Rig::new();
                let run = ready(&mut rig);
                rig.fleet_settings(|f| f.max_gates = 1);
                rig.guard_for(checks);
                directed(&mut rig, DIRECTOR);
                if state_of(&rig, &run).map(|s| s.0) != Some("drafting") {
                    continue;
                }
                hit += 1;
                let gates = rig
                    .book
                    .lock()
                    .held
                    .get(&project_id())
                    .map(|held| held.gates)
                    .unwrap_or(0);
                assert_eq!(gates, 1, "lost after {checks} checks");
            }
            assert!(hit > 0);
        }

        #[test]
        fn a_refused_placement_gives_its_slot_back_in_the_same_pass() {
            let mut rig = Rig::new();
            let first = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            rig.view = fleet_for(None, vec![], None);
            rig.hub.issue(6, &["factory:needs-info"]);
            let second = stopped(&rig, 6, 1, Stop::default());
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &first),
                Some(("left_for_person", Some(NO_MACHINE.into())))
            );
            assert_eq!(
                state_of(&rig, &second),
                Some(("left_for_person", Some(NO_MACHINE.into())))
            );
        }

        #[test]
        fn a_drafting_stops_workspace_is_neither_ended_nor_archived_by_a_pass() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let (_, workspace) = session_of(&rig, &run);
            show(&mut rig, &run, None);
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let calls = rig.worker.inner.calls();
            assert!(!calls.contains(&Call::EndSessions { workspace }));
            assert!(!calls.contains(&Call::Archive { workspace }));
        }

        #[test]
        fn a_stop_waiting_for_a_slot_is_not_rewritten_by_a_pass_that_finds_none() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 0);
            directed(&mut rig, DIRECTOR);
            let before = rig
                .store
                .lock()
                .unwrap()
                .director_record(&run)
                .unwrap()
                .unwrap();
            assert_eq!(before.record.reason.as_deref(), Some(NO_SLOT));
            rig.clock.advance(SNAPSHOT_EVERY);
            directed(&mut rig, DIRECTOR);
            let after = rig
                .store
                .lock()
                .unwrap()
                .director_record(&run)
                .unwrap()
                .unwrap();
            assert_eq!(after, before);
        }

        const TIP: &str = "feedfeedfeedfeedfeedfeedfeedfeedfeedfeed";

        fn digests(rig: &Rig, run: &RunId) -> (String, String) {
            let held = record(rig, run).expect("a record");
            (held.title_digest, held.body_digest)
        }

        fn new_text(rig: &Rig) {
            rig.hub.edit(5, |issue| {
                issue.title = "A changed title".into();
                issue.body = "A changed body.".into();
            });
        }

        fn pushed(branch: &str) -> Event {
            Event::SessionLaunched {
                thread_id: SessionId(uuid::Uuid::from_u128(0xe5)).to_string(),
                worktree: None,
                branch: Some(branch.into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            }
        }

        fn opened(pr: u64) -> Event {
            Event::PrOpened {
                pr,
                url: format!("https://github.com/{REPO}/pull/{pr}"),
            }
        }

        #[test]
        fn a_start_replaces_the_records_digests_with_the_text_it_sends() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 0);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("waiting", Some(NO_SLOT.into())))
            );
            let before = digests(&rig, &run);
            new_text(&rig);
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.fleet_settings(|f| f.max_gates = 2);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let after = digests(&rig, &run);
            assert_ne!(before, after);
            assert_eq!(
                after,
                (
                    crate::factory::text::sha256("A changed title"),
                    crate::factory::text::sha256("A changed body."),
                )
            );
            let sent = sends(&rig);
            assert_eq!(sent[0].request.title, "A changed title");
            assert_eq!(sent[0].request.issue_body, "A changed body.");
        }

        #[test]
        fn a_resend_after_the_session_is_lost_replaces_the_digests_too() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let before = digests(&rig, &run);
            new_text(&rig);
            show(&mut rig, &run, None);
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let sent = sends(&rig);
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[1].request.title, "A changed title");
            let after = digests(&rig, &run);
            assert_ne!(before, after);
            assert_eq!(
                after,
                (
                    crate::factory::text::sha256("A changed title"),
                    crate::factory::text::sha256("A changed body."),
                )
            );
        }

        #[test]
        fn a_stop_with_a_pushed_branch_is_read_at_that_branchs_tip() {
            let mut rig = Rig::new();
            let run = ready_with(&mut rig, vec![pushed("fac/5-1")]);
            rig.hub.lock().tips.insert("fac/5-1".into(), TIP.into());
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig)[0].head, TIP);
            let creates = rig.creates();
            assert!(matches!(
                &creates[0].checkout,
                crate::workspaces::Checkout::Commit { sha } if sha == TIP
            ));
        }

        #[test]
        fn a_stop_whose_branch_is_not_on_the_remote_is_read_at_the_default_branchs_tip() {
            let mut rig = Rig::new();
            let run = ready_with(&mut rig, vec![pushed("fac/5-1")]);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig)[0].head, SHA);
        }

        #[test]
        fn an_open_pull_request_goes_in_the_request_with_its_text_and_every_path() {
            let mut rig = Rig::new();
            let run = ready_with(&mut rig, vec![opened(12)]);
            {
                let mut hub = rig.hub.lock();
                hub.pulls.insert(12, "fac/5-1".into());
                hub.pull_files.insert(
                    12,
                    vec![
                        ("a.rs".into(), None),
                        ("new.rs".into(), Some("old.rs".into())),
                        ("a.rs".into(), None),
                    ],
                );
            }
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let pull = sends(&rig)[0]
                .request
                .pull_request
                .clone()
                .expect("a pull request");
            assert_eq!(pull.title, "Issue 12");
            assert_eq!(pull.body, "");
            assert_eq!(pull.paths, vec!["a.rs", "new.rs", "old.rs"]);
        }

        #[test]
        fn a_merged_pull_request_is_not_in_the_request() {
            let mut rig = Rig::new();
            let run = ready_with(&mut rig, vec![opened(12)]);
            {
                let mut hub = rig.hub.lock();
                hub.pulls.insert(12, "fac/5-1".into());
                hub.merged.insert(12);
                hub.pull_files.insert(12, vec![("a.rs".into(), None)]);
            }
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig)[0].request.pull_request, None);
        }

        const UNREAD: &str = "The director session's state could not be read for 6 passes.";

        fn unreadable(rig: &Rig, unknown: bool) {
            script(
                rig,
                if unknown {
                    Ok(DirectorRead::from(Seen::Unknown))
                } else {
                    Err(WorkerError::Failed("the read broke".into()))
                },
            );
        }

        #[test]
        fn a_state_that_cannot_be_read_six_passes_in_a_row_leaves_the_stop_for_a_person() {
            for unknown in [false, true] {
                let mut rig = Rig::new();
                let run = started(&mut rig);
                show(&mut rig, &run, None);
                for _ in 0..5 {
                    unreadable(&rig, unknown);
                    directed(&mut rig, DIRECTOR);
                    assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
                }
                unreadable(&rig, unknown);
                directed(&mut rig, DIRECTOR);
                assert_eq!(
                    state_of(&rig, &run),
                    Some(("left_for_person", Some(UNREAD.into())))
                );
            }
        }

        #[test]
        fn one_good_read_between_unreadable_ones_resets_the_count() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            for _ in 0..5 {
                unreadable(&rig, false);
                directed(&mut rig, DIRECTOR);
            }
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            for _ in 0..5 {
                unreadable(&rig, true);
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            }
            unreadable(&rig, true);
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(UNREAD.into())))
            );
        }

        fn stale_workspace(run: &RunId) -> Record<Workspace> {
            let mut record = workspace_record(
                builder_machine(),
                WorkspaceId::random(),
                &gate::director_name(run),
            );
            record.body.branch = String::new();
            record.body.base = SHA.into();
            record
        }

        fn position(rig: &Rig, wanted: Call) -> Option<usize> {
            rig.worker
                .inner
                .calls()
                .iter()
                .position(|call| *call == wanted)
        }

        #[test]
        fn a_branch_tip_that_cannot_be_read_leaves_the_stop_waiting_and_gives_the_slot_back() {
            let mut rig = Rig::new();
            let run = ready_with(&mut rig, vec![pushed("fac/5-1")]);
            rig.fleet_settings(|f| f.max_gates = 1);
            rig.hub.lock().tips.insert("fac/5-1".into(), TIP.into());
            rig.hub.fail("heads/fac/5-1", 1);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("waiting"));
            assert!(rig.creates().is_empty());
            assert!(sends(&rig).is_empty());
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig)[0].head, TIP);
        }

        #[test]
        fn a_start_ends_and_archives_a_director_workspace_that_is_already_in_the_fleet() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            let stale = stale_workspace(&run);
            let stale_id = stale.body.id;
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![stale], None);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let (_, workspace) = session_of(&rig, &run);
            assert_ne!(workspace, stale_id);
            let ended = position(
                &rig,
                Call::EndSessions {
                    workspace: stale_id,
                },
            )
            .expect("ended");
            let archived = position(
                &rig,
                Call::Archive {
                    workspace: stale_id,
                },
            )
            .expect("archived");
            let created = rig
                .worker
                .inner
                .calls()
                .iter()
                .position(|call| matches!(call, Call::Create { .. }))
                .expect("created");
            assert!(ended < created && archived < created);
        }

        #[test]
        fn a_second_director_workspace_beside_a_drafting_ones_own_is_ended_and_archived() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let (machine, own) = session_of(&rig, &run);
            let mut own_record = workspace_record(machine, own, &gate::director_name(&run));
            own_record.body.branch = String::new();
            own_record.body.base = SHA.into();
            let extra = stale_workspace(&run);
            let extra_id = extra.body.id;
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![own_record, extra], None);
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions {
                workspace: extra_id
            }));
            assert!(calls.contains(&Call::Archive {
                workspace: extra_id
            }));
            assert!(!calls.contains(&Call::EndSessions { workspace: own }));
            assert!(!calls.contains(&Call::Archive { workspace: own }));
        }

        #[test]
        fn a_session_lost_twice_is_sent_its_start_once_and_then_left_for_a_person() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let (_, workspace) = session_of(&rig, &run);
            show(&mut rig, &run, None);
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            assert_eq!(sends(&rig).len(), 2);
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(NO_ANSWER.into())))
            );
            assert_eq!(sends(&rig).len(), 2);
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions { workspace }));
            assert!(calls.contains(&Call::Archive { workspace }));
        }

        #[test]
        fn a_drafting_record_whose_run_is_never_visited_is_given_up_and_frees_its_slot() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            let ghost = RunId::new(REPO, 7, 1).unwrap();
            rig.hub.issue(7, &["factory:needs-info"]);
            put(
                &rig,
                me(),
                held(
                    &ghost,
                    0,
                    DirectorState::Drafting {
                        machine: builder_machine(),
                        workspace: WorkspaceId::random(),
                    },
                ),
            );
            for _ in 0..5 {
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &ghost).map(|s| s.0), Some("drafting"));
                assert_eq!(
                    state_of(&rig, &run),
                    Some(("waiting", Some(NO_SLOT.into())))
                );
            }
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &ghost),
                Some(("left_for_person", Some(UNREAD.into())))
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
        }

        fn busy_fleet() -> StoreView {
            StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0).with(|s| s.load_per_core = 5.0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .speaks(builder_machine(), DIRECTOR_SINCE)
                .build()
        }

        fn second_stop(rig: &Rig) -> RunId {
            rig.hub.issue(6, &["factory:needs-info"]);
            stopped(rig, 6, 1, Stop::default())
        }

        fn states(rig: &Rig, runs: &[&RunId]) -> Vec<Option<(&'static str, Option<String>)>> {
            runs.iter().map(|run| state_of(rig, run)).collect()
        }

        fn one_drafts_and_the_other(
            rig: &Rig,
            first: &RunId,
            second: &RunId,
        ) -> Option<(&'static str, Option<String>)> {
            let both = states(rig, &[first, second]);
            let drafting = both
                .iter()
                .filter(|s| s.as_ref().map(|s| s.0) == Some("drafting"))
                .count();
            assert_eq!(drafting, 1, "{both:?}");
            both.into_iter()
                .find(|s| s.as_ref().map(|s| s.0) != Some("drafting"))
                .unwrap()
        }

        #[test]
        fn a_workspace_that_cannot_be_created_leaves_the_stop_for_a_person_and_gives_the_slot_back()
        {
            let mut rig = Rig::new();
            let first = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            let second = second_stop(&rig);
            rig.worker
                .machine_create
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Failed("no disk".into())));
            directed(&mut rig, DIRECTOR);
            let other = one_drafts_and_the_other(&rig, &first, &second);
            assert_eq!(other, Some(("left_for_person", Some(NO_MACHINE.into()))));
        }

        #[test]
        fn a_machine_that_cannot_be_reached_to_create_the_workspace_leaves_the_stop_waiting_and_gives_the_slot_back()
         {
            let mut rig = Rig::new();
            let first = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            let second = second_stop(&rig);
            rig.worker
                .machine_create
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Unreachable("down".into())));
            directed(&mut rig, DIRECTOR);
            let other = one_drafts_and_the_other(&rig, &first, &second);
            assert_eq!(other.map(|s| s.0), Some("waiting"));
        }

        #[test]
        fn a_start_the_session_refuses_leaves_the_stop_for_a_person_and_gives_the_slot_back() {
            let mut rig = Rig::new();
            let first = ready(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            let second = second_stop(&rig);
            rig.worker
                .director_start
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Failed("refused".into())));
            directed(&mut rig, DIRECTOR);
            let other = one_drafts_and_the_other(&rig, &first, &second);
            assert_eq!(other, Some(("left_for_person", Some(NO_MACHINE.into()))));
        }

        #[test]
        fn a_start_sent_to_a_machine_that_cannot_be_reached_is_still_drafting() {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.worker
                .director_start
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Unreachable("down".into())));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
        }

        #[test]
        fn a_stop_waits_with_the_busy_reason_while_the_only_machine_is_busy_and_starts_when_it_frees()
         {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.view = busy_fleet();
            directed(&mut rig, DIRECTOR);
            let (name, reason) = state_of(&rig, &run).expect("a record");
            assert_eq!(name, "waiting");
            assert!(
                reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with(crate::factory::runs::directing::BUSY)),
                "{reason:?}"
            );
            assert!(sends(&rig).is_empty());
            rig.view = fleet_for(Some(DIRECTOR_SINCE), vec![], None);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
        }

        mod machine_pause {
            use super::*;
            use crate::factory::runs::directing::MACHINES_PAUSED;

            fn two_machines() -> StoreView {
                let held = || MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                };
                StoreView::builder()
                    .online(me())
                    .online(builder_machine())
                    .sample(sample(me(), 0))
                    .sample(sample(builder_machine(), 0))
                    .held(me(), held())
                    .held(builder_machine(), held())
                    .speaks(me(), DIRECTOR_SINCE)
                    .speaks(builder_machine(), DIRECTOR_SINCE)
                    .build()
            }

            fn ready_on_two(rig: &mut Rig) -> RunId {
                let run = ready(rig);
                rig.shared.limits.insert(me(), limits(8));
                rig.view = two_machines();
                run
            }

            #[test]
            fn a_stop_waits_as_paused_while_its_only_machine_is_paused_and_drafts_once_unpaused() {
                let mut rig = Rig::new();
                let run = ready(&mut rig);
                rig.shared.paused.insert(builder_machine());
                for _ in 0..3 {
                    directed(&mut rig, DIRECTOR);
                    let (name, reason) = state_of(&rig, &run).expect("a record");
                    assert_eq!(name, "waiting");
                    let reason = reason.expect("a reason");
                    assert!(reason.starts_with(MACHINES_PAUSED), "{reason}");
                    assert!(reason.ends_with("builder: paused"), "{reason}");
                    assert!(sends(&rig).is_empty());
                }
                rig.shared.paused.clear();
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
                assert_eq!(sends(&rig).len(), 1);
            }

            #[test]
            fn a_session_limit_of_0_on_the_only_machine_waits_as_paused_and_leaves_nothing_for_a_person()
             {
                let mut rig = Rig::new();
                let run = ready(&mut rig);
                rig.shared.limits.insert(builder_machine(), limits(0));
                directed(&mut rig, DIRECTOR);
                let (name, reason) = state_of(&rig, &run).expect("a record");
                assert_eq!(name, "waiting");
                assert!(
                    reason
                        .as_deref()
                        .is_some_and(|r| r.starts_with(MACHINES_PAUSED)),
                    "{reason:?}"
                );
                assert!(sends(&rig).is_empty());
            }

            #[test]
            fn a_paused_machine_beside_a_busy_one_waits_as_paused() {
                let mut rig = Rig::new();
                let run = ready_on_two(&mut rig);
                rig.view = StoreView::builder()
                    .online(me())
                    .online(builder_machine())
                    .sample(sample(me(), 0))
                    .sample(sample(builder_machine(), 0).with(|s| s.load_per_core = 5.0))
                    .held(
                        me(),
                        MachineHeld {
                            logins: vec![LOGIN.into()],
                            skill: true,
                            ..Default::default()
                        },
                    )
                    .held(
                        builder_machine(),
                        MachineHeld {
                            logins: vec![LOGIN.into()],
                            skill: true,
                            ..Default::default()
                        },
                    )
                    .speaks(me(), DIRECTOR_SINCE)
                    .speaks(builder_machine(), DIRECTOR_SINCE)
                    .build();
                rig.shared.paused.insert(me());
                directed(&mut rig, DIRECTOR);
                let (name, reason) = state_of(&rig, &run).expect("a record");
                assert_eq!(name, "waiting");
                assert!(
                    reason
                        .as_deref()
                        .is_some_and(|r| r.starts_with(MACHINES_PAUSED)),
                    "{reason:?}"
                );
                assert!(sends(&rig).is_empty());
            }

            #[test]
            fn the_director_pause_alone_starts_no_draft_on_any_machine() {
                let mut rig = Rig::new();
                let run = ready_on_two(&mut rig);
                rig.shared.director.paused = true;
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run), Some(("waiting", Some(PAUSED.into()))));
                assert!(sends(&rig).is_empty());
            }

            #[test]
            fn a_machine_pause_alone_keeps_the_draft_off_that_machine_only() {
                for paused in [me(), builder_machine()] {
                    let mut rig = Rig::new();
                    let run = ready_on_two(&mut rig);
                    rig.shared.paused.insert(paused);
                    directed(&mut rig, DIRECTOR);
                    assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
                    let (machine, _) = session_of(&rig, &run);
                    assert_ne!(machine, paused);
                    assert_eq!(sends(&rig).len(), 1);
                }
            }

            #[test]
            fn the_director_pause_and_a_machine_pause_together_start_nothing() {
                let mut rig = Rig::new();
                let run = ready_on_two(&mut rig);
                rig.shared.director.paused = true;
                rig.shared.paused.insert(builder_machine());
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run), Some(("waiting", Some(PAUSED.into()))));
                assert!(sends(&rig).is_empty());
                rig.shared.director.paused = false;
                rig.shared.paused.insert(me());
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("waiting"));
                assert!(sends(&rig).is_empty());
            }
        }

        #[test]
        fn a_director_paused_mid_draft_still_ends_the_draft_drafted() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            rig.shared.director.paused = true;
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
        }

        #[test]
        fn needs_info_turned_off_mid_draft_still_ends_the_draft_drafted() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            rig.shared.director.needs_info = NeedsInfoMode::Off;
            script(&rig, done(answer()));
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
        }

        #[test]
        fn a_draft_whose_stop_is_taken_over_by_a_newer_attempt_dies_with_the_newer_reason_and_its_workspace_is_archived()
         {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            let (_, workspace) = session_of(&rig, &run);
            show(&mut rig, &run, None);
            let newer = stopped(&rig, 5, 2, Stop::default());
            rig.clock.advance(SNAPSHOT_EVERY);
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("dead", Some(crate::factory::runs::directing::NEWER.into())))
            );
            assert_ne!(run, newer);
            let calls = rig.worker.inner.calls();
            assert!(calls.contains(&Call::EndSessions { workspace }));
            assert!(calls.contains(&Call::Archive { workspace }));
        }

        #[test]
        fn a_lost_session_whose_start_cannot_be_sent_again_is_left_for_a_person() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            rig.worker
                .director_start
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Failed("refused".into())));
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(NO_ANSWER.into())))
            );
            assert_eq!(sends(&rig).len(), 2);
        }

        #[test]
        fn a_workspace_missing_from_the_fleet_for_six_passes_leaves_the_stop_for_a_person() {
            let mut rig = Rig::new();
            let run = started(&mut rig);
            for _ in 0..5 {
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafting"));
            }
            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("left_for_person", Some(UNREAD.into())))
            );
        }

        #[test]
        fn a_building_run_waits_for_its_gate_while_a_draft_holds_the_only_slot_and_starts_it_once_drafted()
         {
            use super::super::following_a_building_run::building_with_report;
            let mut rig = Rig::new();
            drafting(&mut rig);
            rig.fleet_settings(|f| f.max_gates = 1);
            rig.hub.issue(6, &["factory:needs-info"]);
            let stop = stopped(&rig, 6, 1, Stop::default());
            let building = building_with_report(&mut rig);
            let workspace = WorkspaceId::random();
            put(
                &rig,
                me(),
                held(
                    &stop,
                    0,
                    DirectorState::Drafting {
                        machine: builder_machine(),
                        workspace,
                    },
                ),
            );
            let mut record =
                workspace_record(builder_machine(), workspace, &gate::director_name(&stop));
            record.body.branch = String::new();
            record.body.base = SHA.into();
            let build_workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
            let session = SessionId(uuid::Uuid::from_u128(0x56));
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .speaks(builder_machine(), DIRECTOR_SINCE)
                .workspace(workspace_record(
                    builder_machine(),
                    build_workspace,
                    "fac/5-1",
                ))
                .workspace(record)
                .session(
                    session_record(
                        builder_machine(),
                        session,
                        build_workspace,
                        SessionState::Idle,
                    )
                    .at(2),
                )
                .turn(SessionTurn {
                    session,
                    workspace: build_workspace,
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
                api_error: None,
            }));
            script(&rig, Ok(DirectorRead::from(Seen::Running)));
            let report = directed(&mut rig, DIRECTOR);
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == building)
                .map(|(_, s)| s)
                .collect();
            assert!(said.iter().any(|s| s.contains("gate: Queued")), "{said:?}");
            script(&rig, done(answer()));
            let report = directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &stop).map(|s| s.0), Some("drafted"));
            let mut said: Vec<String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == building)
                .map(|(_, s)| s.clone())
                .collect();
            let next = directed(&mut rig, DIRECTOR);
            said.extend(
                next.runs
                    .iter()
                    .filter(|(r, _)| *r == building)
                    .map(|(_, s)| s.clone()),
            );
            assert!(
                said.iter()
                    .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
                "{said:?}"
            );
        }

        #[test]
        fn a_drafted_records_citation_paths_go_through_the_ledgers_hide() {
            const SECRET: &str = "ghp_madeUpToken1234567890abcdefABCDEF";
            let mut rig = Rig::new();
            let run = started(&mut rig);
            show(&mut rig, &run, None);
            rig.ledger = Ledger::new(
                rig.store.clone(),
                me(),
                1,
                crate::factory::ledger::testing::hiding(SECRET),
            );
            script(
                &rig,
                done(DirectorResult::Answer {
                    text: "Use the shared login.".into(),
                    citations: vec![Cited::Read(format!("docs/{SECRET}.md"))],
                    learnings: Vec::new(),
                }),
            );
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
            let Some(DirectorDraft::Answer { citations, .. }) = record(&rig, &run).unwrap().draft
            else {
                panic!("no answer");
            };
            let [DirectorCitation::Read { path }] = citations.as_slice() else {
                panic!("{citations:?}");
            };
            assert!(!path.contains(SECRET), "{path}");
            assert!(path.starts_with("docs/"), "{path}");
        }

        mod director_learnings {
            use super::*;
            use foundry_proto::settings::Learning;

            fn hold(rig: &mut Rig, number: u64, text: &str) {
                rig.shared
                    .learnings
                    .entry(project_id())
                    .or_default()
                    .insert(number, Learning { text: text.into() });
            }

            #[test]
            fn a_start_carries_the_projects_learnings_as_the_shared_settings_hold_them() {
                let mut rig = Rig::new();
                hold(&mut rig, 7, "Ask before turning.");
                hold(&mut rig, 3, "Widgets turn left.");
                rig.shared
                    .learnings
                    .entry(ProjectId(uuid::Uuid::from_u128(99)))
                    .or_default()
                    .insert(
                        1,
                        Learning {
                            text: "Elsewhere.".into(),
                        },
                    );
                started(&mut rig);
                assert_eq!(
                    sends(&rig)[0].request.learnings,
                    vec![
                        DirectorLearning {
                            number: 3,
                            text: "Widgets turn left.".into(),
                        },
                        DirectorLearning {
                            number: 7,
                            text: "Ask before turning.".into(),
                        },
                    ]
                );
            }

            #[test]
            fn a_draft_keeps_the_text_its_start_gave_after_the_learning_is_changed() {
                let mut rig = Rig::new();
                hold(&mut rig, 3, "Widgets turn left.");
                let run = started(&mut rig);
                show(&mut rig, &run, None);
                hold(&mut rig, 3, "Widgets turn right.");
                script(
                    &rig,
                    done(DirectorResult::Answer {
                        text: "Turn it left.".into(),
                        citations: vec![Cited::Learning(3)],
                        learnings: vec![foundry_proto::factory::DirectorLearning {
                            number: 3,
                            text: "Widgets turn left.".into(),
                        }],
                    }),
                );
                directed(&mut rig, DIRECTOR);
                let Some(DirectorDraft::Answer { learnings, .. }) =
                    record(&rig, &run).unwrap().draft
                else {
                    panic!("no answer");
                };
                assert_eq!(
                    learnings,
                    vec![foundry_proto::factory::DirectorLearning {
                        number: 3,
                        text: "Widgets turn left.".into(),
                    }]
                );
            }

            #[test]
            fn a_drafted_records_cited_learning_text_goes_through_the_ledgers_hide() {
                const SECRET: &str = "ghp_madeUpToken1234567890abcdefABCDEF";
                let mut rig = Rig::new();
                let run = started(&mut rig);
                show(&mut rig, &run, None);
                rig.ledger = Ledger::new(
                    rig.store.clone(),
                    me(),
                    1,
                    crate::factory::ledger::testing::hiding(SECRET),
                );
                script(
                    &rig,
                    done(DirectorResult::Answer {
                        text: "Use the shared login.".into(),
                        citations: vec![Cited::Learning(3)],
                        learnings: vec![foundry_proto::factory::DirectorLearning {
                            number: 3,
                            text: format!("Log in with {SECRET} first."),
                        }],
                    }),
                );
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &run).map(|s| s.0), Some("drafted"));
                let Some(DirectorDraft::Answer { learnings, .. }) =
                    record(&rig, &run).unwrap().draft
                else {
                    panic!("no answer");
                };
                let [learning] = learnings.as_slice() else {
                    panic!("{learnings:?}");
                };
                assert_eq!(learning.number, 3);
                assert!(!learning.text.contains(SECRET), "{}", learning.text);
                assert!(
                    learning.text.starts_with("Log in with "),
                    "{}",
                    learning.text
                );
            }
        }
    }

    #[test]
    fn a_stop_with_no_acceptance_criteria_is_left_for_a_person() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                cause: Some("no-acceptance-criteria"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(NO_CRITERIA.into())))
        );
    }

    #[test]
    fn questions_that_name_missing_criteria_in_their_text_are_not_told_from_it() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = RunId::new(REPO, 5, 1).unwrap();
        stopped(
            &rig,
            5,
            1,
            Stop {
                cause: Some("the issue has no acceptance criteria"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_stop_after_a_review_send_back_is_left_for_a_person_with_the_arbiter_off() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                sent_back: Some("review"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(REVIEWED.into())))
        );
    }

    #[test]
    fn a_stop_after_a_command_send_back_waits_for_the_director() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                sent_back: Some("command"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_stop_on_an_issue_stuck_rounds_holds_is_left_for_a_person() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.lock().config = CONFIG.replace(
            "interruption_resumes: 2 }",
            "interruption_resumes: 2, stuck_rounds: 2 }",
        );
        rig.hub.issue(5, &["factory:needs-info"]);
        super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
        super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 2, State::Stuck, "two");
        let run = stopped(&rig, 5, 3, Stop::default());
        directed(&mut rig, DIRECTOR);
        let (state, reason) = state_of(&rig, &run).expect("a record");
        assert_eq!(state, "left_for_person");
        let reason = reason.unwrap_or_default();
        assert!(reason.starts_with(HELD), "{reason}");
        assert!(
            rig.hub.writes().iter().all(|w| !w.contains("foundry:held")),
            "{:?}",
            rig.hub.writes()
        );
    }

    #[test]
    fn a_stop_on_an_issue_the_director_has_answered_enough_is_left_for_a_person() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let earlier = RunId::new(REPO, 5, 1).unwrap();
        put(
            &rig,
            builder_machine(),
            DirectorRecord {
                comment: Some(COMMENT.into()),
                ..held(&earlier, 1, DirectorState::Posted)
            },
        );
        let run = stopped(&rig, 5, 2, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(ANSWERED.into())))
        );
    }

    #[test]
    fn a_director_record_with_no_comment_does_not_count_as_an_answer() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let earlier = RunId::new(REPO, 5, 1).unwrap();
        put(
            &rig,
            builder_machine(),
            held(&earlier, 1, DirectorState::Left),
        );
        let run = stopped(&rig, 5, 2, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_stop_of_a_run_built_on_vims_is_left_for_a_person() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(ON_VIMS.into())))
        );
    }

    #[test]
    fn a_left_for_person_record_is_written_once() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                cause: Some("no-acceptance-criteria"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        let first = rig.store.lock().unwrap().director_record(&run).unwrap();
        directed(&mut rig, DIRECTOR);
        let second = rig.store.lock().unwrap().director_record(&run).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn an_eligible_stop_waits_with_its_issue_and_approval_on_the_record() {
        let mut rig = Rig::new();
        let calls = drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        let report = directed(&mut rig, DIRECTOR);
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            record(&rig, &run),
            Some(DirectorRecord {
                generation: 1,
                reason: Some(crate::factory::runs::directing::NO_SLOT.into()),
                ..held(&run, 1, DirectorState::Waiting)
            })
        );
        let held = rig.store.lock().unwrap().director_record(&run).unwrap();
        assert_eq!(held.map(|held| held.owner), Some(me()));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_eligible_stop_writes_nothing_to_the_run_and_starts_nothing() {
        let mut rig = Rig::new();
        let calls = drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        let before = rig.store.lock().unwrap().run_events(&run).unwrap();
        let writes = rig.hub.writes();
        directed(&mut rig, DIRECTOR);
        assert_eq!(rig.store.lock().unwrap().run_events(&run).unwrap(), before);
        assert_eq!(rig.hub.writes(), writes);
        assert!(
            rig.worker.inner.calls().is_empty(),
            "{:?}",
            rig.worker.inner.calls()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_run_with_no_approval_is_left_for_a_person() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                unapproved: true,
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        let record = record(&rig, &run).expect("a record");
        assert_eq!(record.state, DirectorState::LeftForPerson);
        assert_eq!(record.reason.as_deref(), Some(UNAPPROVED));
        assert_eq!(record.approved_at, "");
    }

    #[test]
    fn a_paused_director_leaves_the_stop_waiting_until_it_resumes() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.shared.director.paused = true;
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(state_of(&rig, &run), Some(("waiting", Some(PAUSED.into()))));
        rig.shared.director.paused = false;
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn the_waiting_reason_is_the_pause_then_the_refusal_then_the_poster_that_can_never_post() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_gates = 0);
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        rig.shared.director.paused = true;
        not_posting(&mut rig, true);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, "");
        assert_eq!(state_of(&rig, &run), Some(("waiting", Some(PAUSED.into()))));
        rig.shared.director.paused = false;
        directed(&mut rig, "");
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some("the project names no Director login".into())
            ))
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some("the App is not installed on the repo".into())
            ))
        );
        posting(&mut rig);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_refused_director_login_leaves_the_stop_waiting_until_one_is_named() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, "");
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some("the project names no Director login".into())
            ))
        );
        directed(&mut rig, "tom");
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::config::DirectorRefusal::Instructor("tom".into()).to_string())
            ))
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_director_that_can_never_post_leaves_the_stop_waiting_until_it_can() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_gates = 0);
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        not_posting(&mut rig, true);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some("the App is not installed on the repo".into())
            ))
        );
        posting(&mut rig);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_director_that_cannot_post_for_now_is_no_reason_to_wait() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_gates = 0);
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        not_posting(&mut rig, false);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_waiting_stop_dies_once_its_issue_leaves_the_label() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
        rig.hub.edit(5, |issue| issue.labels.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("dead", Some(LEFT_LABEL.into())))
        );
    }

    #[test]
    fn a_left_for_person_record_stays_once_its_issue_leaves_the_label() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                cause: Some("no-acceptance-criteria"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        rig.hub.edit(5, |issue| issue.labels.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(NO_CRITERIA.into())))
        );
    }

    #[test]
    fn with_the_mode_off_no_record_is_written() {
        let mut rig = Rig::new();
        posting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(record(&rig, &run), None);
        assert_eq!(draft_of(&rig, &run), None);
    }

    #[test]
    fn turning_the_mode_off_leaves_a_waiting_record_as_it_is() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.shared.director.paused = true;
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        let before = rig.store.lock().unwrap().director_record(&run).unwrap();
        rig.shared.director.needs_info = NeedsInfoMode::Off;
        rig.shared.director.paused = false;
        directed(&mut rig, DIRECTOR);
        rig.hub.edit(5, |issue| issue.labels.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            rig.store.lock().unwrap().director_record(&run).unwrap(),
            before
        );
    }

    #[test]
    fn a_stop_that_is_not_the_newest_run_of_its_issue_gets_no_record() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let older = stopped(&rig, 5, 1, Stop::default());
        let newer = rig.run_in(5, 2, State::Building);
        directed(&mut rig, DIRECTOR);
        assert_eq!(record(&rig, &older), None);
        assert_eq!(record(&rig, &newer), None);
    }

    #[test]
    fn a_stop_whose_issue_lacks_the_label_gets_no_record() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:ready"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(record(&rig, &run), None);
    }

    #[test]
    fn a_record_past_waiting_is_left_as_it_is() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        put(
            &rig,
            builder_machine(),
            held(&run, 1, DirectorState::NotDrafted),
        );
        let before = rig.store.lock().unwrap().director_record(&run).unwrap();
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            rig.store.lock().unwrap().director_record(&run).unwrap(),
            before
        );
    }

    #[test]
    fn a_second_coordinator_carries_a_waiting_record_on() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        let first = MachineId(uuid::Uuid::from_u128(0x3));
        put(
            &rig,
            first,
            DirectorRecord {
                reason: Some(PAUSED.into()),
                ..held(&run, 1, DirectorState::Waiting)
            },
        );
        rig.ledger = Ledger::new(
            rig.store.clone(),
            me(),
            2,
            crate::factory::ledger::testing::shown(),
        );
        rig.lease = LeaseState::Held { generation: 2 };
        rig.guard = Box::new(AlwaysHeld(2));
        directed(&mut rig, DIRECTOR);
        let held = rig
            .store
            .lock()
            .unwrap()
            .director_record(&run)
            .unwrap()
            .expect("a record");
        assert_eq!(held.owner, me());
        assert_eq!(held.record.generation, 2);
        assert_eq!(held.record.state, DirectorState::Waiting);
        assert_eq!(
            held.record.reason,
            Some(crate::factory::runs::directing::NO_SLOT.into())
        );
        rig.hub.edit(5, |issue| issue.labels.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("dead", Some(LEFT_LABEL.into())))
        );
    }

    #[test]
    fn a_waiting_record_shows_on_its_held_up_run() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.shared.director.paused = true;
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            draft_of(&rig, &run),
            Some(HeldDraft {
                kind: HeldDraftKind::NeedsInfo,
                state: "waiting".into(),
                reason: Some(PAUSED.into()),
                questions: Some(QUESTIONS.into()),
                ..HeldDraft::default()
            })
        );
    }

    #[test]
    fn a_left_for_person_record_shows_on_its_held_up_run() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                cause: Some("no-acceptance-criteria"),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            draft_of(&rig, &run),
            Some(HeldDraft {
                kind: HeldDraftKind::NeedsInfo,
                state: "left_for_person".into(),
                reason: Some(NO_CRITERIA.into()),
                questions: Some(QUESTIONS.into()),
                ..HeldDraft::default()
            })
        );
    }

    #[test]
    fn a_drafting_record_shows_its_machine_and_draft_on_its_held_up_run() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        put(
            &rig,
            builder_machine(),
            DirectorRecord {
                draft: Some(DirectorDraft::Answer {
                    text: "Use softfac-bot.".into(),
                    citations: vec![
                        DirectorCitation::Learning { number: 4 },
                        DirectorCitation::Read {
                            path: "docs/a.md".into(),
                        },
                        DirectorCitation::Issue,
                    ],
                    learnings: vec![DirectorLearning {
                        number: 4,
                        text: "The bot posts.".into(),
                    }],
                }),
                comment: Some(COMMENT.into()),
                decision: Some(DirectorDecision::Director),
                ..held(
                    &run,
                    1,
                    DirectorState::Drafting {
                        machine: builder_machine(),
                        workspace: WorkspaceId(uuid::Uuid::from_u128(0xd1)),
                    },
                )
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            draft_of(&rig, &run),
            Some(HeldDraft {
                kind: HeldDraftKind::NeedsInfo,
                state: "drafting".into(),
                machine: Some("builder".into()),
                questions: Some(QUESTIONS.into()),
                answer: Some(HeldAnswer {
                    text: "Use softfac-bot.".into(),
                    citations: vec![
                        HeldCitation::Learning { number: 4 },
                        HeldCitation::Read {
                            path: "docs/a.md".into(),
                        },
                        HeldCitation::Issue,
                    ],
                    learnings: vec![HeldLearning {
                        number: 4,
                        text: "The bot posts.".into(),
                    }],
                }),
                decision: Some("director".into()),
                comment: Some(COMMENT.into()),
                ..HeldDraft::default()
            })
        );
    }

    #[test]
    fn a_not_drafted_record_shows_no_draft() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        put(
            &rig,
            builder_machine(),
            held(&run, 1, DirectorState::NotDrafted),
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(draft_of(&rig, &run), None);
    }

    #[test]
    fn a_run_held_up_while_unfinished_shows_its_record() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = rig.run_in(5, 1, State::NeedsInfo);
        put(
            &rig,
            builder_machine(),
            DirectorRecord {
                reason: Some(PAUSED.into()),
                ..held(&run, 1, DirectorState::Waiting)
            },
        );
        directed(&mut rig, DIRECTOR);
        let draft = draft_of(&rig, &run).expect("a draft");
        assert_eq!(draft.state, "waiting");
        assert_eq!(draft.reason.as_deref(), Some(PAUSED));
    }

    #[test]
    fn a_finished_run_shows_its_questions_whole_past_the_cut_reason() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.shared.director.paused = true;
        rig.hub.issue(5, &["factory:needs-info"]);
        let long = format!("1. {}?", "Which login should it use ".repeat(20));
        let run = stopped(
            &rig,
            5,
            1,
            Stop {
                questions: Some(&long),
                ..Stop::default()
            },
        );
        directed(&mut rig, DIRECTOR);
        let draft = draft_of(&rig, &run).expect("a draft");
        assert_eq!(draft.questions, Some(long));
    }

    #[test]
    fn a_run_held_up_while_unfinished_shows_its_questions_whole() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = rig.run_in(5, 1, State::NeedsInfo);
        let long = format!("1. {}?", "Which repo should it read ".repeat(20));
        rig.ledger
            .write(
                &run,
                &Event::QuestionsPosted {
                    questions: long.clone(),
                },
                &Cause::new(CauseStep::Watch, "session-stopped"),
            )
            .unwrap();
        put(
            &rig,
            builder_machine(),
            held(&run, 1, DirectorState::Waiting),
        );
        directed(&mut rig, DIRECTOR);
        let draft = draft_of(&rig, &run).expect("a draft");
        assert_eq!(draft.questions, Some(long));
    }

    #[test]
    fn a_held_up_run_with_no_record_shows_no_draft() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        rig.pass();
        assert_eq!(draft_of(&rig, &run), None);
    }

    const NEWER: &str = "A newer run of the issue started before a draft was made.";

    #[test]
    fn a_waiting_record_dies_once_a_newer_run_of_its_issue_stops() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let older = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &older),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
        let newer = stopped(&rig, 5, 2, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(state_of(&rig, &older), Some(("dead", Some(NEWER.into()))));
        assert_eq!(
            state_of(&rig, &newer),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_waiting_record_left_while_the_mode_was_off_dies_once_a_newer_run_stops() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let older = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        rig.shared.director.needs_info = NeedsInfoMode::Off;
        let newer = stopped(&rig, 5, 2, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &older),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        directed(&mut rig, DIRECTOR);
        assert_eq!(state_of(&rig, &older), Some(("dead", Some(NEWER.into()))));
        assert_eq!(
            state_of(&rig, &newer),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
    }

    #[test]
    fn a_waiting_record_dies_once_a_newer_run_of_its_issue_is_building() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let older = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        let newer = rig.run_in(5, 2, State::Building);
        directed(&mut rig, DIRECTOR);
        assert_eq!(state_of(&rig, &older), Some(("dead", Some(NEWER.into()))));
        assert_eq!(record(&rig, &newer), None);
    }

    #[test]
    fn a_secret_in_a_waiting_reason_is_hidden_before_the_record_is_written() {
        let mut rig = Rig::new();
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        rig.tracker = Hiding::new(
            rig.hub.clone(),
            Arc::new(|text: &str| text.replace("s3cret", "***")),
        )
        .with_director_poster(DirectorPosting::never("token s3cret refused".into()));
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("waiting", Some("token *** refused".into())))
        );
        assert_eq!(
            draft_of(&rig, &run).and_then(|draft| draft.reason),
            Some("token *** refused".into())
        );
    }

    #[test]
    fn the_poster_is_asked_once_a_pass_however_many_stops_wait() {
        let mut rig = Rig::new();
        rig.shared.director.needs_info = NeedsInfoMode::Draft;
        let asked = Arc::new(AtomicUsize::new(0));
        let built = Arc::new(AtomicUsize::new(0));
        let (counted, building) = (asked.clone(), built.clone());
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_director_poster(DirectorPosting::new(
                move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                    Err(NoPoster::Never(
                        "the App is not installed on the repo".into(),
                    ))
                },
                move || {
                    building.fetch_add(1, Ordering::SeqCst);
                    Err(NoPoster::Never("the poster was built".into()))
                },
            ));
        rig.hub.issue(5, &["factory:needs-info"]);
        rig.hub.issue(6, &["factory:needs-info"]);
        let five = stopped(&rig, 5, 1, Stop::default());
        let six = stopped(&rig, 6, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(built.load(Ordering::SeqCst), 0);
        for run in [&five, &six] {
            assert_eq!(
                state_of(&rig, run),
                Some((
                    "waiting",
                    Some("the App is not installed on the repo".into())
                ))
            );
        }
    }

    #[test]
    fn a_waiting_stop_is_left_for_a_person_once_the_director_has_answered_enough() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 2, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
        let earlier = RunId::new(REPO, 5, 1).unwrap();
        put(
            &rig,
            builder_machine(),
            DirectorRecord {
                comment: Some(COMMENT.into()),
                ..held(&earlier, 1, DirectorState::Posted)
            },
        );
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some(ANSWERED.into())))
        );
    }

    #[test]
    fn a_stop_whose_issue_is_not_in_a_cut_snapshot_is_recorded_from_the_issue_itself() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        directed(&mut rig, DIRECTOR);
        let mut snapshot = (**rig.memo.snapshot.as_ref().expect("a snapshot")).clone();
        snapshot.issues.retain(|issue| issue.number != 5);
        snapshot.cut = true;
        rig.memo.snapshot = Some(Arc::new(snapshot));
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert!(
            rig.memo
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.issue(5).is_none())
        );
        assert_eq!(
            record(&rig, &run),
            Some(DirectorRecord {
                generation: 1,
                reason: Some(crate::factory::runs::directing::NO_SLOT.into()),
                ..held(&run, 1, DirectorState::Waiting)
            })
        );
    }

    mod sending {
        use super::*;
        use crate::factory::director;
        use crate::factory::director_records::DirectorRecords;
        use crate::factory::github::Gh;
        use crate::factory::runs::directing;
        use crate::factory::runs::directing::Desk;
        use crate::factory::runs::testing::approval_answer;
        use foundry_proto::factory::RunEvent;
        use foundry_proto::settings::DirectorSettings;
        use foundry_proto::settings::StuckRetryMode;
        use std::collections::VecDeque;

        const NOT_REACHED: &str = "The post did not reach GitHub. Send again.";
        const KIND_OFF: &str = "The Director is off for this kind of stop.";
        const LABEL_GONE: &str = "The issue no longer carries the stop's label.";
        const COMMENTED: &str = "Someone commented on the issue after the factory's stop comment.";
        const TEXT_CHANGED: &str = "The issue's title or body changed after the draft was made.";
        const APPROVAL_GONE: &str = "The issue's approval no longer holds.";
        const WAS_LEFT: &str = "The draft was left.";
        const SENT: &str = "The answer has already been sent.";
        const ANSWER: &str = "Use the softfac-bot login, on rawphp/softfac.";
        const TIMED_OUT: &str = "`gh api` timed out after 30 s";
        const POST_UNKNOWN: &str =
            "The post's result is not known yet; a pass will look for it on the issue.";
        const BEING_SENT: &str = "The answer is being sent.";

        #[derive(Clone, Copy, PartialEq)]
        enum Fault {
            Fail,
            Lose,
        }

        type Hook = Box<dyn FnOnce(&Hub) + Send>;

        #[derive(Default)]
        struct Faults {
            posts: VecDeque<Fault>,
            reads: usize,
            moves: VecDeque<Fault>,
            after_post: Option<Hook>,
            during_post: Option<Box<dyn FnOnce() + Send>>,
            log: Vec<String>,
        }

        #[derive(Clone)]
        struct Hand {
            hub: Arc<Hub>,
            faults: Arc<Mutex<Faults>>,
        }

        impl std::fmt::Debug for Hand {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Hand")
            }
        }

        fn timeout() -> TrackerError {
            TrackerError::Timeout {
                command: "gh api".into(),
                seconds: 30,
            }
        }

        impl Hand {
            fn faults(&self) -> std::sync::MutexGuard<'_, Faults> {
                self.faults.lock().unwrap()
            }

            fn log(&self) -> Vec<String> {
                self.faults().log.clone()
            }

            fn posts(&self) -> usize {
                self.log().iter().filter(|call| *call == "post").count()
            }

            fn moves(&self) -> usize {
                self.log()
                    .iter()
                    .filter(|call| call.starts_with("move"))
                    .count()
            }
        }

        impl DirectorPoster for Hand {
            fn login(&self) -> &str {
                DIRECTOR
            }

            fn post_comment(
                &self,
                repo: &str,
                issue: u64,
                text: &str,
            ) -> Result<String, TrackerError> {
                let (fault, hook, during) = {
                    let mut faults = self.faults();
                    faults.log.push("post".into());
                    (
                        faults.posts.pop_front(),
                        faults.after_post.take(),
                        faults.during_post.take(),
                    )
                };
                if let Some(during) = during {
                    during();
                }
                if fault == Some(Fault::Fail) {
                    return Err(timeout());
                }
                let id = self.hub.lock().next_comment;
                self.hub.comment_as(issue, DIRECTOR, text);
                if let Some(hook) = hook {
                    hook(&self.hub);
                }
                match fault {
                    Some(_) => Err(timeout()),
                    None => Ok(format!(
                        "{}#issuecomment-{id}",
                        crate::factory::issue_url(repo, issue)
                    )),
                }
            }

            fn issue_comments(
                &self,
                _: &str,
                issue: u64,
            ) -> Result<Vec<IssueComment>, TrackerError> {
                {
                    let mut faults = self.faults();
                    faults.log.push("comments".into());
                    if faults.reads > 0 {
                        faults.reads -= 1;
                        return Err(timeout());
                    }
                }
                Ok(self
                    .hub
                    .lock()
                    .comments
                    .iter()
                    .filter(|row| row.1 == issue)
                    .map(|(id, _, author, body)| IssueComment {
                        id: *id,
                        author: Some(author.clone()),
                        body: body.clone(),
                        created_at: LABELED_AT.into(),
                    })
                    .collect())
            }

            fn move_label(
                &self,
                _: &str,
                issue: u64,
                from: State,
                to: State,
            ) -> Result<(), TrackerError> {
                let fault = {
                    let mut faults = self.faults();
                    faults
                        .log
                        .push(format!("move {} {}", from.label(), to.label()));
                    faults.moves.pop_front()
                };
                if fault == Some(Fault::Fail) {
                    return Err(timeout());
                }
                let mut hub = self.hub.lock();
                let labels = &mut hub.issues.get_mut(&issue).expect("an issue").labels;
                labels.retain(|label| label != from.label());
                labels.push(to.label().into());
                match fault {
                    Some(_) => Err(timeout()),
                    None => Ok(()),
                }
            }
        }

        struct Reworded {
            hub: Arc<Hub>,
            clean: AtomicUsize,
        }

        impl Gh for Reworded {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let approval = args.iter().any(|arg| arg.contains("userContentEdits"));
                if approval
                    && self
                        .clean
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                            left.checked_sub(1)
                        })
                        .is_err()
                {
                    return Ok(approval_answer(
                        LABELED_AT,
                        "tom",
                        &[("2026-10-05T10:00:00Z", "mallory")],
                    ));
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        fn hand(rig: &mut Rig, gh: Arc<dyn crate::factory::github::Tracker>) -> Hand {
            let hand = Hand {
                hub: rig.hub.clone(),
                faults: Arc::default(),
            };
            let poster = hand.clone();
            rig.tracker = Hiding::new(gh, Arc::new(|text: &str| text.to_string()))
                .with_director_poster(DirectorPosting::new(
                    || Ok(()),
                    move || Ok(Arc::new(poster.clone()) as Arc<dyn DirectorPoster>),
                ));
            hand
        }

        fn answer() -> DirectorDraft {
            DirectorDraft::Answer {
                text: ANSWER.into(),
                citations: vec![DirectorCitation::Issue],
                learnings: vec![DirectorLearning {
                    number: 3,
                    text: "Builds run as softfac-bot.".into(),
                }],
            }
        }

        fn sendable(rig: &mut Rig) -> (RunId, Hand) {
            sendable_with(
                rig,
                Arc::new(Reworded {
                    hub: rig.hub.clone(),
                    clean: AtomicUsize::new(usize::MAX),
                }),
            )
        }

        fn sendable_with(
            rig: &mut Rig,
            gh: Arc<dyn crate::factory::github::Tracker>,
        ) -> (RunId, Hand) {
            sendable_as(rig, gh, me())
        }

        fn sendable_as(
            rig: &mut Rig,
            gh: Arc<dyn crate::factory::github::Tracker>,
            owner: MachineId,
        ) -> (RunId, Hand) {
            rig.shared.director.needs_info = NeedsInfoMode::Draft;
            rig.fleet_settings(|f| f.max_gates = 0);
            let hand = hand(rig, gh);
            rig.hub.issue(5, &["factory:needs-info"]);
            rig.hub.comment_as(
                5,
                LOGIN,
                "**Factory status:** an older stop\n\n<!-- foundry:questions 5 -->",
            );
            rig.hub.comment_as(
                5,
                LOGIN,
                "**Factory status:** questions\n\n<!-- foundry:questions 5 -->",
            );
            let run = stopped(
                rig,
                5,
                1,
                Stop {
                    before: vec![Event::StepChanged {
                        step: "questions-commenting 100".into(),
                    }],
                    ..Stop::default()
                },
            );
            put(
                rig,
                owner,
                DirectorRecord {
                    draft: Some(answer()),
                    ..held(&run, 1, DirectorState::Drafted)
                },
            );
            (run, hand)
        }

        fn at_desk<T>(
            rig: &Rig,
            refusal: Option<&str>,
            act: impl FnOnce(&Desk<'_>, &[RunEvent]) -> T,
        ) -> T {
            let records = rig.ledger.director_records();
            let instructors = vec!["tom".to_string()];
            let desk = Desk {
                repo: REPO,
                me: me(),
                sending: &rig.sending,
                guard: rig.guard.as_ref(),
                tracker: &rig.tracker,
                records: &records,
                settings: &rig.shared.director,
                refusal: refusal.map(str::to_owned),
                instructors: &instructors,
                bot: None,
            };
            let run = RunId::new(REPO, 5, 1).unwrap();
            let events = rig.ledger.read(&run).unwrap();
            act(&desk, &events)
        }

        struct Beside {
            me: MachineId,
            sending: Sending,
            records: DirectorRecords,
            tracker: Hiding,
            settings: DirectorSettings,
            events: Vec<RunEvent>,
        }

        impl Beside {
            fn of(rig: &Rig, hand: &Hand) -> Self {
                Self::over(rig, hand, rig.store.clone(), me())
            }

            fn over(rig: &Rig, hand: &Hand, store: Arc<Mutex<Store>>, mine: MachineId) -> Self {
                let poster = hand.clone();
                let gh = Arc::new(Reworded {
                    hub: rig.hub.clone(),
                    clean: AtomicUsize::new(usize::MAX),
                });
                let generation = rig.ledger.director_records().generation();
                Beside {
                    me: mine,
                    sending: rig.sending.clone(),
                    records: Ledger::new(
                        store,
                        mine,
                        generation,
                        crate::factory::ledger::testing::shown(),
                    )
                    .director_records(),
                    tracker: Hiding::new(gh, Arc::new(|text: &str| text.to_string()))
                        .with_director_poster(DirectorPosting::new(
                            || Ok(()),
                            move || Ok(Arc::new(poster.clone()) as Arc<dyn DirectorPoster>),
                        )),
                    settings: rig.shared.director.clone(),
                    events: rig.ledger.read(&RunId::new(REPO, 5, 1).unwrap()).unwrap(),
                }
            }

            fn at<T>(&self, act: impl FnOnce(&Desk<'_>, &[RunEvent]) -> T) -> T {
                let instructors = vec!["tom".to_string()];
                let desk = Desk {
                    repo: REPO,
                    me: self.me,
                    sending: &self.sending,
                    guard: &AlwaysHeld(1),
                    tracker: &self.tracker,
                    records: &self.records,
                    settings: &self.settings,
                    refusal: None,
                    instructors: &instructors,
                    bot: None,
                };
                act(&desk, &self.events)
            }
        }

        pub(super) fn send(rig: &Rig, run: &RunId) -> Result<(), String> {
            send_from(rig, run, me(), "studio")
        }

        fn send_from(rig: &Rig, run: &RunId, machine: MachineId, name: &str) -> Result<(), String> {
            at_desk(rig, None, |desk, events| {
                desk.send(run, events, machine, name)
                    .expect("the lease is held")
            })
        }

        fn leave(rig: &Rig, run: &RunId) -> Result<(), String> {
            at_desk(rig, None, |desk, _| {
                desk.leave(run, me()).expect("the lease is held")
            })
        }

        fn director_comments(rig: &Rig) -> Vec<String> {
            rig.hub
                .lock()
                .comments
                .iter()
                .filter(|row| row.2 == DIRECTOR)
                .map(|row| row.3.clone())
                .collect()
        }

        fn readied() -> DirectorState {
            DirectorState::Readied { attempt: 2 }
        }

        fn sent_url() -> String {
            format!("{}#issuecomment-102", crate::factory::issue_url(REPO, 5))
        }

        #[test]
        fn a_send_in_flight_on_one_machine_does_not_hold_back_the_same_run_on_another() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let mut other = Rig::new();
            let gh = Arc::new(Reworded {
                hub: other.hub.clone(),
                clean: AtomicUsize::new(usize::MAX),
            });
            let (_, other_hand) = sendable_as(&mut other, gh, builder_machine());
            let beside = Beside::over(&other, &other_hand, other.store.clone(), builder_machine());
            let (told, heard) = std::sync::mpsc::channel();
            let inner = run.clone();
            hand.faults().during_post = Some(Box::new(move || {
                let sent = beside.at(|desk, events| {
                    desk.send(&inner, events, me(), "studio")
                        .expect("the lease is held")
                });
                told.send(sent).unwrap();
            }));

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(heard.recv().unwrap(), Ok(()));
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(director_comments(&other).len(), 1);
            assert_eq!(record(&other, &run).unwrap().state, readied());
        }

        #[test]
        fn a_send_in_flight_in_one_daemon_does_not_hold_back_the_same_machine_and_run_in_another() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let mut other = Rig::new();
            let (_, other_hand) = sendable(&mut other);
            let beside = Beside::of(&other, &other_hand);
            let (told, heard) = std::sync::mpsc::channel();
            let inner = run.clone();
            hand.faults().during_post = Some(Box::new(move || {
                let sent = beside.at(|desk, events| {
                    desk.send(&inner, events, me(), "studio")
                        .expect("the lease is held")
                });
                told.send(sent).unwrap();
            }));

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(heard.recv().unwrap(), Ok(()));
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(director_comments(&other).len(), 1);
            assert_eq!(record(&other, &run).unwrap().state, readied());
        }

        #[test]
        fn a_second_store_handle_on_the_same_database_holds_back_a_send_in_flight() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let reopened = Arc::new(Mutex::new(
                Store::open(rig._dir.path().join("foundry.db")).unwrap(),
            ));
            let beside = Beside::over(&rig, &hand, reopened.clone(), me());
            let (told, heard) = std::sync::mpsc::channel();
            let inner = run.clone();
            hand.faults().during_post = Some(Box::new(move || {
                let stored = || reopened.lock().unwrap().director_record(&inner).unwrap();
                let before = stored();
                let sent = beside.at(|desk, events| {
                    desk.send(&inner, events, me(), "studio")
                        .expect("the lease is held")
                });
                beside.at(|desk, events| desk.carry_on(&inner, events).expect("the lease is held"));
                told.send((sent, before.clone(), stored())).unwrap();
            }));

            assert_eq!(send(&rig, &run), Ok(()));

            let (sent, before, after) = heard.recv().unwrap();
            assert_eq!(sent, Err(BEING_SENT.into()));
            assert_eq!(after, before);
            assert_eq!(before.unwrap().record.state, DirectorState::Sending);
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(hand.posts(), 1);
            assert_eq!(record(&rig, &run).unwrap().state, readied());
        }

        #[test]
        fn a_send_or_a_pass_during_a_post_in_flight_changes_nothing_and_it_posts_once() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let beside = Beside::of(&rig, &hand);
            let store = rig.store.clone();
            let (told, heard) = std::sync::mpsc::channel();
            let inner = run.clone();
            hand.faults().during_post = Some(Box::new(move || {
                let stored = || store.lock().unwrap().director_record(&inner).unwrap();
                let before = stored();
                let sent = beside.at(|desk, events| {
                    desk.send(&inner, events, me(), "studio")
                        .expect("the lease is held")
                });
                beside.at(|desk, events| desk.carry_on(&inner, events).expect("the lease is held"));
                told.send((sent, before.clone(), stored())).unwrap();
            }));

            assert_eq!(send(&rig, &run), Ok(()));

            let (sent, before, after) = heard.recv().unwrap();
            assert_eq!(sent, Err(BEING_SENT.into()));
            assert_eq!(after, before);
            assert_eq!(before.unwrap().record.state, DirectorState::Sending);
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(hand.posts(), 1);
            assert_eq!(record(&rig, &run).unwrap().state, readied());
        }

        #[test]
        fn leave_declines_the_draft_posts_nothing_and_it_is_never_drafted_again() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);

            assert_eq!(leave(&rig, &run), Ok(()));
            let left = record(&rig, &run).unwrap();
            assert_eq!(left.state, DirectorState::Left);
            assert_eq!(
                left.decision,
                Some(DirectorDecision::Left { machine: me() })
            );
            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);

            assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Left);
            assert_eq!(hand.log(), Vec::<String>::new());
            assert_eq!(rig.hub.writes(), Vec::<String>::new());
            assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);
            assert_eq!(leave(&rig, &run), Err(WAS_LEFT.into()));
            assert_eq!(send(&rig, &run), Err(WAS_LEFT.into()));
        }

        #[test]
        fn leave_takes_a_retry_draft_too() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let mut record_now = record(&rig, &run).unwrap();
            record_now.draft = Some(DirectorDraft::Retry {
                reason: "The checks failed on main.".into(),
                checks: Vec::new(),
                default_commit: None,
            });
            rig.store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: me(),
                        version: 2,
                        body: FactoryBody::Director(record_now),
                    },
                    me(),
                )
                .unwrap();

            assert_eq!(leave(&rig, &run), Ok(()));
            assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Left);
            assert_eq!(hand.log(), Vec::<String>::new());
        }

        #[test]
        fn send_posts_the_answer_as_the_director_and_moves_the_label_as_the_director() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);

            assert_eq!(send(&rig, &run), Ok(()));

            let sent = record(&rig, &run).unwrap();
            assert_eq!(sent.state, readied());
            assert_eq!(sent.reason, None);
            assert_eq!(
                sent.decision,
                Some(DirectorDecision::Sent { machine: me() })
            );
            assert_eq!(sent.comment, Some(sent_url()));
            assert_eq!(
                hand.log(),
                vec!["post", "move factory:needs-info factory:ready"]
            );
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            assert_eq!(rig.hub.writes(), Vec::<String>::new());
            let posted = director_comments(&rig);
            assert_eq!(posted.len(), 1);
            assert!(posted[0].contains(ANSWER), "{}", posted[0]);
            assert!(
                posted[0].contains("- 3: Builds run as softfac-bot."),
                "{}",
                posted[0]
            );
            assert!(
                posted[0].contains("Sent by a person from studio."),
                "{}",
                posted[0]
            );
            assert_eq!(
                posted[0].lines().rfind(|line| !line.trim().is_empty()),
                Some(director::marker(5, 1).as_str())
            );
            assert!(!posted[0].contains("<!-- foundry:"), "{}", posted[0]);
            assert!(!posted[0].contains("<!-- softfac"), "{}", posted[0]);
            assert_eq!(send(&rig, &run), Err(SENT.into()));
            assert_eq!(leave(&rig, &run), Err(SENT.into()));
        }

        #[test]
        fn a_carried_send_records_the_carrying_machine_and_names_it_in_the_comment() {
            let mut rig = Rig::new();
            let (run, _hand) = sendable(&mut rig);

            assert_eq!(send_from(&rig, &run, builder_machine(), "laptop"), Ok(()));

            assert_eq!(
                record(&rig, &run).unwrap().decision,
                Some(DirectorDecision::Sent {
                    machine: builder_machine()
                })
            );
            assert!(director_comments(&rig)[0].contains("Sent by a person from laptop."));
        }

        #[test]
        fn each_gate_failure_refuses_the_send_before_a_decision() {
            type Gate = (
                &'static str,
                fn(&mut Rig),
                Option<&'static str>,
                &'static str,
            );
            let gates: [Gate; 5] = [
                (
                    "paused",
                    |rig| rig.shared.director.paused = true,
                    None,
                    PAUSED,
                ),
                (
                    "off",
                    |rig| rig.shared.director.needs_info = NeedsInfoMode::Off,
                    None,
                    KIND_OFF,
                ),
                (
                    "refused",
                    |_| {},
                    Some("The director login is an instructor."),
                    "The director login is an instructor.",
                ),
                (
                    "never",
                    |rig| not_posting(rig, true),
                    None,
                    "the App is not installed on the repo",
                ),
                ("later", |rig| not_posting(rig, false), None, TIMED_OUT),
            ];
            for (name, gate, refusal, reason) in gates {
                let mut rig = Rig::new();
                let (run, _) = sendable(&mut rig);
                gate(&mut rig);
                let held = |rig: &Rig| {
                    let held = rig.store.lock().unwrap().director_record(&run).unwrap();
                    held.map(|held| (held.version, held.record))
                };
                let before = held(&rig);

                let refused = at_desk(&rig, refusal, |desk, events| {
                    desk.send(&run, events, me(), "studio").unwrap()
                });

                assert_eq!(refused, Err(reason.into()), "{name}");
                assert_eq!(held(&rig), before, "{name}");
                let kept = record(&rig, &run).unwrap();
                assert_eq!(kept.state, DirectorState::Drafted, "{name}");
                assert_eq!(kept.decision, None, "{name}");
                assert_eq!(kept.comment, None, "{name}");
                assert!(director_comments(&rig).is_empty(), "{name}");
                assert_eq!(
                    rig.hub.labels(5),
                    vec!["factory:needs-info".to_string()],
                    "{name}"
                );
            }
        }

        type Change = fn(&Hub);

        fn changes() -> [(&'static str, Change, &'static str); 5] {
            [
                (
                    "label",
                    |hub| hub.edit(5, |issue| issue.labels = vec!["factory:proposed".into()]),
                    LABEL_GONE,
                ),
                (
                    "comment",
                    |hub| hub.comment_as(5, "mallory", "Actually, use the other repo."),
                    COMMENTED,
                ),
                (
                    "title",
                    |hub| hub.edit(5, |issue| issue.title = "Issue five".into()),
                    TEXT_CHANGED,
                ),
                (
                    "body",
                    |hub| hub.edit(5, |issue| issue.body = "Do another thing.".into()),
                    TEXT_CHANGED,
                ),
                (
                    "closed",
                    |hub| hub.edit(5, |issue| issue.closed = true),
                    LABEL_GONE,
                ),
            ]
        }

        #[test]
        fn each_failed_read_before_the_post_kills_the_draft_and_posts_nothing() {
            for (name, change, reason) in changes() {
                let mut rig = Rig::new();
                let (run, hand) = sendable(&mut rig);
                change(&rig.hub);

                assert_eq!(send(&rig, &run), Err(reason.into()), "{name}");

                assert_eq!(
                    state_of(&rig, &run),
                    Some(("dead", Some(reason.into()))),
                    "{name}"
                );
                assert_eq!(hand.posts(), 0, "{name}");
                assert_eq!(hand.moves(), 0, "{name}");
            }
        }

        #[test]
        fn a_changed_approval_before_the_post_kills_the_draft() {
            let mut rig = Rig::new();
            let gh = Arc::new(Reworded {
                hub: rig.hub.clone(),
                clean: AtomicUsize::new(0),
            });
            let (run, hand) = sendable_with(&mut rig, gh);

            assert_eq!(send(&rig, &run), Err(APPROVAL_GONE.into()));

            assert_eq!(
                state_of(&rig, &run),
                Some(("dead", Some(APPROVAL_GONE.into())))
            );
            assert_eq!(hand.log(), Vec::<String>::new());
        }

        #[test]
        fn the_stop_comment_is_found_above_the_runs_questions_commenting_step() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            rig.hub.lock().comments.retain(|row| row.0 != 101);

            assert_eq!(
                send(&rig, &run),
                Err("The factory's stop comment is not on the issue.".into())
            );
            assert_eq!(hand.posts(), 0);
        }

        #[test]
        fn each_failed_read_before_the_label_move_kills_the_record_after_the_post() {
            for (name, change, reason) in changes() {
                let mut rig = Rig::new();
                let (run, hand) = sendable(&mut rig);
                hand.faults().after_post = Some(Box::new(change));

                assert_eq!(send(&rig, &run), Err(reason.into()), "{name}");

                let dead = record(&rig, &run).unwrap();
                assert_eq!(
                    (dead.state.name(), dead.reason),
                    ("dead", Some(reason.into())),
                    "{name}"
                );
                assert_eq!(dead.comment, Some(sent_url()), "{name}");
                assert_eq!(hand.posts(), 1, "{name}");
                assert_eq!(hand.moves(), 0, "{name}");
            }
        }

        #[test]
        fn a_changed_approval_before_the_label_move_kills_the_record() {
            let mut rig = Rig::new();
            let gh = Arc::new(Reworded {
                hub: rig.hub.clone(),
                clean: AtomicUsize::new(1),
            });
            let (run, hand) = sendable_with(&mut rig, gh);

            assert_eq!(send(&rig, &run), Err(APPROVAL_GONE.into()));

            assert_eq!(
                state_of(&rig, &run),
                Some(("dead", Some(APPROVAL_GONE.into())))
            );
            assert_eq!((hand.posts(), hand.moves()), (1, 0));
        }

        #[test]
        fn pause_between_the_post_and_the_move_holds_the_move_until_it_lifts() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().moves.push_back(Fault::Fail);
            assert_eq!(send(&rig, &run), Ok(()));
            assert_eq!(
                state_of(&rig, &run),
                Some(("readied", Some(TIMED_OUT.into())))
            );
            rig.shared.director.paused = true;

            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);

            assert_eq!(state_of(&rig, &run), Some(("readied", Some(PAUSED.into()))));
            assert_eq!((hand.posts(), hand.moves()), (1, 1));
            assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);

            rig.shared.director.paused = false;
            directed(&mut rig, DIRECTOR);

            assert_eq!(state_of(&rig, &run), Some(("readied", None)));
            assert_eq!((hand.posts(), hand.moves()), (1, 2));
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_failed_label_move_is_tried_again_by_a_pass_and_never_posts_again() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().moves.extend([Fault::Fail, Fault::Fail]);
            assert_eq!(send(&rig, &run), Ok(()));

            directed(&mut rig, DIRECTOR);
            assert_eq!(
                state_of(&rig, &run),
                Some(("readied", Some(TIMED_OUT.into())))
            );
            directed(&mut rig, DIRECTOR);

            let sent = record(&rig, &run).unwrap();
            assert_eq!((sent.state, sent.reason), (readied(), None));
            assert_eq!((hand.posts(), hand.moves()), (1, 3));
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_label_move_whose_result_was_lost_is_taken_as_made() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().moves.push_back(Fault::Lose);

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(state_of(&rig, &run), Some(("readied", None)));
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            directed(&mut rig, DIRECTOR);
            assert_eq!((hand.posts(), hand.moves()), (1, 1));
        }

        #[test]
        fn a_post_whose_result_was_lost_is_found_by_its_marker_and_never_posted_twice() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Lose);

            assert_eq!(send(&rig, &run), Ok(()));

            let sent = record(&rig, &run).unwrap();
            assert_eq!((sent.state, sent.comment), (readied(), Some(sent_url())));
            assert_eq!(hand.posts(), 1);
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_record_left_sending_is_carried_on_from_the_marker_a_pass_finds() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Lose);
            hand.faults().reads = 1;
            assert_eq!(send(&rig, &run), Err(format!("{POST_UNKNOWN} {TIMED_OUT}")));
            assert_eq!(
                state_of(&rig, &run),
                Some(("sending", Some(TIMED_OUT.into())))
            );

            directed(&mut rig, DIRECTOR);

            let sent = record(&rig, &run).unwrap();
            assert_eq!((sent.state, sent.comment), (readied(), Some(sent_url())));
            assert_eq!((hand.posts(), hand.moves()), (1, 1));
        }

        #[test]
        fn a_failed_post_whose_check_also_failed_is_refused_as_not_known_and_a_pass_settles_it() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Fail);
            hand.faults().reads = 1;

            assert_eq!(send(&rig, &run), Err(format!("{POST_UNKNOWN} {TIMED_OUT}")));
            assert_eq!(
                state_of(&rig, &run),
                Some(("sending", Some(TIMED_OUT.into())))
            );

            directed(&mut rig, DIRECTOR);

            assert_eq!(
                state_of(&rig, &run),
                Some(("drafted", Some(NOT_REACHED.into())))
            );
            assert_eq!(hand.posts(), 1);
            assert!(director_comments(&rig).is_empty());
        }

        #[test]
        fn a_failed_post_goes_back_to_drafted_no_pass_posts_and_a_later_send_posts_it() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Fail);

            assert_eq!(send(&rig, &run), Err(NOT_REACHED.into()));

            let back = record(&rig, &run).unwrap();
            assert_eq!(
                (back.state.clone(), back.reason.clone()),
                (DirectorState::Drafted, Some(NOT_REACHED.into()))
            );
            assert_eq!(back.decision, None);
            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);
            assert_eq!(hand.posts(), 1);
            assert!(director_comments(&rig).is_empty());

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(state_of(&rig, &run), Some(("readied", None)));
            assert_eq!(hand.posts(), 2);
            assert_eq!(director_comments(&rig).len(), 1);
        }

        #[test]
        fn a_draft_back_at_drafted_with_the_same_reason_shows_a_newer_version_each_time() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Fail);
            hand.faults().posts.push_back(Fault::Fail);

            assert_eq!(send(&rig, &run), Err(NOT_REACHED.into()));
            directed(&mut rig, DIRECTOR);
            let first = shown_draft(&rig, &run).expect("the draft is shown");
            assert_eq!(send(&rig, &run), Err(NOT_REACHED.into()));
            directed(&mut rig, DIRECTOR);
            let second = shown_draft(&rig, &run).expect("the draft is shown");

            assert_eq!(
                (first.state.as_str(), first.reason.as_deref()),
                ("drafted", Some(NOT_REACHED))
            );
            let (Some(was), Some(now)) = (first.version, second.version) else {
                panic!("the draft carries its record's version: {first:?} {second:?}");
            };
            assert!(now > was, "{was} then {now}");
            assert_eq!(
                HeldDraft {
                    version: None,
                    ..second
                },
                HeldDraft {
                    version: None,
                    ..first
                }
            );
        }

        #[test]
        fn readied_without_the_stop_label_needs_nothing_from_a_pass() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            assert_eq!(send(&rig, &run), Ok(()));
            let before = record(&rig, &run);
            let calls = hand.log();

            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);

            assert_eq!(record(&rig, &run), before);
            assert_eq!(hand.log(), calls);
        }

        struct ViewFails {
            hub: Arc<Hub>,
            at: usize,
            seen: AtomicUsize,
        }

        impl Gh for ViewFails {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let view = args.first().is_some_and(|arg| arg == "issue")
                    && args.get(1).is_some_and(|arg| arg == "view");
                if view && self.seen.fetch_add(1, Ordering::SeqCst) == self.at {
                    return Err(timeout());
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        fn view_fails(rig: &mut Rig, at: usize) -> (RunId, Hand) {
            let gh = Arc::new(ViewFails {
                hub: rig.hub.clone(),
                at,
                seen: AtomicUsize::new(0),
            });
            sendable_with(rig, gh)
        }

        #[test]
        fn a_read_error_after_the_decision_puts_the_draft_back_without_a_decision_and_posts_nothing()
         {
            let mut rig = Rig::new();
            let (run, hand) = view_fails(&mut rig, 0);

            assert_eq!(send(&rig, &run), Err(TIMED_OUT.into()));

            let back = record(&rig, &run).unwrap();
            assert_eq!(
                (back.state.name(), back.reason, back.decision),
                ("drafted", Some(TIMED_OUT.into()), None)
            );
            assert_eq!(hand.log(), Vec::<String>::new());
            assert!(director_comments(&rig).is_empty());
            assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);
        }

        #[test]
        fn a_gate_that_closes_after_the_decision_puts_the_draft_back_and_posts_nothing() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            let asked = Arc::new(AtomicUsize::new(0));
            let poster = hand.clone();
            let gh = Arc::new(Reworded {
                hub: rig.hub.clone(),
                clean: AtomicUsize::new(usize::MAX),
            });
            rig.tracker = Hiding::new(gh, Arc::new(|text: &str| text.to_string()))
                .with_director_poster(DirectorPosting::new(
                    || Ok(()),
                    move || match asked.fetch_add(1, Ordering::SeqCst) {
                        0 => Ok(Arc::new(poster.clone()) as Arc<dyn DirectorPoster>),
                        _ => Err(refused(true)),
                    },
                ));

            assert_eq!(
                send(&rig, &run),
                Err("the App is not installed on the repo".into())
            );

            let back = record(&rig, &run).unwrap();
            assert_eq!((back.state.name(), back.decision), ("drafted", None));
            assert_eq!(hand.log(), Vec::<String>::new());
            assert!(director_comments(&rig).is_empty());
        }

        #[test]
        fn a_record_left_posted_is_readied_by_the_next_pass_and_never_posted_again() {
            let mut rig = Rig::new();
            let (run, hand) = view_fails(&mut rig, 1);

            assert_eq!(send(&rig, &run), Ok(()));
            assert_eq!(
                state_of(&rig, &run),
                Some(("posted", Some(TIMED_OUT.into())))
            );
            assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);

            directed(&mut rig, DIRECTOR);

            let sent = record(&rig, &run).unwrap();
            assert_eq!(
                (sent.state, sent.reason, sent.comment),
                (readied(), None, Some(sent_url()))
            );
            assert_eq!((hand.posts(), hand.moves()), (1, 1));
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_pass_with_no_poster_for_now_keeps_a_record_left_sending_as_it_stands() {
            let mut rig = Rig::new();
            let (run, hand) = sendable(&mut rig);
            hand.faults().posts.push_back(Fault::Fail);
            hand.faults().reads = 1;
            assert_eq!(send(&rig, &run), Err(format!("{POST_UNKNOWN} {TIMED_OUT}")));
            let calls = hand.log();
            not_posting(&mut rig, false);

            directed(&mut rig, DIRECTOR);
            directed(&mut rig, DIRECTOR);

            assert_eq!(
                state_of(&rig, &run),
                Some(("sending", Some(TIMED_OUT.into())))
            );
            assert_eq!(hand.log(), calls);
            assert!(director_comments(&rig).is_empty());
            assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);
        }

        fn stuck(rig: &mut Rig, draft: DirectorDraft) -> (RunId, Hand) {
            rig.shared.director.stuck_retry = StuckRetryMode::Draft;
            rig.fleet_settings(|f| f.max_gates = 0);
            let gh = Arc::new(Reworded {
                hub: rig.hub.clone(),
                clean: AtomicUsize::new(usize::MAX),
            });
            let hand = hand(rig, gh);
            rig.hub.issue(5, &["factory:stuck"]);
            rig.hub.comment_as(
                5,
                LOGIN,
                "**Factory status:** an older stop\n\n<!-- foundry:held 5 -->",
            );
            rig.hub.comment_as(
                5,
                LOGIN,
                "**Factory status:** stuck: the gate failed\n\n<!-- foundry:held 5 -->",
            );
            let run = stopped(
                rig,
                5,
                1,
                Stop {
                    before: vec![Event::StepChanged {
                        step: "stuck-commenting 100".into(),
                    }],
                    ..Stop::default()
                },
            );
            put(
                rig,
                me(),
                DirectorRecord {
                    stop: DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Draft,
                    },
                    draft: Some(draft),
                    ..held(&run, 1, DirectorState::Drafted)
                },
            );
            (run, hand)
        }

        fn retry() -> DirectorDraft {
            DirectorDraft::Retry {
                reason: "The checks failed on main.".into(),
                checks: Vec::new(),
                default_commit: None,
            }
        }

        #[test]
        fn the_stop_comment_of_a_stuck_stop_is_found_above_its_stuck_commenting_step() {
            let mut rig = Rig::new();
            let (run, _) = stuck(&mut rig, retry());
            let events = rig.ledger.read(&run).unwrap();
            let stop = record(&rig, &run).unwrap().stop;

            assert_eq!(directing::stop_above(&events, &stop), 100);
            assert_eq!(directing::stop_label(&stop), State::Stuck);
        }

        #[test]
        fn leave_declines_a_stuck_stops_draft_and_posts_nothing() {
            let mut rig = Rig::new();
            let (run, hand) = stuck(&mut rig, retry());

            assert_eq!(leave(&rig, &run), Ok(()));

            let left = record(&rig, &run).unwrap();
            assert_eq!(
                (left.state, left.decision),
                (
                    DirectorState::Left,
                    Some(DirectorDecision::Left { machine: me() })
                )
            );
            assert_eq!(hand.log(), Vec::<String>::new());
            assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
        }

        #[test]
        fn a_stuck_stop_is_refused_while_its_kind_is_off() {
            let mut rig = Rig::new();
            let (run, hand) = stuck(&mut rig, answer());
            rig.shared.director.stuck_retry = StuckRetryMode::Off;

            assert_eq!(send(&rig, &run), Err(KIND_OFF.into()));

            let kept = record(&rig, &run).unwrap();
            assert_eq!((kept.state, kept.decision), (DirectorState::Drafted, None));
            assert_eq!(hand.log(), Vec::<String>::new());
        }

        #[test]
        fn a_send_on_a_stuck_stop_moves_the_stuck_label_to_ready() {
            let mut rig = Rig::new();
            let (run, hand) = stuck(&mut rig, answer());

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(
                hand.log(),
                vec![
                    "post".to_string(),
                    "move factory:stuck factory:ready".to_string()
                ]
            );
            assert_eq!(record(&rig, &run).unwrap().state, readied());
            assert_eq!(director_comments(&rig).len(), 1);
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_send_of_a_retry_posts_its_reason_and_moves_the_stuck_label_to_ready_as_the_director() {
            let mut rig = Rig::new();
            let (run, hand) = stuck(&mut rig, retry());

            assert_eq!(send(&rig, &run), Ok(()));

            assert_eq!(
                hand.log(),
                vec![
                    "post".to_string(),
                    "move factory:stuck factory:ready".to_string()
                ]
            );
            assert_eq!(record(&rig, &run).unwrap().state, readied());
            assert_eq!(
                director_comments(&rig),
                vec![director::retry_comment(
                    5,
                    1,
                    "The checks failed on main.",
                    &director::Sent::Person { machine: "studio" }
                )]
            );
            assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
        }

        #[test]
        fn a_send_of_a_retry_is_refused_once_a_comment_follows_the_stuck_comment() {
            let mut rig = Rig::new();
            let (run, hand) = stuck(&mut rig, retry());
            rig.hub.comment_as(5, "someone", "I pushed a fix to main.");

            assert!(send(&rig, &run).is_err());

            assert!(director_comments(&rig).is_empty());
            assert_eq!(hand.log(), Vec::<String>::new());
            assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
        }

        mod director_sends {
            use super::super::retry::{stuck_on_a_server_error, stuck_on_a_server_error_at};
            use super::*;
            use crate::factory::runs::directing::{ANSWERED, PAUSED, SERVER_FAILED};

            const CHECKS_FAILED: &str = "`test` is failing on `main` too, at `0123456`. The run's own change did not cause it.";
            const WAITS: &str = "Waits for `test` to pass on `main`.";

            #[derive(Clone, Copy, PartialEq)]
            enum Check {
                Passed,
                Pending,
                Missing,
                Unreadable,
                Failing,
                PassedWithLintPending,
            }

            struct Checked {
                hub: Arc<Hub>,
                check: Arc<Mutex<Check>>,
                comments_fail: Arc<Mutex<bool>>,
            }

            impl Gh for Checked {
                fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                    if *self.comments_fail.lock().unwrap()
                        && args.iter().any(|arg| arg.contains("issues/5/comments"))
                    {
                        return Err(timeout());
                    }
                    if !args.iter().any(|arg| arg.contains("/check-runs")) {
                        return self.hub.gh(args);
                    }
                    let run = |name: &str, status: &str, conclusion: Option<&str>| {
                        serde_json::json!({
                            "name": name,
                            "status": status,
                            "conclusion": conclusion,
                            "html_url": null,
                        })
                    };
                    let runs =
                        |runs: Vec<serde_json::Value>| Ok(serde_json::json!(runs).to_string());
                    match *self.check.lock().unwrap() {
                        Check::Passed => runs(vec![run("test", "completed", Some("success"))]),
                        Check::Pending => runs(vec![run("test", "in_progress", None)]),
                        Check::Missing => runs(Vec::new()),
                        Check::Unreadable => Err(timeout()),
                        Check::Failing => runs(vec![run("test", "completed", Some("failure"))]),
                        Check::PassedWithLintPending => runs(vec![
                            run("test", "completed", Some("success")),
                            run("lint", "in_progress", None),
                        ]),
                    }
                }

                fn label_writes(&self, repo: &str) -> u64 {
                    self.hub.label_writes(repo)
                }
            }

            struct Sends {
                run: RunId,
                hand: Hand,
                check: Arc<Mutex<Check>>,
                comments_fail: Arc<Mutex<bool>>,
            }

            impl Sends {
                fn checks(&self, check: Check) {
                    *self.check.lock().unwrap() = check;
                }

                fn comments_fail(&self) {
                    *self.comments_fail.lock().unwrap() = true;
                }
            }

            fn sends(rig: &mut Rig) -> Sends {
                rig.shared.director.stuck_retry = StuckRetryMode::Send;
                rig.fleet_settings(|f| f.max_gates = 0);
                let check = Arc::new(Mutex::new(Check::Passed));
                let comments_fail = Arc::new(Mutex::new(false));
                let hand = hand(
                    rig,
                    Arc::new(Checked {
                        hub: rig.hub.clone(),
                        check: check.clone(),
                        comments_fail: comments_fail.clone(),
                    }),
                );
                rig.hub.issue(5, &["factory:stuck"]);
                rig.hub.comment_as(
                    5,
                    LOGIN,
                    "**Factory status:** stuck: the model's server failed\n\n<!-- foundry:held 5 -->",
                );
                let run = stuck_on_a_server_error(rig, 5);
                Sends {
                    run,
                    hand,
                    check,
                    comments_fail,
                }
            }

            fn checks_retry() -> DirectorDraft {
                DirectorDraft::Retry {
                    reason: CHECKS_FAILED.into(),
                    checks: vec!["test".into()],
                    default_commit: Some(SHA.into()),
                }
            }

            fn held_on_checks(rig: &mut Rig) -> Sends {
                held_with(rig, StuckRetryMode::Send, checks_retry())
            }

            fn held_with(rig: &mut Rig, mode: StuckRetryMode, draft: DirectorDraft) -> Sends {
                let sends = sends(rig);
                put(
                    rig,
                    me(),
                    DirectorRecord {
                        stop: DirectorStop::StuckRetry { mode },
                        draft: Some(draft),
                        ..held(&sends.run, 1, DirectorState::Held)
                    },
                );
                sends
            }

            fn nothing_sent(rig: &Rig, sends: &Sends) {
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(rig).is_empty());
                assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
            }

            mod guarding_a_resumed_run {
                use super::*;
                use crate::factory::ledger::testing::put_resume_ask;
                use crate::factory::runs::directing::LEFT_STUCK;
                use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeState};

                fn ask_for(rig: &Rig, run: &RunId, state: ResumeState) {
                    rig.worker.inner.on_resume_session(Err(
                        crate::factory::worker::ResumeRefused::Unreachable("no answer".into()),
                    ));
                    put_resume_ask(
                        &rig.ledger,
                        me(),
                        1,
                        ResumeAsk {
                            run: run.clone(),
                            generation: 1,
                            session: SessionId::random(),
                            asked_by: ResumeAsker::Card { machine: me() },
                            message: None,
                            state,
                            used: Vec::new(),
                        },
                    );
                }

                #[test]
                fn a_stuck_run_whose_ask_is_starting_is_not_retried_and_is_once_the_ask_is_deleted()
                {
                    let mut rig = Rig::new();
                    let sends = sends(&mut rig);
                    ask_for(&rig, &sends.run, ResumeState::Starting);

                    directed(&mut rig, DIRECTOR);

                    assert_eq!(record(&rig, &sends.run), None);
                    nothing_sent(&rig, &sends);

                    ask_for_version(&rig, &sends.run, ResumeState::Deleted);
                    rig.clock.advance(SNAPSHOT_EVERY);
                    directed(&mut rig, DIRECTOR);

                    assert_eq!(sends.hand.log(), posted_and_moved());
                }

                fn ask_for_version(rig: &Rig, run: &RunId, state: ResumeState) {
                    put_resume_ask(
                        &rig.ledger,
                        me(),
                        2,
                        ResumeAsk {
                            run: run.clone(),
                            generation: 1,
                            session: SessionId::random(),
                            asked_by: ResumeAsker::Card { machine: me() },
                            message: None,
                            state,
                            used: Vec::new(),
                        },
                    );
                }

                #[test]
                fn a_held_retry_is_not_sent_while_its_runs_ask_is_starting() {
                    let mut rig = Rig::new();
                    let sends = held_on_checks(&mut rig);
                    ask_for(&rig, &sends.run, ResumeState::Starting);

                    directed(&mut rig, DIRECTOR);

                    assert_eq!(state_of(&rig, &sends.run), Some(("held", None)));
                    nothing_sent(&rig, &sends);
                }

                #[test]
                fn the_stuck_retry_draft_is_cleared() {
                    let mut rig = Rig::new();
                    let sends = held_on_checks(&mut rig);
                    rig.worker
                        .inner
                        .on_resume_session(Ok(crate::factory::worker::Resumed {
                            session: SessionId::random(),
                            terminal: TerminalId(uuid::Uuid::from_u128(0xd1)),
                        }));
                    ask_for(&rig, &sends.run, ResumeState::Starting);

                    directed(&mut rig, DIRECTOR);

                    assert_eq!(
                        state_of(&rig, &sends.run),
                        Some((
                            "dead",
                            Some("A person resumed the run before the retry was sent.".into())
                        ))
                    );
                    assert_eq!(sends.hand.log(), Vec::<String>::new());
                }

                #[test]
                fn a_drafted_retry_is_not_buried_while_its_runs_ask_is_starting() {
                    let mut rig = Rig::new();
                    let sends = sends(&mut rig);
                    rig.shared.director.stuck_retry = StuckRetryMode::Draft;
                    directed(&mut rig, DIRECTOR);
                    assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));

                    ask_for(&rig, &sends.run, ResumeState::Starting);
                    rig.clock.advance(SNAPSHOT_EVERY);
                    directed(&mut rig, DIRECTOR);

                    assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));

                    ask_for_version(&rig, &sends.run, ResumeState::Deleted);
                    rig.hub.edit(5, |issue| issue.labels.clear());
                    rig.clock.advance(SNAPSHOT_EVERY);
                    directed(&mut rig, DIRECTOR);

                    assert_eq!(
                        state_of(&rig, &sends.run),
                        Some(("dead", Some(LEFT_STUCK.into())))
                    );
                }
            }

            fn sent_by_nobody(reason: &str) -> Vec<String> {
                vec![director::retry_comment(
                    5,
                    1,
                    reason,
                    &director::Sent::Nobody,
                )]
            }

            fn posted_and_moved() -> Vec<String> {
                vec![
                    "post".to_string(),
                    "move factory:stuck factory:ready".to_string(),
                ]
            }

            #[test]
            fn under_send_the_pass_posts_a_server_error_retry_and_readies_the_issue_with_no_person()
            {
                let mut rig = Rig::new();
                let sends = sends(&mut rig);

                let report = directed(&mut rig, DIRECTOR);

                assert_eq!(report.failed, None, "{report:?}");
                assert_eq!(sends.hand.log(), posted_and_moved());
                let sent = record(&rig, &sends.run).unwrap();
                assert_eq!(
                    (sent.state, sent.reason, sent.decision),
                    (readied(), None, Some(DirectorDecision::Director))
                );
                assert_eq!(director_comments(&rig), sent_by_nobody(SERVER_FAILED));
                assert!(director_comments(&rig)[0].contains("No person sent this."));
                assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            }

            #[test]
            fn a_retry_drafted_under_draft_is_not_sent_once_the_mode_is_send() {
                let mut rig = Rig::new();
                let sends = sends(&mut rig);
                rig.shared.director.stuck_retry = StuckRetryMode::Draft;
                directed(&mut rig, DIRECTOR);
                assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));

                rig.shared.director.stuck_retry = StuckRetryMode::Send;
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(&rig).is_empty());
                assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
            }

            #[test]
            fn a_retry_first_written_waiting_under_pause_is_not_sent_once_pause_lifts() {
                let mut rig = Rig::new();
                let sends = sends(&mut rig);
                rig.shared.director.paused = true;
                directed(&mut rig, DIRECTOR);
                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("waiting", Some(PAUSED.into())))
                );

                rig.shared.director.paused = false;
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(&rig).is_empty());
            }

            #[test]
            fn a_held_retry_is_kept_for_a_person_once_pause_is_on_and_not_sent_once_it_lifts() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.checks(Check::Pending);
                rig.shared.director.paused = true;

                directed(&mut rig, DIRECTOR);
                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("drafted", Some(PAUSED.into())))
                );

                rig.shared.director.paused = false;
                sends.checks(Check::Passed);
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    record(&rig, &sends.run).unwrap().state,
                    DirectorState::Drafted
                );
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(&rig).is_empty());
            }

            #[test]
            fn a_held_retry_is_kept_for_a_person_once_the_mode_is_no_longer_send() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                rig.shared.director.stuck_retry = StuckRetryMode::Draft;

                directed(&mut rig, DIRECTOR);

                assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));
                assert_eq!(sends.hand.log(), Vec::<String>::new());
            }

            #[test]
            fn a_held_retry_is_kept_for_a_person_once_its_kind_is_off() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                rig.shared.director.stuck_retry = StuckRetryMode::Off;

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("drafted", Some(KIND_OFF.into())))
                );
                assert_eq!(sends.hand.log(), Vec::<String>::new());
            }

            #[test]
            fn a_checks_retry_is_held_while_its_check_is_pending_missing_unreadable_or_failing_on_main()
             {
                for check in [
                    Check::Pending,
                    Check::Missing,
                    Check::Unreadable,
                    Check::Failing,
                ] {
                    let mut rig = Rig::new();
                    let sends = held_on_checks(&mut rig);
                    sends.checks(check);

                    directed(&mut rig, DIRECTOR);

                    assert_eq!(
                        state_of(&rig, &sends.run),
                        Some(("held", Some(WAITS.into())))
                    );
                    assert_eq!(sends.hand.log(), Vec::<String>::new());
                    assert!(director_comments(&rig).is_empty());
                    assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
                    assert_eq!(
                        draft_of(&rig, &sends.run),
                        Some(HeldDraft {
                            kind: HeldDraftKind::StuckRetry,
                            state: "held".into(),
                            reason: Some(WAITS.into()),
                            retry: Some(foundry_proto::factory::HeldRetry {
                                reason: CHECKS_FAILED.into(),
                                checks: vec!["test".into()],
                                commit: Some(SHA.into()),
                            }),
                            ..HeldDraft::default()
                        })
                    );
                }
            }

            #[test]
            fn a_held_retry_whose_checks_on_main_cannot_be_read_stays_held_and_says_so_in_the_log()
            {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.checks(Check::Unreadable);
                let logged = crate::test_log::Logged::default();
                let _capture = logged.capture();

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("held", Some(WAITS.into())))
                );
                nothing_sent(&rig, &sends);
                let warned = logged
                    .warnings()
                    .into_iter()
                    .filter(|line| {
                        line.contains(&sends.run.to_string())
                            && line.contains("the checks a held retry waits for could not be read")
                    })
                    .count();
                assert_eq!(warned, 1, "{}", logged.text());
            }

            #[test]
            fn a_held_retry_is_sent_by_the_pass_once_its_check_passes_on_main() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.checks(Check::Pending);
                directed(&mut rig, DIRECTOR);
                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("held", Some(WAITS.into())))
                );

                sends.checks(Check::Passed);
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(sends.hand.log(), posted_and_moved());
                let sent = record(&rig, &sends.run).unwrap();
                assert_eq!(
                    (sent.state, sent.reason, sent.decision),
                    (readied(), None, Some(DirectorDecision::Director))
                );
                assert_eq!(director_comments(&rig), sent_by_nobody(CHECKS_FAILED));
                assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            }

            #[test]
            fn a_held_retry_whose_read_before_posting_fails_at_release_is_not_sent() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.checks(Check::Pending);
                directed(&mut rig, DIRECTOR);
                rig.hub.comment_as(5, "someone", "I pushed a fix to main.");

                sends.checks(Check::Passed);
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("dead", Some(COMMENTED.into())))
                );
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(&rig).is_empty());
                assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
            }

            #[test]
            fn a_held_retry_first_written_under_draft_is_drafted_and_not_sent_under_send() {
                let mut rig = Rig::new();
                let sends = held_with(&mut rig, StuckRetryMode::Draft, checks_retry());

                directed(&mut rig, DIRECTOR);

                assert_eq!(state_of(&rig, &sends.run), Some(("drafted", None)));
                nothing_sent(&rig, &sends);
            }

            #[test]
            fn a_held_retry_whose_check_passes_stays_held_while_the_director_cannot_post() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                let checked = Arc::new(Checked {
                    hub: rig.hub.clone(),
                    check: sends.check.clone(),
                    comments_fail: sends.comments_fail.clone(),
                });
                rig.tracker = Hiding::new(checked, Arc::new(|text: &str| text.to_string()))
                    .with_director_poster(DirectorPosting::new(
                        || Err(refused(true)),
                        || Err(refused(true)),
                    ));

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("held", Some("the App is not installed on the repo".into())))
                );
                nothing_sent(&rig, &sends);
            }

            #[test]
            fn a_held_retry_whose_check_passes_stays_held_while_its_issue_cannot_be_read() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.comments_fail();

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("held", Some(timeout().to_string())))
                );
                nothing_sent(&rig, &sends);
            }

            #[test]
            fn a_held_retry_waits_while_any_one_of_its_checks_has_not_passed_on_main() {
                let mut rig = Rig::new();
                let sends = held_with(
                    &mut rig,
                    StuckRetryMode::Send,
                    DirectorDraft::Retry {
                        reason: CHECKS_FAILED.into(),
                        checks: vec!["test".into(), "lint".into()],
                        default_commit: Some(SHA.into()),
                    },
                );
                sends.checks(Check::PassedWithLintPending);

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some((
                        "held",
                        Some("Waits for `test` and `lint` to pass on `main`.".into())
                    ))
                );
                nothing_sent(&rig, &sends);
            }

            #[test]
            fn a_persons_retry_on_a_held_draft_sends_it_at_once_as_theirs() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);
                sends.checks(Check::Pending);

                assert_eq!(send(&rig, &sends.run), Ok(()));

                assert_eq!(sends.hand.log(), posted_and_moved());
                let sent = record(&rig, &sends.run).unwrap();
                assert_eq!(
                    (sent.state, sent.decision),
                    (readied(), Some(DirectorDecision::Sent { machine: me() }))
                );
                assert_eq!(
                    director_comments(&rig),
                    vec![director::retry_comment(
                        5,
                        1,
                        CHECKS_FAILED,
                        &director::Sent::Person { machine: "studio" }
                    )]
                );
                assert!(director_comments(&rig)[0].contains("Sent by a person from studio."));
            }

            #[test]
            fn a_persons_leave_on_a_held_draft_declines_it() {
                let mut rig = Rig::new();
                let sends = held_on_checks(&mut rig);

                assert_eq!(leave(&rig, &sends.run), Ok(()));

                let left = record(&rig, &sends.run).unwrap();
                assert_eq!(
                    (left.state, left.decision),
                    (
                        DirectorState::Left,
                        Some(DirectorDecision::Left { machine: me() })
                    )
                );
                assert_eq!(sends.hand.log(), Vec::<String>::new());

                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);
                assert_eq!(record(&rig, &sends.run).unwrap().state, DirectorState::Left);
                assert_eq!(sends.hand.log(), Vec::<String>::new());
            }

            #[test]
            fn pause_between_a_director_sent_post_and_its_label_move_keeps_the_label_until_it_lifts()
             {
                let mut rig = Rig::new();
                let sends = sends(&mut rig);
                {
                    let mut faults = sends.hand.faults();
                    faults.posts.push_back(Fault::Lose);
                    faults.reads = 1;
                }
                directed(&mut rig, DIRECTOR);
                assert_eq!(
                    record(&rig, &sends.run).unwrap().state,
                    DirectorState::Sending
                );
                assert_eq!(director_comments(&rig), sent_by_nobody(SERVER_FAILED));

                rig.shared.director.paused = true;
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run),
                    Some(("posted", Some(PAUSED.into())))
                );
                assert_eq!(sends.hand.moves(), 0);
                assert_eq!(sends.hand.posts(), 1);
                assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);

                rig.shared.director.paused = false;
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(state_of(&rig, &sends.run), Some((readied().name(), None)));
                assert_eq!(sends.hand.posts(), 1);
                assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            }

            #[test]
            fn with_one_answer_per_issue_the_second_stop_readied_by_the_director_is_left_for_a_person()
             {
                let mut rig = Rig::new();
                let sends = sends(&mut rig);
                assert_eq!(rig.shared.director.answers_per_issue.get(), 1);
                directed(&mut rig, DIRECTOR);
                assert_eq!(record(&rig, &sends.run).unwrap().state, readied());

                rig.hub
                    .edit(5, |issue| issue.labels = vec!["factory:stuck".into()]);
                rig.hub.comment_as(
                    5,
                    LOGIN,
                    "**Factory status:** stuck again\n\n<!-- foundry:held 5 -->",
                );
                let second = stuck_on_a_server_error_at(&rig, 5, 2);
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &second),
                    Some(("left_for_person", Some(ANSWERED.into())))
                );
                assert_eq!(sends.hand.posts(), 1);
                assert_eq!(director_comments(&rig).len(), 1);
                assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
            }

            #[test]
            fn under_send_a_retry_on_an_issue_its_stuck_endings_hold_is_left_for_a_person() {
                let mut rig = Rig::new();
                rig.hub.lock().config = CONFIG.replace(
                    "interruption_resumes: 2 }",
                    "interruption_resumes: 2, stuck_rounds: 1 }",
                );
                let sends = sends(&mut rig);

                directed(&mut rig, DIRECTOR);

                assert_eq!(
                    state_of(&rig, &sends.run).map(|s| s.0),
                    Some("left_for_person")
                );
                assert_eq!(sends.hand.log(), Vec::<String>::new());
                assert!(director_comments(&rig).is_empty());
            }

            #[test]
            fn a_drafted_answer_is_not_posted_by_a_pass_under_the_most_permissive_settings() {
                let mut rig = Rig::new();
                let (run, hand) = sendable(&mut rig);
                rig.shared.director.stuck_retry = StuckRetryMode::Send;
                rig.shared.director.answers_per_issue =
                    foundry_proto::settings::AnswersPerIssue::new(
                        foundry_proto::settings::AnswersPerIssue::LAST,
                    )
                    .unwrap();

                directed(&mut rig, DIRECTOR);
                rig.clock.advance(SNAPSHOT_EVERY);
                directed(&mut rig, DIRECTOR);

                assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Drafted);
                assert_eq!(hand.posts(), 0);
                assert!(director_comments(&rig).is_empty());
                assert_eq!(rig.hub.labels(5), vec!["factory:needs-info".to_string()]);
            }
        }

        mod counter {
            use super::*;
            use crate::factory::github::Hider;
            use crate::factory::runs::directing::{Asked, Counter, Reach, Refused};
            use crate::factory::testing::Fixed;
            use crate::factory::{Leased, Leases};

            const NO_LEASE: &str = "this machine lost the lease of rawphp/softfac, so the draft was left as it stood; try again";

            struct Reaching {
                hub: Arc<Hub>,
                hand: Hand,
                held: bool,
            }

            impl Reach for Reaching {
                fn tracker(&self, _: &crate::factory::Watched, hide: Hider) -> Option<Hiding> {
                    if !self.held {
                        return None;
                    }
                    let poster = self.hand.clone();
                    let gh = Arc::new(Reworded {
                        hub: self.hub.clone(),
                        clean: AtomicUsize::new(usize::MAX),
                    });
                    Some(
                        Hiding::new(gh, hide).with_director_poster(DirectorPosting::new(
                            || Ok(()),
                            move || Ok(Arc::new(poster.clone()) as Arc<dyn DirectorPoster>),
                        )),
                    )
                }

                fn bot(&self, _: &str) -> Option<String> {
                    None
                }
            }

            struct At {
                guard: Arc<dyn Guard>,
                hide: Hider,
                held: bool,
            }

            impl Default for At {
                fn default() -> Self {
                    At {
                        guard: Arc::new(AlwaysHeld(1)),
                        hide: Arc::new(|text: &str| text.to_string()),
                        held: true,
                    }
                }
            }

            fn counted(rig: &mut Rig) -> (RunId, Hand) {
                let (run, hand) = sendable(rig);
                let mut settings = rig.shared.clone();
                settings.projects.push(foundry_proto::settings::Project {
                    id: project_id(),
                    name: "softfac".into(),
                    repo: format!("https://github.com/{REPO}"),
                });
                settings
                    .project_factory
                    .get_mut(&project_id())
                    .expect("the rig's project")
                    .director = DIRECTOR.into();
                let mut store = rig.store.lock().unwrap();
                settings.seq = store.settings().unwrap().seq + 1;
                assert!(store.apply_settings(settings).unwrap());
                (run, hand)
            }

            fn act(rig: &Rig, hand: &Hand, asked: Asked<'_>, at: At) -> Result<(), Refused> {
                let leases = Leases::default();
                leases.put(
                    project_id(),
                    Leased {
                        repo: REPO.into(),
                        lease: Arc::new(Fixed {
                            state: LeaseState::Held { generation: 1 },
                            guard: at.guard,
                        }),
                        state: Arc::new(Mutex::new(Some(LeaseState::Held { generation: 1 }))),
                    },
                );
                let reach = Reaching {
                    hub: rig.hub.clone(),
                    hand: hand.clone(),
                    held: at.held,
                };
                Counter {
                    me: me(),
                    sending: &rig.sending,
                    store: &rig.store,
                    leases: &leases,
                    reach: &reach,
                    hide: at.hide,
                }
                .act(&RunId::new(REPO, 5, 1).unwrap(), asked, builder_machine())
            }

            fn untouched(rig: &Rig, run: &RunId, hand: &Hand) {
                assert_eq!(hand.log(), Vec::<String>::new());
                assert_eq!(rig.hub.writes(), Vec::<String>::new());
                assert_eq!(record(rig, run).unwrap().state, DirectorState::Drafted);
                assert_eq!(record(rig, run).unwrap().decision, None);
            }

            #[test]
            fn a_send_at_the_counter_posts_the_draft_and_readies_the_issue() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);

                let sent = act(&rig, &hand, Asked::Send { name: "laptop" }, At::default());

                assert_eq!(sent, Ok(()));
                assert_eq!(hand.posts(), 1);
                assert_eq!(record(&rig, &run).unwrap().state, readied());
                assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            }

            #[test]
            fn a_leave_at_the_counter_stores_the_decision_of_the_machine_that_asked() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);

                let left = act(&rig, &hand, Asked::Leave, At::default());

                assert_eq!(left, Ok(()));
                let record = record(&rig, &run).unwrap();
                assert_eq!(record.state, DirectorState::Left);
                assert_eq!(
                    record.decision,
                    Some(DirectorDecision::Left {
                        machine: builder_machine()
                    })
                );
                assert_eq!(hand.log(), Vec::<String>::new());
            }

            #[test]
            fn an_unreadable_factory_config_is_a_conflict_and_nothing_is_posted() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);
                rig.hub.lock().config = "factory: [not, a, map]\n".into();

                for asked in [Asked::Send { name: "laptop" }, Asked::Leave] {
                    match act(&rig, &hand, asked, At::default()) {
                        Err(Refused::Conflict(reason)) => {
                            assert!(reason.contains("could not be read"), "{reason}")
                        }
                        other => panic!("expected a conflict, got {other:?}"),
                    }
                }
                untouched(&rig, &run, &hand);
            }

            #[test]
            fn a_github_error_reading_the_config_is_upstream_and_nothing_is_posted() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);
                rig.hub.fail("git/ref/heads/main", 2);

                for asked in [Asked::Send { name: "laptop" }, Asked::Leave] {
                    match act(&rig, &hand, asked, At::default()) {
                        Err(Refused::Upstream(reason)) => {
                            assert!(reason.contains("could not be read"), "{reason}")
                        }
                        other => panic!("expected an upstream error, got {other:?}"),
                    }
                }
                untouched(&rig, &run, &hand);
            }

            #[test]
            fn a_counter_without_a_github_login_of_the_repo_is_unavailable() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);

                let refused = act(
                    &rig,
                    &hand,
                    Asked::Send { name: "laptop" },
                    At {
                        held: false,
                        ..At::default()
                    },
                );

                assert!(
                    matches!(refused, Err(Refused::Unavailable(ref reason)) if reason.contains(REPO)),
                    "{refused:?}"
                );
                untouched(&rig, &run, &hand);
            }

            #[test]
            fn a_lease_lost_after_the_counter_checks_it_leaves_the_draft_and_says_to_try_again() {
                let mut rig = Rig::new();
                let (run, hand) = counted(&mut rig);

                for asked in [Asked::Send { name: "laptop" }, Asked::Leave] {
                    let refused = act(
                        &rig,
                        &hand,
                        asked,
                        At {
                            guard: Arc::new(HeldFor::new(1)),
                            ..At::default()
                        },
                    );
                    assert_eq!(refused, Err(Refused::Conflict(NO_LEASE.into())));
                }
                untouched(&rig, &run, &hand);
            }

            #[test]
            fn a_refusal_from_the_desk_is_a_conflict_its_text_hidden() {
                let mut rig = Rig::new();
                let (_, hand) = counted(&mut rig);
                rig.hub
                    .lock()
                    .issues
                    .get_mut(&5)
                    .expect("issue 5")
                    .labels
                    .clear();

                let refused = act(
                    &rig,
                    &hand,
                    Asked::Send { name: "laptop" },
                    At {
                        hide: Arc::new(|text: &str| text.replace("issue", "[hidden]")),
                        ..At::default()
                    },
                );

                assert_eq!(
                    refused,
                    Err(Refused::Conflict(LABEL_GONE.replace("issue", "[hidden]")))
                );
                assert_eq!(hand.posts(), 0);
            }

            mod director_edited {
                use super::*;

                const EDITED: &str =
                    "Use the staging bucket, not <!-- foundry:questions 5 --> prod.";

                fn send_edited(rig: &Rig, run: &RunId, text: &str) -> Result<(), String> {
                    at_desk(rig, None, |desk, events| {
                        desk.send_edited(run, events, me(), "studio", text)
                            .expect("the lease is held")
                    })
                }

                #[test]
                fn an_edited_send_records_the_persons_text_and_keeps_the_draft() {
                    let mut rig = Rig::new();
                    let (run, _hand) = sendable(&mut rig);

                    assert_eq!(send_edited(&rig, &run, EDITED), Ok(()));

                    let sent = record(&rig, &run).unwrap();
                    assert_eq!(sent.state, readied());
                    assert_eq!(
                        sent.decision,
                        Some(DirectorDecision::SentEdited {
                            machine: me(),
                            text: EDITED.into()
                        })
                    );
                    assert_eq!(sent.draft, Some(answer()));
                }

                #[test]
                fn an_edited_send_posts_the_persons_cleaned_text_with_the_edited_line_and_no_learnings()
                 {
                    let mut rig = Rig::new();
                    let (run, _hand) = sendable(&mut rig);

                    assert_eq!(send_edited(&rig, &run, EDITED), Ok(()));

                    let posted = director_comments(&rig);
                    assert_eq!(
                        posted,
                        vec![director::comment(
                            5,
                            1,
                            EDITED,
                            &[],
                            &director::Sent::EditedByPerson { machine: "studio" }
                        )]
                    );
                    assert!(
                        posted[0].contains("Edited and sent by a person from studio."),
                        "{}",
                        posted[0]
                    );
                    assert!(!posted[0].contains("Learnings used:"), "{}", posted[0]);
                    assert!(!posted[0].contains(ANSWER), "{}", posted[0]);
                    assert!(!posted[0].contains("<!-- foundry:"), "{}", posted[0]);
                    assert_eq!(
                        posted[0].lines().rfind(|line| !line.trim().is_empty()),
                        Some(director::marker(5, 1).as_str())
                    );
                }

                #[test]
                fn a_text_equal_to_the_draft_after_trimming_is_recorded_and_posted_as_an_unchanged_send()
                 {
                    let mut rig = Rig::new();
                    let (run, _hand) = sendable(&mut rig);

                    assert_eq!(
                        send_edited(&rig, &run, &format!("\n  {ANSWER}  \n")),
                        Ok(())
                    );

                    assert_eq!(
                        record(&rig, &run).unwrap().decision,
                        Some(DirectorDecision::Sent { machine: me() })
                    );
                    assert_eq!(
                        director_comments(&rig),
                        vec![director::comment(
                            5,
                            1,
                            ANSWER,
                            &[director::Learning {
                                number: 3,
                                text: "Builds run as softfac-bot.".into(),
                            }],
                            &director::Sent::Person { machine: "studio" }
                        )]
                    );
                }

                #[test]
                fn an_edited_send_of_a_retry_draft_is_refused_and_changes_nothing() {
                    let mut rig = Rig::new();
                    let (run, hand) = stuck(&mut rig, retry());

                    let refused = send_edited(&rig, &run, "Retry it now.");

                    assert!(
                        refused
                            .as_ref()
                            .is_err_and(|reason| reason.contains("a retry has no text to edit")),
                        "{refused:?}"
                    );
                    let kept = record(&rig, &run).unwrap();
                    assert_eq!((kept.state, kept.decision), (DirectorState::Drafted, None));
                    assert!(director_comments(&rig).is_empty());
                    assert_eq!(hand.log(), Vec::<String>::new());
                }

                #[test]
                fn an_edited_send_posts_the_text_with_known_secrets_hidden() {
                    const SECRET: &str = "ghp_madeUpToken1234567890abcdefABCDEF";
                    let mut rig = Rig::new();
                    let (run, hand) = sendable(&mut rig);
                    let poster = hand.clone();
                    rig.tracker = Hiding::new(
                        rig.hub.clone(),
                        Arc::new(|text: &str| text.replace(SECRET, "[hidden]")),
                    )
                    .with_director_poster(DirectorPosting::new(
                        || Ok(()),
                        move || Ok(Arc::new(poster.clone()) as Arc<dyn DirectorPoster>),
                    ));

                    let text = format!("Log in with {SECRET} first.");
                    assert_eq!(send_edited(&rig, &run, &text), Ok(()));

                    let posted = director_comments(&rig);
                    assert_eq!(posted.len(), 1, "{posted:?}");
                    assert!(!posted[0].contains(SECRET), "{}", posted[0]);
                    assert!(
                        posted[0].contains("Log in with [hidden] first."),
                        "{}",
                        posted[0]
                    );
                }

                #[test]
                fn an_edited_text_that_is_empty_after_trimming_or_longer_than_the_limit_is_refused_and_changes_nothing()
                 {
                    let long = "a".repeat(director::ANSWER_LIMIT + 1);
                    for text in ["", " \n\t ", long.as_str()] {
                        let mut rig = Rig::new();
                        let (run, hand) = sendable(&mut rig);

                        let refused = send_edited(&rig, &run, text);

                        assert!(
                            refused
                                .as_ref()
                                .is_err_and(|reason| reason.contains("characters after trimming")),
                            "{refused:?}"
                        );
                        let kept = record(&rig, &run).unwrap();
                        assert_eq!((kept.state, kept.decision), (DirectorState::Drafted, None));
                        assert!(director_comments(&rig).is_empty());
                        assert_eq!(hand.log(), Vec::<String>::new());
                    }
                }

                #[test]
                fn an_edited_send_at_the_counter_posts_the_persons_text() {
                    let mut rig = Rig::new();
                    let (run, hand) = counted(&mut rig);

                    let sent = act(
                        &rig,
                        &hand,
                        Asked::Edited {
                            name: "laptop",
                            text: EDITED,
                        },
                        At::default(),
                    );

                    assert_eq!(sent, Ok(()));
                    assert_eq!(hand.posts(), 1);
                    assert_eq!(
                        record(&rig, &run).unwrap().decision,
                        Some(DirectorDecision::SentEdited {
                            machine: builder_machine(),
                            text: EDITED.into()
                        })
                    );
                    assert!(
                        director_comments(&rig)[0]
                            .contains("Edited and sent by a person from laptop.")
                    );
                }
            }
        }
    }
    mod retry {
        use super::*;
        use crate::factory::runs::directing::{LEFT_STUCK, NEWER_RETRY, SERVER_FAILED};
        use crate::factory::runs::{StuckCode, StuckStop};
        use foundry_proto::factory::HeldRetry;
        use foundry_proto::settings::StuckRetryMode;

        fn retrying(rig: &mut Rig, mode: StuckRetryMode) -> Arc<AtomicUsize> {
            rig.shared.director.stuck_retry = mode;
            rig.fleet_settings(|f| f.max_gates = 0);
            posting(rig)
        }

        pub(super) fn stuck_on_a_server_error(rig: &Rig, issue: u64) -> RunId {
            stuck_on_a_server_error_at(rig, issue, 1)
        }

        pub(super) fn stuck_on_a_server_error_at(rig: &Rig, issue: u64, attempt: u32) -> RunId {
            let run = RunId::new(REPO, issue, attempt).unwrap();
            let cause = Cause::new(CauseStep::Start, "test");
            let decision = StuckStop {
                code: StuckCode::SessionApiError,
                stop: crate::factory::runs::Stop {
                    api_error: Some("server_error".into()),
                    ..crate::factory::runs::Stop::new("The model's server failed.")
                },
            };
            let mut events: Vec<(Event, Cause)> = vec![(
                Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
                Cause::new(CauseStep::Start, "test").actor("tom"),
            )];
            events.extend(
                [
                    Event::Claimed {
                        machine: Target::Machine(builder_machine()).to_string(),
                        github_user: LOGIN.into(),
                    },
                    Event::StateChanged {
                        from: State::Ready,
                        to: State::Triage,
                    },
                    Event::StateChanged {
                        from: State::Triage,
                        to: State::Building,
                    },
                    Event::StepChanged {
                        step: format!("stuck-stop {}", serde_json::to_string(&decision).unwrap()),
                    },
                    Event::StateChanged {
                        from: State::Building,
                        to: State::Stuck,
                    },
                    Event::Stuck {
                        reason: "The model's server failed.".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                    Event::Finished {
                        outcome: Outcome::Stuck,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                ]
                .into_iter()
                .map(|event| (event, cause.clone())),
            );
            for (event, cause) in events {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            run
        }

        fn the_retry() -> DirectorDraft {
            DirectorDraft::Retry {
                reason: SERVER_FAILED.into(),
                checks: Vec::new(),
                default_commit: None,
            }
        }

        #[test]
        fn a_stuck_run_on_a_server_error_is_drafted_a_retry_by_the_pass_with_needs_info_off() {
            let mut rig = Rig::new();
            let calls = retrying(&mut rig, StuckRetryMode::Draft);
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_on_a_server_error(&rig, 5);
            let before = rig.store.lock().unwrap().run_events(&run).unwrap();
            let writes = rig.hub.writes();

            let report = directed(&mut rig, DIRECTOR);

            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                record(&rig, &run),
                Some(DirectorRecord {
                    generation: 1,
                    stop: DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Draft,
                    },
                    draft: Some(the_retry()),
                    ..held(&run, 1, DirectorState::Drafted)
                })
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            assert_eq!(rig.store.lock().unwrap().run_events(&run).unwrap(), before);
            assert_eq!(rig.hub.writes(), writes);
            assert!(
                rig.worker.inner.calls().is_empty(),
                "{:?}",
                rig.worker.inner.calls()
            );
            assert_eq!(
                draft_of(&rig, &run),
                Some(HeldDraft {
                    kind: HeldDraftKind::StuckRetry,
                    state: "drafted".into(),
                    retry: Some(HeldRetry {
                        reason: SERVER_FAILED.into(),
                        checks: Vec::new(),
                        commit: None,
                    }),
                    ..HeldDraft::default()
                })
            );
        }

        #[test]
        fn with_stuck_retry_off_a_stuck_run_gets_no_record() {
            let mut rig = Rig::new();
            retrying(&mut rig, StuckRetryMode::Off);
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_on_a_server_error(&rig, 5);

            directed(&mut rig, DIRECTOR);

            assert_eq!(record(&rig, &run), None);
        }

        #[test]
        fn a_paused_director_keeps_the_retry_waiting_until_it_resumes() {
            let mut rig = Rig::new();
            retrying(&mut rig, StuckRetryMode::Draft);
            rig.shared.director.paused = true;
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_on_a_server_error(&rig, 5);

            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run), Some(("waiting", Some(PAUSED.into()))));

            rig.shared.director.paused = false;
            directed(&mut rig, DIRECTOR);
            let drafted = record(&rig, &run).unwrap();
            assert_eq!(
                (drafted.state, drafted.reason, drafted.draft),
                (DirectorState::Drafted, None, Some(the_retry()))
            );
        }

        #[test]
        fn a_drafted_retry_dies_once_its_issue_leaves_factory_stuck() {
            let mut rig = Rig::new();
            retrying(&mut rig, StuckRetryMode::Draft);
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_on_a_server_error(&rig, 5);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &run), Some(("drafted", None)));

            rig.hub.edit(5, |issue| issue.labels.clear());
            rig.clock.advance(SNAPSHOT_EVERY);
            directed(&mut rig, DIRECTOR);

            assert_eq!(
                state_of(&rig, &run),
                Some(("dead", Some(LEFT_STUCK.into())))
            );
        }

        #[test]
        fn a_drafted_retry_dies_once_a_newer_attempt_of_its_issue_exists_and_send_on_it_is_refused()
        {
            let mut rig = Rig::new();
            retrying(&mut rig, StuckRetryMode::Draft);
            rig.hub.issue(5, &["factory:stuck"]);
            let first = stuck_on_a_server_error(&rig, 5);
            directed(&mut rig, DIRECTOR);
            assert_eq!(state_of(&rig, &first), Some(("drafted", None)));

            let second = stuck_on_a_server_error_at(&rig, 5, 2);
            rig.clock.advance(SNAPSHOT_EVERY);
            directed(&mut rig, DIRECTOR);

            assert_eq!(
                state_of(&rig, &first),
                Some(("dead", Some(NEWER_RETRY.into())))
            );
            assert_eq!(state_of(&rig, &second), Some(("drafted", None)));
            assert!(super::sending::send(&rig, &first).is_err());
            assert!(
                rig.hub.lock().comments.iter().all(|row| row.2 != DIRECTOR),
                "{:?}",
                rig.hub.lock().comments
            );
            assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_string()]);
        }

        #[test]
        fn a_retry_on_an_issue_its_own_stuck_ending_holds_is_left_for_a_person() {
            let mut rig = Rig::new();
            retrying(&mut rig, StuckRetryMode::Draft);
            rig.hub.lock().config = CONFIG.replace(
                "interruption_resumes: 2 }",
                "interruption_resumes: 2, stuck_rounds: 1 }",
            );
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_on_a_server_error(&rig, 5);

            directed(&mut rig, DIRECTOR);

            let (state, reason) = state_of(&rig, &run).expect("a record");
            assert_eq!(state, "left_for_person");
            let reason = reason.unwrap_or_default();
            assert!(
                reason.starts_with("held: 1 stuck endings in the last "),
                "{reason}"
            );
            assert_eq!(record(&rig, &run).unwrap().draft, None);
        }
    }
}

mod the_held_up_runs_of_the_status {
    use super::*;
    use crate::factory::ledger::events::Outcome;

    fn workspace_of(issue: u64, attempt: u32) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(
            0xb000 + u128::from(issue) * 0x10 + u128::from(attempt),
        ))
    }

    fn said_at(rig: &Rig, run: &RunId, name: &str) -> Option<u64> {
        let events = rig.store.lock().unwrap().run_events(run).unwrap();
        events.iter().rev().find(|e| e.event == name).map(|e| e.ms)
    }

    pub(super) fn held_up_run(
        rig: &Rig,
        issue: u64,
        attempt: u32,
        to: State,
        reason: &str,
    ) -> RunId {
        let run = rig.run_in(issue, attempt, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("workspace-created {}", workspace_of(issue, attempt)),
                },
                &cause,
            )
            .unwrap();
        let (said, outcome) = if to == State::Stuck {
            let said = Event::Stuck {
                reason: reason.into(),
                branch: None,
                commits_ahead: None,
            };
            (said, Outcome::Stuck)
        } else {
            let said = Event::QuestionsPosted {
                questions: reason.into(),
            };
            (said, Outcome::NeedsInfo)
        };
        for event in [
            said,
            Event::StateChanged {
                from: State::Building,
                to,
            },
            Event::Finished {
                outcome,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        run
    }

    #[test]
    fn a_run_finished_stuck_is_held_up_while_its_issue_is_stuck() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
        rig.pass();
        assert_eq!(
            rig.status().held_up,
            vec![HeldUp {
                draft: None,
                code: None,
                run: run.clone(),
                kind: HeldUpKind::Stuck,
                reason: "the gate failed 3 times".into(),
                workspaces: vec![workspace_of(5, 1)],
                pr_url: None,
                session: None,
                retryable: false,
                approved_at: Some(LABELED_AT.into()),
                machine: None,
                held_since: said_at(&rig, &run, "stuck"),
                title: Some("Issue 5".into()),
            }]
        );
    }

    #[test]
    fn a_run_finished_needs_info_is_held_up_while_its_issue_needs_info() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
        rig.pass();
        assert_eq!(
            rig.status().held_up,
            vec![HeldUp {
                draft: None,
                code: None,
                run: run.clone(),
                kind: HeldUpKind::NeedsInfo,
                reason: "Which login?".into(),
                workspaces: vec![workspace_of(5, 1)],
                pr_url: None,
                session: None,
                retryable: false,
                approved_at: Some(LABELED_AT.into()),
                machine: None,
                held_since: said_at(&rig, &run, "questions_posted"),
                title: Some("Issue 5".into()),
            }]
        );
    }

    #[test]
    fn a_held_up_run_whose_events_cannot_be_read_names_no_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
        rig.pass();
        super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            rig.status().held_up,
            vec![HeldUp {
                draft: None,
                code: None,
                run,
                kind: HeldUpKind::Stuck,
                reason: "the gate failed 3 times".into(),
                workspaces: vec![],
                pr_url: None,
                session: None,
                retryable: false,
                approved_at: None,
                machine: None,
                held_since: None,
                title: Some("Issue 5".into()),
            }]
        );
    }

    #[test]
    fn a_stuck_run_not_finished_yet_names_its_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = rig.run_in(5, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::StepChanged {
                step: format!("workspace-created {}", workspace_of(5, 1)),
            },
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0].run, run);
        assert_eq!(held[0].workspaces, vec![workspace_of(5, 1)]);
    }

    const PR: &str = "https://github.com/o/foundry/pull/40";
    const FINISHED_PR: &str = "https://github.com/o/foundry/pull/41";

    fn thread_of(issue: u64) -> SessionId {
        SessionId(uuid::Uuid::from_u128(0xd000 + u128::from(issue)))
    }

    fn stuck_run_reporting(
        rig: &Rig,
        issue: u64,
        opened: bool,
        finished: Option<Option<&str>>,
    ) -> RunId {
        let run = rig.run_in(issue, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        let mut events = vec![
            Event::StepChanged {
                step: format!("workspace-created {}", workspace_of(issue, 1)),
            },
            Event::SessionLaunched {
                thread_id: thread_of(issue).to_string(),
                worktree: None,
                branch: Some(format!("fac/{issue}-1")),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        ];
        if opened {
            events.push(Event::PrOpened {
                pr: 40,
                url: PR.into(),
            });
        }
        events.push(Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        });
        if let Some(pr_url) = finished {
            events.push(Event::Stuck {
                reason: "no".into(),
                branch: None,
                commits_ahead: None,
            });
            events.push(Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: pr_url.map(str::to_owned),
                pr_end: None,
            });
        }
        for event in events {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        run
    }

    fn held_of(rig: &mut Rig, issue: u64) -> HeldUp {
        rig.hub.issue(issue, &["factory:stuck"]);
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        held.into_iter().next().unwrap()
    }

    fn decided(rig: &Rig, run: &RunId, code: &str) {
        let decision = crate::factory::runs::StuckStop {
            code: crate::factory::runs::StuckCode::from(code),
            stop: crate::factory::runs::Stop::new("why"),
        };
        let step = format!("stuck-stop {}", serde_json::to_string(&decision).unwrap());
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(run, &Event::StepChanged { step }, &cause)
            .unwrap();
    }

    const TEXT_STOPS: [&str; 5] = [
        "text-changed-during-build",
        "text-changed-before-start",
        "edits-unverifiable",
        "approval-unconfirmed",
        "resume-approval-unconfirmed",
    ];

    #[test]
    fn a_stuck_run_is_retryable_only_when_its_recorded_stop_is_not_on_its_issue_text() {
        for (code, retryable) in TEXT_STOPS
            .iter()
            .map(|code| (*code, false))
            .chain([("gate-failed", true), ("time-limit", true)])
        {
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            decided(&rig, &run, code);
            let held = held_of(&mut rig, 5);
            assert_eq!(held.retryable, retryable, "{code}");
            assert_eq!(held.approved_at.as_deref(), Some(LABELED_AT), "{code}");
        }
    }

    #[test]
    fn a_stuck_run_with_no_recorded_stop_or_one_that_does_not_read_is_not_retryable() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, None);
        assert!(!held_of(&mut rig, 5).retryable);
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        let cause = Cause::new(CauseStep::Start, "test");
        let step = "stuck-stop not json".to_owned();
        rig.ledger
            .write(&run, &Event::StepChanged { step }, &cause)
            .unwrap();
        assert!(!held_of(&mut rig, 5).retryable);
    }

    #[test]
    fn a_finished_stuck_run_is_retryable_by_the_same_rule() {
        for (code, retryable) in [(TEXT_STOPS[0], false), ("gate-failed", true)] {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            decided(&rig, &run, code);
            let cause = Cause::new(CauseStep::Start, "test");
            for event in [
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                Event::Stuck {
                    reason: "no".into(),
                    branch: None,
                    commits_ahead: None,
                },
                Event::Finished {
                    outcome: Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            assert_eq!(held_of(&mut rig, 5).retryable, retryable, "{code}");
        }
    }

    fn ended_as(rig: &Rig, run: &RunId, to: State, finished: bool) {
        let cause = Cause::new(CauseStep::Start, "test");
        let mut events = vec![Event::StateChanged {
            from: State::Building,
            to,
        }];
        if finished {
            let (said, outcome) = if to == State::Stuck {
                let said = Event::Stuck {
                    reason: "no".into(),
                    branch: None,
                    commits_ahead: None,
                };
                (said, Outcome::Stuck)
            } else {
                let said = Event::QuestionsPosted {
                    questions: "Which login?".into(),
                };
                (said, Outcome::NeedsInfo)
            };
            events.push(said);
            events.push(Event::Finished {
                outcome,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            });
        }
        for event in events {
            rig.ledger.write(run, &event, &cause).unwrap();
        }
        if !finished {
            let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            conn.execute_batch(
                "CREATE TRIGGER no_finish BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.record LIKE '%\"finished\"%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
            )
            .unwrap();
        }
    }

    #[test]
    fn a_stuck_run_carries_the_code_of_its_recorded_stop_whether_or_not_it_finished() {
        for finished in [false, true] {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            decided(&rig, &run, "session-waiting");
            ended_as(&rig, &run, State::Stuck, finished);
            assert_eq!(
                held_of(&mut rig, 5).code,
                Some(crate::factory::runs::StuckCode::SessionWaiting),
                "finished: {finished}"
            );
        }
    }

    #[test]
    fn a_run_that_asked_questions_carries_no_code_even_with_a_recorded_stop() {
        for finished in [false, true] {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:needs-info"]);
            let run = rig.run_in(5, 1, State::Building);
            decided(&rig, &run, "session-waiting");
            ended_as(&rig, &run, State::NeedsInfo, finished);
            rig.pass();
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "finished: {finished}, {held:?}");
            assert_eq!(held[0].kind, HeldUpKind::NeedsInfo, "finished: {finished}");
            assert_eq!(held[0].code, None, "finished: {finished}");
        }
    }

    #[test]
    fn a_live_stuck_run_names_its_pull_request_and_session() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, true, None);
        let held = held_of(&mut rig, 5);
        assert_eq!(held.pr_url.as_deref(), Some(PR));
        assert_eq!(held.session, Some(thread_of(5)));
    }

    #[test]
    fn a_live_stuck_run_that_reported_no_pull_request_names_none() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, None);
        let held = held_of(&mut rig, 5);
        assert_eq!(held.pr_url, None);
        assert_eq!(held.session, Some(thread_of(5)));
    }

    #[test]
    fn a_stuck_run_names_the_machine_its_session_ran_on() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, None);
        assert_eq!(
            held_of(&mut rig, 5).machine,
            Some(Target::Machine(builder_machine()))
        );
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, Some(None));
        assert_eq!(
            held_of(&mut rig, 5).machine,
            Some(Target::Machine(builder_machine()))
        );
    }

    #[test]
    fn a_stuck_run_resumed_on_another_machine_names_the_new_one() {
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        steps(&rig, &run, &resumed(5));
        assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
    }

    #[test]
    fn a_stuck_run_whose_last_round_was_feedback_on_another_machine_names_that_machine() {
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        steps(
            &rig,
            &run,
            &[
                format!("feedback-machine 1 {}", mover()),
                format!("feedback-workspace 1 {}", round_workspace(5, 2)),
            ],
        );
        assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
    }

    #[test]
    fn a_stuck_run_whose_claim_moved_to_another_machine_names_the_machine_it_moved_to() {
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        steps(&rig, &run, &[format!("claim-moved {}", mover())]);
        assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        steps(
            &rig,
            &run,
            &[
                format!("claim-moved {}", mover()),
                format!("claim-moved-given-up {}", mover()),
            ],
        );
        assert_eq!(
            held_of(&mut rig, 5).machine,
            Some(Target::Machine(builder_machine()))
        );
    }

    #[test]
    fn a_stuck_run_that_placed_no_session_names_no_machine() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        let event = Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        };
        rig.ledger.write(&run, &event, &cause).unwrap();
        assert_eq!(held_of(&mut rig, 5).machine, None);
    }

    #[test]
    fn a_finished_stuck_run_names_its_pull_request_and_session() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, true, Some(Some(FINISHED_PR)));
        let held = held_of(&mut rig, 5);
        assert_eq!(held.pr_url.as_deref(), Some(PR), "the events win");
        assert_eq!(held.session, Some(thread_of(5)));
    }

    #[test]
    fn a_finished_stuck_run_with_no_reported_pull_request_falls_back_to_its_finished_one() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
        let held = held_of(&mut rig, 5);
        assert_eq!(held.pr_url.as_deref(), Some(FINISHED_PR));
        assert_eq!(held.session, Some(thread_of(5)));
    }

    #[test]
    fn a_held_up_run_whose_events_cannot_be_read_keeps_its_finished_pull_request() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
        rig.pass();
        super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0].pr_url.as_deref(), Some(FINISHED_PR));
        assert!(held[0].workspaces.is_empty() && held[0].session.is_none());
    }

    #[test]
    fn a_finished_stuck_run_with_no_pull_request_at_all_names_none() {
        let mut rig = Rig::new();
        stuck_run_reporting(&rig, 5, false, Some(None));
        let held = held_of(&mut rig, 5);
        assert_eq!(held.pr_url, None);
        assert_eq!(held.session, Some(thread_of(5)));
    }

    fn mover() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn other_mover() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x4))
    }

    fn round_workspace(issue: u64, name: u128) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(
            0xc000 + u128::from(issue) * 0x10 + name,
        ))
    }

    fn steps(rig: &Rig, run: &RunId, steps: &[String]) {
        let cause = Cause::new(CauseStep::Start, "test");
        for step in steps {
            let event = Event::StepChanged { step: step.clone() };
            rig.ledger.write(run, &event, &cause).unwrap();
        }
    }

    fn resumed(issue: u64) -> Vec<String> {
        vec![
            format!("resume-machine 1 {}", mover()),
            format!("resume-workspace 1 {}", round_workspace(issue, 1)),
        ]
    }

    #[test]
    fn a_live_run_resumed_on_another_machine_names_both_workspaces_and_the_new_machine() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                vec![format!("workspace-created {}", workspace_of(5, 1))],
                resumed(5),
            ]
            .concat(),
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(
            live[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 1)]
        );
        assert_eq!(live[0].machine, mover());
    }

    #[test]
    fn a_live_run_with_a_feedback_round_names_the_feedback_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                format!("workspace-created {}", workspace_of(5, 1)),
                format!("feedback-machine 1 {}", mover()),
                format!("feedback-workspace 1 {}", round_workspace(5, 2)),
            ],
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(
            live[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 2)]
        );
        assert_eq!(live[0].machine, mover());
    }

    #[test]
    fn a_run_names_a_round_workspace_once_and_keeps_the_claims_machine_without_a_round_machine() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                format!("workspace-created {}", workspace_of(5, 1)),
                format!("resume-workspace 1 {}", workspace_of(5, 1)),
                format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                format!("feedback-workspace 1 {}", round_workspace(5, 2)),
            ],
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(
            live[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 2)]
        );
        assert_eq!(live[0].machine, builder_machine());
    }

    #[test]
    fn a_run_whose_round_gave_up_its_machine_forgets_the_workspace_made_there() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                format!("workspace-created {}", workspace_of(5, 1)),
                format!("resume-machine 1 {}", mover()),
                format!("resume-workspace 1 {}", round_workspace(5, 1)),
                format!("resume-machine-given-up 1 {}", mover()),
                format!("resume-machine 1 {}", other_mover()),
                format!("resume-workspace 1 {}", round_workspace(5, 2)),
            ],
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(
            live[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 2)]
        );
        assert_eq!(live[0].machine, other_mover());
    }

    #[test]
    fn a_run_whose_round_gave_up_its_machine_after_the_workspace_names_only_the_build_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        let mut given_up = resumed(5);
        given_up.push(format!("resume-machine-given-up 1 {}", mover()));
        steps(
            &rig,
            &run,
            &[
                vec![format!("workspace-created {}", workspace_of(5, 1))],
                given_up,
            ]
            .concat(),
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(live[0].workspaces, vec![workspace_of(5, 1)]);
        assert_eq!(live[0].machine, builder_machine());
    }

    #[test]
    fn a_round_workspace_that_is_the_build_workspace_keeps_the_claims_machine() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                format!("workspace-created {}", workspace_of(5, 1)),
                format!("resume-machine 1 {}", mover()),
                format!("resume-workspace 1 {}", workspace_of(5, 1)),
            ],
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(live[0].workspaces, vec![workspace_of(5, 1)]);
        assert_eq!(live[0].machine, builder_machine());
    }

    #[test]
    fn a_live_run_resumed_then_given_feedback_names_every_workspace_oldest_first_and_the_newest_machine()
     {
        let mut rig = Rig::new();
        rig.hub.issue(5, &[]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                vec![format!("workspace-created {}", workspace_of(5, 1))],
                resumed(5),
                vec![
                    format!("feedback-machine 1 {}", other_mover()),
                    format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                ],
            ]
            .concat(),
        );
        rig.pass();
        let live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(
            live[0].workspaces,
            vec![
                workspace_of(5, 1),
                round_workspace(5, 1),
                round_workspace(5, 2)
            ]
        );
        assert_eq!(live[0].machine, other_mover());
    }

    #[test]
    fn a_held_up_run_that_was_resumed_names_its_resume_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                vec![format!("workspace-created {}", workspace_of(5, 1))],
                resumed(5),
            ]
            .concat(),
        );
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &run,
                &Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                &cause,
            )
            .unwrap();
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(
            held[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 1)]
        );
    }

    #[test]
    fn a_finished_held_up_run_that_was_resumed_names_its_resume_workspace() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = rig.run_in(5, 1, State::Building);
        steps(
            &rig,
            &run,
            &[
                vec![format!("workspace-created {}", workspace_of(5, 1))],
                resumed(5),
            ]
            .concat(),
        );
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::Stuck {
                reason: "no".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
            Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(
            held[0].workspaces,
            vec![workspace_of(5, 1), round_workspace(5, 1)]
        );
    }

    #[test]
    fn a_held_up_run_is_let_go_once_its_issue_leaves_the_label() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        held_up_run(&rig, 5, 1, State::Stuck, "no");
        rig.pass();
        assert_eq!(rig.status().held_up.len(), 1);
        rig.hub.edit(5, |issue| issue.labels.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert!(rig.status().held_up.is_empty());
    }

    #[test]
    fn only_the_newest_run_of_the_issue_is_held_up_and_only_for_its_own_label() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        held_up_run(&rig, 5, 1, State::Stuck, "the first time");
        let newest = held_up_run(&rig, 5, 2, State::Stuck, "the second time");
        rig.hub.issue(6, &["factory:stuck"]);
        held_up_run(&rig, 6, 1, State::NeedsInfo, "Which login?");
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![newest]);
    }

    #[test]
    fn a_newer_unfinished_run_of_the_issue_is_held_up_alone() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        held_up_run(&rig, 5, 1, State::Stuck, "the first time");
        let newer = rig.run_in(5, 2, State::Stuck);
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![newer]);
    }

    #[test]
    fn with_no_held_up_run_nothing_past_the_snapshot_is_read() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        rig.hub.issue(6, &["factory:needs-info"]);
        let report = rig.pass();
        assert!(report.failed.is_none(), "{report:?}");
        assert!(rig.status().held_up.is_empty());
        let read: Vec<Vec<String>> = rig
            .hub
            .calls()
            .into_iter()
            .filter(|args| {
                args.iter().any(|a| a == "list") || args.join(" ").contains("resource(url:")
            })
            .collect();
        assert!(read.is_empty(), "{read:?}");
    }

    #[test]
    fn a_failed_read_of_the_label_fails_the_pass_and_keeps_the_last_held_up_runs() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
        rig.pass();
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.hub.fail("factory:stuck", 1);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![run]);
    }

    fn fill_the_listing(rig: &Rig, label: &str) {
        for n in 1..=200 {
            rig.hub.issue(n, &[label]);
        }
    }

    fn batched_reads(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.join(" ").contains("resource(url:"))
            .count()
    }

    #[test]
    fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_keeps_the_label() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        rig.hub.issue(300, &["factory:stuck"]);
        let run = held_up_run(&rig, 300, 1, State::Stuck, "the gate failed 3 times");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            rig.status().held_up,
            vec![HeldUp {
                draft: None,
                code: None,
                run: run.clone(),
                kind: HeldUpKind::Stuck,
                reason: "the gate failed 3 times".into(),
                workspaces: vec![workspace_of(300, 1)],
                pr_url: None,
                session: None,
                retryable: false,
                approved_at: Some(LABELED_AT.into()),
                machine: None,
                held_since: said_at(&rig, &run, "stuck"),
                title: Some("Issue 300".into()),
            }]
        );
    }

    #[test]
    fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_needs_info() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:needs-info");
        rig.hub.issue(300, &["factory:needs-info"]);
        let run = held_up_run(&rig, 300, 1, State::NeedsInfo, "Which login?");
        rig.pass();
        let held: Vec<(RunId, HeldUpKind)> = rig
            .status()
            .held_up
            .into_iter()
            .map(|h| (h.run, h.kind))
            .collect();
        assert_eq!(held, vec![(run, HeldUpKind::NeedsInfo)]);
    }

    #[test]
    fn past_the_cut_a_run_whose_issue_left_the_label_or_was_closed_is_not_held_up() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        rig.hub.issue(201, &["factory:stuck"]);
        rig.hub.issue(300, &[]);
        rig.hub.issue(301, &["factory:stuck"]);
        rig.hub.edit(301, |issue| issue.closed = true);
        rig.hub.issue(302, &["factory:needs-info"]);
        held_up_run(&rig, 300, 1, State::Stuck, "left the label");
        held_up_run(&rig, 301, 1, State::Stuck, "closed");
        held_up_run(&rig, 302, 1, State::Stuck, "asked a question since");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            rig.status().held_up.is_empty(),
            "{:?}",
            rig.status().held_up
        );
        assert_eq!(batched_reads(&rig), 1);
    }

    #[test]
    fn past_the_cut_an_issue_with_the_label_and_another_factory_label_is_held_up() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        rig.hub.issue(300, &["factory:stuck", "factory:ready"]);
        let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![run]);
    }

    #[test]
    fn the_issues_a_cut_listing_left_out_are_read_in_one_call_per_pass() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        let runs: Vec<RunId> = (300..303)
            .map(|n| {
                rig.hub.issue(n, &["factory:stuck"]);
                held_up_run(&rig, n, 1, State::Stuck, "no")
            })
            .collect();
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, runs);
        assert_eq!(batched_reads(&rig), 1);
        rig.pass();
        assert_eq!(batched_reads(&rig), 2, "each pass reads them again, once");
    }

    #[test]
    fn a_cut_listing_holds_up_its_own_issues_runs_and_reads_only_the_rest() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        let listed = held_up_run(&rig, 5, 1, State::Stuck, "listed");
        rig.hub.issue(300, &["factory:stuck"]);
        let past = held_up_run(&rig, 300, 1, State::Stuck, "past the cut");
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![listed, past]);
        let reads: Vec<Vec<String>> = rig
            .hub
            .calls()
            .into_iter()
            .filter(|args| args.join(" ").contains("resource(url:"))
            .collect();
        assert_eq!(reads.len(), 1, "{reads:?}");
        let asks = |n: u64| {
            let url = format!("/issues/{n}");
            reads[0].iter().any(|arg| arg.ends_with(&url))
        };
        assert!(asks(300), "{:?}", reads[0]);
        assert!(!asks(5), "{:?}", reads[0]);
    }

    #[test]
    fn more_than_100_issues_past_the_cut_are_read_100_to_a_call_and_any_failed_call_fails_the_pass()
    {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        let runs: Vec<RunId> = (300..=400)
            .map(|n| {
                rig.hub.issue(n, &["factory:stuck"]);
                held_up_run(&rig, n, 1, State::Stuck, "no")
            })
            .collect();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, runs);
        assert_eq!(batched_reads(&rig), 2);
        rig.hub.fail("/issues/400", 1);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert_eq!(batched_reads(&rig), 4);
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, runs);
    }

    #[test]
    fn an_uncut_listing_makes_no_batched_read() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        rig.hub.issue(6, &[]);
        let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
        held_up_run(&rig, 6, 1, State::Stuck, "left the label");
        rig.pass();
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![run]);
        assert_eq!(batched_reads(&rig), 0);
    }

    #[test]
    fn a_failed_batched_read_fails_the_pass_and_keeps_the_last_held_up_runs() {
        let mut rig = Rig::new();
        fill_the_listing(&rig, "factory:stuck");
        rig.hub.issue(300, &["factory:stuck"]);
        let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
        rig.pass();
        rig.hub.fail("resource(url:", 1);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
        assert_eq!(held, vec![run]);
    }
}

mod postponed_held_up {
    use super::director::{
        DIRECTOR, LEFT_LABEL, Stop, directed, drafting, record, state_of, stopped,
    };
    use super::the_held_up_runs_of_the_status::held_up_run;
    use super::*;

    fn held(rig: &Rig) -> Vec<RunId> {
        rig.status().held_up.into_iter().map(|h| h.run).collect()
    }

    #[test]
    fn a_needs_info_run_whose_issue_is_postponed_is_not_held_up() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info", "postponed"]);
        held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
        rig.hub.issue(6, &["factory:needs-info", "Postponed"]);
        held_up_run(&rig, 6, 1, State::NeedsInfo, "Which login?");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(held(&rig).is_empty(), "{:?}", held(&rig));
    }

    #[test]
    fn a_stuck_run_whose_issue_is_postponed_is_not_held_up() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck", "postponed"]);
        held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(held(&rig).is_empty(), "{:?}", held(&rig));
    }

    #[test]
    fn a_label_that_only_starts_with_postponed_keeps_the_run_held_up() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info", "postponed-later"]);
        let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
        rig.pass();
        assert_eq!(held(&rig), vec![run]);
    }

    #[test]
    fn postponing_lets_the_run_go_and_unpostponing_holds_it_up_again() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
        rig.pass();
        assert_eq!(held(&rig), vec![run.clone()]);
        rig.hub
            .edit(5, |issue| issue.labels.push("postponed".into()));
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert!(held(&rig).is_empty(), "{:?}", held(&rig));
        rig.hub
            .edit(5, |issue| issue.labels.retain(|label| label != "postponed"));
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert_eq!(held(&rig), vec![run]);
    }

    #[test]
    fn past_the_cut_a_run_whose_issue_is_postponed_is_not_held_up() {
        let mut rig = Rig::new();
        for n in 1..=200 {
            rig.hub.issue(n, &["factory:needs-info"]);
        }
        rig.hub.issue(300, &["factory:needs-info", "postponed"]);
        held_up_run(&rig, 300, 1, State::NeedsInfo, "Which login?");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(held(&rig).is_empty(), "{:?}", held(&rig));
        let read = rig
            .hub
            .calls()
            .iter()
            .filter(|args| args.join(" ").contains("resource(url:"))
            .count();
        assert_eq!(
            read, 1,
            "the issue past the cut is read, and judged postponed"
        );
    }

    #[test]
    fn a_postponed_issue_in_a_cut_listing_is_not_read_again() {
        let mut rig = Rig::new();
        for n in 1..=201 {
            rig.hub.issue(n, &["factory:needs-info"]);
        }
        rig.hub
            .edit(5, |issue| issue.labels.push("postponed".into()));
        held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(held(&rig).is_empty(), "{:?}", held(&rig));
        let read: Vec<Vec<String>> = rig
            .hub
            .calls()
            .into_iter()
            .filter(|args| args.join(" ").contains("resource(url:"))
            .collect();
        assert!(read.is_empty(), "{read:?}");
    }

    #[test]
    fn the_director_writes_no_record_for_a_run_whose_issue_is_postponed() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info", "postponed"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(record(&rig, &run), None);
    }

    #[test]
    fn a_waiting_director_record_dies_once_its_issue_is_postponed() {
        let mut rig = Rig::new();
        drafting(&mut rig);
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = stopped(&rig, 5, 1, Stop::default());
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some((
                "waiting",
                Some(crate::factory::runs::directing::NO_SLOT.into())
            ))
        );
        rig.hub
            .edit(5, |issue| issue.labels.push("postponed".into()));
        rig.clock.advance(SNAPSHOT_EVERY);
        directed(&mut rig, DIRECTOR);
        assert_eq!(
            state_of(&rig, &run),
            Some(("dead", Some(LEFT_LABEL.into())))
        );
    }
}

mod feedback_and_the_fleets_slots {
    use super::*;

    struct Watching {
        inner: Arc<crate::factory::pass::testing::Hub>,
        book: Arc<Book>,
        free_during_reads: Mutex<Vec<u32>>,
        found: Vec<crate::factory::github::Feedback>,
    }

    impl Watching {
        fn hub(&self) -> &crate::factory::pass::testing::Hub {
            &self.inner
        }
    }

    impl crate::factory::github::Tracker for Watching {
        crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, open_blockers, text_blockers, pull_request_text, open_pull_requests_on_head, open_pull_requests_closing, checks, pull_request_files, actions_checks, default_branch, branch_tip, file_at, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, merge_pull_request, put_file, open_pull_request);

        fn mark_pr_ready(&self, _: &str, _: u64) -> Result<(), TrackerError> {
            Ok(())
        }

        fn mark_pr_draft(&self, _: &str, _: u64) -> Result<(), TrackerError> {
            Ok(())
        }

        fn pull_request(
            &self,
            _: &str,
            number: u64,
        ) -> Result<Option<crate::factory::github::PullRequest>, TrackerError> {
            Ok(Some(crate::factory::github::PullRequest {
                number,
                is_draft: false,
                open: true,
                merged: false,
                head_ref: "fac/3-1".into(),
                cross_repository: false,
                base_ref: "main".into(),
                head_sha: SHA.into(),
                mergeable: crate::factory::github::Mergeable::Mergeable,
                created_at: "2026-10-29T05:50:00Z".into(),
            }))
        }

        fn pr_feedback(
            &self,
            _: &str,
            _: u64,
            _: &str,
            _: &str,
            _: &[String],
        ) -> Result<Vec<crate::factory::github::Feedback>, TrackerError> {
            let free = self.book.runs_free(1);
            self.free_during_reads.lock().unwrap().push(free);
            Ok(self.found.clone())
        }

        fn activity_since(
            &self,
            _: &str,
            _: u64,
            _: &str,
            _: &[String],
        ) -> Result<crate::factory::github::Activity, TrackerError> {
            Ok(crate::factory::github::Activity {
                comments: Vec::new(),
                body_edit: None,
                dropped: Vec::new(),
            })
        }
    }

    impl Commenting for Watching {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    fn in_pr_open(rig: &Rig) -> RunId {
        let run = rig.run_in(3, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        let write = |event: Event| rig.ledger.write(&run, &event, &cause).unwrap();
        write(Event::SessionLaunched {
            thread_id: "t-1".into(),
            worktree: Some(WorkspaceId(uuid::Uuid::from_u128(0x44)).to_string()),
            branch: Some("fac/3-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Issue 3".into()),
        });
        write(Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        });
        for step in ["build-session-ended", "build-archiving", "build-archived"] {
            write(Event::StepChanged { step: step.into() });
        }
        write(Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        });
        rig.hub.issue(3, &["factory:pr-open"]);
        run
    }

    #[test]
    fn a_read_that_finds_nothing_holds_no_slot_while_it_waits_on_github() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        in_pr_open(&rig);
        let book = Arc::new(Book::default());
        let watching = Arc::new(Watching {
            inner: rig.hub.clone(),
            book: book.clone(),
            free_during_reads: Mutex::new(Vec::new()),
            found: Vec::new(),
        });
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker: &*watching,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        let report = run(&world, &mut rig.memo);
        assert_eq!(report.failed, None, "{report:?}");
        let free = watching.free_during_reads.lock().unwrap().clone();
        assert!(!free.is_empty(), "the feedback was read: {report:?}");
        assert!(
            free.iter().all(|free| *free == 1),
            "the one slot was taken during a read that started no round: {free:?}"
        );
        assert_eq!(book.runs_free(1), 1);
    }

    fn review() -> crate::factory::github::Feedback {
        crate::factory::github::Feedback {
            id: "pr-comment:9".into(),
            author: "tom".into(),
            kind: crate::factory::github::FeedbackKind::PrComment,
            created_at: "2099-01-01T00:00:00Z".into(),
            body: "please rename it".into(),
            inline: Vec::new(),
            inline_unread: 0,
        }
    }

    fn pass_finding(
        rig: &mut Rig,
        book: &Arc<Book>,
        found: Vec<crate::factory::github::Feedback>,
    ) -> PassReport {
        let watching = Arc::new(Watching {
            inner: rig.hub.clone(),
            book: book.clone(),
            free_during_reads: Mutex::new(Vec::new()),
            found,
        });
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker: &*watching,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        run(&world, &mut rig.memo)
    }

    fn builder_running_one(version: u64, session: Option<Record<Session>>) -> StoreView {
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1).at(version))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            );
        if let Some(session) = session {
            view = view.session(session);
        }
        view.build()
    }

    #[test]
    fn a_feedback_round_holds_its_machine_until_a_sample_shows_its_session() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 3);
        rig.shared.limits.insert(builder_machine(), limits(2));
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        rig.view = builder_running_one(3, None);
        let run = in_pr_open(&rig);
        let book = Arc::new(Book::default());
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("Decided")),
            "{report:?}"
        );
        let mut other = Rig::new();
        other.project.id = other_project();
        other.shared = rig.shared.clone();
        other.book = book.clone();
        other.view = builder_running_one(3, None);
        other.hub.ready(7);
        let theirs = other.pass();
        assert!(other.claimed_issues().is_empty(), "{theirs:?}");
        let reason = waiting_reason(&theirs, 7).unwrap_or_default();
        assert!(
            reason.starts_with("no machine can take it now")
                && reason.contains("builder: sessions 2 at limit 2"),
            "{reason}"
        );

        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x3f1));
        let session = SessionId(uuid::Uuid::from_u128(0x3f2));
        rig.ledger
            .write(
                &run,
                &Event::SessionLaunched {
                    thread_id: session.to_string(),
                    worktree: Some(workspace.to_string()),
                    branch: Some("fac/3-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Issue 3".into()),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        pass_finding(&mut rig, &book, Vec::new());
        other.view = builder_running_one(
            6,
            Some(
                session_record(
                    builder_machine(),
                    session,
                    workspace,
                    SessionState::Finished,
                )
                .at(4),
            ),
        );
        let theirs = other.pass();
        assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
    }

    fn round_beside_another(book: &Arc<Book>) -> (Rig, Rig, RunId) {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 3);
        rig.shared.limits.insert(builder_machine(), limits(2));
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        rig.view = builder_running_one(3, None);
        let run = in_pr_open(&rig);
        let mut other = Rig::new();
        other.project.id = other_project();
        other.shared = rig.shared.clone();
        other.book = book.clone();
        other.view = builder_running_one(3, None);
        other.hub.ready(7);
        (rig, other, run)
    }

    fn fail_writes_of_3_holding(rig: &Rig, text: &str) {
        let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        conn.execute_batch(&format!(
            "CREATE TRIGGER fail_3 BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.id LIKE 'rawphp__softfac__3__%' \
                 AND NEW.record LIKE '%{text}%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
        ))
        .unwrap();
    }

    struct LostOncePicked {
        book: Arc<Book>,
    }

    impl Guard for LostOncePicked {
        fn check(&self) -> Result<u64, LeaseLost> {
            if self
                .book
                .lock()
                .holds
                .get(&project_id())
                .is_some_and(|holds| !holds.is_empty())
            {
                Err(LeaseLost {
                    reason: "the test's guard lost the lease once a machine was picked".into(),
                })
            } else {
                Ok(1)
            }
        }
    }

    #[test]
    fn a_round_whose_step_fails_before_it_records_its_machine_holds_nothing() {
        let book = Arc::new(Book::default());
        let (mut rig, mut other, run) = round_beside_another(&book);
        fail_writes_of_3_holding(&rig, "feedback-machine ");
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.starts_with("error: ")),
            "{report:?}"
        );
        assert!(
            !rig.ledger.read(&run).unwrap().iter().any(|event| {
                event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("feedback-machine "))
            }),
            "the round recorded no machine"
        );
        let theirs = other.pass();
        assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_round_whose_pass_loses_the_lease_before_it_records_its_machine_holds_nothing() {
        let book = Arc::new(Book::default());
        let (mut rig, mut other, _) = round_beside_another(&book);
        rig.guard = Box::new(LostOncePicked { book: book.clone() });
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert!(report.lease_lost, "{report:?}");
        let theirs = other.pass();
        assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_round_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
        let book = Arc::new(Book::default());
        let (mut rig, _, _) = round_beside_another(&book);
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert_eq!(report.failed, None, "{report:?}");
        let restarted = Arc::new(Book::default());
        seed(&restarted, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        let (_, mut other, _) = round_beside_another(&restarted);
        let theirs = other.pass();
        assert!(other.claimed_issues().is_empty(), "{theirs:?}");
        let reason = waiting_reason(&theirs, 7).unwrap_or_default();
        assert!(
            reason.starts_with("no machine can take it now")
                && reason.contains("builder: sessions 2 at limit 2"),
            "{reason}"
        );
    }

    #[test]
    fn a_round_whose_run_stops_stuck_after_it_recorded_its_machine_holds_it_no_more() {
        let book = Arc::new(Book::default());
        let (mut rig, mut other, run) = round_beside_another(&book);
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert!(
            report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("Decided")),
            "{report:?}"
        );
        rig.ledger
            .write(
                &run,
                &Event::StateChanged {
                    from: State::PrOpen,
                    to: State::Stuck,
                },
                &Cause::new(CauseStep::Forward, "test"),
            )
            .unwrap();
        pass_finding(&mut rig, &book, Vec::new());
        let theirs = other.pass();
        assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
        let restarted = Arc::new(Book::default());
        seed(&restarted, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        let (_, mut after, _) = round_beside_another(&restarted);
        let theirs = after.pass();
        assert_eq!(after.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_check_that_a_round_could_start_holds_no_machine() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        rig.shared.limits.insert(builder_machine(), limits(2));
        rig.view = builder_running_one(3, None);
        let run = in_pr_open(&rig);
        let book = Arc::new(Book::default());
        let other = book.ticket(other_project());
        assert!(book.begin(
            other,
            Held {
                runs: 2,
                gates: 0,
                ..Held::default()
            },
        ));
        rig.hub.ready(7);
        pass_finding(&mut rig, &book, vec![review()]);
        assert_eq!(rig.status().feedback_waiting.len(), 1);
        assert!(rig.claimed_issues().is_empty());
        book.finish(other, Held::default());
        let report = pass_finding(&mut rig, &book, Vec::new());
        assert!(
            !report
                .runs
                .iter()
                .any(|(r, said)| *r == run && said.contains("Decided")),
            "{report:?}"
        );
        assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
    }

    #[test]
    fn feedback_that_is_found_with_a_slot_free_starts_its_round_and_the_run_holds_the_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = in_pr_open(&rig);
        let book = Arc::new(Book::default());
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert_eq!(report.failed, None, "{report:?}");
        let said = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, said)| said.clone())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(said.contains("Decided"), "{said}");
        assert_eq!(book.runs_free(1), 0, "the round holds the one slot");
    }

    #[test]
    fn feedback_that_is_found_with_no_slot_free_waits_and_takes_nothing() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        in_pr_open(&rig);
        let book = Arc::new(Book::default());
        let other = book.ticket(other_project());
        assert!(book.begin(
            other,
            Held {
                runs: 1,
                gates: 0,
                ..Held::default()
            },
        ));
        let report = pass_finding(&mut rig, &book, vec![review()]);
        assert_eq!(report.failed, None, "{report:?}");
        let waiting = &rig.status().feedback_waiting;
        assert_eq!(waiting.len(), 1, "{report:?}");
        assert_eq!(waiting[0].reason, NO_SLOT);
        assert_eq!(
            book.runs_free(1),
            0,
            "only the other project's slot is held"
        );
    }
}

mod the_book_follows_the_ledger {
    use super::*;
    use crate::factory::github::Commenting;

    struct StatusFails(Arc<crate::factory::pass::testing::Hub>);

    impl crate::factory::github::Gh for StatusFails {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.0.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.0, repo)
        }
    }

    impl Commenting for StatusFails {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }

        fn upsert_status_comment(
            &self,
            _: &str,
            _: u64,
            _: &crate::factory::github::FactoryIdentity,
            _: &str,
        ) -> Result<(), TrackerError> {
            Err(TrackerError::Other {
                kind: crate::factory::github::OtherKind::Failed,
                message: "the status comment could not be written".into(),
            })
        }
    }

    fn pass_over(rig: &mut Rig, tracker: &dyn Commenting, book: &Book) -> PassReport {
        let world = World {
            director: "",
            credential: None,
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
        };
        run(&world, &mut rig.memo)
    }

    #[test]
    fn a_run_carried_on_from_its_claim_holds_a_slot_before_the_claims_read_them() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.hub.ready(6);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
        assert_eq!(rig.book.runs_free(1), 0, "the carried run holds the slot");
    }

    #[test]
    fn a_run_carried_on_and_a_claim_both_fit_when_two_slots_are_free() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 2);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        assert_eq!(rig.book.runs_free(2), 0, "both runs hold a slot");
    }

    #[test]
    fn a_claim_that_errors_after_it_recorded_keeps_its_slot() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        let book = Book::default();
        let tracker = StatusFails(rig.hub.clone());
        let report = pass_over(&mut rig, &tracker, &book);
        assert!(report.failed.is_some(), "{report:?}");
        assert!(
            !rig.ledger
                .read(&RunId::new(REPO, 5, 1).unwrap())
                .unwrap()
                .is_empty(),
            "the claim was recorded"
        );
        assert_eq!(
            book.runs_free(1),
            0,
            "another project's pass must not take the slot of a run that is going"
        );
    }
}

mod seeding_the_book {
    use super::*;

    #[test]
    fn a_project_whose_pass_has_not_begun_counts_what_its_ledger_holds_once_seeded() {
        let rig = Rig::new();
        rig.run_in(3, 1, State::Building);
        let book = Book::default();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(book.runs_free(3), 2);
    }

    #[test]
    fn seeding_again_counts_the_runs_once() {
        let rig = Rig::new();
        rig.run_in(3, 1, State::Building);
        let book = Book::default();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(book.runs_free(3), 2);
    }

    #[test]
    fn a_pass_begun_before_the_seed_changes_nothing_after_it() {
        let rig = Rig::new();
        rig.run_in(3, 1, State::Building);
        let book = Book::default();
        let stale = book.ticket(project_id());
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        book.finish(stale, Held::default());
        assert!(!book.take_run(stale, 9));
        assert_eq!(book.runs_free(3), 2, "the seed stands");
    }

    #[test]
    fn a_project_forgotten_holds_nothing_even_when_it_was_seeded() {
        let rig = Rig::new();
        rig.run_in(3, 1, State::Building);
        let book = Book::default();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        book.forget(project_id());
        assert_eq!(book.runs_free(3), 3);
    }
}

mod a_failed_claim_keeps_what_the_pass_reserved {
    use super::*;

    fn fail_state_change_of(rig: &Rig, issue: u64) {
        let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        conn.execute_batch(&format!(
            "CREATE TRIGGER fail_issue_{issue} BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.id LIKE 'rawphp__softfac__{issue}__%' \
                 AND NEW.record LIKE '%state_changed%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
        ))
        .unwrap();
    }

    #[test]
    fn a_claim_placed_and_started_earlier_still_holds_its_machine_after_a_later_claim_fails() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.shared.limits.insert(builder_machine(), limits(2));
        for issue in [5, 6, 7] {
            rig.hub.ready(issue);
        }
        let terminal = TerminalId(uuid::Uuid::from_u128(0x78));
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(
                workspace_record(
                    builder_machine(),
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    "fac/5-1",
                )
                .with(|w| w.setup = Some(terminal)),
            )
            .terminal(Record {
                owner: builder_machine(),
                version: 1,
                deleted: false,
                body: foundry_proto::record::Terminal {
                    id: terminal,
                    workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    state: foundry_proto::state::TerminalState::Exited,
                    exit_code: Some(0),
                },
            })
            .build();
        fail_state_change_of(&rig, 6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            rig.ledger
                .read(&RunId::new(REPO, 6, 1).unwrap())
                .is_ok_and(|events| !events.is_empty()),
            "the claim of 6 recorded its run before it failed: {report:?}"
        );
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "the session of 5 started: {report:?}"
        );
        assert!(
            !rig.claimed_issues().contains(&7),
            "5 and 6 hold the builder's two sessions: {report:?}"
        );
        let reason = waiting_reason(&report, 7).unwrap_or_default();
        assert!(reason.contains("no machine"), "{reason}");
    }

    #[test]
    fn a_claim_that_fails_after_it_recorded_keeps_its_slot_against_the_next_ready_issue() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        rig.hub.ready(6);
        fail_state_change_of(&rig, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
    }
}

mod a_pass_that_panics_after_a_carried_run_recorded {
    use super::*;

    struct PanicsOnceClaimed {
        hub: Arc<Hub>,
        store: Arc<Mutex<Store>>,
        run: RunId,
    }

    impl crate::factory::github::Gh for PanicsOnceClaimed {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let claimed = self
                .store
                .lock()
                .unwrap()
                .run_has_event(&self.run, "claimed")
                .unwrap();
            if claimed {
                panic!("an answer of a shape nobody expected");
            }
            self.hub.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    #[test]
    fn leaves_the_slot_of_the_run_it_recorded_held_in_the_book() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.tracker = Hiding::new(
            Arc::new(PanicsOnceClaimed {
                hub: rig.hub.clone(),
                store: rig.store.clone(),
                run: run.clone(),
            }),
            Arc::new(|text: &str| text.to_string()),
        );
        let report = rig.pass();
        assert_eq!(
            report.failed.as_deref(),
            Some("the pass panicked"),
            "{report:?}"
        );
        assert!(
            !rig.ledger.read(&run).unwrap().is_empty(),
            "the takeover recorded its run before the panic"
        );
        assert_eq!(
            rig.book.runs_free(1),
            0,
            "no other project's pass may take the slot of a run that is going"
        );
    }
}

mod a_finished_run_this_build_cannot_fully_read {
    use super::a_run_this_build_cannot_read::unreadable_row;
    use super::*;
    use crate::factory::ledger::events::Outcome;

    #[test]
    fn is_noted_by_the_sweep_and_does_not_fail_the_pass() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        unreadable_row(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            report.runs.contains(&(run, UNREADABLE_SWEPT.into())),
            "the run is noted: {report:?}"
        );
    }
}

mod the_finished_runs_across_a_change_of_lease_holder {
    use super::*;
    use crate::factory::ledger::events::Outcome;

    #[test]
    fn a_run_finished_at_a_higher_generation_comes_first_whatever_its_version() {
        let mut rig = Rig::new();
        let finished = Event::Finished {
            outcome: Outcome::PrOpen,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        };
        let cause = Cause::new(CauseStep::Start, "test");
        let first = rig.run_in(3, 1, State::Building);
        for n in 0..20 {
            rig.ledger
                .write(
                    &first,
                    &Event::StepChanged {
                        step: format!("padding {n}"),
                    },
                    &cause,
                )
                .unwrap();
        }
        rig.ledger.write(&first, &finished, &cause).unwrap();
        let second = rig.run_in(4, 1, State::Building);
        let taker_id = MachineId(uuid::Uuid::from_u128(0x3));
        let (_taker_dir, taker_store) = open_store();
        let taker = Ledger::new(
            taker_store.clone(),
            taker_id,
            2,
            crate::factory::ledger::testing::shown(),
        );
        taker.write(&second, &finished, &cause).unwrap();
        let synced = taker_store
            .lock()
            .unwrap()
            .factory_since(taker_id, 0, 10)
            .unwrap();
        assert_eq!(synced.len(), 1);
        assert!(
            synced[0].version < 5,
            "a low version: {}",
            synced[0].version
        );
        rig.store
            .lock()
            .unwrap()
            .apply_factory(&synced[0], taker_id)
            .unwrap();
        rig.pass();
        let runs: Vec<RunId> = rig
            .status()
            .finished
            .iter()
            .map(|finished| finished.run.clone())
            .collect();
        assert_eq!(runs, vec![second, first]);
    }
}

mod the_sweep_when_the_store_fails {
    use super::*;
    use crate::factory::ledger::events::Outcome;

    fn finish(rig: &Rig, run: &RunId) {
        rig.ledger
            .write(
                run,
                &Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    }

    pub(super) fn finished(rig: &Rig, issue: u64) -> RunId {
        let run = rig.run_in(issue, 1, State::Building);
        finish(rig, &run);
        run
    }

    pub(super) fn workspace_of(issue: u64) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa00 + u128::from(issue)))
    }

    pub(super) fn fleet_with(issues: &[u64]) -> StoreView {
        let mut view = StoreView::builder().online(me()).online(builder_machine());
        for issue in issues {
            view = view.workspace(workspace_record(
                builder_machine(),
                workspace_of(*issue),
                &format!("fac/{issue}-1"),
            ));
        }
        view.build()
    }

    fn break_store_when_archived(rig: &Rig, issue: u64) {
        break_store_with(rig, issue, "ALTER TABLE factory_records RENAME TO gone");
    }

    pub(super) fn break_store_with(rig: &Rig, issue: u64, sql: &'static str) {
        let path = rig._dir.path().join("foundry.db");
        *rig.worker.after_archive.lock().unwrap() = Some(Box::new(move |archived| {
            if archived == workspace_of(issue) {
                rusqlite::Connection::open(&path)
                    .unwrap()
                    .execute_batch(sql)
                    .unwrap();
            }
        }));
    }

    fn unreadable_notes(report: &PassReport) -> Vec<&RunId> {
        report
            .runs
            .iter()
            .filter(|(_, said)| said == UNREADABLE_SWEPT)
            .map(|(run, _)| run)
            .collect()
    }

    #[test]
    fn a_reconcile_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
        let mut rig = Rig::new();
        let (first, second) = (finished(&rig, 3), finished(&rig, 4));
        assert_eq!(rig.pass().failed, None);
        rig.view = fleet_with(&[3]);
        rig.clock.advance(STUCK_READ_EVERY);
        break_store_when_archived(&rig, 3);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert!(
            report.archived.contains(&workspace_of(3)),
            "run {first}'s workspace was archived before the store failed: {report:?}"
        );
        assert_eq!(
            unreadable_notes(&report),
            Vec::<&RunId>::new(),
            "run {second} is readable: only the store failed: {report:?}"
        );
    }

    #[test]
    fn a_failed_check_for_a_finished_run_ends_the_pass() {
        let mut rig = Rig::new();
        finished(&rig, 3);
        assert_eq!(rig.pass().failed, None);
        let second = finished(&rig, 4);
        rig.view = fleet_with(&[3]);
        rig.clock.advance(STUCK_READ_EVERY);
        break_store_with(&rig, 3, "ALTER TABLE factory_records DROP COLUMN record");
        let report = rig.pass();
        assert!(
            report.failed.is_some(),
            "the sweep could not ask whether {second} finished: {report:?}"
        );
        assert_eq!(
            unreadable_notes(&report),
            Vec::<&RunId>::new(),
            "{report:?}"
        );
    }

    #[test]
    fn an_orphan_read_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
        let mut rig = Rig::new();
        let run = finished(&rig, 3);
        rig.view = fleet_with(&[3]);
        break_store_when_archived(&rig, 3);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert!(
            report.archived.contains(&workspace_of(3)),
            "the reconcile archived it before the store failed: {report:?}"
        );
        assert_eq!(
            unreadable_notes(&report),
            Vec::<&RunId>::new(),
            "run {run} is readable: only the store failed: {report:?}"
        );
    }
}

mod a_pass_that_fails_after_a_carried_run_recorded {
    use super::*;
    use crate::factory::github::OtherKind;

    struct FailsOnceClaimed {
        hub: Arc<Hub>,
        store: Arc<Mutex<Store>>,
        run: RunId,
    }

    impl crate::factory::github::Gh for FailsOnceClaimed {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let claimed = self
                .store
                .lock()
                .unwrap()
                .run_has_event(&self.run, "claimed")
                .unwrap();
            if claimed {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: "gh stopped answering".into(),
                });
            }
            self.hub.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    #[test]
    fn leaves_the_slot_of_the_run_it_recorded_held_in_the_book() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.tracker = Hiding::new(
            Arc::new(FailsOnceClaimed {
                hub: rig.hub.clone(),
                store: rig.store.clone(),
                run: run.clone(),
            }),
            Arc::new(|text: &str| text.to_string()),
        );
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert!(
            !rig.ledger.read(&run).unwrap().is_empty(),
            "the takeover recorded its run before the call failed"
        );
        assert_eq!(
            rig.book.runs_free(1),
            0,
            "no other project's pass may take the slot of a run that is going"
        );
    }
}

mod a_run_placed_when_the_pass_begins {
    use super::*;

    #[test]
    fn is_reserved_on_its_machine_once_however_often_the_pass_counts_it() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 5);
        rig.shared.limits.insert(builder_machine(), limits(2));
        rig.hub.issue(3, &["factory:triage"]);
        rig.run_in(3, 1, State::Triage);
        let carried = RunId::new(REPO, 5, 1).unwrap();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&carried, &Target::Machine(me())),
        );
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
    }
}

mod one_machine_s_session_limit_across_projects {
    use super::*;
    use crate::factory::github::{Commenting, write};

    struct Meanwhile<'a> {
        hub: Arc<Hub>,
        then: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
    }

    impl crate::factory::github::Gh for Meanwhile<'_> {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.hub.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    impl Commenting for Meanwhile<'_> {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }

        fn post_claim(
            &self,
            repo: &str,
            issue: u64,
            run: &RunId,
            target: &Target,
            mode: foundry_proto::factory::TurnMode,
        ) -> Result<(), TrackerError> {
            let then = self.then.lock().unwrap().take();
            if let Some(then) = then {
                then();
            }
            write::post_claim(self, repo, issue, run, target, mode)
        }
    }

    fn pass_over(rig: &mut Rig, tracker: &dyn Commenting) -> PassReport {
        let world = World {
            director: "",
            project: &rig.project,
            lease: &rig.lease,
            guard: rig.guard.as_ref(),
            tracker,
            worker: &rig.worker,
            view: &rig.view,
            ledger: &rig.ledger,
            store: &rig.store,
            me: me(),
            sending: &rig.sending,
            shared: &rig.shared,
            book: &rig.book,
            clock: &*rig.clock,
            pool: &rig.pool,
            zone: &rig.zone,
            credential: rig.credential.clone(),
        };
        run(&world, &mut rig.memo)
    }

    fn two_projects(sessions: u32) -> (Rig, Rig) {
        let mut x = Rig::new();
        x.shared.limits.insert(builder_machine(), limits(sessions));
        x.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared = x.shared.clone();
        y.book = x.book.clone();
        (x, y)
    }

    pub(super) fn builder_at(version: u64, sessions: u32, ready: bool) -> StoreView {
        builder_of(version, sessions, ready).build()
    }

    fn builder_of(
        version: u64,
        sessions: u32,
        ready: bool,
    ) -> crate::factory::worker::FleetViewBuilder {
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), sessions).at(version))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            );
        if ready {
            let workspace = WorkspaceId(uuid::Uuid::from_u128(0x77));
            let terminal = TerminalId(uuid::Uuid::from_u128(0x78));
            view = view
                .workspace(
                    workspace_record(builder_machine(), workspace, "fac/5-1")
                        .with(|w| w.setup = Some(terminal)),
                )
                .terminal(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: foundry_proto::record::Terminal {
                        id: terminal,
                        workspace,
                        state: foundry_proto::state::TerminalState::Exited,
                        exit_code: Some(0),
                    },
                });
        }
        view
    }

    pub(super) fn session_5() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x79))
    }

    pub(super) fn builder_showing(version: u64, sessions: u32, session_at: u64) -> StoreView {
        builder_of(version, sessions, false)
            .session(
                session_record(
                    builder_machine(),
                    session_5(),
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    SessionState::Working,
                )
                .at(session_at),
            )
            .build()
    }

    fn no_machine(report: &PassReport, issue: u64) -> String {
        let reason = waiting_reason(report, issue).unwrap_or_default();
        assert!(
            reason.starts_with("no machine can take it now"),
            "{reason}: {report:?}"
        );
        reason
    }

    #[test]
    fn two_projects_passes_at_once_place_one_run_on_a_machine_with_one_session_free() {
        let (mut x, mut y) = two_projects(1);
        x.hub.ready(5);
        y.hub.ready(7);
        let mut theirs = None;
        let tracker = Meanwhile {
            hub: x.hub.clone(),
            then: Mutex::new(Some(Box::new(|| theirs = Some(y.pass())))),
        };
        let ours = pass_over(&mut x, &tracker);
        drop(tracker);
        let theirs = theirs.expect("the other project's pass ran during the claim");
        assert_eq!(ours.failed, None, "{ours:?}");
        assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    struct FailsOncePicked {
        hub: Arc<Hub>,
        book: Arc<Book>,
        panics: bool,
    }

    impl crate::factory::github::Gh for FailsOncePicked {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let picked = self
                .book
                .lock()
                .holds
                .get(&project_id())
                .is_some_and(|holds| !holds.is_empty());
            if !picked {
                return self.hub.gh(args);
            }
            assert!(
                !self.panics,
                "the test's tracker panics once a machine is picked"
            );
            Err(TrackerError::Timeout {
                command: "the test's tracker".into(),
                seconds: 1,
            })
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    impl Commenting for FailsOncePicked {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    fn a_pass_that_ends_after_its_claim_picked(panics: bool) {
        let (mut x, mut y) = two_projects(1);
        x.view = builder_at(1, 0, false);
        y.view = builder_at(1, 0, false);
        x.hub.ready(5);
        y.hub.ready(7);
        let tracker = FailsOncePicked {
            hub: x.hub.clone(),
            book: x.book.clone(),
            panics,
        };
        let ours = pass_over(&mut x, &tracker);
        assert!(ours.failed.is_some(), "{ours:?}");
        assert!(
            x.ledger
                .read(&RunId::new(REPO, 5, 1).unwrap())
                .is_ok_and(|events| events.iter().all(|e| e.event != "claimed")),
            "the claim recorded no run: {ours:?}"
        );
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_pass_that_fails_after_its_claim_picked_a_machine_leaves_it_free() {
        a_pass_that_ends_after_its_claim_picked(false);
    }

    #[test]
    fn a_pass_that_panics_after_its_claim_picked_a_machine_leaves_it_free() {
        a_pass_that_ends_after_its_claim_picked(true);
    }

    fn claimed_on_a_machine_long_gone(x: &Rig) -> (RunId, StoreView) {
        let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
        let run = RunId::new(REPO, 5, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = |step: &str| Event::StepChanged { step: step.into() };
        for event in [
            step(&format!("approved {LABELED_AT}")),
            Event::Claimed {
                machine: gone.to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            step("launch-model opus"),
            step("workspace-requested fac/5-1"),
        ] {
            x.ledger.write(&run, &event, &cause).unwrap();
        }
        x.hub.issue(5, &["factory:triage"]);
        x.hub.edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        let view = builder_of(1, 0, false)
            .unreachable(gone, Duration::from_secs(15 * 60))
            .build();
        (run, view)
    }

    #[test]
    fn a_claim_moved_to_the_builder_holds_it_against_another_project_s_pass() {
        let (mut x, mut y) = two_projects(1);
        let (run, view) = claimed_on_a_machine_long_gone(&x);
        x.view = view.clone();
        let ours = x.pass();
        assert!(
            x.ledger.read(&run).unwrap().iter().any(|event| {
                event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("claim-moved "))
            }),
            "the claim moved: {ours:?}"
        );
        y.view = view.clone();
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
        let restarted = Arc::new(Book::default());
        seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
        let (_, mut after) = two_projects(1);
        after.book = restarted;
        after.view = view;
        after.hub.ready(7);
        let theirs = after.pass();
        assert!(after.claimed_issues().is_empty(), "{theirs:?}");
    }

    fn placements_after(steps: &[String]) -> (usize, bool, Option<(MachineId, bool)>) {
        let (x, _) = two_projects(1);
        let (run, _) = claimed_on_a_machine_long_gone(&x);
        let cause = Cause::new(CauseStep::Forward, "test");
        for step in steps {
            x.ledger
                .write(&run, &Event::StepChanged { step: step.clone() }, &cause)
                .unwrap();
        }
        placements(&x.ledger.read(&run).unwrap())
    }

    #[test]
    fn the_newest_placement_decides_the_machine_and_a_given_up_one_names_none() {
        let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
        let b = builder_machine();
        assert_eq!(placements_after(&[]), (1, false, Some((gone, true))));
        assert_eq!(
            placements_after(&[format!("claim-moved {b}")]),
            (2, false, Some((b, true)))
        );
        assert_eq!(
            placements_after(&[
                format!("claim-moved {b}"),
                format!("claim-moved-given-up {b}"),
            ]),
            (2, true, None)
        );
        assert_eq!(
            placements_after(&[
                format!("resume-machine 1 {b}"),
                format!("resume-machine-given-up 1 {b}"),
            ]),
            (2, true, None)
        );
        assert_eq!(
            placements_after(&[
                format!("feedback-machine 1 {b}"),
                format!("feedback-machine-given-up 1 {b}"),
                format!("feedback-machine 1 {gone}"),
            ]),
            (3, false, Some((gone, false)))
        );
    }

    #[test]
    fn a_claim_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
        let (mut x, _) = two_projects(1);
        x.view = builder_at(1, 0, false);
        x.hub.ready(5);
        let ours = x.pass();
        assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
        let restarted = Arc::new(Book::default());
        seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
        let (_, mut y) = two_projects(1);
        y.book = restarted;
        y.view = builder_at(1, 0, false);
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn a_run_whose_session_started_holds_its_machine_until_its_samples_show_the_session() {
        let (mut x, mut y) = two_projects(1);
        x.view = builder_at(3, 0, true);
        y.view = builder_at(3, 0, false);
        x.hub.ready(5);
        let report = x.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "{report:?}"
        );
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn a_run_whose_session_the_samples_show_is_not_counted_twice() {
        let (mut x, mut y) = two_projects(2);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        let report = x.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "{report:?}"
        );
        for version in [4, 5] {
            x.view = builder_at(version, 1, true);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }
        y.view = builder_showing(6, 1, 4);
        y.hub.ready(7);
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn the_first_sample_after_the_session_started_counts_it_without_this_project_s_next_pass() {
        let (mut x, mut y) = two_projects(2);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        let report = x.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "{report:?}"
        );
        y.view = builder_showing(5, 1, 4);
        y.hub.ready(7);
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_sample_written_before_the_session_s_record_does_not_end_its_hold() {
        let (mut x, mut y) = two_projects(1);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        let report = x.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "{report:?}"
        );
        y.view = builder_showing(4, 0, 5);
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    fn builder_with_an_earlier_session(
        version: u64,
        sessions: u32,
        state: SessionState,
    ) -> StoreView {
        let earlier = SessionId(uuid::Uuid::from_u128(0x7b));
        builder_of(version, sessions, false)
            .session(
                session_record(
                    builder_machine(),
                    earlier,
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    SessionState::Finished,
                )
                .at(2),
            )
            .turn(SessionTurn {
                session: earlier,
                workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            })
            .session(
                session_record(
                    builder_machine(),
                    session_5(),
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    state,
                )
                .at(5),
            )
            .build()
    }

    #[test]
    fn a_session_another_session_of_its_workspace_hides_still_holds_its_machine() {
        let (mut x, mut y) = two_projects(1);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        x.pass();
        y.view = builder_with_an_earlier_session(4, 0, SessionState::Working);
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn a_session_that_ended_while_another_hid_it_lets_its_machine_go() {
        let (mut x, mut y) = two_projects(1);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        x.pass();
        y.view = builder_with_an_earlier_session(6, 0, SessionState::Failed);
        y.hub.ready(7);
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_session_another_machine_runs_lets_the_picked_machine_go() {
        let (mut x, mut y) = two_projects(1);
        x.worker.inner.on_start_session(Ok(session_5()));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        x.pass();
        y.view = builder_of(3, 0, false)
            .session(
                session_record(
                    me(),
                    session_5(),
                    WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    SessionState::Working,
                )
                .at(9),
            )
            .build();
        y.hub.ready(7);
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_session_start_that_never_reached_the_machine_keeps_its_hold() {
        let (mut x, mut y) = two_projects(1);
        x.worker
            .inner
            .on_start_session(Err(crate::factory::worker::WorkerError::Unreachable(
                "cut off".into(),
            )));
        x.view = builder_at(3, 0, true);
        x.hub.ready(5);
        let report = x.pass();
        assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
        y.view = builder_at(4, 0, false);
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn a_started_session_is_still_counted_after_this_project_s_next_pass_at_the_same_sample() {
        let (mut x, mut y) = two_projects(1);
        x.view = builder_at(3, 0, true);
        y.view = builder_at(3, 0, false);
        x.hub.ready(5);
        x.pass();
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        let reason = no_machine(&theirs, 7);
        assert!(
            reason.contains("builder: sessions 1 at limit 1"),
            "{reason}"
        );
    }

    #[test]
    fn a_skipped_claim_holds_no_machine() {
        let (mut x, _) = two_projects(1);
        x.hub.ready(5);
        x.hub
            .edit(5, |issue| issue.assignees = vec!["someone".into()]);
        x.hub.ready(6);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(x.claimed_issues(), vec![6], "{report:?}");
    }

    #[test]
    fn a_run_given_up_before_its_session_started_holds_no_machine() {
        let (mut x, mut y) = two_projects(1);
        x.hub.ready(5);
        x.pass();
        assert_eq!(x.claimed_issues(), vec![5]);
        let run = RunId::new(REPO, 5, 1).unwrap();
        x.ledger
            .write(
                &run,
                &Event::StateChanged {
                    from: State::Triage,
                    to: State::Stuck,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        x.pass();
        y.hub.ready(7);
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }
}

mod one_project_s_passes_and_a_machine_s_session_limit {
    use super::*;

    const READY: [u64; 6] = [11, 12, 13, 14, 15, 16];

    fn one_project() -> Rig {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 20);
        rig.shared.limits.insert(builder_machine(), limits(4));
        rig
    }

    fn placed_on_the_builder(rig: &Rig, issues: &[u64]) -> Vec<u64> {
        issues
            .iter()
            .copied()
            .filter(|issue| {
                rig.ledger
                    .read(&RunId::new(REPO, *issue, 1).unwrap())
                    .is_ok_and(|events| {
                        events.iter().any(|e| {
                            e.event == "claimed"
                                && e.data["machine"].as_str()
                                    == Some(&builder_machine().to_string())
                        })
                    })
            })
            .collect()
    }

    fn waiting_for_a_machine(report: &PassReport, issues: &[u64]) -> Vec<u64> {
        issues
            .iter()
            .copied()
            .filter(|issue| {
                waiting_reason(report, *issue)
                    .is_some_and(|reason| reason.starts_with("no machine can take it now"))
            })
            .collect()
    }

    #[test]
    fn several_passes_before_the_next_sample_place_four_runs_on_a_machine_of_four() {
        let mut rig = one_project();
        let mut last = None;
        for pass in 0..5 {
            for issue in READY.chunks(2).nth(pass).unwrap_or_default() {
                rig.hub.ready(*issue);
            }
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            last = Some(report);
        }
        let last = last.unwrap();
        let placed = placed_on_the_builder(&rig, &READY);
        assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
        assert_eq!(rig.claimed_issues().len(), 4, "{last:?}");
        let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
        assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
    }

    fn placed_as_on_the_day(rig: &Rig, issue: u64) {
        let run = RunId::new(REPO, issue, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = |step: String| Event::StepChanged { step };
        let workspace = uuid::Uuid::from_u128(0x5030_0000 + u128::from(issue));
        for event in [
            step(format!("approved {LABELED_AT}")),
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            step(format!("workspace-requested fac/{issue}-1")),
            step(format!("workspace-created {workspace}")),
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.hub.issue(issue, &["factory:triage"]);
        rig.hub
            .edit(issue, |issue| issue.assignees = vec![LOGIN.into()]);
    }

    fn placed_runs_as_on_the_day_and_several_passes(restarted: bool) {
        let mut rig = one_project();
        let (earlier, ready) = READY.split_at(2);
        for issue in earlier {
            placed_as_on_the_day(&rig, *issue);
        }
        for issue in ready {
            rig.hub.ready(*issue);
        }
        if restarted {
            seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
            assert_eq!(
                rig.book.lock().counted(&rig.view).get(&builder_machine()),
                Some(&2),
                "the seeded book holds the two runs on the builder"
            );
        }
        let mut last = None;
        for _ in 0..5 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            last = Some(report);
        }
        let last = last.unwrap();
        for issue in earlier {
            let events = rig
                .ledger
                .read(&RunId::new(REPO, *issue, 1).unwrap())
                .unwrap();
            assert!(
                events.iter().all(|e| e.event != "session_launched"),
                "no session of {issue} launched: {events:?}"
            );
        }
        let placed = placed_on_the_builder(&rig, &READY);
        assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
        assert_eq!(rig.claimed_issues().len(), 2, "{last:?}");
        let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
    }

    #[test]
    fn runs_placed_as_on_the_day_count_toward_the_limit_in_a_book_that_never_held_them() {
        placed_runs_as_on_the_day_and_several_passes(false);
    }

    #[test]
    fn runs_placed_as_on_the_day_count_toward_the_limit_after_a_restart() {
        placed_runs_as_on_the_day_and_several_passes(true);
    }

    #[test]
    fn a_placed_run_whose_session_the_samples_show_is_not_counted_twice() {
        use super::one_machine_s_session_limit_across_projects::{
            builder_at, builder_showing, session_5,
        };
        let mut rig = one_project();
        rig.shared.limits.insert(builder_machine(), limits(2));
        rig.worker.inner.on_start_session(Ok(session_5()));
        rig.view = builder_at(3, 0, true);
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(
            report
                .runs
                .iter()
                .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
            "{report:?}"
        );
        rig.view = builder_showing(5, 1, 4);
        rig.hub.ready(7);
        rig.hub.ready(9);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5, 7], "{report:?}");
        assert_eq!(waiting_for_a_machine(&report, &[9]), vec![9], "{report:?}");
    }
}

mod the_sweep_that_ends_part_way {
    use super::the_sweep_when_the_store_fails::{
        break_store_with, finished, fleet_with, workspace_of,
    };
    use super::*;

    #[test]
    fn is_swept_again_by_the_next_pass() {
        let mut rig = Rig::new();
        finished(&rig, 3);
        finished(&rig, 4);
        assert_eq!(rig.pass().failed, None);
        let swept = rig.memo.swept;
        assert!(swept.is_some());
        rig.view = fleet_with(&[3]);
        rig.clock.advance(STUCK_READ_EVERY);
        break_store_with(&rig, 3, "ALTER TABLE factory_records RENAME TO gone");
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert!(report.archived.contains(&workspace_of(3)), "{report:?}");
        assert_eq!(
            rig.memo.swept, swept,
            "a sweep that did not finish is not counted as done"
        );
    }

    fn finished_stuck(rig: &Rig, issue: u64) -> RunId {
        let run = rig.run_in(issue, 1, State::Stuck);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        run
    }

    #[test]
    fn a_sweep_that_stops_at_its_last_run_is_done_at_the_next_pass() {
        let mut rig = Rig::new();
        finished_stuck(&rig, 3);
        assert_eq!(rig.pass().failed, None);
        rig.view = fleet_with(&[3]);
        rig.hub.fail("issue view 3", usize::MAX);
        rig.clock.advance(STUCK_READ_EVERY);
        let first = rig.pass();
        assert!(first.failed.is_some(), "the sweep is due: {first:?}");
        let next = rig.pass();
        assert_eq!(next.failed, None, "it sweeps on after run 3: {next:?}");
        let after = rig.pass();
        assert_eq!(after.failed, None, "{after:?}");
        assert_eq!(rig.status().idle, None, "{:?}", rig.status());
    }

    #[test]
    fn a_sweep_that_fails_again_waits_for_the_next_stuck_read() {
        let mut rig = Rig::new();
        for issue in [3, 4, 5] {
            finished_stuck(&rig, issue);
        }
        assert_eq!(rig.pass().failed, None);
        rig.view = fleet_with(&[3, 4, 5]);
        for issue in [3, 4, 5] {
            rig.hub.fail(&format!("issue view {issue}"), usize::MAX);
        }
        rig.clock.advance(STUCK_READ_EVERY);
        let first = rig.pass();
        assert!(
            first.failed.is_some(),
            "the sweep stops at run 3: {first:?}"
        );
        let retry = rig.pass();
        assert!(
            retry.failed.is_some(),
            "the retry stops at run 4: {retry:?}"
        );
        let next = rig.pass();
        assert_eq!(
            next.failed, None,
            "the next sweep waits for STUCK_READ_EVERY: {next:?}"
        );
        assert_eq!(rig.status().idle, None, "{:?}", rig.status());
    }

    #[test]
    fn a_run_whose_sweep_always_fails_does_not_keep_the_runs_after_it_from_being_swept() {
        let mut rig = Rig::new();
        finished_stuck(&rig, 3);
        finished_stuck(&rig, 4);
        rig.hub.issue(4, &[]);
        assert_eq!(rig.pass().failed, None);
        rig.view = fleet_with(&[3, 4]);
        rig.hub.fail("issue view 3", usize::MAX);
        rig.clock.advance(STUCK_READ_EVERY);
        let first = rig.pass();
        assert!(
            first.failed.is_some(),
            "the sweep stops at run 3: {first:?}"
        );
        assert!(!first.archived.contains(&workspace_of(4)), "{first:?}");
        let next = rig.pass();
        assert_eq!(next.failed, None, "{next:?}");
        assert!(
            next.archived.contains(&workspace_of(4)),
            "the sweep goes on from run 4: {next:?}"
        );
        rig.clock.advance(STUCK_READ_EVERY);
        let again = rig.pass();
        assert!(
            again.failed.is_some(),
            "the next sweep tries run 3 again: {again:?}"
        );
    }
}

mod reads_on_a_change {
    use super::*;
    use crate::factory::github::SnapshotIssue;
    use crate::factory::runs::testing::issue_views;

    fn comment_reads(rig: &Rig, issue: u64) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| {
                args.iter()
                    .any(|a| a.contains(&format!("issues/{issue}/comments")))
            })
            .count()
    }

    #[test]
    fn an_unheld_building_issue_has_its_comments_read_again_when_it_changes() {
        let mut rig = Rig::new();
        rig.hub.issue(4, &["factory:building"]);
        rig.hub
            .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            4,
            LOGIN,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
        let foreign = vec![ForeignClaim {
            issue: 4,
            title: "Issue 4".into(),
            state: "building".into(),
        }];
        assert_eq!(rig.pass().foreign, foreign);
        assert_eq!(comment_reads(&rig, 4), 1);
        for _ in 0..10 {
            rig.clock.advance(Duration::from_secs(30));
            assert_eq!(rig.pass().foreign, foreign);
        }
        assert_eq!(comment_reads(&rig, 4), 1);
        rig.hub
            .edit(4, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(SNAPSHOT_EVERY);
        assert_eq!(rig.pass().foreign, foreign);
        assert_eq!(comment_reads(&rig, 4), 2);
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 2);
    }

    #[test]
    fn an_unheld_building_issue_has_its_comments_read_again_after_the_backstop() {
        let mut rig = Rig::new();
        rig.hub.issue(4, &["factory:building"]);
        rig.hub
            .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            4,
            LOGIN,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 1);
        rig.clock
            .advance(RUN_READS_BACKSTOP - Duration::from_secs(1));
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 1);
        rig.clock.advance(Duration::from_secs(1));
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 2);
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 2);
    }

    fn snapshot_with_issue_4(updated_at: Option<&str>) -> Arc<IssueSnapshot> {
        Arc::new(IssueSnapshot {
            read_at: Duration::ZERO,
            label_writes: 0,
            issues: updated_at
                .map(|updated_at| SnapshotIssue {
                    number: 4,
                    title: "Issue 4".into(),
                    body: String::new(),
                    updated_at: updated_at.into(),
                    author: None,
                    assignees: vec![],
                    labels: vec!["factory:building".into()],
                })
                .into_iter()
                .collect(),
            cut: false,
        })
    }

    #[test]
    fn a_claim_is_kept_only_for_an_issue_the_snapshot_holds() {
        let at = Duration::from_secs(30);
        let mut memo = Memo {
            snapshot: Some(snapshot_with_issue_4(Some("2026-10-04T10:00:00Z"))),
            ..Memo::default()
        };
        memo.keep_claim(4, &None, Duration::ZERO);
        assert_eq!(memo.kept_claim(4, at), Some(None));
        memo.snapshot = Some(snapshot_with_issue_4(None));
        assert_eq!(memo.kept_claim(4, at), None);
        memo.keep_claim(4, &None, at);
        assert!(!memo.claims.contains_key(&4));
        memo.snapshot = None;
        memo.keep_claim(4, &None, at);
        assert_eq!(memo.kept_claim(4, at), None);
        assert!(memo.claims.is_empty());
    }

    #[test]
    fn an_issue_that_leaves_the_listings_has_its_comments_read_again_when_it_is_back() {
        let mut rig = Rig::new();
        rig.hub.issue(4, &["factory:building"]);
        rig.hub
            .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            4,
            LOGIN,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 1);
        rig.hub
            .edit(4, |issue| issue.labels = vec!["factory:pr-open".into()]);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 1);
        rig.hub
            .edit(4, |issue| issue.labels = vec!["factory:building".into()]);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert_eq!(comment_reads(&rig, 4), 2);
    }

    #[test]
    fn a_building_run_whose_issue_is_in_the_snapshot_reads_no_issue_across_ten_passes() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        rig.run_in(5, 1, State::Building);
        for _ in 0..10 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            rig.clock.advance(Duration::from_secs(30));
        }
        assert_eq!(issue_views(&rig.hub.calls(), 5), 0, "{:?}", rig.hub.calls());
    }

    #[test]
    fn a_building_run_whose_issue_left_the_snapshot_reads_it_live() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Building);
        rig.pass();
        assert_eq!(issue_views(&rig.hub.calls(), 5), 0);
        rig.hub.edit(5, |i| i.closed = true);
        rig.clock.advance(SNAPSHOT_EVERY);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(issue_views(&rig.hub.calls(), 5), 1, "{:?}", rig.hub.calls());
        assert!(
            rig.ledger
                .read(&run)
                .unwrap()
                .iter()
                .any(|e| e.event == "finished"),
            "{report:?}"
        );
    }

    fn text_and_activity_reads(rig: &Rig) -> (usize, usize) {
        let calls = rig.hub.calls();
        let timeline = calls
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
            .count();
        let activity = calls
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
            .count();
        (timeline, activity)
    }

    #[test]
    fn a_building_runs_text_and_activity_reads_are_kept_across_passes_until_its_issue_changes() {
        let mut rig = Rig::new();
        let run = super::following_a_building_run::building_with_report(&mut rig);
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: "turn-read 1".into(),
                },
                &Cause::new(CauseStep::Advance, "test"),
            )
            .unwrap();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            text_and_activity_reads(&rig),
            (1, 1),
            "{:?}",
            rig.hub.calls()
        );
        for _ in 0..10 {
            rig.clock.advance(Duration::from_secs(30));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }
        assert_eq!(
            text_and_activity_reads(&rig),
            (1, 1),
            "{:?}",
            rig.hub.calls()
        );
        rig.hub
            .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert_eq!(
            text_and_activity_reads(&rig),
            (2, 2),
            "{:?}",
            rig.hub.calls()
        );
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert_eq!(
            text_and_activity_reads(&rig),
            (2, 2),
            "{:?}",
            rig.hub.calls()
        );
        assert!(rig.memo.reads.lock().unwrap().holds_run(&run));
        rig.hub.edit(5, |issue| issue.closed = true);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert!(
            rig.ledger
                .read(&run)
                .unwrap()
                .iter()
                .any(|e| e.event == "finished")
        );
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert!(!rig.memo.reads.lock().unwrap().holds_run(&run));
    }
}

mod the_snapshot {
    use super::the_held_up_runs_of_the_status::held_up_run;
    use super::*;
    use crate::factory::github::Tracker;
    use crate::factory::github::read::snapshot_labels;
    use crate::factory::pass::testing::is_search;

    fn searches(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| is_search(args))
            .count()
    }

    fn listings(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
            .count()
    }

    #[test]
    fn a_pass_with_no_snapshot_sends_one_search_naming_every_factory_label_and_no_listing() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(searches(&rig), 1, "{:?}", rig.hub.calls());
        assert_eq!(listings(&rig), 0, "{:?}", rig.hub.calls());
        let search = rig
            .hub
            .calls()
            .into_iter()
            .find(|args| is_search(args))
            .unwrap();
        let labels = snapshot_labels();
        assert_eq!(
            labels,
            "factory:ready,factory:triage,factory:needs-info,factory:building,factory:pr-open,factory:stuck,factory:proposed"
        );
        assert!(
            search
                .iter()
                .any(|arg| arg.contains(&format!("label:{labels}"))),
            "{search:?}"
        );
        assert!(rig.memo.snapshot.is_some());
    }

    #[test]
    fn with_poll_seconds_at_30_every_other_pass_searches() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.poll_seconds = 30);
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.pass();
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert_eq!(searches(&rig), 1);
        rig.clock.advance(Duration::from_secs(30));
        rig.pass();
        assert_eq!(searches(&rig), 2);
        assert_eq!(SNAPSHOT_EVERY, Duration::from_secs(60));
    }

    #[test]
    fn a_ready_issue_is_offered_to_the_claims_a_triage_one_to_steps_3_and_4_and_one_with_both_to_both()
     {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.hub.issue(6, &["factory:triage"]);
        rig.hub
            .issue(7, &["factory:ready", "factory:triage", "postponed"]);
        for n in [6, 7] {
            rig.hub.comment_as(
                n,
                LOGIN,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let waiting: Vec<u64> = report.waiting.iter().map(|w| w.issue).collect();
        assert_eq!(waiting, vec![5, 7], "{report:?}");
        let foreign: Vec<u64> = report.foreign.iter().map(|c| c.issue).collect();
        assert_eq!(foreign, vec![6, 7], "{report:?}");
    }

    #[test]
    fn a_label_write_makes_the_next_pass_search_and_a_comment_or_a_refused_edit_does_not() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info"]);
        rig.pass();
        assert_eq!(searches(&rig), 1);
        rig.pass();
        assert_eq!(searches(&rig), 1, "nothing moved");
        rig.tracker.post_comment(REPO, 5, "a note").unwrap();
        rig.pass();
        assert_eq!(searches(&rig), 1, "a comment does not move it");
        rig.hub.fail("issue edit", 1);
        rig.tracker.set_state(REPO, 5, State::Stuck).unwrap_err();
        rig.pass();
        assert_eq!(searches(&rig), 1, "a refused edit does not move it");
        rig.tracker.set_state(REPO, 5, State::Stuck).unwrap();
        rig.pass();
        assert_eq!(searches(&rig), 2, "a label write does");
        rig.pass();
        assert_eq!(searches(&rig), 2);
    }

    #[test]
    fn a_claim_the_pass_makes_moves_a_label_so_the_next_pass_searches() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        rig.pass();
        assert_eq!(searches(&rig), 2);
    }

    #[test]
    fn a_two_page_answer_is_one_refresh() {
        let mut rig = Rig::new();
        for n in 1..=150 {
            rig.hub.issue(n, &["factory:needs-info"]);
        }
        rig.hub.issue(151, &["factory:ready", "postponed"]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(searches(&rig), 2, "two pages");
        assert!(waiting_reason(&report, 151).is_some(), "{report:?}");
        rig.pass();
        assert_eq!(searches(&rig), 2, "one refresh, read once");
    }

    #[test]
    fn issues_past_the_limit_in_one_state_cut_that_state_and_no_other() {
        let mut rig = Rig::new();
        for n in 1..=201 {
            rig.hub.issue(n, &["factory:stuck"]);
        }
        rig.hub.ready(300);
        rig.pass();
        let snapshot = rig.memo.snapshot.as_ref().unwrap();
        assert!(snapshot.listing(State::Stuck).cut);
        assert_eq!(snapshot.listing(State::Stuck).items.len(), 200);
        assert!(!snapshot.listing(State::Ready).cut);
        assert_eq!(rig.claimed_issues(), vec![300]);
    }

    #[test]
    fn a_failed_refresh_keeps_the_old_snapshot_and_ends_the_pass() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:ready", "postponed"]);
        rig.pass();
        let kept = rig.memo.snapshot.clone().unwrap();
        rig.clock.advance(Duration::from_secs(121));
        rig.hub.ready(6);
        rig.hub.fail("search(type: ISSUE", 1);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(rig.memo.snapshot.as_ref(), Some(&kept));
        assert_eq!(searches(&rig), 2);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6]);
    }

    struct Jumps {
        hub: Arc<Hub>,
        clock: Arc<FakeClock>,
        needle: &'static str,
        by: Duration,
        jumped: AtomicBool,
    }

    impl crate::factory::github::Gh for Jumps {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if args.join(" ").contains(self.needle) && !self.jumped.swap(true, Ordering::SeqCst) {
                self.clock.advance(self.by);
            }
            self.hub.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    fn claims_with_a_snapshot_aged(by: Duration) -> (Rig, PassReport) {
        let mut rig = Rig::new();
        rig.hub.issue(4, &["factory:triage"]);
        rig.hub.ready(5);
        let jumps = Jumps {
            hub: rig.hub.clone(),
            clock: rig.clock.clone(),
            needle: "issues/4/comments",
            by,
            jumped: AtomicBool::new(false),
        };
        rig.tracker = Hiding::new(Arc::new(jumps), Arc::new(|text: &str| text.to_string()));
        let report = rig.pass();
        (rig, report)
    }

    #[test]
    fn a_snapshot_more_than_two_minutes_old_starts_no_claim() {
        let (rig, report) = claims_with_a_snapshot_aged(Duration::from_secs(121));
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{:?}", rig.hub.writes());
        assert!(report.claimed.is_empty());
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(STALE_SNAPSHOT),
            "{report:?}"
        );
        assert_eq!(searches(&rig), 1);
    }

    #[test]
    fn a_snapshot_two_minutes_old_still_claims() {
        let (rig, report) = claims_with_a_snapshot_aged(SNAPSHOT_CLAIM_AGE);
        assert_eq!(SNAPSHOT_CLAIM_AGE, Duration::from_secs(120));
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5]);
    }

    #[test]
    fn the_stuck_and_needs_info_labels_are_read_from_the_snapshot() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        rig.hub.issue(6, &["factory:needs-info"]);
        held_up_run(&rig, 5, 1, State::Stuck, "no");
        held_up_run(&rig, 6, 1, State::NeedsInfo, "which?");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().held_up.len(), 2);
        assert_eq!(searches(&rig), 1);
        assert_eq!(listings(&rig), 0);
    }
}

mod relay_claims {
    use super::*;
    use foundry_proto::factory::{HostKind, HostSettings, TurnMode, VimsSettings};

    fn with_relay(relay: bool) -> SharedSettings {
        let mut shared = SharedSettings::default();
        shared.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                relay,
                login: "tomkaczocha".into(),
                ..VimsSettings::default()
            }),
        );
        shared
    }

    #[test]
    fn a_pass_on_a_vims_project_with_relay_on_claims_on_the_relay() {
        let mut rig = Rig::new();
        rig.shared.host = with_relay(true).host;
        super::overflow::overflowing(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{:?}", rig.hub.writes());
        let run = RunId::new(REPO, 5, 1).unwrap();
        let marker = format!("<!-- foundry:claim {run} vims relay -->");
        assert!(
            rig.hub.writes().iter().any(|w| w.contains(&marker)),
            "{:?}",
            rig.hub.writes()
        );
        assert_eq!(
            crate::factory::runs::turn_mode(&rig.ledger.read(&run).unwrap()),
            TurnMode::Relay
        );
    }

    #[test]
    fn a_claim_on_vims_takes_relay_while_relay_is_on() {
        assert_eq!(
            claim_mode(&with_relay(true), Some(HostKind::Vims)),
            TurnMode::Relay
        );
    }

    #[test]
    fn a_claim_is_headless_with_relay_off_left_out_or_on_the_fleet() {
        assert_eq!(
            claim_mode(&with_relay(false), Some(HostKind::Vims)),
            TurnMode::Headless
        );
        assert_eq!(
            claim_mode(&SharedSettings::default(), Some(HostKind::Vims)),
            TurnMode::Headless
        );
        assert_eq!(claim_mode(&with_relay(true), None), TurnMode::Headless);
    }
}

mod a_busy_hour {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;
    use crate::factory::github::gh::testing::{WALL0, fake_gh};
    use crate::factory::github::{Budget, Budgets, GhCli, LoginBudget, budget_of};
    use crate::factory::pass::testing::is_search;
    use crate::factory::runs::testing::{any_issue_views, issue_views, pull_views};

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    const BOUND: u64 = 500;

    const UPDATE_CHECKS: u64 = 42;

    const SEARCH_PAGE_COST: u64 = 2;

    const POLL: Duration = Duration::from_secs(30);

    const HOUR: Duration = Duration::from_secs(3600);

    const MAX_RUNS: u32 = 11;

    const SESSIONS: u32 = 10;

    const BLOCKER: u64 = 1;

    const CHANGING: u64 = 200;

    const PR_OPEN: u64 = 300;

    const PR_READS: usize = 12;
    const BACKSTOP_READS: usize = 2;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Ready {
        Text,
        Link,
        Clear,
    }

    struct Counted {
        hub: Arc<Hub>,
        gh: Arc<GhCli>,
        dir: PathBuf,
    }

    fn printing_gh(dir: &Path) -> PathBuf {
        fake_gh(
            dir,
            r#"d=$(dirname "$0")
if [ -f "$d/failed" ]; then cat "$d/answer" >&2; exit 1; fi
cat "$d/answer""#,
        )
    }

    fn priced(answer: &str) -> String {
        let mut value: Value = serde_json::from_str(answer).unwrap();
        value["data"]["rateLimit"] = json!({
            "cost": SEARCH_PAGE_COST,
            "remaining": 4000,
            "limit": 5000,
            "resetAt": "2026-11-28T12:00:00Z",
        });
        value.to_string()
    }

    impl crate::factory::github::Gh for Counted {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let answer = self.hub.gh(args);
            if budget_of(args) != Budget::Graphql {
                return answer;
            }
            let failed = self.dir.join("failed");
            let printed = match &answer {
                Ok(stdout) if is_search(args) => priced(stdout),
                Ok(stdout) => stdout.clone(),
                Err(error) => error.to_string(),
            };
            fs::write(self.dir.join("answer"), &printed).unwrap();
            if answer.is_err() {
                fs::write(&failed, "").unwrap();
            } else {
                let _ = fs::remove_file(&failed);
            }
            let counted = self.gh.gh(args);
            answer.and(counted)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.hub, repo)
        }
    }

    fn graphql_points(budget: &Mutex<LoginBudget>, searches: u64) -> u64 {
        let budget = budget.lock().unwrap();
        let calls: u64 = budget
            .counts
            .iter()
            .filter(|((kind, _), _)| *kind == Budget::Graphql)
            .map(|(_, n)| *n)
            .sum();
        budget.points + calls - searches
    }

    fn spent(budget: &Mutex<LoginBudget>) -> String {
        let budget = budget.lock().unwrap();
        format!(
            "{} points from rateLimit; {:?}",
            budget.points, budget.counts
        )
    }

    fn project(n: u128) -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x7100 + n))
    }

    fn view_of(rig: &Rig, building: &[u64]) -> StoreView {
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), SESSIONS))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            );
        for n in building {
            let (workspace, session) = ids_of(*n);
            view = view
                .workspace(
                    workspace_record(builder_machine(), workspace, &format!("fac/{n}-1"))
                        .with(|w| w.project = rig.project.id),
                )
                .session(
                    session_record(builder_machine(), session, workspace, SessionState::Idle)
                        .at(2)
                        .with(|s| {
                            s.terminal =
                                TerminalId(uuid::Uuid::from_u128(0x5_0000 + u128::from(*n)))
                        }),
                )
                .turn(SessionTurn {
                    session,
                    workspace,
                    project: rig.project.id,
                    turn: 1,
                    prompts: 1,
                    question: false,
                });
        }
        view.build()
    }

    fn ids_of(n: u64) -> (WorkspaceId, SessionId) {
        let n = u128::from(n);
        (
            WorkspaceId(uuid::Uuid::from_u128(0x3_0000 + n)),
            SessionId(uuid::Uuid::from_u128(0x4_0000 + n)),
        )
    }

    fn building_run(rig: &Rig, issue: u64) {
        let run = rig.run_in(issue, 1, State::Building);
        let (workspace, session) = ids_of(issue);
        let write = |event: Event| {
            rig.ledger
                .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        };
        write(Event::StepChanged {
            step: format!("workspace-created {workspace}"),
        });
        write(Event::SessionLaunched {
            thread_id: session.to_string(),
            worktree: None,
            branch: Some(format!("fac/{issue}-1")),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some(format!("Issue {issue}")),
        });
        write(Event::StepChanged {
            step: "turn-read 1".into(),
        });
        rig.hub.issue(issue, &["factory:building"]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    }

    struct Fleet {
        rigs: Vec<Rig>,
        budget: Arc<Mutex<LoginBudget>>,
        clock: Arc<FakeClock>,
        ready: Vec<Vec<(u64, Ready)>>,
        building: Vec<Vec<u64>>,
        _dir: tempfile::TempDir,
    }

    impl Fleet {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let program = printing_gh(dir.path());
            let clock = Arc::new(FakeClock::new());
            let budget = Budgets::default().of(LOGIN);
            let gh = Arc::new(
                GhCli::new(LOGIN, TOKEN, clock.clone(), budget.clone())
                    .with_program(program)
                    .with_wall(Arc::new(|| WALL0)),
            );
            let book = Arc::new(Book::default());
            let mut rigs = Vec::new();
            let mut ready = Vec::new();
            for p in 0..3u64 {
                let mut rig = Rig::new();
                let id = project(u128::from(p));
                let settings = rig.shared.project_factory.remove(&project_id()).unwrap();
                rig.shared.project_factory.insert(id, settings);
                rig.project.id = id;
                rig.shared
                    .limits
                    .insert(builder_machine(), limits(SESSIONS));
                rig.fleet_settings(|f| {
                    f.max_runs = MAX_RUNS;
                    f.poll_seconds = 30;
                });
                rig.book = book.clone();
                rig.clock = clock.clone();
                let counted = Counted {
                    hub: rig.hub.clone(),
                    gh: gh.clone(),
                    dir: dir.path().to_path_buf(),
                };
                rig.tracker =
                    Hiding::new(Arc::new(counted), Arc::new(|text: &str| text.to_string()));
                rig.hub.issue(BLOCKER, &[]);
                rigs.push(rig);
                ready.push(Vec::new());
            }
            for i in 0..44u64 {
                let p = usize::try_from(i % 3).unwrap();
                let n = 100 + i;
                let kind = match i {
                    0..10 => Ready::Text,
                    10..15 => Ready::Link,
                    _ => Ready::Clear,
                };
                let hub = &rigs[p].hub;
                hub.ready(n);
                match kind {
                    Ready::Text => hub.edit(n, |issue| {
                        issue.body = format!("Do it.\n\n## Depends on\n\n- #{BLOCKER}\n");
                    }),
                    Ready::Link => hub.edit(n, |issue| issue.linked = vec![BLOCKER]),
                    Ready::Clear => {}
                }
                ready[p].push((n, kind));
            }
            let mut building: Vec<Vec<u64>> = vec![Vec::new(); 3];
            for j in 0..10u64 {
                building[usize::try_from(j % 3).unwrap()].push(CHANGING + j);
            }
            for (rig, building) in rigs.iter_mut().zip(&building) {
                for n in building {
                    building_run(rig, *n);
                }
                rig.view = view_of(rig, building);
            }
            stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::reviewed_pr_open(
                &mut rigs[0],
                PR_OPEN,
            );
            Self {
                rigs,
                budget,
                clock,
                ready,
                building,
                _dir: dir,
            }
        }

        fn hour(&mut self, mut between: impl FnMut(&Fleet, Duration)) -> Vec<PassReport> {
            let mut last = Vec::new();
            let mut at = Duration::ZERO;
            while at < HOUR {
                between(self, at);
                last.clear();
                for rig in &mut self.rigs {
                    let report = rig.pass();
                    assert_eq!(report.failed, None, "at {at:?}: {report:?}");
                    assert!(report.claimed.is_empty(), "at {at:?}: {report:?}");
                    last.push(report);
                }
                self.clock.advance(POLL);
                at += POLL;
            }
            last
        }

        fn total(&self, last: &[PassReport], changed: Option<u64>) -> u64 {
            for (p, rig) in self.rigs.iter().enumerate() {
                let calls = rig.hub.calls();
                let listings: Vec<&Vec<String>> = calls
                    .iter()
                    .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
                    .collect();
                assert!(listings.is_empty(), "project {p} listed: {listings:?}");
                assert_eq!(
                    issue_views(&calls, BLOCKER),
                    0,
                    "project {p} read a blocker with gh issue view"
                );
                assert_eq!(any_issue_views(&calls), 0, "project {p} ran gh issue view");
                assert_eq!(calls.iter().filter(|args| is_search(args)).count(), 60);
                let pr_reads = if p == 0 { PR_READS } else { 0 };
                assert_eq!(pull_views(&calls), pr_reads, "project {p}");
                for n in &self.building[p] {
                    let reads = run_reads(rig, *n);
                    if changed == Some(*n) {
                        assert!(
                            reads.0 > BACKSTOP_READS && reads.1 > BACKSTOP_READS,
                            "#{n}: {reads:?}"
                        );
                    } else {
                        assert_eq!(reads, (BACKSTOP_READS, BACKSTOP_READS), "#{n}");
                    }
                }
                for (n, kind) in &self.ready[p] {
                    let reason = waiting_reason(&last[p], *n).unwrap_or_default();
                    match kind {
                        Ready::Text => assert!(reason.contains("Depends on"), "#{n}: {reason}"),
                        Ready::Link => {
                            assert!(
                                reason.starts_with(&format!("blocked by #{BLOCKER}")),
                                "#{n}: {reason}"
                            );
                            assert!(!reason.contains("Depends on"), "#{n}: {reason}");
                        }
                        Ready::Clear => assert!(
                            reason.starts_with("no machine can take it now")
                                || reason.starts_with("waiting behind"),
                            "#{n}: {reason}"
                        ),
                    }
                }
            }
            assert_eq!(self.rigs[0].book.runs_free(MAX_RUNS), 1);
            let searches = 3 * 60;
            let points = self.budget.lock().unwrap().points;
            assert_eq!(
                points,
                searches * SEARCH_PAGE_COST,
                "{}",
                spent(&self.budget)
            );
            graphql_points(&self.budget, searches) + UPDATE_CHECKS
        }
    }

    fn run_reads(rig: &Rig, issue: u64) -> (usize, usize) {
        let calls = rig.hub.calls();
        let timeline = calls
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
            .filter(|args| Hub::number_arg(args) == Some(issue))
            .count();
        let comments = format!("issues/{issue}/comments?since=");
        let activity = calls
            .iter()
            .filter(|args| args.iter().any(|a| a.contains(&comments)))
            .count();
        (timeline, activity)
    }

    #[test]
    fn an_hour_with_no_issue_changing_spends_under_500_graphql_points() {
        let mut fleet = Fleet::new();
        let last = fleet.hour(|_, _| {});
        let total = fleet.total(&last, None);
        for rig in &fleet.rigs {
            assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
        }
        assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
    }

    #[test]
    fn an_hour_with_one_building_issue_changing_every_ten_minutes_spends_under_500_points() {
        let mut fleet = Fleet::new();
        let mut changes = 0;
        let last = fleet.hour(|fleet, at| {
            if at > Duration::ZERO && at.as_secs() % 600 == 0 {
                changes += 1;
                let minute = at.as_secs() / 60;
                fleet.rigs[0].hub.edit(CHANGING, |issue| {
                    issue.updated_at = format!("2026-10-04T11:{minute:02}:00Z");
                });
            }
        });
        assert_eq!(changes, 5);
        let total = fleet.total(&last, Some(CHANGING));
        assert_eq!(
            run_reads(&fleet.rigs[0], CHANGING),
            (1 + changes, 1 + changes)
        );
        assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
    }
}

mod a_run_the_stuck_path_ends {
    use super::*;
    use crate::factory::runs::testing::issue_views;

    fn stop_asked_for(rig: &Rig) -> RunId {
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        let run = rig.run_in(5, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::StopRequested {
                    by: "operator".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        run
    }

    fn said_once(report: &PassReport, run: &RunId) -> String {
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, said)| said)
            .collect();
        assert_eq!(said.len(), 1, "{report:?}");
        said[0].clone()
    }

    fn outcome_of(rig: &Rig, run: &RunId) -> serde_json::Value {
        let finished = rig.ledger.read(run).unwrap().pop().unwrap();
        assert_eq!(finished.event, "finished");
        finished.data
    }

    #[test]
    fn a_run_that_goes_stuck_is_said_to_be_stuck() {
        let mut rig = Rig::new();
        let run = stop_asked_for(&rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_once(&report, &run), "stuck: stopped by hand");
        assert_eq!(outcome_of(&rig, &run)["outcome"], "stuck");
        assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
    }

    #[test]
    fn a_run_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned() {
        let mut rig = Rig::new();
        let run = stop_asked_for(&rig);
        rig.hub.close_after("issue view 5", 1, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_once(&report, &run), "stop: Abandoned");
        assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
        let finished = outcome_of(&rig, &run);
        assert_eq!(finished["outcome"], "stuck");
        assert!(rig.hub.labels(5).iter().all(|l| l != "factory:stuck"));
    }

    #[test]
    fn a_run_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended() {
        let mut rig = Rig::new();
        let run = stop_asked_for(&rig);
        rig.ledger
            .write(
                &run,
                &Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        {
            let mut hub = rig.hub.lock();
            hub.pulls.insert(12, "fac/5-1".into());
            hub.merged.insert(12);
        }
        rig.hub.close_after("issue view 5", 1, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_once(&report, &run), "stop: Ended");
        assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
        assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
    }

    fn past_its_time_limit(rig: &mut Rig) -> RunId {
        use crate::wall::system_ms;
        const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
        let run = super::following_a_building_run::building_with_report(rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        rig.ledger
            .write(
                &run,
                &Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        run
    }

    #[test]
    fn a_run_past_its_time_limit_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned()
     {
        let mut rig = Rig::new();
        let run = past_its_time_limit(&mut rig);
        rig.hub.close_after("issue view 5", 1, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_once(&report, &run), "limit: Abandoned");
        assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
        let finished = rig.ledger.read(&run).unwrap().pop().unwrap();
        assert_eq!(finished.event, "finished");
        assert_eq!(finished.data["outcome"], "stuck");
        assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
    }

    #[test]
    fn a_run_past_its_time_limit_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended()
     {
        let mut rig = Rig::new();
        let run = past_its_time_limit(&mut rig);
        rig.hub.lock().merged.insert(12);
        rig.hub.close_after("issue view 5", 1, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_once(&report, &run), "limit: Ended");
        assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
        assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
    }
}

mod a_session_that_failed_at_launch {
    use std::time::Duration;

    use super::*;
    use crate::factory::runs::progress::UNREACHABLE_FOR;

    fn workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x614))
    }

    fn session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x6140))
    }

    fn stranded(rig: &mut Rig) -> RunId {
        let run = RunId::new(REPO, 5, 1).unwrap();
        let start = Cause::new(CauseStep::Start, "test");
        let write = |event: Event, cause: &Cause| {
            rig.ledger.write(&run, &event, cause).unwrap();
        };
        let step = |text: String| Event::StepChanged { step: text };
        write(step(format!("approved {LABELED_AT}")), &start);
        write(
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            &start,
        );
        write(
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            &start,
        );
        write(step("launch-model opus".into()), &start);
        write(step("workspace-requested fac/5-1".into()), &start);
        write(step(format!("workspace-created {}", workspace())), &start);
        write(step("approval-rechecked".into()), &start);
        write(step("launch-sending".into()), &start);
        write(
            Event::SessionLaunched {
                thread_id: session().to_string(),
                worktree: Some(workspace().to_string()),
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Issue 5".into()),
            },
            &start,
        );
        write(
            Event::StateChanged {
                from: State::Triage,
                to: State::Building,
            },
            &Cause::new(CauseStep::Start, "session-started"),
        );
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(
                workspace_record(builder_machine(), workspace(), "fac/5-1")
                    .at(4)
                    .gone(),
            )
            .session(
                session_record(
                    builder_machine(),
                    session(),
                    workspace(),
                    SessionState::Failed,
                )
                .at(3),
            )
            .build();
        rig.hub.issue(5, &["factory:building"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        run
    }

    fn holding(rig: &Rig, run: &RunId) -> bool {
        rig.ledger
            .runs(REPO)
            .unwrap()
            .iter()
            .any(|info| info.id == *run && holds_slot(info))
    }

    fn finished(rig: &Rig, run: &RunId) -> bool {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .any(|event| event.event == "finished")
    }

    fn stuck_code(rig: &Rig, run: &RunId) -> Option<serde_json::Value> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .find(|event| event.event == "stuck")
            .and_then(|event| event.cause)
            .map(|cause| cause["reason"].clone())
    }

    fn passes(rig: &mut Rig, run: &RunId) -> Vec<String> {
        let mut said = Vec::new();
        let mut waited = Duration::ZERO;
        loop {
            let report = rig.pass();
            said.extend(
                report
                    .runs
                    .iter()
                    .filter(|(r, _)| r == run)
                    .map(|(_, s)| s.clone()),
            );
            if finished(rig, run) || waited >= UNREACHABLE_FOR {
                return said;
            }
            rig.clock.advance(Duration::from_secs(60));
            waited += Duration::from_secs(60);
        }
    }

    #[test]
    fn goes_stuck_within_15_minutes_whatever_the_probe_answers_and_lets_its_slot_go() {
        let answers: [(&str, Option<WorkerError>); 4] = [
            ("a turn the owner has", None),
            (
                "never written",
                Some(WorkerError::NotWritten("turn 1 will not be written".into())),
            ),
            (
                "failed",
                Some(WorkerError::Failed(
                    "the owner runs an older Foundry".into(),
                )),
            ),
            (
                "unreachable",
                Some(WorkerError::Unreachable("timed out".into())),
            ),
        ];
        for (case, answer) in answers {
            let mut rig = Rig::new();
            let run = stranded(&mut rig);
            assert!(holding(&rig, &run), "{case}");
            for _ in 0..=UNREACHABLE_FOR.as_secs() / 60 + 1 {
                rig.worker.inner.on_turn(match &answer {
                    None => Ok(TurnText {
                        message: String::new(),
                        question: None,
                        api_error: None,
                    }),
                    Some(error) => Err(error.clone()),
                });
            }
            let said = passes(&mut rig, &run);
            assert!(finished(&rig, &run), "{case}: {said:?}");
            assert!(!holding(&rig, &run), "{case}: {said:?}");
            assert_eq!(
                stuck_code(&rig, &run),
                Some(serde_json::Value::from("session-failed-at-launch")),
                "{case}: {said:?}"
            );
            assert_eq!(rig.hub.labels(5), ["factory:stuck"], "{case}");
            assert!(
                !rig.ledger
                    .read(&run)
                    .unwrap()
                    .iter()
                    .any(|event| event.event == "session_interrupted"),
                "{case}: no resume is spent"
            );
        }
    }
}

mod which_step_acts {
    use std::time::Duration;

    use super::a_reported_pull_request_cut_off_at_work::gated;
    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::messages::TIME_LIMIT;
    use crate::factory::runs::progress::UNREACHABLE_FOR;
    use crate::wall::system_ms;

    const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;

    struct Acted {
        said: String,
        written: Vec<String>,
    }

    fn acted(rig: &mut Rig, run: &RunId) -> Acted {
        let before = rig.ledger.read(run).unwrap().len();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = report
            .runs
            .iter()
            .find(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"));
        let written = rig.ledger.read(run).unwrap()[before..]
            .iter()
            .map(|event| match event.data["step"].as_str() {
                Some(step) => format!(
                    "{} {}",
                    event.event,
                    step.split_whitespace().next().unwrap_or_default()
                ),
                None => event.event.clone(),
            })
            .collect();
        Acted { said, written }
    }

    fn write(rig: &Rig, run: &RunId, event: Event) {
        rig.ledger
            .write(run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn step(rig: &Rig, run: &RunId, text: &str) {
        write(rig, run, Event::StepChanged { step: text.into() });
    }

    fn launched(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            Event::SessionLaunched {
                thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                worktree: None,
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
    }

    fn live(rig: &Rig, issue: u64, state: State) -> RunId {
        let run = rig.run_in(issue, 1, state);
        rig.hub.issue(issue, &[state.label()]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        run
    }

    fn two_hours_ago(rig: &mut Rig, make: impl FnOnce(&mut Rig) -> RunId) -> RunId {
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
        let run = make(rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        run
    }

    fn cut_off(rig: &mut Rig, span: Duration) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        rig.view = StoreView::builder()
            .online(me())
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .workspace(workspace_record(
                builder_machine(),
                WorkspaceId(uuid::Uuid::from_u128(0x6a7)),
                "fac/5-1-g1",
            ))
            .session(
                session_record(
                    builder_machine(),
                    session,
                    workspace,
                    SessionState::Unreachable,
                )
                .at(3),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 2,
                question: false,
            })
            .unreachable(builder_machine(), span)
            .build();
    }

    fn reported(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        run
    }

    fn stop_asked_for(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
    }

    fn acts(rig: &mut Rig, run: &RunId, said: &str, written: &[&str]) {
        let acted = acted(rig, run);
        assert!(
            acted.said.starts_with(said),
            "said {:?}, not {said:?}",
            acted.said
        );
        assert_eq!(acted.written, written, "said {:?}", acted.said);
    }

    fn gate_requested_at_a_host(rig: &mut Rig) -> RunId {
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        let run = building_with_report(rig);
        let sha = "1111111111111111111111111111111111111111";
        write(
            rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(rig, &run, &format!("gate-requested 1 1 {sha} {sha} vims"));
        run
    }

    fn interrupted_with_its_resume_owed(rig: &mut Rig, pr_reported: bool) -> RunId {
        let run = if pr_reported {
            gated(rig)
        } else {
            building_with_report(rig)
        };
        cut_off(rig, UNREACHABLE_FOR);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.view = fleet();
        run
    }

    fn a_gate_made_on_the_builder(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(
            rig,
            run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
        );
        step(
            rig,
            run,
            &format!(
                "gate-created 1 {}",
                WorkspaceId(uuid::Uuid::from_u128(0x6a7))
            ),
        );
        write(
            rig,
            run,
            Event::GateCheckout {
                attempt: 1,
                dir: "fac/5-1-g1".into(),
                sha: SHA.into(),
                base_sha: SHA.into(),
            },
        );
    }

    const STUCK_PATH: [&str; 5] = [
        "step_changed stuck-stop",
        "step_changed stuck-commenting",
        "stuck",
        "state_changed",
        "finished",
    ];

    #[test]
    fn a_gate_in_flight_the_resume_step_does_not_take_is_the_gate_s() {
        let mut rig = Rig::new();
        let run = gated(&mut rig);
        acts(&mut rig, &run, "gate: ", &["step_changed gate-unseen"]);
    }

    #[test]
    fn a_gate_in_flight_whose_session_s_machine_is_cut_off_for_15_minutes_is_the_resume_s() {
        let mut rig = Rig::new();
        let run = gated(&mut rig);
        cut_off(&mut rig, UNREACHABLE_FOR);
        acts(
            &mut rig,
            &run,
            "resume: ",
            &[
                "step_changed gate-could-not-run",
                "session_interrupted",
                "step_changed resume-archiving",
                "step_changed resume-archive-asked",
            ],
        );
    }

    #[test]
    fn a_gate_at_a_host_not_yet_made_past_the_time_limit_is_stuck_for_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_requested_at_a_host);
        rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
            "the build workspace's pause is under way".into(),
        )));
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    }

    fn gate_session_open(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        let sha = "1111111111111111111111111111111111111111";
        write(
            rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(rig, &run, &format!("ci-waiting 1 {sha} 1 0 main"));
        step(
            rig,
            &run,
            &format!("gate-session-requested 1 1 {sha} {sha} {}", me()),
        );
        step(
            rig,
            &run,
            &format!(
                "gate-created 1 {}",
                WorkspaceId(uuid::Uuid::from_u128(0x6a7)).0
            ),
        );
        step(
            rig,
            &run,
            &format!(
                "gate-session-started 1 {}",
                SessionId(uuid::Uuid::from_u128(0x6e1))
            ),
        );
        gate_session_shown(rig, Some(SessionState::Working));
        run
    }

    fn gate_session_shown(rig: &mut Rig, state: Option<SessionState>) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let gate = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .workspace(workspace_record(me(), gate, "fac/5-1-g1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(2),
            );
        if let Some(state) = state {
            view = view.session(session_record(
                me(),
                SessionId(uuid::Uuid::from_u128(0x6e1)),
                gate,
                state,
            ));
        }
        rig.view = view
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            })
            .build();
    }

    fn gate_session_ends(rig: &Rig) -> usize {
        rig.worker
            .inner
            .calls()
            .iter()
            .filter(|call| {
                **call
                    == Call::EndSessions {
                        workspace: WorkspaceId(uuid::Uuid::from_u128(0x6a7)),
                    }
            })
            .count()
    }

    #[test]
    fn a_gate_session_open_past_the_time_limit_is_stuck_for_the_time_limit_and_keeps_its_workspace()
    {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_session_open);
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
        let archived: Vec<_> = rig
            .worker
            .inner
            .calls()
            .into_iter()
            .filter(|call| matches!(call, Call::Archive { .. }))
            .collect();
        assert!(
            archived
                .iter()
                .all(|call| !matches!(call, Call::Archive { workspace } if *workspace == WorkspaceId(uuid::Uuid::from_u128(0x6a7)))),
            "{archived:?}"
        );
        assert_eq!(gate_session_ends(&rig), 1);
    }

    #[test]
    fn a_gate_session_end_that_fails_at_the_time_limit_is_asked_again_before_the_run_is_stuck() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_session_open);
        rig.worker
            .inner
            .on_end_sessions(Err(WorkerError::Unreachable("away".into())));
        let report = rig.pass();
        assert_eq!(gate_session_ends(&rig), 1);
        assert!(
            rig.ledger
                .read(&run)
                .unwrap()
                .iter()
                .all(|event| event.event != "finished"),
            "{report:?}"
        );
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
        assert_eq!(gate_session_ends(&rig), 2);
    }

    #[test]
    fn a_gate_session_on_an_unreachable_machine_does_not_hold_up_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_session_open);
        gate_session_shown(&mut rig, Some(SessionState::Unreachable));
        rig.worker
            .inner
            .on_end_sessions(Err(WorkerError::Unreachable("away".into())));
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
        assert_eq!(gate_session_ends(&rig), 1);
    }

    #[test]
    fn a_gate_session_the_fleet_does_not_show_is_asked_to_end_at_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_session_open);
        gate_session_shown(&mut rig, None);
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
        assert_eq!(gate_session_ends(&rig), 1);
    }

    #[test]
    fn a_gate_session_the_time_limit_stops_gives_back_its_gate_slot() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, gate_session_open);
        let gates = |rig: &Rig| {
            Pass::holding(
                &known_of(&rig.ledger, REPO).unwrap(),
                project_id(),
                None,
                None,
                0,
                0,
            )
            .gates
        };
        assert_eq!(gates(&rig), 1);
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
        assert_eq!(gates(&rig), 0);
    }

    #[test]
    fn a_stop_asked_for_while_building_is_stuck_stopped_by_hand() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Building);
        stop_asked_for(&rig, &run);
        acts(&mut rig, &run, "stuck: stopped by hand", &STUCK_PATH);
    }

    #[test]
    fn a_stop_asked_for_while_building_whose_issue_a_person_closed_is_the_stop_s() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Building);
        stop_asked_for(&rig, &run);
        rig.hub.close_after("issue view 5", 1, 5);
        acts(&mut rig, &run, "stop: ", &["finished"]);
    }

    #[test]
    fn a_stop_asked_for_while_stuck_is_stuck_stopped_by_hand() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Stuck);
        step(
            &rig,
            &run,
            "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}",
        );
        stop_asked_for(&rig, &run);
        acts(&mut rig, &run, "stuck: stopped by hand", &["finished"]);
    }

    #[test]
    fn a_stop_asked_for_while_the_gate_holds_the_run_is_the_gate_s() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Building);
        write(
            &rig,
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 1000,
            },
        );
        step(&rig, &run, &format!("gate-passed {SHA} 1"));
        stop_asked_for(&rig, &run);
        acts(&mut rig, &run, "gate: ", &[]);
    }

    #[test]
    fn a_run_in_triage_past_the_time_limit_with_no_gate_is_stuck_for_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, |rig| live(rig, 5, State::Triage));
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    }

    #[test]
    fn a_run_building_past_the_time_limit_with_no_gate_is_stuck_for_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, building_with_report);
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    }

    #[test]
    fn a_made_gate_in_flight_past_the_time_limit_is_the_gate_s() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, building_with_report);
        a_gate_made_on_the_builder(&rig, &run);
        acts(&mut rig, &run, "gate: ", &["step_changed gate-unseen"]);
    }

    #[test]
    fn a_run_with_no_state_yet_past_the_time_limit_is_stuck_for_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, |rig| {
            let run = rig.run_in(5, 1, State::Ready);
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            run
        });
        acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    }

    #[test]
    fn an_interruption_whose_resume_is_owed_is_the_resume_s() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig, false);
        rig.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
        acts(
            &mut rig,
            &run,
            "resume: ",
            &[
                "step_changed resume-machine",
                "step_changed resume-requested",
                "step_changed resume-workspace",
            ],
        );
    }

    #[test]
    fn an_interruption_whose_resume_is_owed_with_no_machine_free_waits_for_a_machine() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig, false);
        rig.shared.limits.insert(builder_machine(), limits(0));
        acts(&mut rig, &run, "the resume waits for a machine: ", &[]);
    }

    #[test]
    fn an_interruption_since_its_pull_request_was_reported_is_the_resume_s() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig, true);
        rig.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
        acts(
            &mut rig,
            &run,
            "resume: ",
            &[
                "step_changed resume-machine",
                "step_changed resume-requested",
                "step_changed resume-workspace",
            ],
        );
    }

    #[test]
    fn an_interruption_since_its_pull_request_was_reported_with_no_machine_free_waits_for_a_machine()
     {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig, true);
        rig.shared.limits.insert(builder_machine(), limits(0));
        acts(&mut rig, &run, "the resume waits for a machine: ", &[]);
    }

    #[test]
    fn a_run_whose_end_is_wound_up_is_the_reconcile_s() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.edit(5, |issue| issue.closed = true);
        for _ in 0..4 {
            rig.worker
                .inner
                .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
        }
        acts(
            &mut rig,
            &run,
            "reconcile: ",
            &[
                "step_changed reconcile-session-ended",
                "step_changed reconcile-archiving",
            ],
        );
    }

    #[test]
    fn a_run_in_triage_a_feedback_round_owns_is_carried_by_the_round() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Triage);
        launched(&rig, &run);
        write(
            &rig,
            &run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: "fac/5-1".into(),
                items: vec!["a".into()],
                message: "fix it".into(),
            },
        );
        launched(&rig, &run);
        acts(&mut rig, &run, "the feedback round carries it", &[]);
    }

    #[test]
    fn a_run_in_triage_is_the_start_s() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Triage);
        acts(
            &mut rig,
            &run,
            "start: ",
            &[
                "step_changed launch-model",
                "step_changed workspace-requested",
                "step_changed workspace-created",
            ],
        );
    }

    #[test]
    fn a_run_with_no_state_yet_is_the_start_s() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Ready);
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        acts(
            &mut rig,
            &run,
            "start: ",
            &[
                "state_changed",
                "step_changed launch-model",
                "step_changed workspace-requested",
                "step_changed workspace-created",
            ],
        );
    }

    #[test]
    fn a_building_run_is_the_build_s() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        acts(
            &mut rig,
            &run,
            "build: ",
            &[
                "step_changed result-line-reminding",
                "step_changed send-intent",
                "step_changed send-typed",
                "step_changed turn-read",
                "step_changed result-line-reminded",
            ],
        );
    }

    #[test]
    fn a_building_run_ready_for_its_gate_is_the_build_s_then_the_gate_s() {
        let mut rig = Rig::new();
        let run = reported(&mut rig);
        let acted = acted(&mut rig, &run);
        assert!(
            acted.said.starts_with("build: ReadyForGate") && acted.said.contains("; gate: "),
            "{:?}",
            acted.said
        );
        assert_eq!(
            acted.written,
            [
                "pr_opened",
                "step_changed turn-read",
                "step_changed gate-requested",
                "step_changed gate-created",
                "gate_checkout",
            ],
            "{:?}",
            acted.said
        );
    }

    #[test]
    fn a_run_in_needs_info_is_the_build_s() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::NeedsInfo);
        acts(&mut rig, &run, "build: ", &["finished"]);
    }

    #[test]
    fn a_stuck_run_with_no_stuck_event_is_skipped_by_the_build_s() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Stuck);
        acts(&mut rig, &run, "build: Skipped", &[]);
    }

    #[test]
    fn a_stuck_path_cut_short_is_finished_by_the_build_s() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        write(
            &rig,
            &run,
            Event::Stuck {
                reason: "The issue names no file to change.".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        write(
            &rig,
            &run,
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
        );
        rig.hub.issue(5, &[State::Stuck.label()]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        acts(&mut rig, &run, "build: Stuck", &["finished"]);
    }

    #[test]
    fn a_run_in_any_other_state_is_left_in_its_label() {
        let mut rig = Rig::new();
        let run = live(&rig, 5, State::Triage);
        write(
            &rig,
            &run,
            Event::StateChanged {
                from: State::Triage,
                to: State::Ready,
            },
        );
        acts(&mut rig, &run, "left in factory:ready", &[]);
    }

    mod review_session {
        use super::*;

        fn review_session_open(rig: &mut Rig) -> RunId {
            rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n");
            let run = gate_session_open(rig);
            step(rig, &run, "gate-receipt-passed 1");
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("gate-passed {SHA} 1"),
                    },
                    &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
                )
                .unwrap();
            step(
                rig,
                &run,
                &format!(
                    "review-session-requested 1 2 {SHA} {} {}",
                    me(),
                    WorkspaceId(uuid::Uuid::from_u128(0x6a7)).0
                ),
            );
            step(rig, &run, "review-session-started 2");
            gate_session_shown(rig, Some(SessionState::Finished));
            run
        }

        #[test]
        fn a_review_session_open_past_the_time_limit_is_not_stuck_for_the_time_limit() {
            let mut rig = Rig::new();
            let run = two_hours_ago(&mut rig, review_session_open);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            let report = rig.pass();
            let events = rig.ledger.read(&run).unwrap();
            assert!(
                events.iter().all(|event| event.event != "finished"),
                "{report:?}"
            );
            assert!(
                report
                    .runs
                    .iter()
                    .all(|(_, said)| !said.contains(TIME_LIMIT)),
                "{report:?}"
            );
            assert_eq!(gate_session_ends(&rig), 0);
        }
    }

    mod run_notes_and_gate_detail {
        use super::*;

        #[test]
        fn a_resume_that_waits_for_a_machine_puts_its_wait_on_the_live_run() {
            let mut rig = Rig::new();
            let run = interrupted_with_its_resume_owed(&mut rig, false);
            rig.shared.limits.insert(builder_machine(), limits(0));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let note = rig
                .status()
                .runs
                .into_iter()
                .find(|live| live.run == run)
                .and_then(|live| live.note)
                .unwrap_or_default();
            assert!(
                note.starts_with("the resume waits for a machine: "),
                "{note}"
            );
        }
    }
}

mod vims_power {
    use super::*;
    use crate::factory::worker::HostPlace;
    use foundry_proto::factory::{OnHost, Power, RunOnHost};

    fn on_vims() -> Rig {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig
    }

    fn live(rig: &Rig, issue: u64) -> RunId {
        let run = rig.run_in(issue, 1, State::Building);
        rig.hub.issue(issue, &[State::Building.label()]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        run
    }

    fn on_host(name: &str, power: Power) -> OnHost {
        OnHost {
            name: name.into(),
            role: "build".into(),
            vcpu: Some(4),
            power,
            created: Some("2026-12-03T00:17:45.060Z".into()),
        }
    }

    fn host_of(rig: &Rig, run: &RunId) -> RunOnHost {
        rig.status()
            .runs
            .into_iter()
            .find(|r| r.run == *run)
            .and_then(|r| r.host)
            .expect("a live run on its host")
    }

    #[test]
    fn a_run_on_vims_carries_the_power_and_the_workspaces_its_host_gave_its_place() {
        let mut rig = on_vims();
        let listed = live(&rig, 5);
        let unlisted = live(&rig, 6);
        let place = |workspace: &str, power: Power| HostPlace {
            workspace: workspace.into(),
            waits_on: None,
            rested: false,
            slotless: false,
            excused: Vec::new(),
            power: Some(power),
            workspaces: vec![on_host(workspace, power)],
        };
        rig.worker
            .inner
            .on_host_place(&listed, place("fac/5-1", Power::Running));
        rig.worker
            .inner
            .on_host_place(&unlisted, place("fac/6-1", Power::Unknown));
        rig.pass();
        let host = host_of(&rig, &listed);
        assert_eq!(host.power, Some(Power::Running));
        assert_eq!(host.workspaces, vec![on_host("fac/5-1", Power::Running)]);
        let host = host_of(&rig, &unlisted);
        assert_eq!(host.power, Some(Power::Unknown));
        assert_eq!(host.workspaces, vec![on_host("fac/6-1", Power::Unknown)]);
    }

    #[test]
    fn a_run_whose_host_has_no_place_for_it_carries_no_power_and_no_workspaces() {
        let mut rig = on_vims();
        let run = live(&rig, 5);
        rig.pass();
        let host = host_of(&rig, &run);
        assert_eq!(host.power, None);
        assert!(host.workspaces.is_empty());
    }

    #[test]
    fn a_workspace_still_to_remove_keeps_its_place_on_the_host_in_the_status() {
        let mut rig = Rig::new();
        let left = HostWorkspace {
            kind: HostKind::Vims,
            run: RunId::new(REPO, 4, 1).unwrap(),
            name: "fac/4-1".into(),
            waits_on: None,
            on_host: Some(on_host("fac/4-1", Power::Stopped)),
        };
        rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
        rig.pass();
        assert_eq!(rig.status().to_remove, vec![left]);
    }
}

mod factory_identity {
    use super::*;

    fn claimed_by_the_first_login(rig: &Rig, run: &RunId) {
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(run, &Target::Machine(builder_machine())),
        );
    }

    #[test]
    fn a_claim_by_an_earlier_login_is_ours_after_the_factory_falls_back_to_a_later_one() {
        let run = RunId::new(REPO, 5, 1).unwrap();
        let mut rig = Rig::new();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        claimed_by_the_first_login(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(report.foreign.is_empty(), "{:?}", report.foreign);
        assert!(report.claimed.is_empty());
        assert!(!rig.ledger.read(&run).unwrap().is_empty());
        assert_eq!(
            rig.creates()
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>(),
            vec!["fac/5-1".to_string()]
        );
    }

    #[test]
    fn a_claim_by_a_login_the_project_no_longer_lists_is_not_ours() {
        let run = RunId::new(REPO, 5, 1).unwrap();
        let mut rig = Rig::new();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec!["second".into()];
        claimed_by_the_first_login(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.creates().is_empty());
        assert!(rig.ledger.read(&run).unwrap().is_empty());
    }

    #[test]
    fn a_runs_project_identity_holds_the_acting_login_every_listed_login_and_the_app_bot() {
        let mut rig = Rig::new();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "Second".into()];
        rig.project.bot = Some("acme-foundry[bot]".into());
        let identity = rig.project.identity();
        assert_eq!(
            identity.logins,
            vec!["second".to_string(), LOGIN.to_string()]
        );
        assert_eq!(identity.bot.as_deref(), Some("acme-foundry[bot]"));
    }
}

mod a_gate_failure_owed_to_the_session {
    use super::a_reported_pull_request_cut_off_at_work::gated;
    use super::*;

    const FAIL_TAIL: &str =
        "$ cargo test\nthread panicked: boom\nsetup failed: cargo test exited 101\n";

    fn gate_terminal() -> TerminalId {
        TerminalId(uuid::Uuid::from_u128(0x6a8))
    }

    fn show(rig: &mut Rig, state: SessionState, turn: u64, version: u64, gate_exit: Option<i32>) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(session_record(builder_machine(), session, workspace, state).at(version))
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn,
                prompts: turn,
                question: false,
            });
        if let Some(code) = gate_exit {
            let gate = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
            view = view
                .workspace(
                    workspace_record(builder_machine(), gate, "fac/5-1-g1").with(|w| {
                        w.branch = String::new();
                        w.setup = Some(gate_terminal());
                    }),
                )
                .terminal(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: foundry_proto::record::Terminal {
                        id: gate_terminal(),
                        workspace: gate,
                        state: TerminalState::Exited,
                        exit_code: Some(code),
                    },
                });
        }
        rig.view = view.build();
    }

    fn lines(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .map(|event| match event.data["step"].as_str() {
                Some(step) if event.event == "step_changed" => step.to_owned(),
                _ => event.event.clone(),
            })
            .collect()
    }

    fn at(lines: &[String], line: &str) -> usize {
        lines
            .iter()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("no {line} in {lines:?}"))
    }

    fn sent_back_lost(rig: &mut Rig) -> RunId {
        let run = gated(rig);
        show(rig, SessionState::Idle, 1, 3, Some(101));
        rig.worker.inner.on_tail(Ok(FAIL_TAIL.into()));
        rig.worker.inner.on_send(Err(SendRefused::Failed {
            reason: "message 1 is queued and not typed yet".into(),
            prompts: Some(1),
        }));
        let report = rig.pass();
        let said = format!("{report:?}");
        assert!(said.contains("queued and not typed yet"), "{said}");
        let sent = lines(rig, &run);
        assert!(sent.iter().any(|l| l == "gate-sending 1 1"), "{sent:?}");
        assert!(!sent.iter().any(|l| l == "gate_sent_back"), "{sent:?}");
        show(rig, SessionState::Working, 1, 4, None);
        rig.pass();
        assert!(!lines(rig, &run).iter().any(|l| l == "turn-read 2"));
        run
    }

    fn done_at_turn_two(rig: &mut Rig, state: SessionState) {
        show(rig, state, 2, 5, None);
        for _ in 0..2 {
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
                api_error: None,
            }));
        }
        rig.worker
            .inner
            .on_send(Err(SendRefused::CountRose { now: 2 }));
        rig.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x6b7))));
    }

    fn gated_again(rig: &mut Rig, run: &RunId) -> Vec<String> {
        for _ in 0..3 {
            rig.pass();
            let lines = lines(rig, run);
            if lines.iter().any(|l| l.starts_with("gate-requested 2 ")) {
                return lines;
            }
        }
        panic!("attempt 2 was never gated: {:?}", lines(rig, run));
    }

    #[test]
    fn an_idle_sessions_next_report_is_read_after_the_send_back_and_goes_to_the_gate() {
        let mut rig = Rig::new();
        let run = sent_back_lost(&mut rig);
        done_at_turn_two(&mut rig, SessionState::Idle);
        let lines = gated_again(&mut rig, &run);
        assert!(
            at(&lines, "gate_sent_back") < at(&lines, "turn-read 2"),
            "{lines:?}"
        );
        assert_eq!(
            lines.iter().filter(|l| *l == "pr_opened").count(),
            2,
            "{lines:?}"
        );
    }

    #[test]
    fn a_failed_sessions_unfinished_turn_goes_to_resume_after_the_send_is_recorded_taken() {
        let mut rig = Rig::new();
        let run = sent_back_lost(&mut rig);
        show(&mut rig, SessionState::Failed, 2, 5, None);
        for _ in 0..3 {
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still working on the failing test.".into(),
                question: None,
                api_error: None,
            }));
        }
        for _ in 0..3 {
            rig.pass();
            if lines(&rig, &run).iter().any(|l| l == "session_interrupted") {
                break;
            }
        }
        let lines = lines(&rig, &run);
        assert!(
            at(&lines, "gate_sent_back") < at(&lines, "session_interrupted"),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("gate-requested 2 ")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_finished_sessions_last_report_is_read_after_the_send_is_recorded_taken() {
        let mut rig = Rig::new();
        let run = sent_back_lost(&mut rig);
        done_at_turn_two(&mut rig, SessionState::Finished);
        let lines = gated_again(&mut rig, &run);
        assert!(
            at(&lines, "gate_sent_back") < at(&lines, "turn-read 2"),
            "{lines:?}"
        );
        assert_eq!(
            lines.iter().filter(|l| *l == "pr_opened").count(),
            2,
            "{lines:?}"
        );
    }
}

mod gate_queue {
    use super::book::{Queueing, Waited};
    use super::*;
    use crate::factory::placing::{GateRoom, GateWait, InLine, Need, Refused};

    fn reviewer_machine() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn holding(review: bool) -> MachineHeld {
        MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            review,
            ..Default::default()
        }
    }

    fn one_machine(sessions: u32) -> StoreView {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), sessions))
            .held(builder_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .build()
    }

    fn settings(sessions: u32) -> SharedSettings {
        SharedSettings {
            machines: [
                (builder_machine(), "builder"),
                (reviewer_machine(), "reviewer"),
            ]
            .into_iter()
            .map(|(id, name)| Machine {
                id,
                name: name.into(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect(),
            limits: [
                (builder_machine(), limits(sessions)),
                (reviewer_machine(), limits(sessions)),
            ]
            .into_iter()
            .collect(),
            ..SharedSettings::default()
        }
    }

    fn gate(issue: u64) -> RunId {
        RunId::new(REPO, issue, 1).unwrap()
    }

    fn begun(book: &Book, project: ProjectId) -> Ticket {
        let ticket = book.ticket(project);
        assert!(book.begin(ticket, Held::default()));
        ticket
    }

    fn wait(book: &Book, ticket: Ticket, run: &RunId, need: Need, room: bool, now: u64) -> InLine {
        Queueing {
            book,
            ticket,
            pass: 1,
        }
        .wait(GateWait {
            run,
            attempt: 1,
            need,
            room,
            login: LOGIN,
            since: None,
            now,
        })
    }

    fn place(
        book: &Book,
        ticket: Ticket,
        view: &StoreView,
        run: &RunId,
        need: Need,
    ) -> Result<MachineId, Refused> {
        Queueing {
            book,
            ticket,
            pass: 1,
        }
        .place(view, &settings(1), LOGIN, need, run, "fac/gate")
    }

    fn claim(book: &Book, ticket: Ticket, view: &StoreView) -> Result<Target, Refused> {
        let booking = Booking {
            book,
            ticket,
            step: None,
        };
        placing::place_claim(
            view,
            &settings(1),
            LOGIN,
            &mut Reserved::sharing(&booking),
            &[],
            &[],
        )
    }

    fn order(book: &Book) -> Vec<RunId> {
        book.queued().into_iter().map(|(run, _, _)| run).collect()
    }

    #[test]
    fn a_new_gate_goes_behind_every_gate_already_waiting() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let first = wait(&book, a, &gate(5), Need::Gate, true, 100);
        let second = wait(&book, b, &gate(7), Need::Gate, true, 50);
        assert_eq!((first.place, first.of), (1, 1));
        assert_eq!((second.place, second.of), (2, 2));
        assert!(second.since > first.since, "{first:?} {second:?}");
        assert_eq!(order(&book), vec![gate(5), gate(7)]);
    }

    #[test]
    fn a_gate_waiting_again_keeps_its_place() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, true, 100);
        wait(&book, b, &gate(7), Need::Gate, true, 200);
        let again = wait(&book, a, &gate(5), Need::Gate, true, 300);
        assert_eq!((again.since, again.place, again.of), (100, 1, 2));
    }

    #[test]
    fn the_older_gate_takes_the_machine_that_frees() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, true, 100);
        wait(&book, b, &gate(7), Need::Gate, true, 200);
        let view = one_machine(0);
        let younger = place(&book, b, &view, &gate(7), Need::Gate).unwrap_err();
        assert!(
            younger
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{younger:?}"
        );
        assert_eq!(
            place(&book, a, &view, &gate(5), Need::Gate),
            Ok(builder_machine())
        );
        assert_eq!(order(&book), vec![gate(7)]);
        assert_eq!(
            place(&book, b, &view, &gate(7), Need::Gate),
            Ok(builder_machine())
        );
    }

    #[test]
    fn a_younger_gate_takes_a_machine_the_older_gate_cannot_use() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        wait(&book, b, &gate(7), Need::Gate, true, 200);
        let view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .online(reviewer_machine())
            .sample(sample(builder_machine(), 0))
            .sample(sample(reviewer_machine(), 0).with(|s| s.load_per_core = 5.0))
            .held(builder_machine(), holding(false))
            .held(reviewer_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .speaks(reviewer_machine(), foundry_proto::messages::PROTOCOL)
            .build();
        assert_eq!(
            place(&book, b, &view, &gate(7), Need::Gate),
            Ok(builder_machine())
        );
        assert!(place(&book, a, &view, &gate(5), Need::GateSession).is_err());
    }

    #[test]
    fn a_gate_waiting_for_room_keeps_its_machine_from_a_claim() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, true, 100);
        let refused = claim(&book, b, &one_machine(0)).unwrap_err();
        assert_eq!(
            refused.reasons,
            vec!["builder: kept for a waiting gate".to_owned()]
        );
        assert!(refused.all_gates, "{refused:?}");
        assert_eq!(refused.gates, 1, "{refused:?}");
    }

    #[test]
    fn a_gate_session_waiting_for_room_keeps_its_machine_from_a_claim() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let refused = claim(&book, b, &one_machine(0)).unwrap_err();
        assert_eq!(
            refused.reasons,
            vec!["builder: kept for a waiting gate".to_owned()]
        );
        assert!(refused.all_gates, "{refused:?}");
    }

    #[test]
    fn a_gate_waiting_only_for_a_slot_keeps_no_machine() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, false, 100);
        assert_eq!(
            claim(&book, b, &one_machine(0)),
            Ok(Target::Machine(builder_machine()))
        );
    }

    #[test]
    fn a_rival_s_gate_left_unrefreshed_for_two_passes_keeps_nothing() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, true, 100);
        book.passed(b);
        assert!(claim(&book, b, &one_machine(0)).is_err());
        book.passed(b);
        assert!(claim(&book, b, &one_machine(0)).is_ok());
    }

    #[test]
    fn a_freed_gate_slot_goes_to_the_oldest_slot_waiter() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, false, 100);
        wait(&book, b, &gate(7), Need::Gate, false, 200);
        assert!(!book.take_gate(b, 1, Some(&gate(7))));
        assert!(book.take_gate(a, 1, Some(&gate(5))));
        assert!(
            !book.take_gate(b, 1, Some(&gate(7))),
            "the one slot is taken"
        );
    }

    #[test]
    fn the_queue_is_seeded_oldest_first_with_ties_broken_by_run() {
        let book = Book::default();
        let waited = |issue, ms| Waited {
            run: gate(issue),
            attempt: 1,
            kind: crate::factory::ledger::steps::QueuedKind::Gate,
            ms,
            login: LOGIN.into(),
        };
        book.seed(
            project_id(),
            Held {
                queued: vec![waited(9, 100), waited(7, 100), waited(3, 50)],
                ..Held::default()
            },
        );
        assert_eq!(order(&book), vec![gate(3), gate(7), gate(9)]);
    }

    #[test]
    fn a_gate_and_a_claim_racing_for_the_last_session_book_exactly_one() {
        for _ in 0..20 {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::GateSession, true, 100);
            let view = one_machine(0);
            let barrier = std::sync::Barrier::new(2);
            let (placed, claimed) = std::thread::scope(|scope| {
                let placing = scope.spawn(|| {
                    barrier.wait();
                    place(&book, a, &view, &gate(5), Need::GateSession)
                });
                let claiming = scope.spawn(|| {
                    barrier.wait();
                    claim(&book, b, &view)
                });
                (placing.join().unwrap(), claiming.join().unwrap())
            });
            assert_eq!(
                usize::from(placed.is_ok()) + usize::from(claimed.is_ok()),
                1,
                "{placed:?} {claimed:?}"
            );
            assert_eq!(book.lock().counted(&view).get(&builder_machine()), Some(&1));
        }
    }

    fn recorded(run: &RunId) -> Held {
        Held {
            placing: vec![Placing {
                run: run.clone(),
                launches: 0,
                session: None,
                record: None,
                state: Some(State::Building),
                placements: 0,
                given_up: false,
                placed: None,
                left: None,
                gate: None,
            }],
            ..Held::default()
        }
    }

    fn on_builder(book: &Book, view: &StoreView) -> Option<u32> {
        book.lock().counted(view).get(&builder_machine()).copied()
    }

    #[test]
    fn a_gate_session_whose_placement_went_nowhere_is_held_no_more() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = one_machine(0);
        place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
        assert_eq!(on_builder(&book, &view), Some(1));
        book.update(a, recorded(&gate(5)));
        assert_eq!(on_builder(&book, &view), None);
        book.update(a, recorded(&gate(5)));
        assert_eq!(on_builder(&book, &view), None);
    }

    #[test]
    fn a_gate_session_that_appears_is_counted_until_a_newer_sample_of_its_machine() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
        let session = SessionId(uuid::Uuid::from_u128(0x92));
        let showing = |sample_at: u64| {
            StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1).at(sample_at))
                .held(builder_machine(), holding(true))
                .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
                .workspace(workspace_record(builder_machine(), workspace, "fac/gate"))
                .session(
                    session_record(builder_machine(), session, workspace, SessionState::Working)
                        .at(3),
                )
                .build()
        };
        place(&book, a, &one_machine(0), &gate(5), Need::GateSession).unwrap();
        assert_eq!(on_builder(&book, &showing(2)), Some(1));
        assert_eq!(on_builder(&book, &showing(4)), None);
    }

    #[test]
    fn a_gate_session_whose_workspace_is_archived_is_held_no_more() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
        let mut record = workspace_record(builder_machine(), workspace, "fac/gate");
        record.deleted = true;
        let gone = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .workspace(record)
            .build();
        let live = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .workspace(workspace_record(builder_machine(), workspace, "fac/gate"))
            .build();
        place(&book, a, &one_machine(0), &gate(5), Need::GateSession).unwrap();
        let mut held = recorded(&gate(5));
        held.placing[0].gate = Some("fac/gate".into());
        book.update(a, held);
        assert_eq!(on_builder(&book, &live), Some(1));
        assert_eq!(on_builder(&book, &gone), None);
    }

    #[test]
    fn a_gate_session_waiting_for_a_session_keeps_no_machine_from_a_younger_gate() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        assert_eq!(
            place(&book, b, &one_machine(1), &gate(7), Need::Gate),
            Ok(builder_machine())
        );
    }

    #[test]
    fn a_gate_session_waiting_for_a_session_still_keeps_its_machine_from_a_younger_gate_session() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let refused = place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
        assert!(
            refused
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{refused:?}"
        );
    }

    #[test]
    fn a_gate_session_hold_survives_the_recount_that_names_its_workspace() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let view = one_machine(0);
        place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
        let mut held = recorded(&gate(5));
        held.placing[0].gate = Some("fac/gate".into());
        book.update(a, held);
        assert_eq!(on_builder(&book, &view), Some(1));
        let refused = claim(&book, b, &view).unwrap_err();
        assert!(refused.busy, "{refused:?}");
    }

    #[test]
    fn a_gate_slot_waiter_keeps_no_machine_from_a_younger_gate() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, false, 100);
        wait(&book, b, &gate(7), Need::Gate, true, 200);
        assert_eq!(
            place(&book, b, &one_machine(0), &gate(7), Need::Gate),
            Ok(builder_machine())
        );
    }

    #[test]
    fn a_claim_that_reuses_its_triage_run_s_slot_passes_over_a_machine_a_gate_waits_for() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Gate, true, 100);
        let booking = Booking {
            book: &book,
            ticket: b,
            step: None,
        };
        let refused = placing::place_claim(
            &one_machine(0),
            &settings(1),
            LOGIN,
            &mut Reserved::sharing(&booking),
            &[],
            &[],
        )
        .unwrap_err();
        assert!(refused.all_gates, "{refused:?}");
    }

    #[test]
    fn a_gate_session_takes_a_machine_a_claim_took_the_last_session_of() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let view = one_machine(0);
        assert_eq!(
            claim(&book, b, &view),
            Ok(Target::Machine(builder_machine()))
        );
        assert_eq!(
            place(&book, a, &view, &gate(5), Need::GateSession),
            Ok(builder_machine())
        );
        assert_eq!(on_builder(&book, &view), Some(2));
    }

    #[test]
    fn a_claim_is_refused_a_machine_a_gate_session_took_the_last_session_of() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let view = one_machine(0);
        assert_eq!(
            place(&book, a, &view, &gate(5), Need::GateSession),
            Ok(builder_machine())
        );
        let refused = claim(&book, b, &view).unwrap_err();
        assert!(refused.busy, "{refused:?}");
        assert_eq!(on_builder(&book, &view), Some(1));
    }

    #[test]
    fn a_gate_session_racing_a_claim_for_the_last_session_is_placed_and_the_claim_books_it_only_first()
     {
        for _ in 0..20 {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            let view = one_machine(0);
            let barrier = std::sync::Barrier::new(2);
            let (placed, claimed) = std::thread::scope(|scope| {
                let placing = scope.spawn(|| {
                    barrier.wait();
                    place(&book, a, &view, &gate(5), Need::GateSession)
                });
                let claiming = scope.spawn(|| {
                    barrier.wait();
                    claim(&book, b, &view)
                });
                (placing.join().unwrap(), claiming.join().unwrap())
            });
            assert_eq!(placed, Ok(builder_machine()), "{claimed:?}");
            assert_eq!(
                on_builder(&book, &view),
                Some(1 + u32::from(claimed.is_ok())),
                "{claimed:?}"
            );
        }
    }

    mod arbiter {
        use super::*;

        #[test]
        fn two_rulings_placed_in_one_pass_are_counted_against_each_other() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let view = one_machine(0);
            assert_eq!(
                place(&book, a, &view, &gate(5), Need::Arbiter),
                Ok(builder_machine())
            );
            assert_eq!(
                place(&book, a, &view, &gate(7), Need::Arbiter),
                Ok(builder_machine())
            );
            assert_eq!(on_builder(&book, &view), Some(2));
        }

        #[test]
        fn a_ruling_does_not_jump_a_gate_session_queued_before_it() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::GateSession, true, 100);
            let refused = place(&book, b, &one_machine(0), &gate(7), Need::Arbiter).unwrap_err();
            assert!(
                refused
                    .reasons
                    .contains(&"builder: kept for a waiting gate".to_owned()),
                "{refused:?}"
            );
        }

        #[test]
        fn a_ruling_waiting_for_a_machine_keeps_it_from_a_younger_gate_session() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::Arbiter, true, 100);
            let refused =
                place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
            assert!(
                refused
                    .reasons
                    .contains(&"builder: kept for a waiting gate".to_owned()),
                "{refused:?}"
            );
        }

        #[test]
        fn a_ruling_waiting_for_a_machine_keeps_none_from_a_younger_local_gate() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::Arbiter, true, 100);
            assert_eq!(
                place(&book, b, &one_machine(1), &gate(7), Need::Gate),
                Ok(builder_machine())
            );
        }

        #[test]
        fn a_ruling_takes_a_gate_slot_and_with_none_free_takes_none() {
            let book = Book::default();
            let a = begun(&book, project_id());
            assert!(book.take_gate(a, 1, Some(&gate(5))));
            assert!(!book.take_gate(a, 1, Some(&gate(7))));
            book.give_gate(a);
            assert!(book.take_gate(a, 1, Some(&gate(7))));
        }

        #[test]
        fn a_refused_ruling_takes_no_machine() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec!["someone-else".into()],
                        ..Default::default()
                    },
                )
                .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
                .build();
            assert!(place(&book, a, &view, &gate(5), Need::Arbiter).is_err());
            assert_eq!(on_builder(&book, &view), None);
        }
    }

    mod director {
        use super::*;

        #[test]
        fn a_director_does_not_jump_a_gate_session_queued_before_it() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::GateSession, true, 100);
            let refused = place(&book, b, &one_machine(0), &gate(7), Need::Director).unwrap_err();
            assert!(
                refused
                    .reasons
                    .contains(&"builder: kept for a waiting gate".to_owned()),
                "{refused:?}"
            );
        }

        #[test]
        fn a_director_waiting_for_a_machine_keeps_it_from_a_younger_gate_session() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::Director, true, 100);
            let refused =
                place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
            assert!(
                refused
                    .reasons
                    .contains(&"builder: kept for a waiting gate".to_owned()),
                "{refused:?}"
            );
        }

        #[test]
        fn a_director_waiting_for_a_machine_keeps_none_from_a_younger_local_gate() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            wait(&book, a, &gate(5), Need::Director, true, 100);
            assert_eq!(
                place(&book, b, &one_machine(1), &gate(7), Need::Gate),
                Ok(builder_machine())
            );
        }

        #[test]
        fn a_director_and_a_gate_session_queue_in_the_order_they_came() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            let first = wait(&book, a, &gate(5), Need::GateSession, true, 100);
            let second = wait(&book, b, &gate(7), Need::Director, true, 50);
            assert_eq!((first.place, first.of), (1, 1));
            assert_eq!((second.place, second.of), (2, 2));
            assert_eq!(order(&book), vec![gate(5), gate(7)]);
        }

        #[test]
        fn a_director_waiting_again_keeps_its_place() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let b = begun(&book, other_project());
            let first = wait(&book, a, &gate(5), Need::Director, true, 100);
            wait(&book, b, &gate(7), Need::GateSession, true, 200);
            let again = wait(&book, a, &gate(5), Need::Director, true, 300);
            assert_eq!(again.since, first.since);
            assert_eq!((again.place, again.of), (1, 2));
            let local = wait(&book, a, &gate(5), Need::Gate, true, 400);
            assert_ne!(local.since, first.since);
        }

        #[test]
        fn a_placed_director_is_held_against_later_placements_on_its_machine() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let view = one_machine(0);
            assert_eq!(
                place(&book, a, &view, &gate(5), Need::Director),
                Ok(builder_machine())
            );
            assert_eq!(on_builder(&book, &view), Some(1));
            assert_eq!(
                place(&book, a, &view, &gate(7), Need::Arbiter),
                Ok(builder_machine())
            );
            assert_eq!(on_builder(&book, &view), Some(2));
        }

        #[test]
        fn a_refused_director_takes_no_machine() {
            let book = Book::default();
            let a = begun(&book, project_id());
            let view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec!["someone-else".into()],
                        ..Default::default()
                    },
                )
                .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
                .build();
            assert!(place(&book, a, &view, &gate(5), Need::Director).is_err());
            assert_eq!(on_builder(&book, &view), None);
        }
    }
}

mod gate_queue_across_projects {
    use super::following_a_building_run::building_with_report_on;
    use super::*;

    fn two_projects() -> (Rig, Rig) {
        let mut x = Rig::new();
        x.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared = x.shared.clone();
        y.book = x.book.clone();
        (x, y)
    }

    fn reported_view(load: f64) -> StoreView {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1).with(|s| s.load_per_core = load))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(2),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            })
            .build()
    }

    fn said(report: &PassReport, run: &RunId) -> String {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, s)| s.clone())
            .collect::<Vec<_>>()
            .join(" | ")
    }

    fn waiting_gate(x: &mut Rig) -> RunId {
        let run = building_with_report_on(
            x,
            sample(builder_machine(), 1).with(|s| s.load_per_core = 5.0),
        );
        x.hub.lock().pulls.insert(12, "fac/5-1".into());
        x.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said(&report, &run);
        assert!(said.contains("gate: Waiting"), "{said}");
        assert!(
            said.contains("waiting for room, 1 of 1 in the gate queue"),
            "{said}"
        );
        run
    }

    fn queued_steps(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .filter(|step| step.starts_with("gate-queued "))
            .collect()
    }

    fn reviewing_fleet() -> StoreView {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    review: true,
                    ..Default::default()
                },
            )
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .build()
    }

    fn gate_session_placed_on_the_builder(x: &mut Rig, name: &str) -> RunId {
        let run = building_with_report_on(x, sample(builder_machine(), 0));
        let write = |step: String| {
            x.ledger
                .write(
                    &run,
                    &Event::StepChanged { step },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        };
        write(format!(
            "gate-session-requested 1 1 {SHA} {SHA2} {}",
            builder_machine()
        ));
        let ticket = x.book.ticket(project_id());
        let placed = super::book::Queueing {
            book: &x.book,
            ticket,
            pass: 1,
        };
        let on = crate::factory::placing::GateRoom::place(
            &placed,
            &reviewing_fleet(),
            &x.shared,
            LOGIN,
            crate::factory::placing::Need::GateSession,
            &run,
            name,
        );
        assert_eq!(on, Ok(builder_machine()));
        run
    }

    fn builder_taken_by_a_gate_session(name_of: impl Fn(&RunId) -> String) -> Vec<u64> {
        let (mut x, mut y) = two_projects();
        x.shared.limits.insert(builder_machine(), limits(1));
        y.shared = x.shared.clone();
        let run = RunId::new(REPO, 5, 1).unwrap();
        gate_session_placed_on_the_builder(&mut x, &name_of(&run));
        x.pass();
        y.view = reviewing_fleet();
        y.hub.ready(7);
        y.pass();
        y.claimed_issues()
    }

    #[test]
    fn a_ci_gate_session_holds_its_machine_s_last_session_from_another_project_s_claim() {
        assert_eq!(
            builder_taken_by_a_gate_session(|run| crate::factory::gate::name(run, 1)),
            Vec::<u64>::new()
        );
    }

    #[test]
    fn the_control_a_hold_under_another_name_is_dropped_and_the_claim_goes_through() {
        assert_eq!(
            builder_taken_by_a_gate_session(|_| "fac/other".into()),
            vec![7]
        );
    }

    #[test]
    fn a_waiting_gate_is_placed_on_the_freed_machine_before_another_project_s_claim() {
        let (mut x, mut y) = two_projects();
        let run = waiting_gate(&mut x);
        y.view = fleet();
        y.hub.ready(7);
        let theirs = y.pass();
        assert!(y.claimed_issues().is_empty(), "{theirs:?}");
        assert_eq!(
            waiting_reason(&theirs, 7).as_deref(),
            Some("waiting behind 1 gate(s)"),
            "{theirs:?}"
        );
        x.view = reported_view(0.1);
        x.worker
            .inner
            .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x6a7))));
        let ours = x.pass();
        assert!(
            gating::gate_running(&x.ledger.read(&run).unwrap()),
            "{ours:?}"
        );
        assert!(x.book.queued().is_empty(), "{:?}", x.book.queued());
        let theirs = y.pass();
        assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
    }

    #[test]
    fn a_waiting_gate_records_its_place_once_per_attempt() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        let again = x.pass();
        assert!(
            said(&again, &run).contains("1 of 1 in the gate queue"),
            "{again:?}"
        );
        let steps = queued_steps(&x, &run);
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert!(steps[0].starts_with("gate-queued 1 gate "), "{steps:?}");
    }

    #[test]
    fn after_a_restart_the_queue_comes_back_in_order_from_the_steps() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        let before = x.book.queued();
        let restarted = Book::default();
        seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(restarted.queued(), before);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].0, run);
        let ms: u64 = queued_steps(&x, &run)[0]
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(before[0].1, ms);
    }

    #[test]
    fn a_stopped_run_leaves_the_queue() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        assert_eq!(x.book.queued().len(), 1);
        x.ledger
            .write(
                &run,
                &Event::StopRequested {
                    by: "operator".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let report = x.pass();
        assert!(x.book.queued().is_empty(), "{report:?}");
    }

    #[test]
    fn a_gate_placed_or_moved_leaves_the_queue_until_its_next_attempt_waits() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        let write = |step: String| {
            x.ledger
                .write(
                    &run,
                    &Event::StepChanged { step },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        };
        write(format!(
            "gate-requested 1 1 {SHA} {SHA2} {}",
            builder_machine()
        ));
        assert_eq!(gating::queued(&x.ledger.read(&run).unwrap()), None);
        write("gate-queued 2 review 500".into());
        assert_eq!(
            gating::queued(&x.ledger.read(&run).unwrap()),
            Some((2, crate::factory::ledger::steps::QueuedKind::Review, 500))
        );
        write(format!("gate-head-moved 2 {SHA2}"));
        assert_eq!(gating::queued(&x.ledger.read(&run).unwrap()), None);
        let restarted = Book::default();
        seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
        assert!(restarted.queued().is_empty(), "{:?}", restarted.queued());
    }

    #[test]
    fn a_run_that_is_stuck_is_not_seeded_into_the_queue_after_a_restart() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        x.ledger
            .write(
                &run,
                &Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        assert!(gating::queued(&x.ledger.read(&run).unwrap()).is_some());
        let restarted = Book::default();
        seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
        assert!(restarted.queued().is_empty(), "{:?}", restarted.queued());
    }

    #[test]
    fn a_gate_that_waits_again_in_its_attempt_records_a_new_step_and_goes_to_the_back() {
        let (mut x, _) = two_projects();
        let run = waiting_gate(&mut x);
        let write = |step: String| {
            x.ledger
                .write(
                    &run,
                    &Event::StepChanged { step },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        };
        write(format!(
            "gate-requested 1 1 {SHA} {SHA2} {}",
            builder_machine()
        ));
        write("gate-could-not-run 1 1 1 1 the create was refused".into());
        x.book.leave(x.book.ticket(project_id()), &run);
        let mut said_waiting = false;
        for _ in 0..6 {
            let report = x.pass();
            said_waiting = said(&report, &run).contains("gate: Waiting");
            if said_waiting {
                break;
            }
        }
        assert!(said_waiting);
        let steps = queued_steps(&x, &run);
        assert_eq!(steps.len(), 2, "{steps:?}");
        let ms = |step: &String| step.rsplit(' ').next().unwrap().parse::<u64>().unwrap();
        assert!(ms(&steps[1]) >= ms(&steps[0]), "{steps:?}");
        assert!(steps[1].starts_with("gate-queued 1 gate "), "{steps:?}");
    }

    #[test]
    fn a_second_gate_behind_the_first_says_its_place_in_the_gate_queue() {
        let (mut x, mut y) = two_projects();
        let first = waiting_gate(&mut x);
        let run = building_with_report_on(
            &mut y,
            sample(builder_machine(), 1).with(|s| s.load_per_core = 5.0),
        );
        y.hub.lock().pulls.insert(12, "fac/5-1".into());
        y.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        let theirs = y.pass();
        let said_theirs = said(&theirs, &run);
        assert!(
            said_theirs.contains("waiting for room, 2 of 2 in the gate queue"),
            "{said_theirs} {theirs:?}"
        );
        let ours = x.pass();
        let said_ours = said(&ours, &first);
        assert!(
            said_ours.contains("waiting for room, 1 of 2 in the gate queue"),
            "{said_ours}"
        );
    }
}

mod hold_lifecycle {
    use super::*;

    fn run() -> RunId {
        RunId::new(REPO, 5, 1).unwrap()
    }

    fn second_machine() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn build_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb1))
    }

    fn resume_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb2))
    }

    fn session(n: u128) -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x5e00 + n))
    }

    fn placing(
        launches: usize,
        session: Option<(WorkspaceId, SessionId)>,
        placements: usize,
        placed: Option<MachineId>,
    ) -> Held {
        Held {
            placing: vec![Placing {
                run: run(),
                launches,
                session,
                record: None,
                state: Some(State::Building),
                placements,
                given_up: false,
                placed,
                left: None,
                gate: None,
            }],
            ..Held::default()
        }
    }

    fn launched_once() -> (Book, Ticket) {
        let book = Book::default();
        let ticket = book.ticket(project_id());
        assert!(book.begin(ticket, placing(0, None, 1, Some(builder_machine()))));
        book.update(
            ticket,
            placing(1, Some((build_workspace(), session(1))), 1, None),
        );
        assert_eq!(
            book.lock().counted(&fleet()).get(&builder_machine()),
            Some(&1),
            "a launched session the fleet has not shown is held"
        );
        (book, ticket)
    }

    #[test]
    fn a_launch_archived_before_its_session_shows_releases_its_machine() {
        let (book, _) = launched_once();
        let archived = StoreView::builder()
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .workspace(workspace_record(builder_machine(), build_workspace(), "run").gone())
            .build();
        assert!(book.lock().counted(&archived).is_empty());
        assert!(
            book.lock()
                .holds
                .get(&project_id())
                .is_none_or(Vec::is_empty),
            "a hold that no longer counts is dropped"
        );
    }

    #[test]
    fn a_launch_superseded_by_a_newer_one_drops_its_hold() {
        let (book, ticket) = launched_once();
        book.update(
            ticket,
            placing(2, Some((resume_workspace(), session(2))), 1, None),
        );
        assert!(
            !book
                .lock()
                .counted(&fleet())
                .contains_key(&builder_machine())
        );
    }

    #[test]
    fn a_placement_after_a_launch_is_held_on_its_new_machine() {
        let (book, ticket) = launched_once();
        book.update(
            ticket,
            placing(
                1,
                Some((build_workspace(), session(1))),
                2,
                Some(second_machine()),
            ),
        );
        let on = book.lock().counted(&fleet());
        assert_eq!(on.get(&second_machine()), Some(&1), "{on:?}");
        assert_eq!(
            on.get(&builder_machine()),
            Some(&1),
            "the launched session is still held"
        );
    }
}

mod a_sent_back_run_whose_gate_session_is_still_open {
    use super::following_a_building_run::building_with_report;
    use super::*;

    const COMMENT: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";

    fn gate_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x6a7))
    }

    fn gate_session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x6e1))
    }

    fn step(rig: &Rig, run: &RunId, text: &str) {
        rig.ledger
            .write(
                run,
                &Event::StepChanged { step: text.into() },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    }

    fn lines(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter(|event| event.event == "step_changed")
            .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn show_idle_at_turn_two(rig: &mut Rig) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    review: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(3),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 2,
                prompts: 2,
                question: false,
            })
            .workspace(workspace_record(
                builder_machine(),
                gate_workspace(),
                "fac/5-1-g1",
            ))
            .session(session_record(
                builder_machine(),
                gate_session(),
                gate_workspace(),
                SessionState::Finished,
            ))
            .build();
    }

    fn wedged(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.ledger
            .write(
                &run,
                &Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let machine = builder_machine();
        let gate = gate_workspace();
        for text in [
            "turn-read 1".to_owned(),
            format!("gate-session-requested 1 1 {SHA} main {machine} [\"It works.\"]"),
            format!("gate-created 1 {gate}"),
            format!("gate-session-started 1 {}", gate_session()),
            "gate-receipt-passed 1".to_owned(),
            format!("gate-passed {SHA} 16"),
            format!("review-session-requested 1 2 {SHA} {machine} {gate}"),
            "review-session-started 2".to_owned(),
            "gate-ended 2 10".to_owned(),
            "gate-archived 2".to_owned(),
            format!("review-saved 2 open 1 3 {SHA} 1 0 0 {COMMENT}"),
            "gate-failing 1 review".to_owned(),
            "gate-sending 1 1".to_owned(),
            "send-intent gate-failure 1 1 50".to_owned(),
            "send-typed gate-failure 1 1".to_owned(),
        ] {
            step(rig, &run, &text);
        }
        rig.ledger
            .write(
                &run,
                &Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        show_idle_at_turn_two(rig);
        for _ in 0..2 {
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
                api_error: None,
            }));
        }
        assert!(gating::gate_running(&rig.ledger.read(&run).unwrap()));
        run
    }

    #[test]
    fn the_gate_workspace_is_archived_and_the_next_pass_reads_the_sessions_next_turn() {
        let mut rig = Rig::new();
        let run = wedged(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let after_archive = lines(&rig, &run);
        assert!(
            after_archive.iter().any(|l| l == "gate-archived 1"),
            "{after_archive:?}"
        );
        assert!(
            !after_archive.iter().any(|l| l == "turn-read 2"),
            "{after_archive:?}"
        );
        assert!(rig.worker.inner.calls().contains(&Call::Archive {
            workspace: gate_workspace()
        }));
        assert!(!gating::gate_running(&rig.ledger.read(&run).unwrap()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let read = lines(&rig, &run);
        assert!(
            read.iter().any(|l| l == "turn-read 2"),
            "{read:?} {report:?}"
        );
    }
}

mod a_dispute_the_arbiter_rules_on {
    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::gate;
    use crate::factory::github::Poster;
    use foundry_proto::messages::ARBITER_SINCE;

    const COMMENT: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";
    pub(super) const ARB: &str = "softfac-arbiter";
    const STOP: &str = "F1 is wrong: the test already covers it.\n\nFACTORY-STOP: stuck";
    const FINDING: &str = "F1 | blocker | src/a.rs:1 | it breaks | fix: mend it";

    fn arbiter_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa01))
    }

    fn write(rig: &Rig, run: &RunId, event: Event) {
        rig.ledger
            .write(run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn show(rig: &mut Rig, run: &RunId, arbiter: bool) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let mut view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    review: true,
                    ..Default::default()
                },
            )
            .speaks(builder_machine(), ARBITER_SINCE)
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(3),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 2,
                prompts: 2,
                question: false,
            });
        if arbiter {
            view = view.workspace(workspace_record(
                builder_machine(),
                arbiter_workspace(),
                &gate::arbiter_name(run, 1),
            ));
        }
        rig.view = view.build();
    }

    pub(super) fn disputing(rig: &mut Rig) -> RunId {
        rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n  arbiter: true\n");
        rig.project_settings(|p| p.director = ARB.into());
        rig.shared.director.disputed_finding = foundry_proto::settings::DisputedFindingMode::Rule;
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_arbiter_poster(Arc::new(|| {
                Ok(Poster {
                    login: ARB.into(),
                    token: "ghs_arbiter0123456789abcdefghij".into(),
                })
            }));
        let run = building_with_report(rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        write(
            rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        let machine = builder_machine();
        let gate_ws = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
        for text in [
            "turn-read 1".to_owned(),
            format!("gate-session-requested 1 1 {SHA} main {machine} [\"It works.\"]"),
            format!("gate-created 1 {gate_ws}"),
            "gate-session-started 1 00000000-0000-0000-0000-0000000006e1".to_owned(),
            "gate-receipt-passed 1".to_owned(),
            format!("gate-passed {SHA} 16"),
            "gate-archived 1".to_owned(),
            format!("review-session-requested 1 2 {SHA} {machine} {gate_ws}"),
            "review-session-started 2".to_owned(),
        ] {
            write(rig, &run, Event::StepChanged { step: text });
        }
        write(
            rig,
            &run,
            Event::GateCleanupFailed {
                dir: gate::review_name(&run, 2),
                error: format!(
                    "commit: {SHA}\nexit: 10\nfinding: {FINDING}\nlast: review-gate: open round 1 score 3/5 head {SHA} open 1/0 comment {COMMENT}\n"
                ),
            },
        );
        for text in [
            "gate-ended 2 10".to_owned(),
            "gate-archived 2".to_owned(),
            format!("review-saved 2 open 1 3 {SHA} 1 0 0 {COMMENT} F1"),
            "gate-failing 1 review".to_owned(),
            "gate-sending 1 1".to_owned(),
            "send-intent gate-failure 1 1 50".to_owned(),
            "send-typed gate-failure 1 1".to_owned(),
        ] {
            write(rig, &run, Event::StepChanged { step: text });
        }
        write(
            rig,
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        show(rig, &run, false);
        for _ in 0..6 {
            rig.worker.inner.on_turn(Ok(TurnText {
                message: STOP.into(),
                question: None,
                api_error: None,
            }));
        }
        run
    }

    pub(super) fn arbiter_starts(rig: &Rig) -> usize {
        rig.worker
            .inner
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::StartArbiter { .. }))
            .count()
    }

    fn gates_held(book: &Book) -> Option<u32> {
        book.lock().held.get(&project_id()).map(|held| held.gates)
    }

    #[test]
    fn a_pass_on_a_disputed_stop_starts_the_arbiter_and_holds_one_gate_slot() {
        let mut rig = Rig::new();
        let run = disputing(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
        assert_eq!(gates_held(&rig.book), Some(1), "{report:?}");
        let live = rig
            .status()
            .runs
            .into_iter()
            .find(|live| live.run == run)
            .expect("the run is live");
        assert!(live.holds_gate, "{live:?}");
    }

    #[test]
    fn a_ruling_in_flight_keeps_its_gate_slot_on_the_next_pass_and_once_seeded() {
        let mut rig = Rig::new();
        let run = disputing(&mut rig);
        rig.pass();
        show(&mut rig, &run, true);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
        assert_eq!(gates_held(&rig.book), Some(1), "{report:?}");
        let book = Book::default();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(gates_held(&book), Some(1));
    }

    #[test]
    fn a_stop_by_hand_while_the_arbiter_rules_ends_the_arbiter_session() {
        let mut rig = Rig::new();
        let run = disputing(&mut rig);
        rig.pass();
        assert_eq!(arbiter_starts(&rig), 1);
        write(
            &rig,
            &run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
        show(&mut rig, &run, true);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            rig.worker.inner.calls().contains(&Call::EndSessions {
                workspace: arbiter_workspace()
            }),
            "{report:?}"
        );
    }
}

mod a_ruling_waits_for_the_directors_secret {
    use super::a_dispute_the_arbiter_rules_on::{ARB, arbiter_starts, disputing};
    use super::*;
    use crate::factory::github::{NoPoster, Poster};
    use crate::factory::messages::TIME_LIMIT;
    use crate::wall::system_ms;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    const MINUTE_MS: u64 = 60 * 1000;

    fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn count(rig: &Rig, run: &RunId, prefix: &str) -> usize {
        steps_of(rig, run)
            .iter()
            .filter(|step| step.starts_with(prefix))
            .count()
    }

    fn minutes_used(rig: &Rig, run: &RunId) -> u64 {
        rig.status()
            .runs
            .into_iter()
            .find(|live| &live.run == run)
            .expect("the run is live")
            .minutes_used
    }

    #[test]
    fn a_wait_past_the_time_limit_is_not_charged_and_a_later_pass_asks_once_the_secret_is_held() {
        let t0 = system_ms() - 90 * MINUTE_MS + 1_500;
        let wall = Arc::new(AtomicU64::new(t0));
        let read = wall.clone();
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        let run = disputing(&mut rig);
        let held = Arc::new(AtomicBool::new(false));
        let holds = held.clone();
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_arbiter_poster(Arc::new(move || {
                if holds.load(Ordering::SeqCst) {
                    Ok(Poster {
                        login: ARB.into(),
                        token: "ghs_arbiter0123456789abcdefghij".into(),
                    })
                } else {
                    Err(NoPoster::Missing(format!(
                        "the fleet holds no secret github:{ARB} for the Director"
                    )))
                }
            }));
        wall.store(t0 + 89 * MINUTE_MS, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            count(&rig, &run, "ruling-secret-waiting 1"),
            1,
            "{report:?}"
        );
        assert_eq!(count(&rig, &run, "ruling-requested"), 0, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 0, "{report:?}");
        assert_eq!(rig.hub.labels(5), ["factory:building"], "{report:?}");

        while system_ms() <= t0 + 90 * MINUTE_MS + 200 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        wall.store(system_ms(), Ordering::SeqCst);
        rig.memo = Memo::default();
        held.store(true, Ordering::SeqCst);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            report
                .runs
                .iter()
                .filter(|(r, _)| r == &run)
                .all(|(_, said)| !said.contains(TIME_LIMIT)),
            "{report:?}"
        );
        assert_eq!(count(&rig, &run, "stuck"), 0, "{report:?}");
        assert_eq!(count(&rig, &run, "ruling-requested 1"), 1, "{report:?}");
        assert_eq!(count(&rig, &run, "ruling-secret-waiting"), 1, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
        assert_eq!(rig.hub.labels(5), ["factory:building"], "{report:?}");
        let used = minutes_used(&rig, &run);
        assert!((88..=90).contains(&used), "{used}");
    }
}

mod a_ruling_waiting_30_minutes_for_the_directors_token {
    use super::a_dispute_the_arbiter_rules_on::{ARB, arbiter_starts, disputing};
    use super::*;
    use crate::factory::github::{NoPoster, Poster};
    use crate::wall::system_ms;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    const MINUTE_MS: u64 = 60 * 1000;
    const SAID: &str = "Waiting: the Director's token is not set on";

    struct Waiting {
        rig: Rig,
        run: RunId,
        wall: Arc<AtomicU64>,
        held: Arc<AtomicBool>,
        t0: u64,
    }

    fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn count(rig: &Rig, run: &RunId, prefix: &str) -> usize {
        steps_of(rig, run)
            .iter()
            .filter(|step| step.starts_with(prefix))
            .count()
    }

    fn said(rig: &Rig) -> Vec<(String, String)> {
        rig.hub
            .lock()
            .comments
            .iter()
            .filter(|(_, issue, _, body)| *issue == 5 && body.contains(SAID))
            .map(|(_, _, author, body)| (author.clone(), body.clone()))
            .collect()
    }

    fn waiting() -> Waiting {
        let t0 = system_ms() - 40 * MINUTE_MS;
        let wall = Arc::new(AtomicU64::new(t0));
        let read = wall.clone();
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        let run = disputing(&mut rig);
        let held = Arc::new(AtomicBool::new(false));
        let holds = held.clone();
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_arbiter_poster(Arc::new(move || {
                if holds.load(Ordering::SeqCst) {
                    Ok(Poster {
                        login: ARB.into(),
                        token: "ghs_arbiter0123456789abcdefghij".into(),
                    })
                } else {
                    Err(NoPoster::Missing(format!(
                        "the fleet holds no secret github:{ARB} for the Director"
                    )))
                }
            }));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            count(&rig, &run, "ruling-secret-waiting 1"),
            1,
            "{report:?}"
        );
        Waiting {
            rig,
            run,
            wall,
            held,
            t0,
        }
    }

    fn pass_at(w: &mut Waiting, minutes: u64) -> PassReport {
        w.wall.store(w.t0 + minutes * MINUTE_MS, Ordering::SeqCst);
        let report = w.rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        report
    }

    #[test]
    fn a_wait_of_29_minutes_is_not_listed_and_says_nothing() {
        let mut w = waiting();
        let report = pass_at(&mut w, 29);
        assert!(
            w.rig.status().director_token_missing.is_empty(),
            "{report:?}"
        );
        assert!(said(&w.rig).is_empty(), "{:?}", w.rig.hub.lock().comments);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 0);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
    }

    #[test]
    fn a_wait_of_30_minutes_is_listed_and_said_once_on_the_issue_as_the_factory() {
        let mut w = waiting();
        let report = pass_at(&mut w, 30);
        assert_eq!(
            w.rig.status().director_token_missing,
            vec![w.run.clone()],
            "{report:?}"
        );
        let said = said(&w.rig);
        assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(said[0].0, LOGIN);
        assert!(!said[0].1.to_lowercase().contains("ghs_"), "{said:?}");
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted 1"), 1);
        assert_eq!(w.rig.hub.labels(5), ["factory:building"], "{report:?}");
        assert_eq!(count(&w.rig, &w.run, "stuck"), 0, "{report:?}");
        assert_eq!(count(&w.rig, &w.run, "ruling-requested"), 0, "{report:?}");
    }

    #[test]
    fn a_later_pass_and_a_pass_with_a_fresh_memo_say_it_no_second_time() {
        let mut w = waiting();
        pass_at(&mut w, 30);
        pass_at(&mut w, 31);
        w.rig.memo = Memo::default();
        let report = pass_at(&mut w, 32);
        assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 1);
        assert_eq!(
            w.rig.status().director_token_missing,
            vec![w.run.clone()],
            "{report:?}"
        );
    }

    #[test]
    fn a_post_whose_answer_was_lost_is_found_on_the_issue_and_not_posted_again() {
        let mut posted = waiting();
        pass_at(&mut posted, 30);
        let body = said(&posted.rig)[0].1.clone();
        let mut w = waiting();
        w.rig.hub.fail("issue comment 5 ", 1);
        w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
        w.rig.pass();
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
        w.rig.hub.comment_as(5, LOGIN, &body);
        let report = pass_at(&mut w, 31);
        assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
        assert_eq!(
            count(&w.rig, &w.run, "ruling-secret-posted 1"),
            1,
            "{report:?}"
        );
    }

    fn issue_reads(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("issues/5/comments")))
            .count()
    }

    #[test]
    fn a_retry_after_a_lost_post_reads_the_issue_once_to_find_it() {
        let mut w = waiting();
        w.rig.hub.fail("issue comment 5 ", 1);
        w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
        w.rig.pass();
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
        let before = issue_reads(&w.rig);
        pass_at(&mut w, 31);
        let retry = issue_reads(&w.rig) - before;
        assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted 1"), 1);
        let before = issue_reads(&w.rig);
        pass_at(&mut w, 32);
        let quiet = issue_reads(&w.rig) - before;
        assert_eq!(retry, quiet + 1, "{:?}", w.rig.hub.calls());
    }

    fn standby() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn moved(w: &mut Waiting) {
        w.rig.shared.machines.push(Machine {
            id: standby(),
            name: "standby".into(),
            address: String::new(),
            key: Hex::default(),
        });
        w.rig.shared.limits.insert(standby(), limits(0));
        let read = w.wall.clone();
        w.rig.ledger = Ledger::new(
            w.rig.store.clone(),
            standby(),
            2,
            crate::factory::ledger::testing::shown(),
        )
        .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        w.rig.lease = LeaseState::Held { generation: 2 };
        w.rig.guard = Box::new(AlwaysHeld(2));
        w.rig.memo = Memo::default();
    }

    #[test]
    fn a_post_whose_answer_was_lost_before_a_coordinator_move_is_not_posted_again() {
        let mut posted = waiting();
        pass_at(&mut posted, 30);
        let body = said(&posted.rig)[0].1.clone();
        let mut w = waiting();
        w.rig.hub.fail("issue comment 5 ", 1);
        w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
        w.rig.pass();
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
        w.rig.hub.comment_as(5, LOGIN, &body);
        moved(&mut w);
        let report = pass_at(&mut w, 31);
        assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(
            count(&w.rig, &w.run, "ruling-secret-posted 1"),
            1,
            "{report:?}"
        );
    }

    #[test]
    fn a_coordinator_move_after_the_post_says_it_no_second_time_and_keeps_the_item() {
        let mut w = waiting();
        pass_at(&mut w, 30);
        moved(&mut w);
        let report = pass_at(&mut w, 31);
        assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 1);
        assert_eq!(
            w.rig.status().director_token_missing,
            vec![w.run.clone()],
            "{report:?}"
        );
    }

    #[test]
    fn a_coordinator_move_at_20_minutes_counts_the_30_from_the_first_wait_step() {
        let mut w = waiting();
        pass_at(&mut w, 20);
        moved(&mut w);
        let report = pass_at(&mut w, 29);
        assert!(
            w.rig.status().director_token_missing.is_empty(),
            "{report:?}"
        );
        assert!(said(&w.rig).is_empty(), "{:?}", w.rig.hub.lock().comments);
        let report = pass_at(&mut w, 30);
        assert_eq!(
            w.rig.status().director_token_missing,
            vec![w.run.clone()],
            "{report:?}"
        );
        let said = said(&w.rig);
        assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert!(said[0].1.contains(&format!("{SAID} standby")), "{said:?}");
    }

    #[test]
    fn the_machine_name_in_the_comment_pings_no_one_and_forges_no_marker() {
        let mut w = waiting();
        for machine in &mut w.rig.shared.machines {
            if machine.id == me() {
                machine.name = "x@octocat<!--y".into();
            }
        }
        pass_at(&mut w, 30);
        let said = said(&w.rig);
        assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
        assert!(
            said[0].1.contains("x@\u{200b}octocat<\u{200b}!--y"),
            "{said:?}"
        );
        assert!(!said[0].1.contains("@octocat"), "{said:?}");
        assert!(!said[0].1.contains("<!--y"), "{said:?}");
    }

    #[test]
    fn the_item_goes_once_the_ruling_is_asked() {
        let mut w = waiting();
        pass_at(&mut w, 30);
        w.held.store(true, Ordering::SeqCst);
        let report = pass_at(&mut w, 33);
        assert_eq!(count(&w.rig, &w.run, "ruling-requested 1"), 1, "{report:?}");
        assert_eq!(arbiter_starts(&w.rig), 1, "{report:?}");
        assert!(
            w.rig.status().director_token_missing.is_empty(),
            "{report:?}"
        );
        assert_eq!(said(&w.rig).len(), 1);
        assert_eq!(w.rig.hub.labels(5), ["factory:building"], "{report:?}");
    }
}

mod pass_routing_recovery {
    use super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::messages::TIME_LIMIT;
    use crate::wall::system_ms;

    const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;

    fn write(rig: &Rig, run: &RunId, event: Event) {
        rig.ledger
            .write(run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn step(rig: &Rig, run: &RunId, text: &str) {
        write(rig, run, Event::StepChanged { step: text.into() });
    }

    fn said_of(report: &PassReport, run: &RunId) -> String {
        report
            .runs
            .iter()
            .find(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"))
    }

    fn events_of(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .map(|e| e.event.clone())
            .collect()
    }

    fn two_hours_ago(rig: &mut Rig, make: impl FnOnce(&mut Rig) -> RunId) -> RunId {
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
        let run = make(rig);
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        run
    }

    fn pending_round(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        write(
            rig,
            &run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: "fac/5-1".into(),
                items: vec!["a".into()],
                message: "fix it".into(),
            },
        );
        run
    }

    #[test]
    fn a_feedback_round_that_is_stopped_by_hand_goes_stuck() {
        let mut rig = Rig::new();
        let run = pending_round(&mut rig);
        write(
            &rig,
            &run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), "stuck: stopped by hand");
        assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
    }

    #[test]
    fn a_feedback_round_that_hangs_past_the_time_limit_goes_stuck_for_it() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, pending_round);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), format!("stuck: {TIME_LIMIT}"));
        assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
    }

    #[test]
    fn a_run_whose_report_starts_the_gate_forwards_no_comment_in_the_same_pass() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.hub
            .comment_as(5, "tom", "please also handle the empty case");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.contains("gate: "), "{said}");
        assert!(!said.contains("forward"), "{said}");
        let activity_reads = rig
            .hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
            .count();
        assert_eq!(activity_reads, 0, "{said}");
    }

    #[test]
    fn a_fleet_gate_waiting_before_its_checkout_past_the_time_limit_goes_stuck_for_it() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, |rig| {
            let run = building_with_report(rig);
            write(
                rig,
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
            );
            step(
                rig,
                &run,
                &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
            );
            run
        });
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), format!("stuck: {TIME_LIMIT}"));
        let events = events_of(&rig, &run);
        assert_eq!(
            events[events.len() - 3..],
            ["stuck", "state_changed", "finished"]
        );
    }

    fn a_checked_out_gate(rig: &Rig, run: &RunId, attempt: u32) {
        write(
            rig,
            run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(
            rig,
            run,
            &format!(
                "gate-requested {attempt} {attempt} {SHA} {SHA} {}",
                builder_machine()
            ),
        );
        step(
            rig,
            run,
            &format!(
                "gate-created {attempt} {}",
                WorkspaceId(uuid::Uuid::from_u128(0x6a0 + u128::from(attempt)))
            ),
        );
        write(
            rig,
            run,
            Event::GateCheckout {
                attempt,
                dir: format!("fac/5-1-g{attempt}"),
                sha: SHA.into(),
                base_sha: SHA.into(),
            },
        );
    }

    fn is_left_to_its_gate(rig: &mut Rig, run: &RunId) {
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, run);
        assert!(said.starts_with("gate: "), "{said}");
        assert!(!said.contains(TIME_LIMIT), "{said}");
        let events = events_of(rig, run);
        assert!(
            !events.iter().any(|e| e == "stuck" || e == "finished"),
            "{events:?}"
        );
    }

    #[test]
    fn a_fleet_gate_past_its_checkout_past_the_time_limit_is_left_to_the_gate() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, |rig| {
            let run = building_with_report(rig);
            a_checked_out_gate(rig, &run, 1);
            run
        });
        is_left_to_its_gate(&mut rig, &run);
    }

    #[test]
    fn a_fleet_gate_checked_out_after_a_send_back_past_the_time_limit_is_left_to_the_gate() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, |rig| {
            let run = building_with_report(rig);
            a_checked_out_gate(rig, &run, 1);
            write(
                rig,
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 1,
                    duration_ms: 1000,
                },
            );
            step(rig, &run, "gate-failing 1 command");
            write(
                rig,
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            a_checked_out_gate(rig, &run, 2);
            run
        });
        is_left_to_its_gate(&mut rig, &run);
    }

    #[test]
    fn a_building_run_whose_gate_is_in_flight_while_a_resume_has_it_forwards_no_comment() {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        write(
            &rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(
            &rig,
            &run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
        );
        write(
            &rig,
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(1),
                branch: Some("fac/5-1".into()),
                t3_error: None,
                ended_in_pass: 1,
            },
        );
        write(
            &rig,
            &run,
            Event::SessionLaunched {
                thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                worktree: None,
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Working).at(2),
            )
            .build();
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.hub
            .comment_as(5, "tom", "please also handle the empty case");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(said, "build: Running");
        let activity_reads = rig
            .hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
            .count();
        assert_eq!(activity_reads, 0, "{said}");
    }

    fn finish(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
    }

    fn seeded_with_a_run_and_a_gate_waiting(rig: &Rig) -> RunId {
        let run = rig.run_in(3, 1, State::Building);
        rig.book.seed(
            project_id(),
            Held {
                runs: 1,
                gates: 0,
                queued: vec![super::book::Waited {
                    run: RunId::new(REPO, 4, 1).unwrap(),
                    attempt: 1,
                    kind: crate::factory::ledger::steps::QueuedKind::Gate,
                    ms: 1,
                    login: LOGIN.into(),
                }],
                ..Held::default()
            },
        );
        assert_eq!(rig.book.runs_free(3), 2);
        assert_eq!(rig.book.queued().len(), 1);
        run
    }

    #[test]
    fn a_pass_without_the_lease_token_clears_what_the_book_was_seeded_with() {
        let mut rig = Rig::new();
        let run = seeded_with_a_run_and_a_gate_waiting(&rig);
        finish(&rig, &run);
        rig.lease = LeaseState::NoToken;
        rig.pass();
        assert_eq!(rig.book.runs_free(3), 3);
        assert!(rig.book.queued().is_empty(), "{:?}", rig.book.queued());
    }

    #[test]
    fn a_pass_whose_guard_fails_clears_what_the_book_was_seeded_with() {
        let mut rig = Rig::new();
        let run = seeded_with_a_run_and_a_gate_waiting(&rig);
        finish(&rig, &run);
        rig.guard = Box::new(Lost);
        rig.pass();
        assert_eq!(rig.book.runs_free(3), 3);
        assert!(rig.book.queued().is_empty(), "{:?}", rig.book.queued());
    }

    fn mover() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn place_on_host(slotless: bool) -> crate::factory::worker::HostPlace {
        crate::factory::worker::HostPlace {
            workspace: "fac/5-1".into(),
            waits_on: None,
            rested: false,
            slotless,
            excused: Vec::new(),
            power: None,
            workspaces: Vec::new(),
        }
    }

    #[test]
    fn a_slotless_triage_run_is_not_a_slot_freed_for_its_issue_s_claim() {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.fleet_settings(|f| f.max_runs = 1);
        let holder = rig.run_in(6, 1, State::Building);
        rig.hub.issue(6, &["factory:building"]);
        rig.hub.edit(6, |i| i.assignees = vec![LOGIN.into()]);
        rig.worker
            .inner
            .on_host_place(&holder, place_on_host(false));
        let slotless = rig.run_in(5, 1, State::Triage);
        rig.hub.ready(5);
        rig.worker
            .inner
            .on_host_place(&slotless, place_on_host(true));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            rig.hub
                .writes()
                .iter()
                .all(|w| !w.contains("foundry:claim")),
            "{:?}",
            rig.hub.writes()
        );
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(super::super::NO_SLOT),
            "{report:?}"
        );
    }

    #[test]
    fn an_unconfirmed_run_in_stuck_is_finished() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = RunId::new(REPO, 5, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            Event::Stuck {
                reason: "it could not go on".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::StateChanged {
                from: State::Triage,
                to: State::Stuck,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        assert_finished_stuck_unwritten(&mut rig, &run, "it could not go on", false);
    }

    fn assert_finished_stuck_unwritten(rig: &mut Rig, run: &RunId, reason: &str, retryable: bool) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let events = rig.ledger.read(run).unwrap();
        let finished = events
            .iter()
            .find(|e| e.event == "finished")
            .unwrap_or_else(|| panic!("{:?} {report:?}", events_of(rig, run)));
        assert_eq!(finished.data["outcome"], "stuck");
        assert!(
            rig.hub.writes().iter().all(|w| !w.contains("issues/5")),
            "{:?}",
            rig.hub.writes()
        );
        assert!(
            rig.hub.lock().issues[&5]
                .labels
                .iter()
                .any(|l| l == "factory:stuck")
        );
        rig.pass();
        let status = rig.status();
        assert!(status.runs.iter().all(|r| &r.run != run), "{status:?}");
        let held = status
            .held_up
            .iter()
            .find(|h| &h.run == run)
            .unwrap_or_else(|| panic!("{:?}", status.held_up));
        let stuck_ms = rig
            .store
            .lock()
            .unwrap()
            .run_events(run)
            .unwrap()
            .iter()
            .rev()
            .find(|e| e.event == "stuck")
            .map(|e| e.ms);
        assert_eq!(held.kind, HeldUpKind::Stuck, "{held:?}");
        assert_eq!(held.reason, reason, "{held:?}");
        assert_eq!(held.retryable, retryable, "{held:?}");
        assert!(held.held_since.is_some(), "{held:?}");
        assert_eq!(held.held_since, stuck_ms, "{held:?}");
        assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
    }

    fn unconfirmed_in_triage(rig: &Rig) -> RunId {
        rig.hub.issue(5, &["factory:stuck"]);
        let run = RunId::new(REPO, 5, 1).unwrap();
        for event in [
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
        ] {
            write(rig, &run, event);
        }
        run
    }

    #[test]
    fn an_unconfirmed_run_with_a_stuck_line_in_triage_is_finished() {
        let mut rig = Rig::new();
        let run = unconfirmed_in_triage(&rig);
        write(
            &rig,
            &run,
            Event::Stuck {
                reason: "it could not go on".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        assert_finished_stuck_unwritten(&mut rig, &run, "it could not go on", false);
    }

    #[test]
    fn an_unconfirmed_run_whose_stuck_path_began_in_triage_is_finished() {
        let mut rig = Rig::new();
        let run = unconfirmed_in_triage(&rig);
        step(
            &rig,
            &run,
            r#"stuck-stop {"code":"label-removed","stop":{"reason":"a person moved it"}}"#,
        );
        assert_finished_stuck_unwritten(&mut rig, &run, "a person moved it", true);
    }

    #[test]
    fn a_feedback_round_whose_stop_by_hand_already_went_stuck_is_carried_out() {
        let mut rig = Rig::new();
        let run = pending_round(&mut rig);
        for event in [
            Event::StopRequested {
                by: "operator".into(),
            },
            Event::Stuck {
                reason: "stopped by hand".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
        ] {
            write(&rig, &run, event);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), "stuck: stopped by hand");
        assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
    }

    #[test]
    fn a_run_whose_report_queues_its_gate_for_a_slot_forwards_no_comment_while_it_waits() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_gates = 1);
        let fleet = rig.book.ticket(other_project());
        assert!(rig.book.begin(
            fleet,
            Held {
                gates: 1,
                ..Held::default()
            }
        ));
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.hub
            .comment_as(5, "tom", "please also handle the empty case");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.contains("gate: Queued"), "{said}");
        let activity_reads = rig
            .hub
            .calls()
            .iter()
            .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
            .count();
        assert_eq!(activity_reads, 0, "{said}");
    }

    fn book_refreshed_by(rig: &mut Rig, lose: impl FnOnce(&mut Rig)) {
        let kept = rig.run_in(3, 1, State::Building);
        let ended = rig.run_in(4, 1, State::Building);
        rig.book.seed(
            project_id(),
            Held {
                runs: 2,
                ..Held::default()
            },
        );
        assert_eq!(rig.book.runs_free(3), 1);
        finish(rig, &ended);
        lose(rig);
        rig.pass();
        assert_eq!(rig.book.runs_free(3), 2, "{kept:?} still holds its slot");
    }

    #[test]
    fn a_pass_without_the_lease_token_keeps_the_slot_of_a_run_still_live() {
        book_refreshed_by(&mut Rig::new(), |rig| rig.lease = LeaseState::NoToken);
    }

    #[test]
    fn a_pass_whose_guard_fails_keeps_the_slot_of_a_run_still_live() {
        book_refreshed_by(&mut Rig::new(), |rig| rig.guard = Box::new(Lost));
    }

    fn gate_slot_free_after(rig: &mut Rig, gate_ends: bool, lose: impl FnOnce(&mut Rig)) -> bool {
        let run = rig.run_in(3, 1, State::Building);
        step(
            rig,
            &run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
        );
        rig.book.seed(
            project_id(),
            Held {
                runs: 1,
                gates: 1,
                ..Held::default()
            },
        );
        if gate_ends {
            finish(rig, &run);
        }
        lose(rig);
        rig.pass();
        let other = rig.book.ticket(other_project());
        rig.book.take_gate(other, 1, None)
    }

    #[test]
    fn a_pass_without_the_lease_token_frees_the_gate_slot_of_a_run_that_finished() {
        assert!(gate_slot_free_after(&mut Rig::new(), true, |rig| {
            rig.lease = LeaseState::NoToken;
        }));
    }

    #[test]
    fn a_pass_whose_guard_fails_frees_the_gate_slot_of_a_run_that_finished() {
        assert!(gate_slot_free_after(&mut Rig::new(), true, |rig| {
            rig.guard = Box::new(Lost);
        }));
    }

    #[test]
    fn a_pass_without_the_lease_token_keeps_the_gate_slot_of_a_gate_in_flight() {
        assert!(!gate_slot_free_after(&mut Rig::new(), false, |rig| {
            rig.lease = LeaseState::NoToken;
        }));
    }

    #[test]
    fn a_pass_whose_guard_fails_keeps_the_gate_slot_of_a_gate_in_flight() {
        assert!(!gate_slot_free_after(&mut Rig::new(), false, |rig| {
            rig.guard = Box::new(Lost);
        }));
    }

    #[test]
    fn a_pass_without_the_lease_token_frees_the_slot_of_a_run_its_host_refused() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        let run = rig.run_in(3, 1, State::Building);
        rig.worker.inner.on_host_place(&run, place_on_host(true));
        rig.book.seed(
            project_id(),
            Held {
                runs: 1,
                ..Held::default()
            },
        );
        rig.lease = LeaseState::NoToken;
        rig.pass();
        assert_eq!(rig.book.runs_free(3), 3);
    }

    #[test]
    fn a_live_run_whose_claim_moved_shows_the_machine_it_moved_to() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        rig.hub.issue(5, &["factory:building"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        step(&rig, &run, &format!("claim-moved {}", mover()));
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert_eq!(live.machine, mover(), "{live:?}");
    }
}

mod a_host_project_s_resume {
    use super::following_a_building_run::building_with_report;
    use super::*;

    fn said_of(report: &PassReport, run: &RunId) -> String {
        report
            .runs
            .iter()
            .find(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"))
    }

    fn create_targets(rig: &Rig) -> Vec<Target> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect()
    }

    pub(super) fn interrupted_with_its_resume_owed(rig: &mut Rig) -> RunId {
        let run = building_with_report(rig);
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        rig.view = StoreView::builder()
            .online(me())
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(
                    builder_machine(),
                    session,
                    workspace,
                    SessionState::Unreachable,
                )
                .at(3),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 2,
                question: false,
            })
            .unreachable(
                builder_machine(),
                crate::factory::runs::progress::UNREACHABLE_FOR,
            )
            .build();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(create_targets(rig).is_empty(), "{report:?}");
        rig.view = fleet();
        let asked = "resume-archive-asked 1".to_owned();
        if !steps_of(rig, &run).contains(&asked) {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(create_targets(rig).is_empty(), "{report:?}");
        }
        let steps = steps_of(rig, &run);
        assert!(steps.contains(&asked), "{steps:?}");
        run
    }

    fn interrupted_at_the_host_with_its_resume_owed(rig: &mut Rig) -> RunId {
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        interrupted_with_its_resume_owed(rig)
    }

    #[test]
    fn it_waits_while_the_host_does_not_answer() {
        let mut rig = Rig::new();
        let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
        rig.host_online = Some(false);
        let before = rig.ledger.read(&run).unwrap().len();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.starts_with("the resume waits for host vims"), "{said}");
        assert_eq!(rig.ledger.read(&run).unwrap().len(), before, "{said}");
        assert!(create_targets(&rig).is_empty(), "{said}");
    }

    fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn it_asks_no_claim_room_and_waits_in_its_own_create_at_the_host() {
        let mut rig = Rig::new();
        let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
        rig.worker.inner.on_room(Err("no room for a claim".into()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims)],
            "{said}"
        );
        let steps = steps_of(&rig, &run);
        assert!(
            !steps.iter().any(|s| s.starts_with("resume-workspace")),
            "{said}: {steps:?}"
        );

        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims), Target::Host(HostKind::Vims)],
            "{said}"
        );
    }

    #[test]
    fn a_create_the_host_holds_for_room_spends_nothing_and_is_asked_again_until_it_is_made() {
        let mut rig = Rig::new();
        let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
        for _ in 0..2 {
            rig.worker
                .host_create
                .lock()
                .unwrap()
                .push_back(Err(WorkerError::Unreachable("waits for room".into())));
        }
        let made = WorkspaceId(uuid::Uuid::from_u128(0x7e1));
        rig.worker.host_create.lock().unwrap().push_back(Ok(made));
        let at_host = format!("resume-machine 1 {}", Target::Host(HostKind::Vims));
        for passes in 1..=2 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let said = said_of(&report, &run);
            assert_eq!(
                create_targets(&rig),
                vec![Target::Host(HostKind::Vims); passes],
                "{said}"
            );
            let steps = steps_of(&rig, &run);
            assert_eq!(
                steps
                    .iter()
                    .filter(|s| s.starts_with("resume-machine "))
                    .collect::<Vec<_>>(),
                vec![&at_host],
                "{said}: {steps:?}"
            );
            assert!(
                !steps
                    .iter()
                    .any(|s| s.starts_with("resume-workspace") || s.contains("given-up")),
                "{said}: {steps:?}"
            );
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims); 3],
            "{said}"
        );
        let steps = steps_of(&rig, &run);
        assert!(
            steps.contains(&format!("resume-workspace 1 {made}")),
            "{said}: {steps:?}"
        );
        assert!(
            !steps.iter().any(|s| s.contains("given-up")),
            "{said}: {steps:?}"
        );
    }

    #[test]
    fn it_is_placed_at_the_host_when_the_host_answers_with_room() {
        let mut rig = Rig::new();
        let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims)],
            "{said}"
        );
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
        let picked = format!("resume-machine 1 {}", Target::Host(HostKind::Vims));
        let steps = steps_of(&rig, &run);
        assert!(steps.contains(&picked), "{said}: {steps:?}");
    }

    #[test]
    fn a_project_with_no_host_places_it_on_a_fleet_machine() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.starts_with("resume: "), "{said}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Machine(builder_machine())],
            "{said}"
        );
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    }

    #[test]
    fn a_run_claimed_on_a_fleet_machine_before_the_host_was_turned_on_resumes_on_the_fleet() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig);
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.starts_with("resume: "), "{said}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Machine(builder_machine())],
            "{said}"
        );
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
        let picked = format!("resume-machine 1 {}", builder_machine());
        let steps = steps_of(&rig, &run);
        assert!(steps.contains(&picked), "{said}: {steps:?}");
    }

    fn a_claim_moved_off_a_fleet_machine_long_gone(host_online: bool, room: Option<&str>) {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(host_online);
        if let Some(why) = room {
            rig.worker.inner.on_room(Err(why.into()));
        }
        let gone = MachineId(uuid::Uuid::from_u128(0x7a2));
        let run = RunId::new(REPO, 5, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = |step: &str| Event::StepChanged { step: step.into() };
        for event in [
            step(&format!("approved {LABELED_AT}")),
            Event::Claimed {
                machine: gone.to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            step("launch-model opus"),
            step("workspace-requested fac/5-1"),
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .unreachable(gone, Duration::from_secs(15 * 60))
            .build();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        let moved = format!("claim-moved {}", builder_machine());
        assert!(steps_of(&rig, &run).contains(&moved), "{said}");
        assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    }

    #[test]
    fn a_claim_moved_off_a_fleet_machine_long_gone_is_still_placed_on_the_fleet() {
        a_claim_moved_off_a_fleet_machine_long_gone(true, None);
    }

    #[test]
    fn a_claim_moved_off_a_fleet_machine_long_gone_does_not_wait_on_a_silent_or_full_host() {
        a_claim_moved_off_a_fleet_machine_long_gone(false, Some("no room on the host"));
    }
}

mod each_run_on_its_own_host {
    use super::*;
    use crate::factory::worker::HostPlace;

    fn vims_run_finishing(rig: &mut Rig, issue: u64) -> RunId {
        let run = RunId::new(REPO, issue, 1).unwrap();
        rig.project.host = None;
        rig.project.finishing.insert(run.clone(), HostKind::Vims);
        run
    }

    fn create_targets(rig: &Rig) -> Vec<Target> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect()
    }

    fn building(rig: &Rig, issue: u64) -> RunId {
        let run = rig.run_in(issue, 1, State::Building);
        rig.hub.issue(issue, &[State::Building.label()]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        run
    }

    fn claimed_at_vims(rig: &Rig, issue: u64, attempt: u32) {
        let run = RunId::new(REPO, issue, attempt).unwrap();
        rig.hub.issue(issue, &["factory:triage"]);
        rig.hub
            .edit(issue, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            issue,
            LOGIN,
            &crate::factory::github::claim_comment(&run, &Target::Host(HostKind::Vims)),
        );
    }

    #[test]
    fn a_vims_claim_of_a_run_that_finishes_on_vims_is_not_foreign() {
        let mut rig = Rig::new();
        vims_run_finishing(&mut rig, 5);
        claimed_at_vims(&rig, 5, 1);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(report.foreign, vec![], "{report:?}");
    }

    #[test]
    fn a_vims_claim_of_an_attempt_that_is_not_finishing_stays_foreign() {
        let mut rig = Rig::new();
        vims_run_finishing(&mut rig, 5);
        claimed_at_vims(&rig, 5, 2);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            report.foreign,
            vec![ForeignClaim {
                issue: 5,
                title: "Issue 5".into(),
                state: "triage".into(),
            }]
        );
    }

    #[test]
    fn a_vims_run_resumes_on_vims_with_the_projects_vims_switch_off() {
        let mut rig = Rig::new();
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        vims_run_finishing(&mut rig, 5);
        let run = super::a_host_project_s_resume::interrupted_with_its_resume_owed(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims)],
            "{run}: {report:?}"
        );
        assert!(rig.worker.inner.rooms().is_empty(), "{report:?}");
    }

    #[test]
    fn a_ready_issue_is_claimed_on_the_fleet_while_a_vims_run_finishes() {
        let mut rig = Rig::new();
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        vims_run_finishing(&mut rig, 5);
        building(&rig, 5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        assert!(
            create_targets(&rig)
                .iter()
                .all(|target| matches!(target, Target::Machine(_))),
            "{:?}",
            create_targets(&rig)
        );
    }

    #[test]
    fn a_vims_run_shows_its_host_with_the_projects_vims_switch_off() {
        let mut rig = Rig::new();
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        let run = vims_run_finishing(&mut rig, 5);
        building(&rig, 5);
        rig.worker.inner.on_host_place(
            &run,
            HostPlace {
                workspace: "fac/5-1".into(),
                waits_on: None,
                rested: false,
                slotless: false,
                excused: Vec::new(),
                power: None,
                workspaces: Vec::new(),
            },
        );
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert_eq!(
            live.host.as_ref().map(|host| host.kind),
            Some(HostKind::Vims),
            "{live:?}"
        );
    }

    #[test]
    fn a_fleet_run_of_a_project_on_vims_has_no_place_on_vims() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        let run = building(&rig, 5);
        rig.pass();
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert_eq!(live.host, None, "{live:?}");
    }

    #[test]
    fn a_vims_run_s_order_comes_from_its_host_with_the_projects_vims_switch_off() {
        let mut rig = Rig::new();
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.project.host = None;
        let carrying_on = building(&rig, 1);
        let gating = building(&rig, 2);
        rig.ledger
            .write(
                &gating,
                &Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let rested = building(&rig, 3);
        let both = building(&rig, 4);
        rig.ledger
            .write(
                &both,
                &Event::StepChanged {
                    step: format!("gate-requested 1 1 {SHA} {SHA2} vims"),
                },
                &Cause::new(CauseStep::Gate, "test"),
            )
            .unwrap();
        rig.claimed_at = None;
        let fleet = building(&rig, 5);
        rig.ledger
            .write(
                &fleet,
                &Event::PrOpened {
                    pr: 15,
                    url: "https://github.com/rawphp/softfac/pull/15".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        for run in [&carrying_on, &gating, &rested, &both] {
            rig.project.finishing.insert(run.clone(), HostKind::Vims);
        }
        for run in [&rested, &both] {
            rig.worker.inner.on_host_place(
                run,
                HostPlace {
                    workspace: "fac/5-1".into(),
                    waits_on: None,
                    rested: true,
                    slotless: false,
                    excused: Vec::new(),
                    power: None,
                    workspaces: Vec::new(),
                },
            );
        }
        let report = rig.pass();
        let order: Vec<RunId> = report.runs.iter().map(|(run, _)| run.clone()).collect();
        assert_eq!(
            order,
            [rested, gating, both, carrying_on, fleet],
            "{:?}",
            report.runs
        );
    }

    fn refused_place() -> HostPlace {
        HostPlace {
            workspace: "fac/5-1".into(),
            waits_on: Some("QUOTA_EXCEEDED: the quota is spent".into()),
            rested: false,
            slotless: true,
            excused: Vec::new(),
            power: None,
            workspaces: Vec::new(),
        }
    }

    fn triage_on_vims(rig: &mut Rig, issue: u64) -> RunId {
        rig.host_online = Some(true);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        vims_run_finishing(rig, issue);
        let run = rig.run_in(issue, 1, State::Triage);
        rig.hub.issue(issue, &[State::Triage.label()]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        rig.claimed_at = None;
        rig.worker.inner.on_host_place(&run, refused_place());
        run
    }

    #[test]
    fn a_vims_run_whose_create_was_refused_holds_no_slot_with_the_projects_vims_switch_off() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = triage_on_vims(&mut rig, 5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
        assert_eq!(rig.book.runs_free(1), 1);
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(!live.holds_slot, "{live:?}");
    }

    #[test]
    fn a_ready_issue_takes_the_slot_a_refused_vims_run_does_not_hold() {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 1);
        triage_on_vims(&mut rig, 5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
    }

    #[test]
    fn a_fleet_run_of_a_project_on_vims_holds_its_slot_whatever_vims_says_of_it() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = building(&rig, 5);
        rig.worker.inner.on_host_place(&run, refused_place());
        rig.pass();
        assert!(rig.worker.inner.grants().is_empty());
        assert_eq!(rig.book.runs_free(1), 0);
        let status = rig.status();
        let live = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("a live run");
        assert!(live.holds_slot, "{live:?}");
    }

    #[test]
    fn three_passes_on_which_vims_could_not_be_reached_raise_idle_with_the_projects_vims_switch_off()
     {
        let mut rig = Rig::new();
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        vims_run_finishing(&mut rig, 5);
        building(&rig, 5);
        rig.host_online = Some(false);
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        let idle = rig.status().idle.expect("idle on the third pass");
        assert!(
            idle.contains("Vims has not answered for 3 passes"),
            "{idle}"
        );
    }

    #[test]
    fn the_hosts_the_unfinished_runs_were_claimed_at_are_read_without_a_run_s_events() {
        let mut rig = Rig::new();
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        let on_vims = rig.run_in(5, 1, State::Building);
        let ended = rig.run_in(6, 1, State::Building);
        rig.ledger
            .write(
                &ended,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.claimed_at = None;
        let on_fleet = rig.run_in(7, 1, State::Building);
        let ids_and_claims = 3 + 3;
        let before = Store::run_rows_read();
        let hosts = run_hosts(&rig.store.lock().unwrap(), REPO).unwrap();
        assert_eq!(Store::run_rows_read() - before, ids_and_claims);
        assert_eq!(
            hosts,
            BTreeMap::from([(on_vims, Some(HostKind::Vims)), (on_fleet, None)])
        );
    }

    #[test]
    fn a_run_claimed_again_keeps_the_host_of_its_first_claim_as_the_pass_reads_it() {
        let mut rig = Rig::new();
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        let run = rig.run_in(5, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let hosts = run_hosts(&rig.store.lock().unwrap(), REPO).unwrap();
        let known = known_of(&rig.ledger, REPO).unwrap();
        let pass_reads = known
            .iter()
            .find(|known| known.info.id == run)
            .map(Known::host);
        assert_eq!(pass_reads, Some(Some(HostKind::Vims)));
        assert_eq!(hosts.get(&run).copied(), pass_reads);
    }
}

mod run_notes_and_gate_detail {
    use super::*;

    fn live(rig: &Rig, run: &RunId) -> foundry_proto::factory::LiveRun {
        rig.status()
            .runs
            .into_iter()
            .find(|live| &live.run == run)
            .expect("the run is live")
    }

    #[test]
    fn a_gated_run_lists_its_gate_workspace_and_the_machine_it_runs_on() {
        let mut rig = Rig::new();
        let run = a_reported_pull_request_cut_off_at_work::gated(&mut rig);
        let live = live(&rig, &run);
        assert!(
            live.workspaces
                .contains(&WorkspaceId(uuid::Uuid::from_u128(0x6a7))),
            "{live:?}"
        );
        assert!(live.gate_machine.is_some(), "{live:?}");
        assert!(!live.stop_requested, "{live:?}");
    }

    #[test]
    fn a_run_this_build_cannot_read_is_listed_as_unreadable() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        a_run_this_build_cannot_read::unreadable_row(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let status = rig.status();
        assert_eq!(status.unreadable, vec![run.clone()]);
        assert!(!status.runs.iter().any(|live| live.run == run));
    }

    #[test]
    fn a_note_is_capped_at_200_characters_on_a_character_boundary() {
        let long = "é".repeat(300);
        let note = capped(&long);
        assert_eq!(note.chars().count(), 200);
        assert_eq!(note, "é".repeat(200));
        assert_eq!(capped("short"), "short");
    }

    fn pr_open_unarchived(rig: &mut Rig, issue: u64) -> RunId {
        let run = RunId::new(REPO, issue, 1).unwrap();
        let write = |event: Event| {
            rig.ledger
                .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        };
        let note = |text: &str| write(Event::StepChanged { step: text.into() });
        let moved = |from, to| write(Event::StateChanged { from, to });
        note(&format!("approved {LABELED_AT}"));
        write(Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        });
        moved(State::Ready, State::Triage);
        note("launch-model opus");
        note(&format!("workspace-requested fac/{issue}-1"));
        let old = uuid::Uuid::from_u128(0xa0);
        note(&format!("workspace-created {old}"));
        note("approval-rechecked");
        write(Event::SessionLaunched {
            thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
            worktree: Some(old.to_string()),
            branch: Some(format!("fac/{issue}-1")),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        });
        moved(State::Triage, State::Building);
        write(Event::PrOpened {
            pr: 12,
            url: "https://github.com/rawphp/softfac/pull/12".into(),
        });
        write(Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        });
        note(&format!("gate-passed {SHA} 1"));
        note("build-session-ended");
        note("gate-results-posted");
        moved(State::Building, State::PrOpen);
        rig.hub.issue(issue, &["factory:pr-open"]);
        rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.lock().pulls.insert(12, format!("fac/{issue}-1"));
        run
    }

    #[test]
    fn a_pr_open_run_whose_build_is_not_cleaned_up_has_its_gate_step_run_in_feedback() {
        let mut rig = Rig::new();
        let run = pr_open_unarchived(&mut rig, 8);
        assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said: Vec<&String> = report
            .runs
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, s)| s)
            .collect();
        assert!(said.iter().any(|s| s.starts_with("gate: ")), "{said:?}");
        let steps: Vec<String> = rig
            .ledger
            .read(&run)
            .unwrap()
            .iter()
            .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
            .collect();
        assert!(
            steps.iter().any(|step| step.starts_with("build-archiving")),
            "{steps:?}"
        );
    }
}

mod pr_open_cleanup_routing {
    use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::pass_reviewed;
    use super::*;

    const ISSUE: u64 = 5;

    fn gate_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x6a7))
    }

    fn build_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa0))
    }

    struct Left {
        session_ended: bool,
        gate_archived: bool,
    }

    const CLEAN: Left = Left {
        session_ended: true,
        gate_archived: true,
    };

    fn write(rig: &Rig, run: &RunId, event: Event) {
        rig.ledger
            .write(run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }

    fn note(rig: &Rig, run: &RunId, text: &str) {
        write(rig, run, Event::StepChanged { step: text.into() });
    }

    fn pr_open(rig: &mut Rig, left: &Left) -> RunId {
        let run = RunId::new(REPO, ISSUE, 1).unwrap();
        let moved = |rig: &Rig, from, to| write(rig, &run, Event::StateChanged { from, to });
        note(rig, &run, &format!("approved {LABELED_AT}"));
        write(
            rig,
            &run,
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
        );
        moved(rig, State::Ready, State::Triage);
        note(rig, &run, "launch-model opus");
        note(rig, &run, &format!("workspace-requested fac/{ISSUE}-1"));
        note(
            rig,
            &run,
            &format!("workspace-created {}", build_workspace()),
        );
        note(rig, &run, "approval-rechecked");
        write(
            rig,
            &run,
            Event::SessionLaunched {
                thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
                worktree: Some(build_workspace().to_string()),
                branch: Some(format!("fac/{ISSUE}-1")),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            },
        );
        moved(rig, State::Triage, State::Building);
        write(
            rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        note(
            rig,
            &run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
        );
        note(rig, &run, &format!("gate-created 1 {}", gate_workspace()));
        write(
            rig,
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 1000,
            },
        );
        note(rig, &run, &format!("gate-passed {SHA} 1"));
        if left.gate_archived {
            note(rig, &run, "gate-archiving 1");
            note(rig, &run, "gate-archived 1");
        }
        if left.session_ended {
            note(rig, &run, "build-session-ended");
        }
        for text in ["build-archiving", "build-archived", "gate-results-posted"] {
            note(rig, &run, text);
        }
        moved(rig, State::Building, State::PrOpen);
        rig.hub.issue(ISSUE, &["factory:pr-open"]);
        rig.hub.edit(ISSUE, |i| i.assignees = vec![LOGIN.into()]);
        rig.hub.lock().pulls.insert(12, format!("fac/{ISSUE}-1"));
        run
    }

    fn steps(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter(|event| event.event == "step_changed")
            .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .collect()
    }

    #[test]
    fn a_pr_open_run_whose_gate_workspace_is_held_has_it_archived_by_one_pass() {
        let mut rig = Rig::new();
        let run = pr_open(
            &mut rig,
            &Left {
                session_ended: true,
                gate_archived: false,
            },
        );
        assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let steps = steps(&rig, &run);
        assert!(steps.iter().any(|s| s == "gate-archived 1"), "{steps:?}");
        assert!(rig.worker.inner.calls().contains(&Call::Archive {
            workspace: gate_workspace()
        }));
        assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    }

    #[test]
    fn a_pr_open_run_whose_build_session_was_not_ended_has_it_ended_by_one_pass() {
        let mut rig = Rig::new();
        let run = pr_open(
            &mut rig,
            &Left {
                session_ended: false,
                gate_archived: true,
            },
        );
        assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let steps = steps(&rig, &run);
        assert!(
            steps.iter().any(|s| s == "build-session-ended"),
            "{steps:?} {report:?}"
        );
        assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    }

    #[test]
    fn a_cleaned_up_pr_open_run_reaches_the_feedback_path_and_no_gating_step() {
        let mut rig = Rig::new();
        let run = pr_open(&mut rig, &CLEAN);
        assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
        let before = steps(&rig, &run);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.iter().any(|s| s.starts_with("feedback: ")), "{said:?}");
        assert!(!said.iter().any(|s| s.contains("gate: ")), "{said:?}");
        let after = steps(&rig, &run);
        assert!(
            !after[before.len()..]
                .iter()
                .any(|s| s.starts_with("gate-") || s.starts_with("build-session-")),
            "{after:?}"
        );
    }

    #[test]
    fn a_pr_open_run_with_a_feedback_round_pending_is_not_handed_to_the_gate() {
        let mut rig = Rig::new();
        let run = pr_open(
            &mut rig,
            &Left {
                session_ended: true,
                gate_archived: false,
            },
        );
        write(
            &rig,
            &run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: format!("fac/{ISSUE}-1"),
                items: vec!["a".into()],
                message: "fix it".into(),
            },
        );
        let events = rig.ledger.read(&run).unwrap();
        assert!(gating::pr_open_unfinished(&events));
        assert!(feedback::round_pending(&events));
        let report = pass_reviewed(&mut rig);
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.iter().any(|s| s.starts_with("feedback: ")), "{said:?}");
        assert!(!said.iter().any(|s| s.contains("gate: ")), "{said:?}");
        let steps = steps(&rig, &run);
        assert!(!steps.iter().any(|s| s == "gate-archived 1"), "{steps:?}");
    }
}

mod a_claim_placed_away_from_its_archived_workspace {
    use super::*;

    fn second() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn archived() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x55))
    }

    fn said_of(report: &PassReport, run: &RunId) -> String {
        report
            .runs
            .iter()
            .find(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"))
    }

    fn create_targets(rig: &Rig) -> Vec<Target> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect()
    }

    fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn holding() -> MachineHeld {
        MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            ..Default::default()
        }
    }

    fn claimed_with_its_workspace_archived_on_the_builder(rig: &mut Rig) -> RunId {
        let run = RunId::new(REPO, 5, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = |step: &str| Event::StepChanged { step: step.into() };
        for event in [
            step(&format!("approved {LABELED_AT}")),
            Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            step("launch-model opus"),
            step("workspace-requested fac/5-1"),
            step(&format!("workspace-created {}", archived())),
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        run
    }

    fn builder_only() -> StoreView {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), holding())
            .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
            .build()
    }

    #[test]
    fn one_pass_moves_the_claim_to_the_other_machine_though_the_builder_ranks_first() {
        let mut rig = Rig::new();
        rig.shared.machines.push(Machine {
            id: second(),
            name: "second".into(),
            address: String::new(),
            key: Hex::default(),
        });
        rig.shared.limits.insert(second(), limits(8));
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .online(second())
            .sample(sample(builder_machine(), 0))
            .sample(sample(second(), 1))
            .held(builder_machine(), holding())
            .held(second(), holding())
            .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
            .build();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        let moved = format!("claim-moved {}", second());
        let steps = steps_of(&rig, &run);
        assert!(steps.contains(&moved), "{said}: {steps:?}");
        assert_eq!(
            create_targets(&rig),
            vec![Target::Machine(second())],
            "{said}"
        );
    }

    #[test]
    fn with_only_the_builder_the_resume_waits_naming_it_and_reserves_nothing_there() {
        let mut rig = Rig::new();
        rig.shared.limits.insert(builder_machine(), limits(1));
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.view = builder_only();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(
            said.starts_with("the resume waits for a machine: "),
            "{said}"
        );
        assert!(
            said.contains("builder: keeps the claim's archived workspace"),
            "{said}"
        );
        assert!(create_targets(&rig).is_empty(), "{said}");
        assert_eq!(
            rig.book
                .lock()
                .counted(&rig.view)
                .get(&builder_machine())
                .copied(),
            None,
            "{said}"
        );
    }

    #[test]
    fn another_run_in_the_same_pass_is_still_placed_on_the_builder() {
        let mut rig = Rig::new();
        rig.shared.limits.insert(builder_machine(), limits(1));
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.view = builder_only();
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(
            said.starts_with("the resume waits for a machine: "),
            "{said}"
        );
        let claim = RunId::new(REPO, 6, 1).unwrap();
        assert_eq!(report.claimed, vec![claim.clone()], "{said}: {report:?}");
        let machines: Vec<String> = rig
            .ledger
            .read(&claim)
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "claimed")
            .filter_map(|e| e.data["machine"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(machines, vec![builder_machine().to_string()], "{said}");
    }

    #[test]
    fn the_slot_the_claim_held_on_the_builder_before_the_archive_is_let_go() {
        let mut rig = Rig::new();
        rig.shared.limits.insert(builder_machine(), limits(1));
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.view = builder_only();
        seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(
            rig.book
                .lock()
                .counted(&rig.view)
                .get(&builder_machine())
                .copied(),
            Some(1)
        );
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        let claim = RunId::new(REPO, 6, 1).unwrap();
        assert_eq!(report.claimed, vec![claim], "{said}: {report:?}");
    }

    #[test]
    fn a_claim_moved_off_the_builder_keeps_its_slot_on_the_machine_it_moved_to() {
        let mut rig = Rig::new();
        rig.shared.machines.push(Machine {
            id: second(),
            name: "second".into(),
            address: String::new(),
            key: Hex::default(),
        });
        rig.shared.limits.insert(builder_machine(), limits(0));
        rig.shared.limits.insert(second(), limits(1));
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("claim-moved {}", second()),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .online(second())
            .sample(sample(builder_machine(), 0))
            .sample(sample(second(), 0))
            .held(builder_machine(), holding())
            .held(second(), holding())
            .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
            .build();
        seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        let on_second = |rig: &Rig| rig.book.lock().counted(&rig.view).get(&second()).copied();
        assert_eq!(on_second(&rig), Some(1));
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(report.claimed, Vec::<RunId>::new(), "{said}: {report:?}");
        assert_eq!(on_second(&rig), Some(1), "{said}");
    }
}

mod overflow {
    use super::*;
    use crate::factory::worker::HostState;
    use foundry_proto::factory::{
        HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings,
    };

    pub(super) const OTHER: &str = "someone-else";
    pub(super) const VIMS: Target = Target::Host(HostKind::Vims);

    pub(super) fn vims_switch(login: &str) -> ProjectHost {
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

    fn switch_both_on(rig: &mut Rig) {
        rig.project.overflow = Some(HostKind::Vims);
        rig.project.host_login = Some(LOGIN.into());
        rig.host_online = Some(true);
        rig.shared
            .project_host
            .insert(project_id(), vims_switch(LOGIN));
        match rig.shared.host.get_mut(&HostKind::Vims) {
            Some(HostSettings::Vims(vims)) => vims.login = LOGIN.into(),
            _ => {
                rig.shared.host.insert(
                    HostKind::Vims,
                    HostSettings::Vims(VimsSettings {
                        login: LOGIN.into(),
                        ..VimsSettings::default()
                    }),
                );
            }
        }
    }

    pub(super) fn both_on() -> Rig {
        let mut rig = Rig::new();
        switch_both_on(&mut rig);
        rig
    }

    pub(super) fn no_machine(rig: &mut Rig) {
        rig.shared.limits.insert(builder_machine(), limits(0));
    }

    pub(super) fn overflowing(rig: &mut Rig) {
        switch_both_on(rig);
        no_machine(rig);
    }

    pub(super) fn targets(rig: &Rig) -> Vec<Target> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect()
    }

    pub(super) fn held(runs: u32) -> Held {
        Held {
            runs,
            gates: 0,
            ..Held::default()
        }
    }

    fn goes_to_a_machine(mut rig: Rig) {
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
        assert!(rig.worker.inner.rooms().is_empty());
    }

    #[test]
    fn a_claim_goes_to_a_machine_with_room_and_vims_is_not_asked_for_room() {
        goes_to_a_machine(both_on());
    }

    #[test]
    fn with_no_machine_with_room_the_claim_goes_to_vims_and_the_project_is_not_waiting() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS]);
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert_eq!(rig.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn four_ready_issues_and_vims_room_for_two_make_two_vims_claims_and_two_issues_wait() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker
            .inner
            .on_room(Ok(()))
            .on_room(Ok(()))
            .on_room(Err("the vCPU limit is reached".into()));
        for n in [5, 6, 7, 8] {
            rig.hub.ready(n);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5, 6], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS, VIMS]);
        for n in [7, 8] {
            assert!(waiting_reason(&report, n).is_some(), "{report:?}");
        }
    }

    #[test]
    fn a_vims_claim_that_leaves_a_step_waiting_rules_vims_out_for_the_next_issue() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker.inner.on_host_state_after_create(HostState {
            waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
            ..HostState::default()
        });
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS]);
        assert_eq!(rig.worker.inner.rooms(), [false]);
        assert!(
            waiting_reason(&report, 6).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
            "{report:?}"
        );
    }

    #[test]
    fn with_neither_host_the_issue_is_left_the_project_waits_and_machines_are_kept_for_it() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker
            .inner
            .on_room(Err("the vCPU limit is reached".into()));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
            "{report:?}"
        );
        assert!(rig.book.waiting_pass(project_id()).is_some());
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![OTHER.into()],
                priority: Priority::Low,
                ..Default::default()
            },
        );
        let rival = rig.book.ticket(other_project());
        assert!(rig.book.begin(rival, held(1)));
        assert!(
            rig.book
                .stronger_waiting(rival, &rig.shared)
                .iter()
                .any(|(login, _)| login == LOGIN)
        );
    }

    #[test]
    fn with_every_machine_kept_for_a_stronger_project_the_claim_goes_to_vims() {
        let mut rig = both_on();
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![OTHER.into()],
                priority: Priority::High,
                ..Default::default()
            },
        );
        rig.book.seed(other_project(), held(0));
        let rival = rig.book.ticket(other_project());
        rig.book.wait(rival, 7, OTHER, "Y");
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into(), OTHER.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS]);
    }

    fn ruled_out(setup: impl Fn(&mut Rig)) {
        let mut rig = both_on();
        setup(&mut rig);
        goes_to_a_machine(rig);
        let mut rig = both_on();
        no_machine(&mut rig);
        setup(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
    }

    pub(super) fn holding_both(rig: &mut Rig) {
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into(), OTHER.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build();
    }

    #[test]
    fn a_daemon_with_no_vims_worker_claims_nothing_on_vims_and_the_project_waits() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker.no_host.store(true, Ordering::SeqCst);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
            "{report:?}"
        );
        assert!(rig.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn vims_not_answering_rules_vims_out() {
        ruled_out(|rig| rig.host_online = Some(false));
    }

    #[test]
    fn a_vims_step_waiting_on_a_refusal_rules_vims_out() {
        ruled_out(|rig| {
            rig.worker.inner.on_host_state(Some(HostState {
                waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
                ..HostState::default()
            }));
        });
    }

    #[test]
    fn a_failed_claiming_condition_rules_vims_out() {
        ruled_out(|rig| {
            rig.worker.inner.on_host_state(Some(HostState {
                refused: Some("the Vims profile does not hold the factory-build skill".into()),
                ..HostState::default()
            }));
        });
    }

    #[test]
    fn logins_other_than_the_vims_login_alone_rule_vims_out() {
        ruled_out(|rig| {
            rig.project_settings(|f| f.logins = vec![LOGIN.into(), OTHER.into()]);
            holding_both(rig);
        });
        ruled_out(|rig| {
            rig.project_settings(|f| f.logins = vec![OTHER.into()]);
            holding_both(rig);
        });
    }

    #[test]
    fn a_project_vims_login_other_than_the_fleets_vims_login_rules_vims_out() {
        ruled_out(|rig| {
            rig.shared
                .project_host
                .insert(project_id(), vims_switch(OTHER));
            rig.project.host_login = Some(OTHER.into());
        });
    }

    #[test]
    fn a_paused_vims_switch_sends_the_claim_to_a_machine_and_none_to_vims() {
        let mut rig = both_on();
        rig.shared
            .project_host
            .get_mut(&project_id())
            .unwrap()
            .paused = true;
        goes_to_a_machine(rig);
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.shared
            .project_host
            .get_mut(&project_id())
            .unwrap()
            .paused = true;
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(targets(&rig).is_empty());
    }

    #[test]
    fn a_paused_factory_claims_nothing_on_either_host_and_live_runs_on_both_carry_on() {
        let mut rig = both_on();
        rig.project_settings(|f| f.paused = true);
        let fleet_run = rig.run_in(3, 1, State::Building);
        rig.hub.issue(3, &["factory:building"]);
        rig.claimed_at = Some(VIMS);
        let vims_run = rig.run_in(4, 1, State::Building);
        rig.hub.issue(4, &["factory:building"]);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some(start::ClaimPause::Project.reason())
        );
        let live: Vec<RunId> = rig.status().runs.iter().map(|r| r.run.clone()).collect();
        assert!(live.contains(&fleet_run), "{live:?}");
        assert!(live.contains(&vims_run), "{live:?}");
    }

    #[test]
    fn a_pool_hold_holds_the_issue_from_both_hosts_and_asks_neither() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
        rig.pool = Pool::Spent {
            horizon: Some(Duration::from_secs(90 * 60)),
            no_accounts: false,
        };
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("model pool is spent")),
            "{report:?}"
        );
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(targets(&rig).is_empty());
        assert_eq!(rig.book.waiting_pass(project_id()), None);
    }

    #[test]
    fn with_no_run_slot_nothing_is_claimed_on_either_host() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        assert!(rig.worker.inner.rooms().is_empty());
        assert!(targets(&rig).is_empty());
    }

    #[test]
    fn the_only_host_reason_stays_the_idle_reason_over_a_refusal_of_the_host() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.claimed_at = Some(VIMS);
        let live = rig.run_in(4, 1, State::Building);
        rig.project.finishing.insert(live, HostKind::Vims);
        rig.hub.issue(4, &["factory:building"]);
        rig.hub.ready(5);
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some("the Vims profile does not hold the factory-build skill".into()),
            waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
            ..HostState::default()
        }));
        for _ in 0..3 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                rig.status().idle.as_deref(),
                Some(
                    "only its vims switch (host:<project>) is on, and vims is overflow only, so \
                     nothing is claimed; turn its factory on"
                )
            );
        }
        assert!(rig.claimed_issues().is_empty());
    }

    #[test]
    fn a_project_with_only_its_vims_switch_on_claims_nothing_and_says_why() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.host_online = Some(true);
        rig.claimed_at = Some(VIMS);
        let live = rig.run_in(4, 1, State::Building);
        rig.hub.issue(4, &["factory:building"]);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        let status = rig.status();
        assert_eq!(
            status.idle.as_deref(),
            Some(
                "only its vims switch (host:<project>) is on, and vims is overflow only, so \
                 nothing is claimed; turn its factory on"
            )
        );
        assert!(status.runs.iter().any(|r| r.run == live), "{status:?}");
        assert_eq!(rig.book.waiting_pass(project_id()), None);
    }
}

mod why_a_ready_issue_waits_on_both_hosts {
    use super::overflow::{
        OTHER, VIMS, both_on, held, holding_both, no_machine, targets, vims_switch,
    };
    use super::*;
    use crate::factory::worker::HostState;

    const ROOM: &str = "the vCPU limit is reached";
    const REFUSED: &str = "the Vims profile does not hold the factory-build skill";
    const QUOTA: &str = "QUOTA_EXCEEDED: the quota is spent";
    const O6: &str = "its last run's Vims workspace is still to be removed";

    fn machine_reason() -> String {
        let mut rig = Rig::new();
        no_machine(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        let reason = waiting_reason(&report, 5).expect("the issue waits");
        assert!(reason.starts_with(placing::MACHINES_PAUSED), "{reason}");
        reason
    }

    fn and_vims(why: &str) -> String {
        format!("{}, and Vims cannot take it: {why}", machine_reason())
    }

    fn waiting(report: &PassReport, issue: u64) -> Waiting {
        report
            .waiting
            .iter()
            .find(|w| w.issue == issue)
            .cloned()
            .unwrap_or_else(|| panic!("{issue} does not wait: {report:?}"))
    }

    fn left_on_both(setup: impl Fn(&mut Rig)) -> String {
        let mut rig = both_on();
        no_machine(&mut rig);
        setup(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.book.waiting_pass(project_id()).is_some());
        waiting_reason(&report, 5).expect("the issue waits")
    }

    #[test]
    fn with_no_machine_and_no_vims_room_the_reason_gains_vims_s_room_reason() {
        let reason = left_on_both(|rig| {
            rig.worker.inner.on_room(Err(ROOM.into()));
        });
        assert_eq!(reason, and_vims(ROOM));
    }

    #[test]
    fn with_every_machine_kept_and_no_vims_room_the_reason_is_waiting_behind_and_vims() {
        let mut rig = both_on();
        rig.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![OTHER.into()],
                priority: Priority::High,
                ..Default::default()
            },
        );
        rig.book.seed(other_project(), held(0));
        let rival = rig.book.ticket(other_project());
        rig.book.wait(rival, 7, OTHER, "Y");
        holding_both(&mut rig);
        rig.worker.inner.on_room(Err(ROOM.into()));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(
            waiting_reason(&report, 5).as_deref(),
            Some("waiting behind Y, and Vims cannot take it: the vCPU limit is reached")
        );
    }

    #[test]
    fn each_form_of_the_machine_reason_gains_vims_s_why() {
        let refused = |all_gates: bool, all_kept: bool| placing::Refused {
            reasons: vec!["builder: 1 of 1 sessions".into(), "big: offline".into()],
            kept_for: vec!["Y".into(), "Z".into()],
            all_kept,
            busy: true,
            paused: false,
            gates: 2,
            all_gates,
        };
        assert_eq!(
            and_vims_reason(&no_machine_reason(&refused(false, false)), Some(ROOM)),
            "no machine can take it now: builder: 1 of 1 sessions; big: offline, and Vims cannot \
             take it: the vCPU limit is reached"
        );
        assert_eq!(
            and_vims_reason(&no_machine_reason(&refused(false, true)), Some(ROOM)),
            "waiting behind Y, Z, and Vims cannot take it: the vCPU limit is reached"
        );
        assert_eq!(
            and_vims_reason(&no_machine_reason(&refused(true, false)), Some(ROOM)),
            "waiting behind 2 gate(s), and Vims cannot take it: the vCPU limit is reached"
        );
        assert_eq!(
            and_vims_reason(&no_machine_reason(&refused(true, false)), None),
            "waiting behind 2 gate(s)"
        );
    }

    mod machine_pause {
        use super::*;

        const PAUSED_REASON: &str = "every machine that can take it is paused: ";

        fn every_machine_paused(rig: &mut Rig) {
            holding_both(rig);
            rig.shared.paused.extend([me(), builder_machine()]);
        }

        #[test]
        fn a_paused_refusal_s_reason_is_the_pause_reason() {
            let refused = placing::Refused {
                reasons: vec!["builder: paused".into(), "big: 2 of 2 sessions".into()],
                kept_for: Vec::new(),
                all_kept: false,
                busy: false,
                paused: true,
                gates: 0,
                all_gates: false,
            };
            assert_eq!(
                no_machine_reason(&refused),
                "every machine that can take it is paused: builder: paused; big: 2 of 2 sessions"
            );
        }

        #[test]
        fn with_every_machine_paused_and_overflow_on_the_claim_goes_to_vims() {
            let mut rig = both_on();
            every_machine_paused(&mut rig);
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
            assert_eq!(targets(&rig), vec![VIMS]);
        }

        #[test]
        fn with_a_paused_machine_beside_a_busy_one_and_overflow_on_the_claim_goes_to_vims() {
            let mut rig = both_on();
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(me(), 0))
                .sample(sample(builder_machine(), 0))
                .held(
                    me(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
            rig.shared.limits.insert(builder_machine(), limits(0));
            rig.shared.limits.insert(me(), limits(8));
            rig.shared.paused.insert(me());
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
            assert_eq!(targets(&rig), vec![VIMS]);
        }

        #[test]
        fn with_every_machine_paused_and_overflow_off_the_claim_waits_with_the_pause_reason() {
            let mut rig = Rig::new();
            every_machine_paused(&mut rig);
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            assert!(targets(&rig).is_empty());
            let reason = waiting_reason(&report, 5).expect("the issue waits");
            assert!(reason.starts_with(PAUSED_REASON), "{reason}");
            assert!(reason.contains("builder: paused"), "{reason}");
        }

        #[test]
        fn with_every_machine_paused_and_no_vims_room_the_pause_reason_gains_vims_s_why() {
            let mut rig = both_on();
            every_machine_paused(&mut rig);
            rig.worker.inner.on_room(Err(ROOM.into()));
            rig.hub.ready(5);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            let reason = waiting_reason(&report, 5).expect("the issue waits");
            assert!(reason.starts_with(PAUSED_REASON), "{reason}");
            assert!(
                reason.ends_with(&format!(", and Vims cannot take it: {ROOM}")),
                "{reason}"
            );
        }
    }

    #[test]
    fn a_paused_vims_switch_is_vims_s_why() {
        let reason = left_on_both(|rig| {
            rig.shared
                .project_host
                .get_mut(&project_id())
                .unwrap()
                .paused = true;
        });
        assert_eq!(reason, and_vims("its Vims claims are paused"));
    }

    #[test]
    fn a_failed_condition_s_text_is_vims_s_why() {
        let reason = left_on_both(|rig| {
            rig.worker.inner.on_host_state(Some(HostState {
                refused: Some(REFUSED.into()),
                ..HostState::default()
            }));
        });
        assert_eq!(reason, and_vims(REFUSED));
    }

    #[test]
    fn a_step_waiting_on_a_refusal_is_vims_s_why() {
        let reason = left_on_both(|rig| {
            rig.worker.inner.on_host_state(Some(HostState {
                waits: Some(QUOTA.into()),
                ..HostState::default()
            }));
        });
        assert_eq!(reason, and_vims(&format!("a step waits on Vims: {QUOTA}")));
    }

    #[test]
    fn vims_not_answering_is_vims_s_why() {
        let reason = left_on_both(|rig| rig.host_online = Some(false));
        assert_eq!(reason, and_vims("host vims does not answer"));
    }

    #[test]
    fn the_login_rule_is_vims_s_why() {
        let reason = left_on_both(|rig| {
            rig.project_settings(|f| f.logins = vec![LOGIN.into(), OTHER.into()]);
        });
        assert_eq!(
            reason,
            and_vims(
                "cannot overflow to vims while factory:<project>.logins is not host:vims.login alone"
            )
        );
    }

    #[test]
    fn a_project_vims_login_other_than_the_fleets_is_vims_s_why() {
        let reason = left_on_both(|rig| {
            rig.shared
                .project_host
                .insert(project_id(), vims_switch(OTHER));
        });
        assert_eq!(
            reason,
            and_vims("host:<project>.login is not host:vims.login")
        );
    }

    #[test]
    fn a_fleet_project_s_reason_names_no_vims() {
        let reason = machine_reason();
        assert!(!reason.contains("Vims"), "{reason}");
    }

    #[test]
    fn after_the_pass_finds_no_machine_each_later_issue_asks_vims() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5, 6], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS, VIMS]);
        assert_eq!(rig.worker.inner.rooms(), [false, false]);
    }

    #[test]
    fn after_the_pass_finds_no_vims_room_a_later_issue_is_left_without_asking_or_a_blockers_read() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker.inner.on_room(Err(ROOM.into()));
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert_eq!(rig.worker.inner.rooms(), [false]);
        let first = waiting(&report, 5);
        assert!(first.blockers_read, "{report:?}");
        let later = waiting(&report, 6);
        assert!(!later.blockers_read, "{report:?}");
        let expected = and_vims(ROOM);
        assert_eq!(first.reason, expected);
        assert_eq!(later.reason, expected);
        assert!(rig.book.waiting_pass(project_id()).is_some());
    }

    #[test]
    fn with_vims_ruled_out_a_later_issue_is_left_with_vims_s_why_and_no_blockers_read() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.host_online = Some(false);
        rig.hub.ready(5);
        rig.hub.ready(6);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.worker.inner.rooms().is_empty());
        let later = waiting(&report, 6);
        assert!(!later.blockers_read, "{report:?}");
        assert_eq!(later.reason, and_vims("host vims does not answer"));
    }

    #[test]
    fn priority_counts_the_project_s_runs_on_both_hosts() {
        let mut rig = both_on();
        rig.run_in(3, 1, State::Building);
        rig.hub.issue(3, &["factory:building"]);
        rig.claimed_at = Some(VIMS);
        rig.run_in(4, 1, State::Building);
        rig.hub.issue(4, &["factory:building"]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.book.lock().held.get(&project_id()).map(|h| h.runs);
        assert_eq!(runs, Some(2));
    }

    #[test]
    fn three_passes_of_vims_not_answering_raise_factory_idle_naming_vims() {
        let mut rig = both_on();
        rig.host_online = Some(false);
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        assert_eq!(
            rig.status().idle.as_deref(),
            Some("Vims has not answered for 3 passes")
        );
    }

    #[test]
    fn three_passes_of_a_vims_step_waiting_on_a_refusal_raise_factory_idle_while_machines_claim() {
        let mut rig = both_on();
        rig.worker.inner.on_host_state(Some(HostState {
            waits: Some(QUOTA.into()),
            ..HostState::default()
        }));
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5]);
        assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
        rig.hub.ready(6);
        rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5, 6]);
        assert_eq!(rig.status().idle, None);
        rig.pass();
        assert_eq!(
            rig.status().idle.as_deref(),
            Some(format!("a step has waited on Vims for 3 passes: {QUOTA}").as_str())
        );
    }

    #[test]
    fn a_failed_vims_condition_raises_no_factory_idle_while_machines_take_claims() {
        let mut rig = both_on();
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some(REFUSED.into()),
            ..HostState::default()
        }));
        for n in [5, 6, 7] {
            rig.hub.ready(n);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().idle, None);
        }
        assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
    }

    fn no_idle_while_machines_claim(mut rig: Rig) {
        for n in [5, 6, 7] {
            rig.hub.ready(n);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().idle, None, "pass of #{n}");
        }
        assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
    }

    #[test]
    fn vims_paused_and_unasked_raises_no_factory_idle_while_machines_take_claims() {
        let mut rig = both_on();
        pause_vims(&mut rig, true);
        rig.worker.inner.on_host_state(Some(HostState {
            unasked: Some("its Vims claims are paused".into()),
            ..HostState::default()
        }));
        no_idle_while_machines_claim(rig);
    }

    #[test]
    fn vims_on_another_login_and_offline_raises_no_factory_idle_while_machines_take_claims() {
        let mut rig = both_on();
        rig.shared
            .project_host
            .insert(project_id(), vims_switch(OTHER));
        rig.host_online = Some(false);
        no_idle_while_machines_claim(rig);
    }

    fn pause_vims(rig: &mut Rig, paused: bool) {
        if let Some(host) = rig.shared.project_host.get_mut(&project_id()) {
            host.paused = paused;
        }
    }

    #[test]
    fn a_vims_pause_between_silent_passes_starts_the_count_of_silent_passes_again() {
        let mut rig = both_on();
        rig.host_online = Some(false);
        rig.hub.ready(5);
        rig.pass();
        rig.pass();
        assert_eq!(rig.status().idle, None);
        pause_vims(&mut rig, true);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        pause_vims(&mut rig, false);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        assert_eq!(rig.status().idle, None);
        rig.pass();
        assert_eq!(
            rig.status().idle.as_deref(),
            Some("Vims has not answered for 3 passes")
        );
    }

    #[test]
    fn a_failed_vims_condition_raises_no_factory_idle_when_no_machine_takes_claims() {
        let mut rig = both_on();
        no_machine(&mut rig);
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some(REFUSED.into()),
            ..HostState::default()
        }));
        rig.hub.ready(5);
        for pass in 1..=3 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(waiting_reason(&report, 5), Some(and_vims(REFUSED)));
            assert_eq!(rig.status().idle, None, "pass {pass}");
        }
        assert!(rig.claimed_issues().is_empty());
    }

    fn still_to_remove(rig: &Rig, issue: u64, waits_on: Option<&str>) {
        rig.worker.inner.on_to_remove(Some(vec![HostWorkspace {
            kind: HostKind::Vims,
            run: RunId::new(&REPO.to_uppercase(), issue, 1).unwrap(),
            name: format!("fac/{issue}-1"),
            waits_on: waits_on.map(str::to_owned),
            on_host: None,
        }]));
    }

    fn waits_with_o6(mut rig: Rig, waits_on: &str) {
        still_to_remove(&rig, 5, Some(waits_on));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        assert!(rig.worker.inner.rooms().is_empty());
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(O6));
    }

    #[test]
    fn an_issue_whose_last_run_has_a_vims_workspace_to_remove_is_claimed_on_neither_host() {
        let unremoved = "its removal is under way";
        waits_with_o6(both_on(), unremoved);
        let mut rig = both_on();
        no_machine(&mut rig);
        waits_with_o6(rig, unremoved);
    }

    #[test]
    fn an_issue_whose_last_run_has_an_unanswered_vims_create_is_claimed_on_neither_host() {
        let unanswered = "Vims has not answered its create";
        waits_with_o6(both_on(), unanswered);
        let mut rig = both_on();
        no_machine(&mut rig);
        waits_with_o6(rig, unanswered);
    }

    #[test]
    fn a_workspace_to_remove_of_another_issue_holds_back_no_claim() {
        let mut rig = both_on();
        still_to_remove(&rig, 4, Some("its removal is under way"));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn a_workspace_to_remove_of_another_repo_holds_back_no_claim() {
        let mut rig = both_on();
        rig.worker.inner.on_to_remove(Some(vec![HostWorkspace {
            kind: HostKind::Vims,
            run: RunId::new("acme/other", 5, 1).unwrap(),
            name: "fac/5-1".into(),
            waits_on: Some("its removal is under way".into()),
            on_host: None,
        }]));
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }

    #[test]
    fn a_fleet_project_whose_last_run_still_owes_a_vims_workspace_claims_nothing_for_it() {
        waits_with_o6(Rig::new(), "its removal is under way");
    }

    #[test]
    fn a_workspace_with_nothing_owed_holds_back_no_claim() {
        let mut rig = both_on();
        still_to_remove(&rig, 5, None);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    }
}

mod feedback_relaunch_after_gate_send_back {
    use super::*;
    use crate::factory::runs::progress::pending_relaunch;

    #[test]
    fn a_feedback_relaunched_run_sent_back_by_the_gate_advances_on_turn_two() {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let feedback_workspace = WorkspaceId(uuid::Uuid::from_u128(0x59));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let feedback_session = SessionId(uuid::Uuid::from_u128(0x5a));
        let gate_workspace = WorkspaceId(uuid::Uuid::from_u128(0x6b7));
        let cause = Cause::new(CauseStep::Start, "test");
        let write = |event: &Event| {
            rig.ledger.write(&run, event, &cause).unwrap();
        };
        write(&Event::StepChanged {
            step: format!("workspace-created {workspace}"),
        });
        write(&Event::SessionLaunched {
            thread_id: session.to_string(),
            worktree: Some(workspace.to_string()),
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Issue 5".into()),
        });
        write(&Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        });
        write(&Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        });
        write(&Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["review:11".into()],
            message: "Fix it".into(),
        });
        write(&Event::StateChanged {
            from: State::PrOpen,
            to: State::Building,
        });
        write(&Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["review:11".into()],
            message: "Fix it".into(),
        });
        write(&Event::StepChanged {
            step: format!("feedback-workspace 1 {feedback_workspace}"),
        });
        write(&Event::SessionLaunched {
            thread_id: feedback_session.to_string(),
            worktree: Some(feedback_workspace.to_string()),
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: Some(crate::factory::ledger::events::ResumedFrom {
                branch: "fac/5-1".into(),
                run: run.to_string(),
            }),
            base: Some("main".into()),
            title: Some("Issue 5".into()),
        });
        write(&Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        });
        write(&Event::StepChanged {
            step: "turn-read 1".into(),
        });
        write(&Event::StepChanged {
            step: "gate-sending 2 1".into(),
        });
        write(&Event::GateSentBack {
            attempt: 2,
            run_ordinal: 1,
        });

        let events = rig.ledger.read(&run).unwrap();
        let seen = read_progress(&events);
        assert_eq!(pending_relaunch(&seen), None);
        assert!(!relaunching(&seen, &events));

        rig.hub.issue(5, &["factory:building"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(
                builder_machine(),
                feedback_workspace,
                "fac/5-1-f1",
            ))
            .session(
                session_record(
                    builder_machine(),
                    feedback_session,
                    feedback_workspace,
                    SessionState::Idle,
                )
                .at(5),
            )
            .turn(SessionTurn {
                session: feedback_session,
                workspace: feedback_workspace,
                project: project_id(),
                turn: 2,
                prompts: 2,
                question: false,
            })
            .build();
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_create(Ok(gate_workspace));

        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");

        let status = rig.status();
        let listed = status
            .runs
            .iter()
            .find(|r| r.run == run)
            .expect("the building run");
        assert!(!listed.relaunching, "{listed:?}");

        let lines: Vec<String> = rig
            .ledger
            .read(&run)
            .unwrap()
            .iter()
            .map(|event| match event.data["step"].as_str() {
                Some(step) if event.event == "step_changed" => step.to_owned(),
                _ => event.event.clone(),
            })
            .collect();
        assert!(lines.iter().any(|line| line == "turn-read 2"), "{lines:?}");
        assert_eq!(
            lines.iter().filter(|line| *line == "pr_opened").count(),
            3,
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.starts_with("gate-requested ")),
            "{lines:?}"
        );
    }
}

mod a_starting_ask {
    use super::*;
    use crate::factory::ledger::events::Outcome;
    use crate::factory::resume_asks::New;
    use foundry_proto::factory::{ResumeAsker, ResumeFailure, ResumeState};

    mod stuck_comments;

    fn taken_over(rig: &mut Rig) {
        rig.me = MachineId(uuid::Uuid::from_u128(0xe1));
        rig.ledger = Ledger::new(
            rig.store.clone(),
            rig.me,
            2,
            crate::factory::ledger::testing::shown(),
        );
        rig.lease = LeaseState::Held { generation: 2 };
        rig.guard = Box::new(AlwaysHeld(2));
        rig.book = Arc::new(seeded(rig));
    }

    fn stuck(rig: &Rig, issue: u64, attempt: u32) -> RunId {
        let run = rig.run_in(issue, attempt, State::Building);
        rig.ledger
            .finish(
                &run,
                Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            )
            .unwrap();
        run
    }

    fn asked(rig: &Rig, run: &RunId) {
        rig.ledger
            .resume_asks()
            .write(New {
                run: run.clone(),
                session: SessionId::random(),
                asked_by: ResumeAsker::Card { machine: me() },
                message: None,
            })
            .unwrap();
    }

    fn seeded(rig: &Rig) -> Book {
        let book = Book::default();
        seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        book
    }

    const WORKSPACE: u128 = 0xa1;
    const BUILD: u128 = 0xb1;
    const REPLACEMENT: u128 = 0xc1;

    fn build_session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(BUILD))
    }

    fn replacement() -> SessionId {
        SessionId(uuid::Uuid::from_u128(REPLACEMENT))
    }

    fn stuck_after_a_pull_request(rig: &Rig, issue: u64) -> RunId {
        stuck_after_a_pull_request_with(rig, issue, Vec::new())
    }

    fn stuck_after_a_pull_request_with(rig: &Rig, issue: u64, extra: Vec<Event>) -> RunId {
        rig.hub.issue(issue, &["factory:stuck"]);
        let run = rig.run_in(issue, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::SessionLaunched {
                thread_id: build_session().to_string(),
                worktree: Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string()),
                branch: Some(format!("fac/{issue}-1")),
                model_instance: None,
                model: Some("sonnet".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Fix it".into()),
            },
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        ]
        .into_iter()
        .chain(extra)
        .chain([Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        }]) {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.ledger
            .finish(&run, Outcome::Stuck, None, None, &cause, None)
            .unwrap();
        run
    }

    fn ask_with(rig: &Rig, run: &RunId, message: Option<&str>) {
        rig.ledger
            .resume_asks()
            .write(New {
                run: run.clone(),
                session: build_session(),
                asked_by: ResumeAsker::Card { machine: me() },
                message: message.map(str::to_owned),
            })
            .unwrap();
    }

    fn resumed() -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
        Ok(crate::factory::worker::Resumed {
            session: replacement(),
            terminal: TerminalId(uuid::Uuid::from_u128(0xd1)),
        })
    }

    fn replacement_runs(rig: &mut Rig, issue: u64, state: SessionState) {
        replacement_runs_at(rig, issue, state, 0);
    }

    fn replacement_runs_at(rig: &mut Rig, issue: u64, state: SessionState, turn: u64) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(WORKSPACE));
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .workspace(workspace_record(
                builder_machine(),
                workspace,
                &format!("fac/{issue}-1"),
            ))
            .session(session_record(builder_machine(), replacement(), workspace, state).at(2))
            .turn(SessionTurn {
                session: replacement(),
                workspace,
                project: project_id(),
                turn,
                prompts: turn,
                question: false,
            })
            .build();
    }

    fn next_run(run: &RunId) -> RunId {
        RunId::new(REPO, run.issue(), run.attempt() + 1).unwrap()
    }

    fn names(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .map(|event| event.event)
            .collect()
    }

    #[test]
    fn a_resumed_session_writes_run_n_plus_one_in_order() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            names(&rig, &next_run(&run)),
            [
                "claimed",
                "step_changed",
                "pr_opened",
                "session_launched",
                "comment_floor",
                "state_changed"
            ]
        );
    }

    #[test]
    fn a_starting_ask_keeps_its_slot_across_a_pass_and_a_restart_seed() {
        let mut rig = Rig::new();
        let run = stuck(&rig, 7, 1);
        assert_eq!(seeded(&rig).runs_free(3), 3, "a stuck run holds no slot");
        asked(&rig, &run);
        assert_eq!(seeded(&rig).runs_free(3), 2, "the restart seed");
        rig.hub.issue(7, &["factory:stuck"]);
        rig.worker.inner.on_resume_session(Err(
            crate::factory::worker::ResumeRefused::Unreachable("no answer".into()),
        ));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.book.runs_free(3), 2, "the pass");
    }

    #[test]
    fn the_slot_is_counted_once_when_the_next_attempt_is_in_the_ledger() {
        let rig = Rig::new();
        let run = stuck(&rig, 7, 1);
        asked(&rig, &run);
        rig.run_in(7, 2, State::Building);
        assert_eq!(seeded(&rig).runs_free(3), 2);
    }

    #[test]
    fn a_failed_ask_holds_no_slot() {
        let rig = Rig::new();
        let run = stuck(&rig, 7, 1);
        asked(&rig, &run);
        let mut failed = rig.ledger.resume_asks().read(&run).unwrap().unwrap().record;
        failed.state = ResumeState::Failed {
            cause: ResumeFailure::Gone,
            reason: None,
        };
        rig.store
            .lock()
            .unwrap()
            .write_own_factory(me(), foundry_proto::factory::FactoryBody::ResumeAsk(failed))
            .unwrap();
        assert_eq!(seeded(&rig).runs_free(3), 3);
    }

    fn started(rig: &mut Rig, message: Option<&str>) -> RunId {
        let run = stuck_after_a_pull_request(rig, 7);
        ask_with(rig, &run, message);
        replacement_runs(rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        run
    }

    fn resume_calls(rig: &Rig) -> Vec<crate::factory::messages::Message> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                crate::factory::worker::Call::ResumeSession { first, .. } => Some(first),
                _ => None,
            })
            .collect()
    }

    fn launched_of(rig: &Rig, run: &RunId) -> Vec<Event> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter(|event| event.event == "session_launched")
            .filter_map(|event| Event::from_parts(&event.event, &event.data))
            .collect()
    }

    fn ask_state(rig: &Rig, run: &RunId) -> Option<ResumeState> {
        rig.ledger
            .resume_asks()
            .read_any(run)
            .unwrap()
            .map(|stored| stored.record.state)
    }

    #[test]
    fn run_n_plus_one_uses_n_workspace_branch_and_pr() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let next = next_run(&run);
        let launched = launched_of(&rig, &next);
        assert_eq!(launched.len(), 1);
        let Event::SessionLaunched {
            thread_id,
            worktree,
            branch,
            resumed_from,
            ..
        } = &launched[0]
        else {
            unreachable!()
        };
        assert_eq!(thread_id, &replacement().to_string());
        assert_eq!(
            worktree,
            &Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string())
        );
        assert_eq!(branch.as_deref(), Some("fac/7-1"));
        assert_eq!(
            resumed_from,
            &Some(crate::factory::ledger::events::ResumedFrom {
                run: run.to_string(),
                branch: "fac/7-1".into()
            })
        );
        let events = rig.ledger.read(&next).unwrap();
        assert!(events.iter().any(|event| event.event == "pr_opened"));
        assert!(
            !events
                .iter()
                .any(|event| format!("{:?}", event.data).contains("workspace-requested")),
            "{events:?}"
        );
    }

    #[test]
    fn the_label_moves_stuck_to_building_and_ready_is_removed() {
        let mut rig = Rig::new();
        started(&mut rig, None);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    }

    #[test]
    fn the_status_comment_names_who_resumed() {
        let mut rig = Rig::new();
        started(&mut rig, None);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let comments = rig.hub.lock().comments.clone();
        let status: Vec<_> = comments
            .iter()
            .filter(|(_, issue, _, body)| *issue == 7 && body.contains("- Resumed by: "))
            .collect();
        assert_eq!(status.len(), 1, "{comments:?}");
    }

    #[test]
    fn the_ask_is_deleted_when_done() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.pass();
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert!(rig.ledger.resume_asks().read(&run).unwrap().is_none());
    }

    fn left_alone_when(change: impl FnOnce(&mut crate::factory::pass::testing::HubIssue)) {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.edit(7, change);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(resume_calls(&rig), vec![]);
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    }

    #[test]
    fn a_starting_ask_of_a_closed_issue_is_deleted_and_resumes_nothing() {
        left_alone_when(|issue| issue.closed = true);
    }

    #[test]
    fn a_starting_ask_of_an_issue_moved_off_stuck_is_deleted_and_resumes_nothing() {
        left_alone_when(|issue| issue.labels = vec!["factory:building".into()]);
    }

    #[test]
    fn the_comment_floor_of_run_n_plus_one_is_one_second_before_run_n_went_stuck() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request_with(
            &rig,
            7,
            vec![Event::Stuck {
                reason: "it broke".into(),
                branch: None,
                commits_ahead: None,
            }],
        );
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let stuck_ms = rig
            .ledger
            .read(&run)
            .unwrap()
            .into_iter()
            .rfind(|event| event.event == "stuck")
            .expect("run N went stuck")
            .ms;
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let floor = rig
            .ledger
            .read(&next_run(&run))
            .unwrap()
            .into_iter()
            .find(|event| event.event == "comment_floor")
            .and_then(|event| Event::from_parts(&event.event, &event.data));
        let expected = jiff::Timestamp::from_millisecond(i64::try_from(stuck_ms).unwrap())
            .unwrap()
            .checked_sub(jiff::SignedDuration::from_secs(1))
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        assert_eq!(floor, Some(Event::CommentFloor { at: expected }));
    }

    fn floor_after(comments: &[(&str, &str)]) -> (Option<Event>, u64) {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request_with(
            &rig,
            7,
            vec![Event::Stuck {
                reason: "it broke".into(),
                branch: None,
                commits_ahead: None,
            }],
        );
        for (body, at) in comments {
            rig.hub
                .comment_at(7, LOGIN, &format!("{body}\n\n<!-- softfac -->"), at);
        }
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let stuck_ms = rig
            .ledger
            .read(&run)
            .unwrap()
            .into_iter()
            .rfind(|event| event.event == "stuck")
            .expect("run N went stuck")
            .ms;
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let floor = rig
            .ledger
            .read(&next_run(&run))
            .unwrap()
            .into_iter()
            .find(|event| event.event == "comment_floor")
            .and_then(|event| Event::from_parts(&event.event, &event.data));
        (floor, stuck_ms)
    }

    fn second_before(ms: u64) -> String {
        jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap())
            .unwrap()
            .checked_sub(jiff::SignedDuration::from_secs(1))
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    const STUCK_SAID: &str =
        "The factory could not finish this issue and has released it.\n\nit broke";

    #[test]
    fn the_comment_floor_is_one_second_before_githubs_time_of_the_stuck_comment() {
        let (floor, _) = floor_after(&[
            ("The factory asks a question.", "2031-05-06T07:08:00Z"),
            (STUCK_SAID, "2031-05-06T07:09:10Z"),
        ]);
        assert_eq!(
            floor,
            Some(Event::CommentFloor {
                at: "2031-05-06T07:09:09Z".into()
            })
        );
    }

    #[test]
    fn the_comment_floor_is_the_ledgers_time_when_the_newest_own_comment_is_not_the_stuck_one() {
        let (floor, stuck_ms) = floor_after(&[
            (STUCK_SAID, "2031-05-06T07:09:10Z"),
            ("The factory asks a question.", "2031-05-06T07:10:00Z"),
        ]);
        assert_eq!(
            floor,
            Some(Event::CommentFloor {
                at: second_before(stuck_ms)
            })
        );
    }

    fn mover() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x3))
    }

    fn moved_to_another_machine() -> Vec<Event> {
        [
            format!("resume-machine 1 {}", mover()),
            format!(
                "resume-workspace 1 {}",
                WorkspaceId(uuid::Uuid::from_u128(WORKSPACE))
            ),
        ]
        .map(|step| Event::StepChanged { step })
        .into()
    }

    #[test]
    fn run_n_plus_one_is_claimed_on_the_machine_the_session_is_on() {
        for (extra, wanted) in [
            (Vec::new(), builder_machine()),
            (moved_to_another_machine(), mover()),
        ] {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request_with(&rig, 7, extra);
            ask_with(&rig, &run, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            rig.worker.inner.on_resume_session(resumed());
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let claimed = rig
                .ledger
                .read(&next_run(&run))
                .unwrap()
                .into_iter()
                .filter_map(|event| Event::from_parts(&event.event, &event.data))
                .find_map(|event| match event {
                    Event::Claimed { machine, .. } => Some(machine),
                    _ => None,
                });
            assert_eq!(claimed, Some(wanted.to_string()));
            let comments = rig.hub.lock().comments.clone();
            let status = comments
                .iter()
                .find(|(_, issue, _, body)| *issue == 7 && body.contains("- Resumed by: "))
                .expect("a status comment");
            let other = [builder_machine(), mover()]
                .into_iter()
                .find(|machine| *machine != wanted)
                .unwrap();
            assert!(!status.3.contains(&other.to_string()), "{status:?}");
        }
    }

    #[test]
    fn the_quarter_hour_counts_the_machine_the_session_is_on() {
        for (minutes, failed) in [(14, false), (15, true)] {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request_with(&rig, 7, moved_to_another_machine());
            ask_with(&rig, &run, None);
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1))
                .unreachable(mover(), Duration::from_secs(minutes * 60))
                .build();
            rig.worker.inner.on_resume_session(Err(silent()));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                matches!(
                    ask_state(&rig, &run),
                    Some(ResumeState::Failed {
                        cause: ResumeFailure::Unreachable,
                        ..
                    })
                ),
                failed,
                "{minutes}"
            );
        }
    }

    #[test]
    fn the_first_prompt_carries_the_message() {
        let mut rig = Rig::new();
        started(&mut rig, Some("take the other approach"));
        rig.pass();
        assert_eq!(
            resume_calls(&rig),
            vec![crate::factory::messages::resume_first(Some(
                "take the other approach"
            ))]
        );
    }

    #[test]
    fn the_first_prompt_without_message() {
        let mut rig = Rig::new();
        started(&mut rig, None);
        rig.pass();
        assert_eq!(
            resume_calls(&rig),
            vec![crate::factory::messages::resume_first(None)]
        );
    }

    fn refused_with(answer: crate::factory::worker::ResumeRefused, cause: ResumeFailure) {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        rig.worker.inner.on_resume_session(Err(answer));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed { cause: got, .. }) if got == cause
        ));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        assert_eq!(seeded(&rig).runs_free(3), 3, "a failed ask holds no slot");
    }

    #[test]
    fn an_answered_refusal_fails_the_ask_and_frees_the_slot() {
        use crate::factory::worker::ResumeRefused as R;
        refused_with(R::Gone("gone".into()), ResumeFailure::Gone);
        refused_with(R::Unknown("unknown".into()), ResumeFailure::Unknown);
        refused_with(R::Failed("broke".into()), ResumeFailure::Error);
        refused_with(R::Refused("no".into()), ResumeFailure::Refused);
    }

    fn unreachable_for_a_while(rig: &mut Rig, minutes: u64) {
        rig.view = StoreView::builder()
            .online(me())
            .sample(sample(builder_machine(), 1))
            .unreachable(builder_machine(), Duration::from_secs(minutes * 60))
            .build();
    }

    fn silent() -> crate::factory::worker::ResumeRefused {
        crate::factory::worker::ResumeRefused::Unreachable("no answer".into())
    }

    #[test]
    fn no_answer_keeps_the_ask_starting() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        unreachable_for_a_while(&mut rig, 14);
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        assert_eq!(rig.book.runs_free(3), 2);
    }

    #[test]
    fn fifteen_minutes_unreachable_fails_the_ask() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        unreachable_for_a_while(&mut rig, 15);
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Unreachable,
                ..
            })
        ));
    }

    #[test]
    fn a_lost_reply_after_handover_becomes_n_plus_one_when_the_machine_is_back() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(Err(silent()));
        rig.worker.inner.on_resume_session(resumed());
        rig.pass();
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(resume_calls(&rig).len(), 2);
    }

    #[test]
    fn a_takeover_after_state_changed_and_before_the_label_move_makes_one_attempt() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.fail("--add-label factory:building", 1);
        let first = rig.pass();
        assert!(first.failed.is_some(), "{first:?}");
        let next = next_run(&run);
        assert_eq!(
            names(&rig, &next).last().map(String::as_str),
            Some("state_changed")
        );
        assert!(!names(&rig, &next).contains(&"finished".to_string()));
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        taken_over(&mut rig);
        let second = rig.pass();
        assert_eq!(second.failed, None, "{second:?}");
        assert_eq!(launched_of(&rig, &next).len(), 1);
        assert_eq!(resume_calls(&rig).len(), 1);
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(rig.ledger.next_attempt(REPO, 7).unwrap(), 3);
    }

    #[test]
    fn a_takeover_after_the_label_move_and_before_the_ask_is_deleted_makes_one_attempt() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.fail("Resumed by", 1);
        let first = rig.pass();
        assert!(first.failed.is_some(), "{first:?}");
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        taken_over(&mut rig);
        let second = rig.pass();
        assert_eq!(second.failed, None, "{second:?}");
        assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
        assert_eq!(resume_calls(&rig).len(), 1);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(rig.ledger.next_attempt(REPO, 7).unwrap(), 3);
    }

    fn sends_to(
        rig: &Rig,
        session: SessionId,
    ) -> Vec<(crate::factory::messages::Message, Option<u64>)> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                crate::factory::worker::Call::Send {
                    session: to,
                    message,
                    only_if_prompts,
                } if to == session => Some((message, only_if_prompts)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_launch_resend_does_not_type_factory_build() {
        let mut rig = Rig::new();
        let run = started(&mut rig, Some("take the other approach"));
        replacement_runs(&mut rig, 7, SessionState::Idle);
        for _ in 0..2 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }
        let sent = sends_to(&rig, replacement());
        assert_eq!(
            sent,
            vec![(
                crate::factory::messages::resume_first(Some("take the other approach")),
                Some(0)
            )],
            "{sent:?} on {:?}",
            names(&rig, &next_run(&run))
        );
    }

    #[test]
    fn a_resumed_session_that_ends_before_its_first_turn_sticks_the_new_run() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        replacement_runs(&mut rig, 7, SessionState::Failed);
        rig.worker
            .inner
            .on_turn(Err(crate::factory::worker::WorkerError::NotWritten(
                "turn 1 will not be written".into(),
            )));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        for _ in 0..4 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }

        let events = names(&rig, &next_run(&run));
        assert!(events.iter().any(|name| name == "stuck"), "{events:?}");
        let code = rig
            .ledger
            .read(&next_run(&run))
            .unwrap()
            .into_iter()
            .find(|event| event.event == "stuck")
            .and_then(|event| event.cause)
            .map(|cause| cause["reason"].clone());
        assert!(
            format!("{code:?}").contains("session-failed-at-launch"),
            "{code:?}"
        );
    }

    #[test]
    fn a_ready_label_that_arrives_while_starting_is_removed_when_the_resume_succeeds() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.issue(7, &["factory:stuck", "factory:ready"]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
        assert_eq!(rig.ledger.next_attempt(REPO, 7).unwrap(), 3);
    }

    #[test]
    fn a_ready_label_that_arrives_while_starting_is_claimed_when_the_ask_fails() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        rig.hub.issue(7, &["factory:stuck", "factory:ready"]);
        rig.worker
            .inner
            .on_resume_session(Err(crate::factory::worker::ResumeRefused::Refused(
                "no".into(),
            )));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed { .. })
        ));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        rig.hub.issue(7, &["factory:ready"]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let claimed = rig.ledger.read(&next_run(&run)).unwrap();
        assert!(
            claimed.iter().any(|event| event.event == "claimed"),
            "{claimed:?}"
        );
    }

    mod the_failure_run_n_could_not_send {
        use super::*;
        use crate::factory::ledger::steps::Step;
        use crate::factory::messages::{Message, resume_first};
        use crate::factory::runs::{Stop, StuckCode, StuckStop};
        use crate::sessions::factory::{BODY_PATH, SendRefused};

        fn ended_with(code: StuckCode) -> Vec<Event> {
            let decision = StuckStop {
                code,
                stop: Stop::new("the session ended"),
            };
            vec![
                Event::StepChanged {
                    step: "gate-failing 1 conflict".into(),
                },
                Event::StepChanged {
                    step: Step::StuckStop {
                        decision: serde_json::to_string(&decision).unwrap(),
                    }
                    .to_string(),
                },
            ]
        }

        fn started_after(rig: &mut Rig, code: StuckCode, message: Option<&str>) -> RunId {
            let run = stuck_after_a_pull_request_with(rig, 7, ended_with(code));
            rig.hub.lock().pulls.insert(12, "fac/7-1".into());
            ask_with(rig, &run, message);
            replacement_runs(rig, 7, SessionState::Working);
            rig.worker.inner.on_resume_session(resumed());
            run
        }

        fn done() -> TurnText {
            TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
                api_error: None,
            }
        }

        fn passes(rig: &mut Rig) {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }

        fn ended_turn(rig: &mut Rig, state: SessionState, turn: u64) {
            replacement_runs_at(rig, 7, state, turn);
            rig.worker.inner.on_turn(Ok(done()));
            passes(rig);
        }

        fn gated(rig: &Rig, run: &RunId) -> bool {
            rig.ledger
                .read(run)
                .unwrap()
                .iter()
                .filter_map(|event| event.data["step"].as_str())
                .any(|step| step.starts_with("gate"))
        }

        fn assert_the_conflict(sent: &[(Message, Option<u64>)], counts: &[u64]) {
            let under: Vec<_> = sent.iter().map(|(_, count)| *count).collect();
            assert_eq!(
                under,
                counts.iter().copied().map(Some).collect::<Vec<_>>(),
                "{sent:?}"
            );
            for (message, _) in sent {
                let body = message.body.as_deref().unwrap_or_default();
                assert!(message.line.contains(BODY_PATH), "{message:?}");
                assert!(body.contains("conflicts with"), "{message:?}");
            }
        }

        #[test]
        fn the_first_prompt_carries_the_persons_words_alone() {
            for message in [None, Some("carry on")] {
                let mut rig = Rig::new();
                started_after(&mut rig, StuckCode::GateFailureUnsent, message);
                passes(&mut rig);
                assert_eq!(resume_calls(&rig), [resume_first(message)]);
                assert_eq!(sends_to(&rig, replacement()), []);
            }
        }

        #[test]
        fn a_failure_an_interruption_followed_is_not_in_the_first_prompt_and_is_sent_after_it() {
            let mut rig = Rig::new();
            let mut ended = ended_with(StuckCode::GateFailureUnsent);
            ended.insert(
                1,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: None,
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            let run = stuck_after_a_pull_request_with(&rig, 7, ended);
            rig.hub.lock().pulls.insert(12, "fac/7-1".into());
            ask_with(&rig, &run, Some("carry on"));
            replacement_runs(&mut rig, 7, SessionState::Working);
            rig.worker.inner.on_resume_session(resumed());
            passes(&mut rig);
            assert_eq!(resume_calls(&rig), [resume_first(Some("carry on"))]);
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
        }

        #[test]
        fn the_first_prompt_sent_again_by_count_carries_the_persons_words_alone() {
            let mut rig = Rig::new();
            started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            replacement_runs(&mut rig, 7, SessionState::Idle);
            passes(&mut rig);
            passes(&mut rig);
            assert_eq!(
                sends_to(&rig, replacement()),
                [(resume_first(None), Some(0))]
            );
        }

        #[test]
        fn it_is_sent_after_the_first_turn_and_before_that_turns_done_line_is_acted_on() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
            let next = next_run(&run);
            assert!(!gated(&rig, &next));
            passes(&mut rig);
            assert!(!gated(&rig, &next));
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);

            ended_turn(&mut rig, SessionState::Idle, 2);
            assert!(gated(&rig, &next));
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
        }

        #[test]
        fn a_send_whose_answer_was_lost_is_settled_by_the_turn_that_followed_it() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(SendRefused::Failed {
                reason: "no answer".into(),
                prompts: Some(1),
            }));
            replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
            rig.worker.inner.on_turn(Ok(done()));
            rig.pass();
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
            let next = next_run(&run);
            assert!(!gated(&rig, &next));

            ended_turn(&mut rig, SessionState::Idle, 2);
            assert!(gated(&rig, &next));
            assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
        }

        #[test]
        fn a_send_whose_answer_was_lost_is_made_again_under_its_count_while_no_turn_followed() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(SendRefused::Failed {
                reason: "no answer".into(),
                prompts: Some(1),
            }));
            replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
            rig.worker.inner.on_turn(Ok(done()));
            rig.pass();
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_the_conflict(&sends_to(&rig, replacement()), &[1, 1]);
            assert!(!gated(&rig, &next_run(&run)));
        }

        #[test]
        fn a_session_that_ended_on_a_done_line_before_it_was_sent_is_resumed_and_not_gated() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let mut rig = Rig::new();
                let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
                passes(&mut rig);
                replacement_runs_at(&mut rig, 7, state, 1);
                rig.worker.inner.on_turn(Ok(done()));
                rig.worker.inner.on_turn(Ok(done()));
                rig.pass();
                let next = next_run(&run);
                assert!(!gated(&rig, &next), "{state:?}");
                assert!(
                    names(&rig, &next)
                        .iter()
                        .any(|name| name == "session_interrupted"),
                    "{state:?}: {:?}",
                    names(&rig, &next)
                );
            }
        }

        #[test]
        fn a_run_that_went_stuck_for_another_reason_owes_nothing() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::SessionStuck, None);
            passes(&mut rig);
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_eq!(sends_to(&rig, replacement()), []);
            assert!(gated(&rig, &next_run(&run)));
        }

        #[test]
        fn a_session_gone_when_it_is_sent_sticks_the_run_as_gone() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(SendRefused::NoSuchSession));
            ended_turn(&mut rig, SessionState::Idle, 1);
            let seen = crate::factory::runs::progress::read_progress(
                &rig.ledger.read(&next_run(&run)).unwrap(),
            );
            assert_eq!(
                crate::factory::runs::recorded_code(&seen),
                Some(StuckCode::SessionGone)
            );
        }

        #[test]
        fn a_failure_run_n_plus_one_never_sent_goes_to_run_n_plus_two() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(SendRefused::NoSuchSession));
            ended_turn(&mut rig, SessionState::Idle, 1);
            let next = next_run(&run);
            let sent = sends_to(&rig, replacement()).len();
            assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);

            ask_with(&rig, &next, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            rig.worker.inner.on_resume_session(resumed());
            passes(&mut rig);
            assert!(!launched_of(&rig, &next_run(&next)).is_empty());
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_the_conflict(&sends_to(&rig, replacement())[sent..], &[1]);
            assert!(!gated(&rig, &next_run(&next)));
        }

        #[test]
        fn a_send_typed_before_a_crash_is_not_made_again_and_that_turns_done_line_is_not_gated() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            let next = next_run(&run);
            let key = "owed-gate-failure 1".to_string();
            for step in [
                Step::SendIntent {
                    key: key.clone(),
                    count: 1,
                },
                Step::SendTyped { key },
            ] {
                rig.ledger
                    .write(
                        &next,
                        &Event::StepChanged {
                            step: step.to_string(),
                        },
                        &Cause::new(CauseStep::Advance, "test"),
                    )
                    .unwrap();
            }
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert!(!gated(&rig, &next));
            assert_eq!(sends_to(&rig, replacement()), []);

            ended_turn(&mut rig, SessionState::Idle, 2);
            assert!(gated(&rig, &next));
            assert_eq!(sends_to(&rig, replacement()), []);
        }

        #[test]
        fn a_send_refused_as_not_idle_is_made_again() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(SendRefused::NotIdle));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert!(!gated(&rig, &next_run(&run)));
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_the_conflict(&sends_to(&rig, replacement()), &[1, 1]);
            assert!(!gated(&rig, &next_run(&run)));
        }

        #[test]
        fn a_send_foundry_can_never_make_sticks_the_run_with_the_failure_still_unsent() {
            for refused in [SendRefused::BodyWithoutPath, SendRefused::SecretsUnreadable] {
                let mut rig = Rig::new();
                let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
                passes(&mut rig);
                rig.worker.inner.on_send(Err(refused.clone()));
                ended_turn(&mut rig, SessionState::Idle, 1);
                let seen = crate::factory::runs::progress::read_progress(
                    &rig.ledger.read(&next_run(&run)).unwrap(),
                );
                assert_eq!(
                    crate::factory::runs::recorded_code(&seen),
                    Some(StuckCode::GateFailureUnsent),
                    "{refused:?}"
                );
            }
        }
    }

    #[test]
    fn a_resumed_run_that_had_opened_its_pull_request_binds_and_gates_its_done_line() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
        rig.hub.lock().pulls.insert(12, "fac/7-1".into());
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
        for _ in 0..2 {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }
        let steps: Vec<String> = rig
            .ledger
            .read(&next_run(&run))
            .unwrap()
            .iter()
            .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
            .collect();
        assert!(
            steps.iter().any(|step| step.starts_with("gate")),
            "{steps:?}"
        );
    }

    #[test]
    fn taken_over_between_the_workers_answer_and_the_first_ledger_write() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(Err(silent()));
        rig.worker.inner.on_resume_session(resumed());
        let before = rig.pass();
        assert_eq!(before.failed, None, "{before:?}");
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        taken_over(&mut rig);
        let after = rig.pass();
        assert_eq!(after.failed, None, "{after:?}");
        let next = next_run(&run);
        let launched = launched_of(&rig, &next);
        assert_eq!(launched.len(), 1, "{launched:?}");
        let sessions: Vec<_> = rig
            .worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                crate::factory::worker::Call::ResumeSession { session, .. } => Some(session),
                _ => None,
            })
            .collect();
        assert_eq!(sessions, vec![build_session(), build_session()]);
        assert_eq!(rig.ledger.next_attempt(REPO, 7).unwrap(), 3);
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    }

    #[test]
    fn a_new_holder_marks_the_ask_an_earlier_holder_wrote_failed_and_gives_the_slot_back() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        taken_over(&mut rig);
        rig.worker
            .inner
            .on_resume_session(Err(crate::factory::worker::ResumeRefused::Gone(
                "gone".into(),
            )));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(
            matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Gone,
                    ..
                })
            ),
            "{:?}",
            ask_state(&rig, &run)
        );
        assert_eq!(resume_calls(&rig).len(), 1);
        rig.pass();
        assert_eq!(resume_calls(&rig).len(), 1);
    }

    mod an_attempt_written_at_once {
        use super::*;

        const WHOLE: [&str; 6] = [
            "claimed",
            "step_changed",
            "pr_opened",
            "session_launched",
            "comment_floor",
            "state_changed",
        ];

        fn resumed_events(run: &RunId, resumed_from: Option<&RunId>) -> Vec<Event> {
            vec![
                Event::Claimed {
                    machine: Target::Machine(builder_machine()).to_string(),
                    github_user: LOGIN.into(),
                },
                Event::StepChanged {
                    step: format!("approved {LABELED_AT}"),
                },
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
                Event::SessionLaunched {
                    thread_id: replacement().to_string(),
                    worktree: Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string()),
                    branch: Some(format!("fac/{}-1", run.issue())),
                    model_instance: None,
                    model: Some("sonnet".into()),
                    model_options: None,
                    resumed_from: resumed_from.map(|from| {
                        crate::factory::ledger::events::ResumedFrom {
                            run: from.to_string(),
                            branch: format!("fac/{}-1", run.issue()),
                        }
                    }),
                    base: Some("main".into()),
                    title: Some("Fix it".into()),
                },
                Event::CommentFloor {
                    at: "2026-01-01T00:00:00Z".into(),
                },
                Event::StateChanged {
                    from: State::Stuck,
                    to: State::Building,
                },
            ]
        }

        fn written(rig: &Rig, run: &RunId, events: &[Event]) {
            let cause = Cause::new(CauseStep::Start, "resumed");
            for event in events {
                rig.ledger.write(run, event, &cause).unwrap();
            }
        }

        #[test]
        fn a_failed_read_of_the_comments_writes_none_of_run_n_plus_one() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            rig.worker.inner.on_resume_session(resumed());
            rig.hub.fail("issues/7/comments", 1);
            rig.pass();
            assert_eq!(resume_calls(&rig).len(), 1);
            assert_eq!(names(&rig, &next_run(&run)), Vec::<String>::new());
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(names(&rig, &next_run(&run)), WHOLE);
            assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        }

        #[test]
        fn a_launched_attempt_gets_only_its_missing_events_and_no_second_call() {
            for held in 4..=6 {
                let mut rig = Rig::new();
                let run = started(&mut rig, None);
                let next = next_run(&run);
                written(&rig, &next, &resumed_events(&next, Some(&run))[..held]);
                let report = rig.pass();
                assert_eq!(report.failed, None, "{held}: {report:?}");
                assert_eq!(names(&rig, &next), WHOLE, "{held}");
                assert_eq!(resume_calls(&rig), vec![], "{held}");
                assert_eq!(
                    rig.hub.labels(7),
                    vec!["factory:building".to_string()],
                    "{held}"
                );
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted), "{held}");
                let said = rig.hub.lock().comments.clone();
                assert_eq!(
                    said.iter()
                        .filter(|(_, issue, _, body)| *issue == 7
                            && body.contains("- Resumed by: "))
                        .count(),
                    1,
                    "{held}: {said:?}"
                );
            }
        }

        #[test]
        fn an_attempt_cut_before_its_launch_asks_the_worker_and_is_completed() {
            for held in 1..=3 {
                let mut rig = Rig::new();
                let run = started(&mut rig, None);
                let next = next_run(&run);
                written(&rig, &next, &resumed_events(&next, Some(&run))[..held]);
                let report = rig.pass();
                assert_eq!(report.failed, None, "{held}: {report:?}");
                assert_eq!(names(&rig, &next), WHOLE, "{held}");
                assert_eq!(resume_calls(&rig).len(), 1, "{held}");
            }
        }

        #[test]
        fn an_attempt_that_is_not_the_asks_is_left_alone() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            let next = next_run(&run);
            written(&rig, &next, &resumed_events(&next, None)[..4]);
            rig.pass();
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            assert_eq!(resume_calls(&rig), vec![]);
            assert!(!names(&rig, &next).contains(&"comment_floor".to_string()));
            assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
            let said = rig.hub.lock().comments.clone();
            assert!(
                !said
                    .iter()
                    .any(|(_, _, _, body)| body.contains("- Resumed by: ")),
                "{said:?}"
            );
        }

        #[test]
        fn an_attempt_that_finished_before_a_launch_asks_the_worker_nothing() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            let next = next_run(&run);
            written(&rig, &next, &resumed_events(&next, None)[..1]);
            rig.ledger
                .finish(
                    &next,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(resume_calls(&rig), vec![]);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        }

        #[test]
        fn an_attempt_that_has_finished_gets_nothing_more() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            let next = next_run(&run);
            written(&rig, &next, &resumed_events(&next, Some(&run))[..4]);
            rig.ledger
                .finish(
                    &next,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            let before = names(&rig, &next);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(names(&rig, &next), before);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        }
    }

    #[test]
    fn a_reply_lost_until_the_ask_failed_is_asked_again_and_its_session_becomes_n_plus_one() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        unreachable_for_a_while(&mut rig, 15);
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Unreachable,
                ..
            })
        ));
        let workspace = WorkspaceId(uuid::Uuid::from_u128(WORKSPACE));
        let mut left = session_record(
            builder_machine(),
            replacement(),
            workspace,
            SessionState::Working,
        );
        left.body.resumed_from = Some(build_session());
        left.body.run = Some(next_run(&run));
        left.body.conversation = Some("conversation-1".into());
        {
            let mut store = rig.store.lock().unwrap();
            store
                .apply(
                    &foundry_proto::record::AnyRecord::Session(left),
                    builder_machine(),
                )
                .unwrap();
            assert_eq!(
                crate::factory::runs::resumed::build_session(
                    &store,
                    &run,
                    workspace,
                    build_session(),
                    0
                )
                .unwrap(),
                Ok(builder_machine())
            );
        }
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let launched = launched_of(&rig, &next_run(&run));
        assert_eq!(launched.len(), 1, "{launched:?}");
        assert!(matches!(
            &launched[0],
            Event::SessionLaunched { thread_id, .. } if *thread_id == replacement().to_string()
        ));
        assert_eq!(resume_calls(&rig).len(), 2);
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(rig.ledger.next_attempt(REPO, 7).unwrap(), 3);
    }

    mod a_view_older_than_the_resume {
        use super::*;

        fn the_view_shows_neither(rig: &mut Rig) {
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
        }

        fn passes(rig: &mut Rig) {
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }

        fn ended(rig: &Rig, run: &RunId) -> bool {
            names(rig, run)
                .iter()
                .any(|name| ["session_interrupted", "stuck", "finished"].contains(&name.as_str()))
        }

        fn assert_untouched(rig: &Rig, run: &RunId) {
            assert!(!ended(rig, run), "{:?}", names(rig, run));
            assert!(
                !rig.worker.inner.calls().contains(&Call::Archive {
                    workspace: WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)),
                }),
                "{:?}",
                rig.worker.inner.calls()
            );
            assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        }

        #[test]
        fn a_resumed_run_waits_for_the_next_pass_and_its_restored_workspace_is_left_alone() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            assert_eq!(launched_of(&rig, &next).len(), 1);
            assert_untouched(&rig, &next);
            replacement_runs(&mut rig, 7, SessionState::Working);
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }

        #[test]
        fn a_next_pass_that_still_shows_neither_waits_a_minute_before_it_reads_them_as_gone() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            passes(&mut rig);
            assert_untouched(&rig, &next);
            rig.clock.advance(Duration::from_secs(59));
            passes(&mut rig);
            assert_untouched(&rig, &next);
            rig.clock.advance(Duration::from_secs(1));
            passes(&mut rig);
            assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
        }

        #[test]
        fn a_new_holder_whose_view_shows_neither_waits_too() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            taken_over(&mut rig);
            rig.memo = Memo::default();
            passes(&mut rig);
            assert_untouched(&rig, &next_run(&run));
        }

        #[test]
        fn a_machine_that_goes_away_before_it_shows_them_has_its_fifteen_minutes() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            let away = |minutes: u64| {
                StoreView::builder()
                    .online(me())
                    .unreachable(builder_machine(), Duration::from_secs(minutes * 60))
                    .build()
            };
            for minutes in [1, 14] {
                rig.clock.advance(Duration::from_secs(7 * 60));
                rig.view = away(minutes);
                passes(&mut rig);
                assert_untouched(&rig, &next);
            }
            rig.clock.advance(Duration::from_secs(60));
            rig.view = away(15);
            passes(&mut rig);
            assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
        }

        #[test]
        fn a_machine_back_from_being_away_has_a_minute_of_its_own_to_show_them() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(5 * 60));
            rig.view = StoreView::builder()
                .online(me())
                .unreachable(builder_machine(), Duration::from_secs(5 * 60))
                .build();
            passes(&mut rig);
            assert_untouched(&rig, &next);
            the_view_shows_neither(&mut rig);
            for seconds in [30, 59] {
                rig.clock.advance(Duration::from_secs(seconds));
                passes(&mut rig);
                assert_untouched(&rig, &next);
            }
            rig.clock.advance(Duration::from_secs(1));
            passes(&mut rig);
            assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
        }

        fn just_found_offline(rig: &mut Rig) {
            rig.view = StoreView::builder()
                .online(me())
                .unreachable(builder_machine(), Duration::ZERO)
                .build();
        }

        #[test]
        fn the_first_look_that_finds_the_machine_offline_does_not_end_the_minute() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(60));
            just_found_offline(&mut rig);
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }

        #[test]
        fn a_single_pass_with_the_machine_offline_starts_the_minute_again() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(30));
            just_found_offline(&mut rig);
            passes(&mut rig);
            the_view_shows_neither(&mut rig);
            for seconds in [30, 59] {
                rig.clock.advance(Duration::from_secs(seconds));
                passes(&mut rig);
                assert_untouched(&rig, &next);
            }
            rig.clock.advance(Duration::from_secs(1));
            passes(&mut rig);
            assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
        }

        #[test]
        fn a_machine_taken_out_of_the_fleet_has_fifteen_minutes_and_no_longer() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            let next = next_run(&run);
            rig.view = StoreView::builder().online(me()).build();
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(15 * 60 - 1));
            passes(&mut rig);
            assert_untouched(&rig, &next);
            rig.clock.advance(Duration::from_secs(1));
            passes(&mut rig);
            assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
        }

        #[test]
        fn a_session_and_workspace_shown_again_start_the_wait_afresh() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            passes(&mut rig);
            let next = next_run(&run);
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(59));
            replacement_runs(&mut rig, 7, SessionState::Working);
            passes(&mut rig);
            rig.clock.advance(Duration::from_secs(59));
            the_view_shows_neither(&mut rig);
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }
    }

    mod an_online_machine_that_never_answers {
        use super::*;

        fn unanswered_after(rig: &mut Rig, minutes: u64) {
            rig.clock.advance(Duration::from_secs(minutes * 60));
            rig.worker.inner.on_resume_session(Err(silent()));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
        }

        #[test]
        fn fifteen_minutes_unanswered_fail_the_ask_and_give_its_slot_back() {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request(&rig, 7);
            ask_with(&rig, &run, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            unanswered_after(&mut rig, 0);
            unanswered_after(&mut rig, 14);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(rig.book.runs_free(3), 2);
            unanswered_after(&mut rig, 1);
            assert!(matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Unreachable,
                    ..
                })
            ));
            assert_eq!(rig.book.runs_free(3), 3);
        }

        #[test]
        fn a_second_ask_of_the_run_waits_its_own_fifteen_minutes() {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request(&rig, 7);
            ask_with(&rig, &run, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            unanswered_after(&mut rig, 0);
            unanswered_after(&mut rig, 15);
            assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
            ask_with(&rig, &run, None);
            unanswered_after(&mut rig, 0);
            unanswered_after(&mut rig, 14);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            unanswered_after(&mut rig, 1);
            assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
        }
    }

    mod a_store_that_fails {
        use super::*;

        fn on_the_store(rig: &Rig, sql: &str) {
            rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
                .unwrap()
                .execute_batch(sql)
                .unwrap();
        }

        #[test]
        fn an_ask_that_cannot_be_read_fails_the_pass_and_keeps_its_slot() {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request(&rig, 7);
            ask_with(&rig, &run, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            rig.worker.inner.on_resume_session(Err(silent()));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.book.runs_free(3), 2);
            on_the_store(
                &rig,
                "UPDATE factory_records SET record = '{' WHERE kind = 'resume_ask'",
            );
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert_eq!(rig.book.runs_free(3), 2, "the slot stays counted");
            let book = Book::default();
            assert!(seed(&book, &rig.ledger, project_id(), REPO, LOGIN).is_err());
        }

        #[test]
        fn an_ask_whose_end_cannot_be_written_fails_the_pass_and_is_ended_by_a_later_one() {
            let mut rig = Rig::new();
            let run = stuck_after_a_pull_request(&rig, 7);
            ask_with(&rig, &run, None);
            replacement_runs(&mut rig, 7, SessionState::Working);
            for _ in 0..2 {
                rig.worker.inner.on_resume_session(Err(
                    crate::factory::worker::ResumeRefused::Gone("gone".into()),
                ));
            }
            on_the_store(
                &rig,
                "CREATE TRIGGER no_end BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'resume_ask' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
            );
            let report = rig.pass();
            assert!(
                report
                    .failed
                    .as_deref()
                    .is_some_and(|why| why.contains("the write failed")),
                "{report:?}"
            );
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(rig.book.runs_free(3), 2, "the slot stays counted");
            on_the_store(&rig, "DROP TRIGGER no_end");
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Gone,
                    ..
                })
            ));
            assert_eq!(rig.book.runs_free(3), 3);
        }
    }
}
