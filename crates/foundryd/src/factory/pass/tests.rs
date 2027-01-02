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
    fn council_state(
        &self,
        w: WorkspaceId,
        run: &str,
        head: &str,
    ) -> Result<crate::factory::worker::CouncilReviewRead, WorkerError> {
        self.note("council_state");
        self.inner.council_state(w, run, head)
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
    fn merge_base(
        &self,
        w: WorkspaceId,
        base: &str,
    ) -> Result<crate::workspaces::BaseMerge, WorkerError> {
        self.note("merge_base");
        self.inner.merge_base(w, base)
    }
    fn send(&self, s: SessionId, m: Message, o: Option<u64>) -> Result<u64, SendRefused> {
        self.note("send");
        self.inner.send(s, m, o)
    }
    fn already_resumed(
        &self,
        s: SessionId,
        r: &RunId,
    ) -> Result<Option<crate::factory::worker::Resumed>, crate::factory::worker::ResumeRefused>
    {
        self.inner.already_resumed(s, r)
    }

    fn resume_session(
        &self,
        s: SessionId,
        st: FactoryStart,
        f: crate::factory::messages::Message,
        c: Option<u64>,
    ) -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
        self.inner.resume_session(s, st, f, c)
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
    app_to_install: Option<String>,
    app_lacks_actions: bool,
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
    fn live_workspaces(&self, p: ProjectId) -> Vec<&Record<Workspace>> {
        self.0.live_workspaces(p)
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
    fn session_since(&self, s: SessionId) -> Option<u64> {
        self.0.session_since(s)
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

fn builder_held() -> MachineHeld {
    MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        sandbox: Some(true),
        gateway: Some(foundry_proto::factory::GatewayKeys {
            key: true,
            management: false,
            url: foundry_proto::factory::GatewayUrlSource::Stored,
        }),
        ..Default::default()
    }
}

fn done_with_pull_12() -> TurnText {
    TurnText {
        message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
        question: None,
        api_error: None,
    }
}

fn fleet() -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), builder_held())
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
            app_to_install: None,
            app_lacks_actions: false,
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

    fn finishes_with_pull_12(&self) {
        self.hub.lock().pulls.insert(12, "fac/5-1".into());
        self.worker.inner.on_turn(Ok(done_with_pull_12()));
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
            app_to_install: self.app_to_install.clone(),
            app_lacks_actions: self.app_lacks_actions,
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

mod the_lease;

mod a_missing_factory_config;
mod a_repo_without_the_factory_labels;
mod claiming_new_issues;

mod compiles_waiting_for_memory;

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

mod two_factories_at_once;

mod blockers_kept_between_passes;

mod flow_board_fields;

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
        let queue: Vec<IssueKey> = rig.status().ready.iter().map(|w| w.issue).collect();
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
                .map(|w| (w.issue.number(), w.reason.as_str()))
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

mod following_a_building_run;

mod what_a_live_run_holds;

mod a_run_relaunching;

mod a_reported_pull_request_cut_off_at_work;

mod a_gate_no_machine_can_take {
    use super::following_a_building_run::building_with_report_on;
    use super::*;

    fn ready_for_its_gate_on(change: impl FnOnce(&mut MachineSample)) -> (Vec<String>, Vec<RunId>) {
        let mut rig = Rig::new();
        let run = building_with_report_on(&mut rig, sample(builder_machine(), 1).with(change));
        rig.finishes_with_pull_12();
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
            rig.finishes_with_pull_12();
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

mod a_comment_made_while_the_gate_waits;

mod a_comment_made_while_the_session_works;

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
        rig.finishes_with_pull_12();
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

mod claims_that_have_no_run_in_the_ledger_more;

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

mod pool_pressure;

mod stuck_rounds;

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

mod guarding_a_resumed_run;

mod stuck_runs_failed_starts_review_rounds_and_the_fleets_slots;

mod the_book;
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
            app_to_install: None,
            app_lacks_actions: false,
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

mod sharing_the_fleet;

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

    pub(super) fn panicking(rig: &mut Rig) {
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

mod a_project_on_a_host_that_waits;

mod room_once_claimable;

mod a_spent_github_limit;

mod the_finished_runs_of_the_status;

mod director;

mod the_held_up_runs_of_the_status;

mod postponed_held_up;

mod feedback_and_the_fleets_slots;

mod the_book_follows_the_ledger;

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
            .held(builder_machine(), builder_held())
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

mod the_sweep_when_the_store_fails;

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

mod one_machine_s_session_limit_across_projects;

mod one_project_s_passes_and_a_machine_s_session_limit;

mod the_base_merge_rule_in_the_review_line;

mod the_sweep_that_ends_part_way;

mod reads_on_a_change;

mod the_snapshot;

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

mod a_busy_hour;

mod a_run_the_stuck_path_ends;

mod a_session_that_failed_at_launch;

mod which_step_acts;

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
        assert_eq!(identity.bots, ["acme-foundry[bot]"]);
    }
}

mod a_gate_failure_owed_to_the_session;

mod gate_queue;

mod gate_queue_across_projects;

mod hold_lifecycle;

mod a_sent_back_run_whose_gate_session_is_still_open;

mod a_dispute_the_arbiter_rules_on;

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

mod a_ruling_waiting_30_minutes_for_the_directors_token;

mod gate_requested_after_the_queue;

mod pass_routing_recovery;

mod a_host_project_s_resume;

mod each_run_on_its_own_host;

mod run_notes_and_gate_detail;

mod pr_open_cleanup_routing;

mod a_claim_placed_away_from_its_archived_workspace;

mod codex_builds;

mod overflow;

mod allowed_machines;

mod a_projects_builder;
mod a_projects_own_model;

mod not_heard_from_the_coordinator;

mod why_a_ready_issue_waits_on_both_hosts;

mod feedback_relaunch_after_gate_send_back;

mod a_shadow_council_review_beside_the_runs {
    use super::*;
    use crate::factory::gate;
    use crate::factory::worker::CouncilReviewRead;

    #[test]
    fn a_pass_reads_every_live_shadow_whatever_the_review_setting_says() {
        let mut rig = Rig::new();
        let run = RunId::new(REPO, 5, 1).unwrap();
        let mut view = StoreView::builder().online(me());
        for k in [2, 4] {
            let id = WorkspaceId(uuid::Uuid::from_u128(0xc0 + u128::from(k)));
            let mut record = workspace_record(me(), id, &gate::shadow_name(&run, k));
            record.body.project = rig.project.id;
            record.body.base = SHA.into();
            record.body.branch = String::new();
            view = view.workspace(record);
            rig.worker
                .inner
                .on_council_state(Ok(CouncilReviewRead::Running));
        }
        rig.view = view.build();
        let report = rig.pass();
        assert_eq!(report.failed, None);
        let asked: Vec<String> = rig
            .worker
            .inner
            .calls()
            .iter()
            .map(|call| format!("{call:?}"))
            .filter(|call| call.starts_with("CouncilState"))
            .collect();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(asked[0].contains("5-1-s2") && asked[0].contains(SHA));
        assert!(asked[1].contains("5-1-s4") && asked[1].contains(SHA));
    }
}

mod a_starting_ask;

mod a_council_pass_the_factory_may_merge;
mod one_failed_read_past_the_ci_deadline;
mod the_merge_queue_in_a_pass;

mod a_claim_waits_for_a_machine_kept_for_a_stronger_project;
