use std::sync::Mutex;
use std::time::Duration;

use foundry_proto::ids::{MachineId, WorkspaceId};
use foundry_proto::settings::SharedSettings;

use super::RunProject;
use super::gating::UNSEEN_PASSES;
use super::progress::{is_a_persons, release_manager_name};
use crate::clock::Clock;
use crate::factory::gate;
use crate::factory::github::Commenting;
use crate::factory::placing;
use crate::factory::receipt;
use crate::factory::release_manager::{self, Candidate, Placed};
use crate::factory::worker::{
    FleetView, Guard, LeaseLost, ReleaseManagerRead, ReleaseManagerResult, ReleaseManagerStart,
    ReleaseManagerState, Target, Worker, WorkerError,
};
use crate::lock::lock;
use crate::secrets::if_read;

pub const TAG: &str = "release-manager";
pub const GRACE: Duration = Duration::from_secs(60);
pub const WROTE: &str = "The Release Manager session changed its workspace.";
pub const LOST: &str = "The Release Manager session ended without an answer.";
pub const LATE: &str = "The Release Manager session gave no answer in time.";
pub const UNREAD: &str = "The Release Manager session could not be read.";
pub const GONE: &str = "The Release Manager session's machine is unreachable.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub machine: MachineId,
    pub workspace: WorkspaceId,
    pub commit: String,
    pub waiting: Vec<u64>,
    pub since: Duration,
    pub unread: u32,
    pub unsent: Option<ReleaseManagerStart>,
}

impl Asked {
    pub fn late(&self, now: Duration) -> bool {
        now.saturating_sub(self.since) > release_manager::TIME_LIMIT + GRACE
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asking {
    Started,
    Already,
    NoSlot,
    NoMachine(String),
    Later,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    Running,
    Order(Vec<Placed>),
    NoAnswer(String),
    Noted {
        reply: Option<String>,
        gave: Result<Vec<Placed>, String>,
    },
}

#[derive(Clone, Copy)]
pub struct Noting<'a> {
    pub text: &'a str,
    pub sent: &'a dyn Fn() -> bool,
}

pub trait Room {
    fn take(&self) -> bool;

    fn give(&self);

    fn place(
        &self,
        view: &dyn FleetView,
        shared: &SharedSettings,
        login: &str,
        need: placing::Need,
        name: &str,
    ) -> Result<MachineId, placing::Refused>;
}

pub struct Asker<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub tracker: &'a dyn Commenting,
    pub worker: &'a dyn Worker,
    pub view: &'a dyn FleetView,
    pub shared: &'a SharedSettings,
    pub clock: &'a dyn Clock,
    pub effort: String,
    pub room: &'a dyn Room,
    pub asked: &'a Mutex<Option<Asked>>,
}

pub fn holding(asked: &Mutex<Option<Asked>>) -> u32 {
    u32::from(lock(asked).is_some())
}

enum Reading {
    Running,
    Silent,
    Unseen,
    Lost,
    Ended(Answer),
}

impl Asker<'_> {
    pub fn ask(
        &self,
        waiting: Vec<Candidate>,
        note: Option<Noting<'_>>,
    ) -> Result<Asking, LeaseLost> {
        if waiting.is_empty() && note.is_none() {
            return Ok(Asking::Later);
        }
        if self.asked().is_some() {
            return Ok(Asking::Already);
        }
        if !self.retire_all(None)? {
            return Ok(Asking::Later);
        }
        let commit = match self
            .tracker
            .default_branch(&self.project.repo)
            .and_then(|branch| self.tracker.branch_tip(&self.project.repo, &branch))
        {
            Ok(commit) => commit,
            Err(error) => {
                self.warn("the default branch's tip was not read", &error.to_string());
                return Ok(Asking::Later);
            }
        };
        if !self.room.take() {
            return Ok(Asking::NoSlot);
        }
        let started = self.start(commit, waiting, note);
        if !matches!(started, Ok(Asking::Started)) {
            self.room.give();
        }
        started
    }

    fn start(
        &self,
        commit: String,
        waiting: Vec<Candidate>,
        note: Option<Noting<'_>>,
    ) -> Result<Asking, LeaseLost> {
        let name = release_manager_name();
        let login = &self.project.fleet_login;
        let need = match note {
            Some(_) => placing::Need::NotedReleaseManager,
            None => placing::Need::ReleaseManager,
        };
        let placed = self.room.place(self.view, self.shared, login, need, &name);
        let machine = match placed {
            Ok(machine) => machine,
            Err(refused) => return Ok(Asking::NoMachine(refused.reasons.join("; "))),
        };
        let target = Target::Machine(machine);
        let request = self.project.read_only_workspace(
            self.view,
            target,
            name,
            &commit,
            format!("{TAG}-{commit}"),
        );
        self.guard.check()?;
        let workspace = match self.worker.create(target, request) {
            Ok(workspace) => workspace,
            Err(error) => {
                self.warn("no Release Manager workspace was made", &error.to_string());
                return Ok(Asking::Later);
            }
        };
        let numbers = waiting.iter().map(|candidate| candidate.number).collect();
        let start = ReleaseManagerStart {
            project: self.project.id,
            effort: self.effort.clone(),
            head: commit.clone(),
            waiting,
            testing: Vec::new(),
            note: note.map(|note| note.text.to_owned()),
        };
        self.guard.check()?;
        if note.is_some_and(|note| !(note.sent)()) {
            self.retire(workspace)?;
            return Ok(Asking::Later);
        }
        let unsent = match self.worker.start_release_manager(workspace, start.clone()) {
            Ok(()) => None,
            Err(WorkerError::Unreachable(_)) => Some(start),
            Err(error) => {
                self.warn("a Release Manager was not started", &error.to_string());
                self.retire(workspace)?;
                return Ok(Asking::Later);
            }
        };
        *self.lock() = Some(Asked {
            machine,
            workspace,
            commit,
            waiting: numbers,
            since: self.clock.now(),
            unread: 0,
            unsent,
        });
        Ok(Asking::Started)
    }

    pub fn follow(&self) -> Result<Answer, LeaseLost> {
        let Some(asked) = self.asked() else {
            return Ok(Answer::Nothing);
        };
        if self.gone(asked.machine) {
            return self.no_answer(&asked, GONE);
        }
        self.guard.check()?;
        let reading = match self
            .worker
            .release_manager_state(asked.workspace, &asked.commit)
        {
            Ok(read) => self.reading(&asked, read),
            Err(WorkerError::Unreachable(_) | WorkerError::NotRouted(_)) => Reading::Silent,
            Err(error) => {
                self.warn("the Release Manager was not read", &error.to_string());
                Reading::Unseen
            }
        };
        let mut asked = asked;
        let unread = match reading {
            Reading::Ended(answer) => {
                self.end(&asked)?;
                return Ok(answer);
            }
            Reading::Lost => return self.send_again(asked),
            Reading::Running => {
                asked.unsent = None;
                0
            }
            Reading::Silent => 0,
            Reading::Unseen => asked.unread + 1,
        };
        if unread >= UNSEEN_PASSES {
            return self.no_answer(&asked, UNREAD);
        }
        if asked.late(self.clock.now()) {
            return self.no_answer(&asked, LATE);
        }
        *self.lock() = Some(Asked { unread, ..asked });
        Ok(Answer::Running)
    }

    fn send_again(&self, mut asked: Asked) -> Result<Answer, LeaseLost> {
        let Some(start) = asked.unsent.take() else {
            return self.no_answer(&asked, LOST);
        };
        self.guard.check()?;
        match self.worker.start_release_manager(asked.workspace, start) {
            Ok(()) | Err(WorkerError::Unreachable(_)) => {
                *self.lock() = Some(Asked {
                    since: self.clock.now(),
                    unread: 0,
                    ..asked
                });
                Ok(Answer::Running)
            }
            Err(error) => {
                self.warn(
                    "a Release Manager was not started again",
                    &error.to_string(),
                );
                self.no_answer(&asked, LOST)
            }
        }
    }

    fn reading(&self, asked: &Asked, read: ReleaseManagerRead) -> Reading {
        let wrote = receipt::read_only_job_wrote(&asked.commit, &read.head, &read.status);
        let result = match read.state {
            ReleaseManagerState::Running => return Reading::Running,
            ReleaseManagerState::Unknown => return Reading::Unseen,
            ReleaseManagerState::Lost => return Reading::Lost,
            ReleaseManagerState::Done { result } => result,
        };
        if wrote {
            return Reading::Ended(Answer::NoAnswer(WROTE.to_owned()));
        }
        Reading::Ended(match result {
            ReleaseManagerResult::Order { order } => {
                if let Err(why) = release_manager::check(&order, &asked.waiting) {
                    return Reading::Ended(Answer::NoAnswer(why.to_owned()));
                }
                let Some(order) = self.hidden(order) else {
                    self.warn(
                        "the Release Manager's reasons were not read",
                        "the secret store could not be read",
                    );
                    return Reading::Unseen;
                };
                Answer::Order(order)
            }
            ReleaseManagerResult::NoAnswer { why } => Answer::NoAnswer(self.tracker.hide(&why)),
            ReleaseManagerResult::Noted { reply, order, why } => {
                let reply = match reply.map(|reply| self.replied(&reply)) {
                    Some(None) => return Reading::Unseen,
                    Some(reply) => reply,
                    None => None,
                };
                let gave = if !why.is_empty() {
                    Err(self.tracker.hide(&why))
                } else if asked.waiting.is_empty() && order.is_empty() {
                    Ok(order)
                } else if let Err(why) = release_manager::check(&order, &asked.waiting) {
                    Err(why.to_owned())
                } else if let Some(order) = self.hidden(order) {
                    Ok(order)
                } else {
                    return Reading::Unseen;
                };
                Answer::Noted { reply, gave }
            }
            ReleaseManagerResult::Unknown => Answer::NoAnswer(LOST.to_owned()),
        })
    }

    fn replied(&self, reply: &str) -> Option<String> {
        if_read(reply, self.tracker.hide(reply)).map(|reply| release_manager::reply(&reply))
    }

    fn hidden(&self, order: Vec<Placed>) -> Option<Vec<Placed>> {
        order
            .into_iter()
            .map(|placed| {
                let why = if_read(&placed.why, self.tracker.hide(&placed.why))?;
                Some(Placed { why, ..placed })
            })
            .collect()
    }

    pub fn stop(&self) -> Result<(), LeaseLost> {
        match self.asked() {
            Some(asked) => self.end(&asked),
            None => Ok(()),
        }
    }

    pub fn sweep(&self) -> Result<(), LeaseLost> {
        let keep = self.asked().map(|asked| asked.workspace);
        self.retire_all(keep).map(|_| ())
    }

    pub fn clear(&self) -> Result<(), LeaseLost> {
        self.sweep()?;
        self.stop()
    }

    fn no_answer(&self, asked: &Asked, why: &str) -> Result<Answer, LeaseLost> {
        self.end(asked)?;
        Ok(Answer::NoAnswer(why.to_owned()))
    }

    fn end(&self, asked: &Asked) -> Result<(), LeaseLost> {
        self.guard.check()?;
        if !self.gone(asked.machine) {
            if let Err(error) = self.worker.stop_release_manager(asked.workspace) {
                self.warn("a Release Manager was not stopped", &error.to_string());
            }
            self.retire(asked.workspace)?;
        }
        *self.lock() = None;
        self.room.give();
        Ok(())
    }

    fn retire_all(&self, keep: Option<WorkspaceId>) -> Result<bool, LeaseLost> {
        let left: Vec<(WorkspaceId, MachineId)> = self
            .view
            .workspaces_named(self.project.id, &release_manager_name())
            .into_iter()
            .filter(|record| !is_a_persons(&record.body))
            .map(|record| (record.body.id, record.owner))
            .filter(|(workspace, _)| Some(*workspace) != keep)
            .collect();
        let mut all = true;
        for (workspace, machine) in left {
            if !self.gone(machine) {
                all &= self.retire(workspace)?;
            }
        }
        Ok(all)
    }

    fn retire(&self, workspace: WorkspaceId) -> Result<bool, LeaseLost> {
        self.guard.check()?;
        if let Err(error) = self.worker.end_sessions(workspace) {
            self.warn("a Release Manager was not ended", &error.to_string());
        }
        let archived = self.worker.archive(workspace);
        if let Err(error) = &archived {
            self.warn(
                "a Release Manager workspace was not archived",
                &error.to_string(),
            );
        }
        Ok(matches!(archived, Ok(()) | Err(WorkerError::Gone(_))))
    }

    fn gone(&self, machine: MachineId) -> bool {
        gate::is_gone(self.view.unreachable_for(Target::Machine(machine)))
    }

    fn asked(&self) -> Option<Asked> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Asked>> {
        lock(self.asked)
    }

    fn warn(&self, what: &str, error: &str) {
        tracing::warn!(project = %self.project.id, "factory: {what}: {error}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, WorkspaceId};
    use foundry_proto::messages::RELEASE_MANAGER_SINCE;
    use foundry_proto::record::{Record, Workspace};
    use foundry_proto::settings::SharedSettings;

    use super::{Answer, Asked, Asker, Asking, GONE, GRACE, LATE, LOST, Room, UNREAD, WROTE};
    use crate::clock::FakeClock;
    use crate::factory::gate::MACHINE_GONE_AFTER;
    use crate::factory::github::fake::{FakeGitHub, Op};
    use crate::factory::ledger::testing::hiding;
    use crate::factory::placing::{Need, Refused};
    use crate::factory::release_manager::{Candidate, Placed, TIME_LIMIT};
    use crate::factory::runs::RunProject;
    use crate::factory::runs::gating::UNSEEN_PASSES;
    use crate::factory::runs::progress::{
        names_a_factory_workspace, release_manager_name, run_of_build_name,
    };
    use crate::factory::runs::testing::{HeldFor, project_id, workspace_record};
    use crate::factory::worker::{
        AlwaysHeld, Call, FakeWorker, FleetView, Guard, ReleaseManagerRead, ReleaseManagerResult,
        ReleaseManagerState, StoreView, Target, WorkerError,
    };
    use crate::secrets::HIDDEN_UNREADABLE;
    use crate::workspaces::{Checkout, Setup};

    const REPO: &str = "acme/app";
    const TIP: &str = "0123456789abcdef0123456789abcdef01234567";
    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    struct FakeRoom {
        free: Cell<u32>,
        machine: RefCell<Result<MachineId, Refused>>,
        named: RefCell<Vec<String>>,
        needs: RefCell<Vec<Need>>,
    }

    impl Room for FakeRoom {
        fn take(&self) -> bool {
            let free = self.free.get();
            self.free.set(free.saturating_sub(1));
            free > 0
        }

        fn give(&self) {
            self.free.set(self.free.get() + 1);
        }

        fn place(
            &self,
            _: &dyn FleetView,
            _: &SharedSettings,
            _: &str,
            need: Need,
            name: &str,
        ) -> Result<MachineId, Refused> {
            self.needs.borrow_mut().push(need);
            self.named.borrow_mut().push(name.to_owned());
            self.machine.borrow().clone()
        }
    }

    struct Desk {
        project: RunProject,
        guard: Box<dyn Guard>,
        tracker: FakeGitHub,
        worker: FakeWorker,
        view: StoreView,
        shared: SharedSettings,
        clock: FakeClock,
        room: FakeRoom,
        asked: Mutex<Option<Asked>>,
        machine: MachineId,
        workspace: WorkspaceId,
    }

    impl Desk {
        fn new() -> Self {
            let machine = MachineId::random();
            let workspace = WorkspaceId::random();
            let tracker = FakeGitHub::new("fleet", hiding(TOKEN));
            tracker.add_repo(REPO, "trunk");
            tracker.set_tip(REPO, "trunk", TIP);
            let worker = FakeWorker::new();
            worker.on_create(Ok(workspace));
            Self {
                project: RunProject {
                    id: project_id(),
                    repo: REPO.into(),
                    fleet_login: "fleet".into(),
                    logins: vec!["fleet".into()],
                    bot: None,
                    host: None,
                    finishing: BTreeMap::new(),
                    host_login: None,
                    overflow: None,
                },
                guard: Box::new(AlwaysHeld(5)),
                tracker,
                worker,
                view: StoreView::builder()
                    .online(machine)
                    .speaks(machine, RELEASE_MANAGER_SINCE)
                    .build(),
                shared: SharedSettings::default(),
                clock: FakeClock::new(),
                room: FakeRoom {
                    free: Cell::new(1),
                    machine: RefCell::new(Ok(machine)),
                    named: RefCell::default(),
                    needs: RefCell::default(),
                },
                asked: Mutex::new(None),
                machine,
                workspace,
            }
        }

        fn asker(&self) -> Asker<'_> {
            Asker {
                project: &self.project,
                guard: self.guard.as_ref(),
                tracker: &self.tracker,
                worker: &self.worker,
                view: &self.view,
                shared: &self.shared,
                clock: &self.clock,
                effort: "high".into(),
                room: &self.room,
                asked: &self.asked,
            }
        }

        fn ask(&self) -> Asking {
            self.asker()
                .ask(vec![candidate(12), candidate(9)], None)
                .unwrap()
        }

        fn started() -> Self {
            let desk = Self::new();
            assert_eq!(desk.ask(), Asking::Started);
            desk
        }

        fn reads(&self, state: ReleaseManagerState) {
            self.worker.on_release_manager_state(Ok(state.into()));
        }

        fn follow(&self) -> Answer {
            self.asker().follow().unwrap()
        }

        fn free(&self) -> u32 {
            self.room.free.get()
        }

        fn left(&self, workspace: WorkspaceId) -> StoreView {
            StoreView::builder()
                .online(self.machine)
                .speaks(self.machine, RELEASE_MANAGER_SINCE)
                .workspace(detached(self.machine, workspace))
                .build()
        }

        fn ended(&self) {
            let workspace = self.workspace;
            let calls = self.worker.calls();
            assert!(
                calls.contains(&Call::StopReleaseManager { workspace }),
                "{calls:?}"
            );
            self.retired(workspace);
            assert_eq!(super::holding(&self.asked), 0);
            assert_eq!(self.free(), 1);
            assert_eq!(self.follow(), Answer::Nothing);
        }

        fn retired(&self, workspace: WorkspaceId) {
            let calls = self.worker.calls();
            assert!(
                calls.contains(&Call::EndSessions { workspace }),
                "{calls:?}"
            );
            assert!(calls.contains(&Call::Archive { workspace }), "{calls:?}");
        }
    }

    fn detached(owner: MachineId, workspace: WorkspaceId) -> Record<Workspace> {
        let mut record = workspace_record(owner, workspace, &release_manager_name());
        record.body.branch = String::new();
        record
    }

    fn candidate(number: u64) -> Candidate {
        Candidate {
            number,
            title: format!("change {number}"),
            ..Default::default()
        }
    }

    fn placed(number: u64, why: &str) -> Placed {
        Placed {
            number,
            why: why.into(),
        }
    }

    fn done(order: Vec<Placed>) -> ReleaseManagerState {
        ReleaseManagerState::Done {
            result: ReleaseManagerResult::Order { order },
        }
    }

    fn answered() -> ReleaseManagerState {
        done(vec![placed(9, "small"), placed(12, "large")])
    }

    #[test]
    fn it_starts_in_a_gate_slot_at_the_default_branchs_tip() {
        let desk = Desk::started();
        assert_eq!(desk.free(), 0);
        assert_eq!(super::holding(&desk.asked), 1);
        let calls = desk.worker.calls();
        let (target, request) = calls
            .iter()
            .find_map(|call| match call {
                Call::Create { target, request } => Some((*target, request.clone())),
                _ => None,
            })
            .expect("a workspace was made");
        assert_eq!(target, Target::Machine(desk.machine));
        assert_eq!(request.name, release_manager_name());
        assert_eq!(request.checkout, Checkout::Commit { sha: TIP.into() });
        assert_eq!(request.setup, Setup::None);
        assert_eq!(request.tag.run, format!("release-manager-{TIP}"));
        assert_eq!(request.login.as_deref(), Some("fleet"));
        assert_eq!(*desk.room.named.borrow(), [release_manager_name()]);
        let starts = desk.worker.release_manager_starts();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].project, project_id());
        assert_eq!(starts[0].head, TIP);
        assert_eq!(starts[0].effort, "high");
        assert_eq!(starts[0].waiting, [candidate(12), candidate(9)]);
        assert_eq!(starts[0].testing, []);
    }

    #[test]
    fn its_workspace_is_never_taken_for_a_run_s_build() {
        assert_eq!(run_of_build_name(REPO, &release_manager_name()), None);
        assert!(names_a_factory_workspace(&release_manager_name()));
    }

    #[test]
    fn at_most_one_runs_at_a_time() {
        let desk = Desk::started();
        desk.room.free.set(1);
        assert_eq!(desk.ask(), Asking::Already);
        assert_eq!(desk.worker.release_manager_starts().len(), 1);
        assert_eq!(desk.free(), 1);
    }

    #[test]
    fn with_nothing_waiting_none_is_asked() {
        let desk = Desk::new();
        assert_eq!(desk.asker().ask(vec![], None).unwrap(), Asking::Later);
        assert_eq!(desk.worker.calls(), []);
        assert_eq!(desk.free(), 1);
    }

    #[test]
    fn with_no_free_gate_slot_none_starts() {
        let desk = Desk::new();
        desk.room.free.set(0);
        assert_eq!(desk.ask(), Asking::NoSlot);
        assert_eq!(desk.worker.calls(), []);
        assert_eq!(super::holding(&desk.asked), 0);
    }

    #[test]
    fn with_no_machine_that_can_take_it_the_slot_is_given_back() {
        let desk = Desk::new();
        *desk.room.machine.borrow_mut() = Err(Refused {
            allowed: crate::factory::placing::Allowed::default(),
            reasons: vec!["mac: old".into(), "vps: paused".into()],
            kept_for: Vec::new(),
            all_kept: false,
            busy: false,
            paused: false,
            gates: 0,
            all_gates: false,
            unheard: false,
            at_limit: false,
            reader: crate::factory::placing::Reach::None,
        });
        assert_eq!(
            desk.ask(),
            Asking::NoMachine("mac: old; vps: paused".into())
        );
        assert_eq!(desk.worker.calls(), []);
        assert_eq!(desk.free(), 1);
    }

    #[test]
    fn a_tip_that_cannot_be_read_takes_no_slot() {
        let desk = Desk::new();
        desk.tracker.fail(Op::BranchTip, 1);
        assert_eq!(desk.ask(), Asking::Later);
        assert_eq!(desk.worker.calls(), []);
        assert_eq!(desk.free(), 1);
    }

    #[test]
    fn a_workspace_that_was_not_made_gives_the_slot_back() {
        let desk = Desk {
            worker: FakeWorker::new(),
            ..Desk::new()
        };
        desk.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert_eq!(desk.ask(), Asking::Later);
        assert_eq!(desk.free(), 1);
        assert_eq!(super::holding(&desk.asked), 0);
        assert!(desk.worker.release_manager_starts().is_empty());
    }

    #[test]
    fn a_refused_start_removes_the_workspace_and_gives_the_slot_back() {
        let desk = Desk::new();
        desk.worker
            .on_start_release_manager(Err(WorkerError::Failed("no".into())));
        assert_eq!(desk.ask(), Asking::Later);
        desk.retired(desk.workspace);
        assert_eq!(desk.free(), 1);
        assert_eq!(super::holding(&desk.asked), 0);
    }

    #[test]
    fn a_start_whose_answer_was_lost_is_followed() {
        let desk = Desk::new();
        desk.worker
            .on_start_release_manager(Err(WorkerError::Unreachable("timed out".into())));
        assert_eq!(desk.ask(), Asking::Started);
        assert_eq!(super::holding(&desk.asked), 1);
        assert_eq!(desk.free(), 0);
        desk.reads(answered());
        assert!(matches!(desk.follow(), Answer::Order(_)));
        desk.ended();
    }

    fn undelivered() -> Desk {
        let desk = Desk::new();
        desk.worker
            .on_start_release_manager(Err(WorkerError::Unreachable("nothing was sent".into())));
        assert_eq!(desk.ask(), Asking::Started);
        desk.clock.advance(TIME_LIMIT);
        desk
    }

    #[test]
    fn a_start_that_never_arrived_is_sent_once_more_with_its_whole_time() {
        let desk = undelivered();
        desk.reads(ReleaseManagerState::Lost);
        assert_eq!(desk.follow(), Answer::Running);
        let starts = desk.worker.release_manager_starts();
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[0], starts[1]);
        assert_eq!(desk.free(), 0);
        desk.clock.advance(TIME_LIMIT);
        desk.reads(ReleaseManagerState::Running);
        assert_eq!(desk.follow(), Answer::Running);
        desk.reads(ReleaseManagerState::Lost);
        assert_eq!(desk.follow(), Answer::NoAnswer(LOST.into()));
        assert_eq!(desk.worker.release_manager_starts().len(), 2);
        desk.ended();
    }

    #[test]
    fn a_start_seen_running_is_never_sent_again() {
        let desk = undelivered();
        desk.worker
            .on_release_manager_state(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(desk.follow(), Answer::Running);
        assert!(
            desk.asked
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .unsent
                .is_some()
        );
        desk.reads(ReleaseManagerState::Running);
        assert_eq!(desk.follow(), Answer::Running);
        desk.reads(ReleaseManagerState::Lost);
        assert_eq!(desk.follow(), Answer::NoAnswer(LOST.into()));
        assert_eq!(desk.worker.release_manager_starts().len(), 1);
        desk.ended();
    }

    #[test]
    fn a_second_start_whose_answer_was_lost_is_followed_and_not_sent_a_third_time() {
        for (state, answer) in [
            (
                answered(),
                Answer::Order(vec![placed(9, "small"), placed(12, "large")]),
            ),
            (ReleaseManagerState::Lost, Answer::NoAnswer(LOST.into())),
        ] {
            let desk = undelivered();
            desk.worker
                .on_start_release_manager(Err(WorkerError::Unreachable("timed out".into())));
            desk.reads(ReleaseManagerState::Lost);
            assert_eq!(desk.follow(), Answer::Running);
            assert_eq!(desk.free(), 0);
            desk.reads(state);
            assert_eq!(desk.follow(), answer);
            assert_eq!(desk.worker.release_manager_starts().len(), 2);
            desk.ended();
        }
    }

    #[test]
    fn a_lease_lost_before_the_second_start_sends_nothing() {
        let desk = Desk {
            guard: Box::new(HeldFor::new(1)),
            ..undelivered()
        };
        desk.reads(ReleaseManagerState::Lost);
        assert!(desk.asker().follow().is_err());
        assert_eq!(desk.worker.release_manager_starts().len(), 1);
    }

    #[test]
    fn a_start_refused_the_second_time_is_no_answer() {
        let desk = undelivered();
        desk.worker
            .on_start_release_manager(Err(WorkerError::Failed("no".into())));
        desk.reads(ReleaseManagerState::Lost);
        assert_eq!(desk.follow(), Answer::NoAnswer(LOST.into()));
        desk.ended();
    }

    #[test]
    fn a_lease_lost_before_the_start_gives_the_slot_back() {
        let desk = Desk {
            guard: Box::new(HeldFor::new(1)),
            ..Desk::new()
        };
        assert!(desk.asker().ask(vec![candidate(12)], None).is_err());
        assert!(desk.worker.release_manager_starts().is_empty());
        assert_eq!(desk.free(), 1);
        assert_eq!(super::holding(&desk.asked), 0);
    }

    #[test]
    fn an_order_is_given_once_and_the_session_ended() {
        let desk = Desk::started();
        desk.reads(ReleaseManagerState::Running);
        assert_eq!(desk.follow(), Answer::Running);
        assert_eq!(desk.free(), 0);
        desk.reads(answered());
        assert_eq!(
            desk.follow(),
            Answer::Order(vec![placed(9, "small"), placed(12, "large")])
        );
        desk.ended();
    }

    #[test]
    fn a_secret_in_a_reason_is_hidden() {
        let desk = Desk::started();
        desk.reads(done(vec![placed(9, TOKEN), placed(12, "large")]));
        let Answer::Order(order) = desk.follow() else {
            panic!("no order");
        };
        assert!(!order[0].why.contains(TOKEN), "{order:?}");
        assert_eq!(order[1].why, "large");
    }

    fn unread(desk: &mut Desk) {
        desk.tracker = FakeGitHub::new(
            "fleet",
            std::sync::Arc::new(|_: &str| HIDDEN_UNREADABLE.to_owned()),
        );
    }

    #[test]
    fn an_answer_read_while_the_secrets_cannot_be_is_read_again_with_its_reasons() {
        let mut desk = Desk::started();
        unread(&mut desk);
        for _ in 1..UNSEEN_PASSES {
            desk.reads(answered());
            assert_eq!(desk.follow(), Answer::Running);
        }
        assert_eq!(desk.free(), 0);
        desk.tracker = FakeGitHub::new("fleet", hiding(TOKEN));
        desk.reads(answered());
        assert_eq!(
            desk.follow(),
            Answer::Order(vec![placed(9, "small"), placed(12, "large")])
        );
        desk.ended();
    }

    #[test]
    fn an_answer_whose_secrets_stay_unread_is_no_answer() {
        let mut desk = Desk::started();
        unread(&mut desk);
        for _ in 1..UNSEEN_PASSES {
            desk.reads(answered());
            assert_eq!(desk.follow(), Answer::Running);
        }
        desk.reads(answered());
        assert_eq!(desk.follow(), Answer::NoAnswer(UNREAD.into()));
        desk.ended();
    }

    #[test]
    fn an_order_that_is_not_of_what_was_asked_is_no_answer() {
        for order in [
            vec![placed(9, "small")],
            vec![placed(9, "small"), placed(4, "testing")],
            vec![placed(9, "small"), placed(9, "again")],
        ] {
            let desk = Desk::started();
            desk.reads(done(order.clone()));
            assert!(matches!(desk.follow(), Answer::NoAnswer(_)), "{order:?}");
            desk.ended();
        }
    }

    #[test]
    fn a_read_with_an_empty_head_is_no_commit_and_its_paths_still_count() {
        for (head, status, wrote) in [
            (String::new(), vec![], false),
            (String::new(), vec!["README.md".to_owned()], true),
            (TIP.to_owned(), vec![], false),
            (TIP.to_owned(), vec!["README.md".to_owned()], true),
            ("f".repeat(40), vec![], true),
        ] {
            let desk = Desk::started();
            desk.worker.on_release_manager_state(Ok(ReleaseManagerRead {
                state: answered(),
                head: head.clone(),
                status: status.clone(),
            }));
            let answer = desk.follow();
            if wrote {
                assert_eq!(
                    answer,
                    Answer::NoAnswer(WROTE.into()),
                    "{head:?} {status:?}"
                );
            } else {
                assert!(
                    matches!(answer, Answer::Order(_)),
                    "{head:?} {status:?}: {answer:?}"
                );
            }
            desk.ended();
        }
    }

    #[test]
    fn a_session_that_wrote_in_its_workspace_gives_no_answer() {
        for (head, status) in [
            ("ffffffffffffffffffffffffffffffffffffffff", vec![]),
            (TIP, vec!["src/lib.rs".to_owned()]),
        ] {
            let desk = Desk::started();
            desk.worker.on_release_manager_state(Ok(ReleaseManagerRead {
                state: answered(),
                head: head.into(),
                status,
            }));
            assert_eq!(desk.follow(), Answer::NoAnswer(WROTE.into()));
            desk.ended();
        }
    }

    #[test]
    fn a_session_that_ended_or_said_nothing_gives_no_answer() {
        let no_answer = |why: &str| ReleaseManagerState::Done {
            result: ReleaseManagerResult::NoAnswer { why: why.into() },
        };
        for (state, why) in [
            (ReleaseManagerState::Lost, LOST),
            (no_answer("two orders"), "two orders"),
            (
                ReleaseManagerState::Done {
                    result: ReleaseManagerResult::Unknown,
                },
                LOST,
            ),
        ] {
            let desk = Desk::started();
            desk.reads(state);
            assert_eq!(desk.follow(), Answer::NoAnswer(why.into()));
            desk.ended();
        }
    }

    #[test]
    fn a_session_past_its_time_is_stopped_with_no_answer() {
        let desk = Desk::started();
        desk.clock.advance(TIME_LIMIT + GRACE);
        assert_eq!(desk.follow(), Answer::Running);
        desk.clock.advance(Duration::from_millis(1));
        assert_eq!(desk.follow(), Answer::NoAnswer(LATE.into()));
        desk.ended();
    }

    #[test]
    fn a_link_that_stays_down_ends_it_when_its_time_is_over() {
        let desk = Desk::started();
        let down = || Err(WorkerError::Unreachable("no route".into()));
        for _ in 0..=UNSEEN_PASSES {
            desk.worker.on_release_manager_state(down());
            assert_eq!(desk.follow(), Answer::Running);
        }
        desk.clock
            .advance(TIME_LIMIT + GRACE + Duration::from_millis(1));
        desk.worker.on_release_manager_state(down());
        assert_eq!(desk.follow(), Answer::NoAnswer(LATE.into()));
        desk.ended();
    }

    #[test]
    fn a_machine_that_is_gone_ends_it_and_frees_its_slot() {
        let mut desk = Desk::started();
        desk.view = StoreView::builder()
            .unreachable(desk.machine, MACHINE_GONE_AFTER)
            .build();
        assert_eq!(desk.follow(), Answer::NoAnswer(GONE.into()));
        assert_eq!(desk.free(), 1);
        assert_eq!(super::holding(&desk.asked), 0);
    }

    #[test]
    fn a_session_the_machine_does_not_know_ends_after_a_few_reads() {
        let desk = Desk::started();
        for _ in 1..UNSEEN_PASSES {
            desk.reads(ReleaseManagerState::Unknown);
            assert_eq!(desk.follow(), Answer::Running);
        }
        desk.worker
            .on_release_manager_state(Err(WorkerError::Failed("404".into())));
        assert_eq!(desk.follow(), Answer::NoAnswer(UNREAD.into()));
        desk.ended();
    }

    #[test]
    fn a_read_that_sees_it_again_starts_the_count_over() {
        let desk = Desk::started();
        for state in [ReleaseManagerState::Unknown, ReleaseManagerState::Running] {
            for _ in 1..UNSEEN_PASSES {
                desk.reads(state.clone());
                assert_eq!(desk.follow(), Answer::Running);
            }
        }
        desk.reads(ReleaseManagerState::Unknown);
        assert_eq!(desk.follow(), Answer::Running);
    }

    #[test]
    fn a_stop_ends_it() {
        let desk = Desk::started();
        desk.asker().stop().unwrap();
        desk.ended();
    }

    #[test]
    fn a_failed_stop_and_archive_still_free_the_slot() {
        let desk = Desk::started();
        desk.worker
            .on_end_sessions(Err(WorkerError::Failed("busy".into())))
            .on_archive(Err(WorkerError::Failed("busy".into())));
        desk.asker().stop().unwrap();
        desk.ended();
    }

    #[test]
    fn one_left_by_a_coordinator_that_restarted_is_swept() {
        let mut desk = Desk::new();
        let left = WorkspaceId::random();
        desk.view = desk.left(left);
        desk.asker().sweep().unwrap();
        desk.retired(left);
        assert_eq!(desk.free(), 1);
    }

    #[test]
    fn a_person_s_workspace_of_that_name_is_left_alone() {
        let mut desk = Desk::new();
        let theirs = WorkspaceId::random();
        desk.view = StoreView::builder()
            .online(desk.machine)
            .speaks(desk.machine, RELEASE_MANAGER_SINCE)
            .workspace(workspace_record(
                desk.machine,
                theirs,
                &release_manager_name(),
            ))
            .build();
        desk.asker().sweep().unwrap();
        assert_eq!(desk.worker.calls(), []);
        assert_eq!(desk.ask(), Asking::Started);
        let calls = desk.worker.calls();
        assert!(
            !calls.contains(&Call::EndSessions { workspace: theirs })
                && !calls.contains(&Call::Archive { workspace: theirs }),
            "{calls:?}"
        );
    }

    #[test]
    fn a_clear_ends_the_one_asked_and_every_one_left() {
        let mut desk = Desk::started();
        let left = WorkspaceId::random();
        desk.view = desk.left(left);
        desk.asker().clear().unwrap();
        desk.retired(left);
        desk.ended();
    }

    #[test]
    fn the_one_that_is_asked_is_not_swept() {
        let mut desk = Desk::started();
        desk.view = desk.left(desk.workspace);
        desk.asker().sweep().unwrap();
        assert!(!desk.worker.calls().contains(&Call::Archive {
            workspace: desk.workspace
        }));
        assert_eq!(super::holding(&desk.asked), 1);
    }

    #[test]
    fn a_new_one_starts_only_once_an_old_one_is_removed() {
        let mut desk = Desk::new();
        let left = WorkspaceId::random();
        desk.view = desk.left(left);
        desk.worker
            .on_archive(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(desk.ask(), Asking::Later);
        assert!(desk.worker.release_manager_starts().is_empty());
        assert_eq!(desk.free(), 1);
        assert_eq!(desk.ask(), Asking::Started);
        desk.retired(left);
    }

    #[test]
    fn one_left_on_a_machine_that_is_gone_does_not_stop_a_new_one() {
        let mut desk = Desk::new();
        let gone = MachineId::random();
        let left = WorkspaceId::random();
        desk.view = StoreView::builder()
            .online(desk.machine)
            .speaks(desk.machine, RELEASE_MANAGER_SINCE)
            .unreachable(gone, MACHINE_GONE_AFTER)
            .workspace(detached(gone, left))
            .build();
        assert_eq!(desk.ask(), Asking::Started);
        assert!(
            !desk
                .worker
                .calls()
                .contains(&Call::Archive { workspace: left })
        );
    }

    mod queue_note {
        use super::*;
        use crate::factory::runs::release_managing::Noting;

        fn asks(desk: &Desk, waiting: Vec<Candidate>, marks: bool) -> (Asking, usize) {
            let marked = Cell::new(0);
            let sent = || {
                marked.set(marked.get() + 1);
                marks
            };
            let note = Noting {
                text: "#9 first",
                sent: &sent,
            };
            let asking = desk.asker().ask(waiting, Some(note)).unwrap();
            (asking, marked.get())
        }

        fn noted(reply: Option<&str>, order: Vec<Placed>, why: &str) -> ReleaseManagerState {
            ReleaseManagerState::Done {
                result: ReleaseManagerResult::Noted {
                    reply: reply.map(str::to_owned),
                    order,
                    why: why.to_owned(),
                },
            }
        }

        #[test]
        fn a_note_goes_with_the_start_once_it_is_marked_sent() {
            let desk = Desk::new();
            let asked = asks(&desk, vec![candidate(12), candidate(9)], true);
            assert_eq!(asked, (Asking::Started, 1));
            let starts = desk.worker.release_manager_starts();
            assert_eq!(starts.len(), 1);
            assert_eq!(starts[0].note.as_deref(), Some("#9 first"));
        }

        #[test]
        fn only_a_request_with_a_note_needs_a_machine_that_reads_notes() {
            let noted = Desk::new();
            asks(&noted, vec![candidate(12)], true);
            assert_eq!(*noted.room.needs.borrow(), [Need::NotedReleaseManager]);
            let plain = Desk::started();
            assert_eq!(*plain.room.needs.borrow(), [Need::ReleaseManager]);
        }

        #[test]
        fn a_note_that_cannot_be_marked_sent_starts_nothing() {
            let desk = Desk::new();
            let asked = asks(&desk, vec![candidate(12)], false);
            assert_eq!(asked, (Asking::Later, 1));
            assert_eq!(desk.worker.release_manager_starts().len(), 0);
            desk.retired(desk.workspace);
            assert_eq!(desk.free(), 1);
        }

        #[test]
        fn a_note_is_asked_with_nothing_waiting_and_its_reply_ends_the_session() {
            let desk = Desk::new();
            assert_eq!(asks(&desk, vec![], true), (Asking::Started, 1));
            desk.reads(noted(Some("Nothing waits."), vec![], ""));
            assert_eq!(
                desk.follow(),
                Answer::Noted {
                    reply: Some("Nothing waits.".into()),
                    gave: Ok(vec![]),
                }
            );
            desk.ended();
        }

        #[test]
        fn an_order_beside_the_reply_is_checked_like_any_order() {
            let whole = vec![placed(9, "asked for"), placed(12, "large")];
            let more = vec![
                placed(5, "asked for"),
                placed(9, "small"),
                placed(12, "large"),
            ];
            for (order, why, taken) in [
                (whole.clone(), "", true),
                (more, "", false),
                (vec![], "", false),
                (vec![], "it gave no order", false),
            ] {
                let desk = Desk::new();
                asks(&desk, vec![candidate(12), candidate(9)], true);
                desk.reads(noted(Some("Yes."), order.clone(), why));
                let Answer::Noted { reply, gave } = desk.follow() else {
                    panic!("no reply for {order:?}");
                };
                assert_eq!(reply.as_deref(), Some("Yes."));
                assert_eq!(gave.is_ok(), taken, "{order:?} {gave:?}");
                desk.ended();
            }
        }

        #[test]
        fn a_secret_in_a_reply_is_hidden() {
            let desk = Desk::new();
            asks(&desk, vec![], true);
            desk.reads(noted(Some(&format!("It is {TOKEN}.")), vec![], ""));
            let Answer::Noted { reply, .. } = desk.follow() else {
                panic!("no reply");
            };
            let reply = reply.unwrap();
            assert!(!reply.contains(TOKEN), "{reply}");
        }
    }
}
