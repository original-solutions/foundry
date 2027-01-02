use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, HostSession, Keyboard, Power, SessionSteps, SessionTask,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::state::SessionState;
use serde::{Deserialize, Serialize};

use super::hook::JournalLine;
use super::journal::{self, Position};
use super::keys::{self, SessionStep};
use super::schedule::{Action, Facts, Gate, Need, Outcome, Schedule};
use super::scripts::{
    self, Caller, EXIT_NOT_OWNER, EXIT_NOT_READY, EXIT_SENT_ALREADY, EXIT_SESSION_EXISTS, Kind,
    Launch, Reading,
};
use super::sends::Queued;
use super::terminal::Viewing;
use super::{failure_text, lock};
use crate::factory::ledger::Hide;
use crate::factory::vims::admission::{Admitted, AskKind, Asker, RoomAsk};
use crate::factory::vims::keys::attempt_held;
use crate::factory::vims::{
    Exec, LOG_READS, OpState, Operation, PRECONDITION_FAILED, Refusal, Streams, Vims, VimsError,
};
use crate::sessions::state::Hook;
use crate::store::{Applied, Store};

const PROBES: u32 = 32;
pub(super) const REFUSED_WAIT: Duration = Duration::from_secs(30);
const NOT_RESUMABLE: &str = "the launch of this session was not kept on this machine, so it cannot be resumed; start a new task instead";
const TURNS: &str = "turns";
const CLAUDE_SESSION_PREFIX: &str = "claude-session-";
const SCREEN: &str = "screen.txt";
const KEPT: &str = "plan.json";
const AT_WORK: [&str; 2] = ["running", "pending"];
const NO_EXIT: &str = "its detach ended with no exit code";
const NO_ASKER: &str = "no acting coordinator can be asked for room on Vims";

pub trait Holder: Send + Sync {
    fn close(&self);

    fn open(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct Ctx {
    pub me: MachineId,
    pub vims: Arc<dyn Vims>,
    pub asker: Option<Asker>,
    pub store: Arc<Mutex<Store>>,
    pub dir: PathBuf,
    pub now: Duration,
    pub wall: u64,
    pub hide: Hide,
}

impl Ctx {
    fn session_dir(&self, session: SessionId) -> PathBuf {
        self.dir.join(session.to_string())
    }

    pub(super) fn turns_dir(&self, session: SessionId) -> PathBuf {
        self.session_dir(session).join(TURNS)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub session: SessionId,
    pub workspace: WorkspaceId,
    pub vims: String,
    pub project: ProjectId,
    pub task: SessionTask,
    pub generation: u64,
    pub vcpu: u32,
    pub power: Power,
    pub launch: Option<Launch>,
    pub prompt: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Settling,
    Owned,
    Elsewhere,
    Overtaken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Done,
    Waiting,
    Overtaken,
    Failed(String),
}

pub(super) enum Ran {
    Exited {
        code: i32,
        output: String,
        read: bool,
    },
    Waiting,
}

enum Keyed {
    Refused(Refusal),
    NotRun(String),
    Running,
    Exited { code: i32, operation: String },
    NoExit(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Lifecycle {
    Unsettled,
    Settled {
        ours: bool,
        elsewhere: bool,
        stage: Stage,
    },
}

enum FailedRecord {
    Wait,
    Drop,
    Keep,
    Unlisted,
}

#[derive(Default)]
struct Dropped {
    keys: HashSet<(u64, MachineId)>,
    last: Option<HostSession>,
    attempts: BTreeMap<String, u32>,
    steps: SessionSteps,
    sent: Option<u64>,
}

impl Dropped {
    fn add(&mut self, held: &HostSession) {
        self.keys.insert((held.generation, held.owner));
        highest_attempts(&mut self.attempts, &held.attempts);
        self.steps = highest_steps(self.steps, held.steps);
        self.sent = self.sent.max(held.sent);
        self.last = Some(held.clone());
    }
}

struct Ranked {
    previous: Option<HostSession>,
    dropped: Dropped,
    unlisted: Option<(u64, MachineId)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Unrecorded {
    Operation {
        step: SessionStep,
        operation: String,
    },
    Output(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FirstPrompt {
    at: u64,
    confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    FenceFailed,
    Unlaunched,
    Launched,
    Started,
    Prompted(FirstPrompt),
    Ended {
        failure: Option<String>,
        prompt: Option<FirstPrompt>,
    },
}

pub(super) enum Detach {
    Running,
    Exited(i32),
    Failed(String),
}

impl Detach {
    pub(super) fn failure(self) -> Option<String> {
        match self {
            Detach::Running | Detach::Exited(0 | EXIT_NOT_OWNER) => None,
            Detach::Exited(code) => Some(format!("the detach exited {code}")),
            Detach::Failed(reason) => Some(reason),
        }
    }
}

enum Looked {
    Found(Operation),
    Unread,
    Missing,
}

pub struct Owner {
    pub(super) plan: Plan,
    standing: Standing,
    pub(super) session: HostSession,
    unwritten: bool,
    attempts: BTreeMap<String, u32>,
    unlisted: HashSet<String>,
    listed: HashMap<String, Vec<Operation>>,
    held: HashMap<String, Duration>,
    inflight: HashMap<String, Option<String>>,
    unread: HashMap<String, u32>,
    reading: Option<String>,
    wake_lost: Option<String>,
    lifecycle: Lifecycle,
    unrecorded: Option<Unrecorded>,
    outranked: bool,
    background: bool,
    need: Need,
    pub(super) schedule: Schedule,
    stuck_heard: bool,
    gate: Gate,
    halted: bool,
    pub(super) waiting: Option<String>,
    holders: Vec<Arc<dyn Holder>>,
    pub(super) queued: Option<Queued>,
    pub(super) recheck: bool,
    pub(super) awaiting: Option<u64>,
    detaching: Option<String>,
    detach_refused: Option<(Duration, String)>,
}

impl Owner {
    pub fn new(plan: Plan) -> Self {
        let session = HostSession {
            session: plan.session,
            generation: plan.generation,
            owner: MachineId(uuid::Uuid::nil()),
            workspace: plan.workspace,
            project: plan.project,
            task: plan.task.clone(),
            state: SessionState::Starting,
            since: None,
            offset: 0,
            prompts: 0,
            steps: SessionSteps::default(),
            sent: None,
            acted: None,
            keyboard: Keyboard::Factory,
            open: None,
            power: plan.power,
            pane: None,
            stop_pending: false,
            prompt_unconfirmed: false,
            fresh_resume: false,
            failure: None,
            attempts: Default::default(),
        };
        Self {
            plan,
            standing: Standing::Settling,
            session,
            unwritten: false,
            attempts: BTreeMap::new(),
            unlisted: HashSet::new(),
            listed: HashMap::new(),
            held: HashMap::new(),
            inflight: HashMap::new(),
            unread: HashMap::new(),
            reading: None,
            wake_lost: None,
            lifecycle: Lifecycle::Unsettled,
            unrecorded: None,
            outranked: false,
            background: false,
            need: Need::None,
            schedule: Schedule::new(),
            stuck_heard: false,
            gate: Gate::Building,
            halted: false,
            waiting: None,
            holders: Vec::new(),
            queued: None,
            recheck: false,
            awaiting: None,
            detaching: None,
            detach_refused: None,
        }
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn standing(&self) -> Standing {
        self.standing
    }

    pub fn record(&self) -> Option<&HostSession> {
        let shown = match self.standing {
            Standing::Owned => true,
            Standing::Settling => {
                self.stage() == Some(&Stage::FenceFailed) && self.settling_sound()
            }
            Standing::Elsewhere | Standing::Overtaken => false,
        };
        (shown && !self.unwritten).then_some(&self.session)
    }

    pub fn heard(&self) -> bool {
        self.schedule.heard()
    }

    pub fn quiet_since(&self) -> Option<u64> {
        let record = self.record()?;
        record
            .since
            .filter(|_| record.state != SessionState::Stuck || self.stuck_heard)
    }

    pub fn waiting(&self) -> Option<&str> {
        self.waiting.as_deref()
    }

    pub fn hold(&mut self, holder: Arc<dyn Holder>) {
        if self.stopped() {
            holder.close();
        } else {
            self.holders.retain(|held| held.open());
            self.holders.push(holder);
        }
    }

    pub fn viewing(&self, ctx: &Ctx) -> Viewing {
        Viewing {
            workspace: self.plan.vims.clone(),
            caller: self.caller(ctx),
            task: self.plan.task.clone(),
            state: self.session.state,
            keyboard: self.session.keyboard,
            power: self.session.power,
            waiting: self.waiting.clone(),
            screen: self.screen(ctx),
        }
    }

    pub fn end(&mut self) {
        if self.need == Need::None {
            self.need = Need::End { captured: false };
        }
    }

    pub fn gone(&self) -> bool {
        self.standing == Standing::Owned
            && self.session.state == SessionState::Failed
            && matches!(self.stage(), Some(Stage::Ended { failure: None, .. }))
    }

    pub fn relaunch(&mut self, launch: Launch) -> bool {
        if !self.gone() {
            return false;
        }
        self.plan.launch = Some(launch);
        self.reading = None;
        self.reach(Stage::Unlaunched);
        self.schedule = Schedule::new();
        self.schedule.owe();
        true
    }

    pub fn claude_session(&self, ctx: &Ctx) -> Option<String> {
        let dir = ctx.session_dir(self.plan.session);
        let newest = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|entry| {
                let name = entry.ok()?.file_name();
                name.to_str()?
                    .strip_prefix(CLAUDE_SESSION_PREFIX)?
                    .parse::<u64>()
                    .ok()
            })
            .max()?;
        read_claude_session(&dir, newest)
    }

    pub fn write_keyboard(&mut self, ctx: &Ctx, keyboard: Keyboard) {
        self.write(ctx, |session| session.keyboard = keyboard);
    }

    pub fn gate(&self) -> Gate {
        self.gate
    }

    pub fn set_gate(&mut self, gate: Gate) {
        self.gate = gate;
    }

    pub fn set_halted(&mut self, halted: bool) {
        self.halted = halted;
    }

    pub fn rest(&mut self) -> bool {
        self.gate = Gate::Waiting;
        self.end();
        self.ready_to_end()
    }

    pub(super) fn rest_dropped(&mut self) {
        if self.gate == Gate::Waiting {
            self.gate = Gate::Building;
            if matches!(self.need, Need::End { .. }) {
                self.need = Need::None;
            }
        }
    }

    pub fn rested(&mut self) {
        if matches!(self.need, Need::End { .. }) {
            self.need = Need::None;
        }
        self.gate = Gate::Paused;
    }

    pub fn ready_to_end(&self) -> bool {
        self.need == (Need::End { captured: true })
    }

    pub fn screen(&self, ctx: &Ctx) -> PathBuf {
        ctx.session_dir(self.plan.session).join(SCREEN)
    }

    pub fn set_power(&mut self, power: Power, ctx: &Ctx) {
        if power == self.session.power {
            return;
        }
        if self.standing == Standing::Owned {
            self.write(ctx, |session| session.power = power);
        } else {
            self.session.power = power;
        }
    }

    pub fn power(&self) -> Power {
        self.session.power
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(super) fn set_keyboard(&mut self, keyboard: Keyboard) {
        self.session.keyboard = keyboard;
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(in crate::factory::vims) fn set_state(&mut self, state: SessionState) {
        self.session.state = state;
    }

    pub fn retire(&mut self) {
        self.overtaken();
    }

    pub fn tick(&mut self, ctx: &Ctx) {
        if self.stopped() {
            return;
        }
        let newest = self.newest(ctx);
        if let Some(newest) = &newest {
            self.note_outranked(newest, ctx.me);
        }
        if newest.is_some_and(|newest| self.newer_known(&newest)) {
            self.overtaken();
            return;
        }
        self.keep(ctx);
        if self.lifecycle == Lifecycle::Unsettled && !self.settle(ctx) {
            return;
        }
        if self.unwritten && !self.write(ctx, |_| {}) {
            return;
        }
        self.follow_detach(ctx);
        if self.stopped() {
            return;
        }
        if self.stage() == Some(&Stage::FenceFailed) {
            self.record_failure(ctx);
            return;
        }
        self.stop_unlaunched(ctx);
        let runs = matches!(self.session.power, Power::Running | Power::Unknown)
            && self.gate != Gate::Paused
            && !self.halted;
        if runs {
            if self.standing == Standing::Settling && !self.fence(ctx) {
                return;
            }
            if !self.record_failure(ctx) {
                return;
            }
            if !self.launch(ctx) || self.stopped() {
                return;
            }
            self.prompt(ctx);
            if self.stopped() {
                return;
            }
            if self.reading.is_none() && self.standing == Standing::Owned && !self.detaching() {
                self.sending(ctx);
                if self.stopped() {
                    return;
                }
            }
            if self.reading.is_some() {
                self.read(ctx);
                return;
            }
        }
        let facts = self.facts();
        let action = self.schedule.next(ctx.now, &facts);
        if self.standing != Standing::Owned {
            if action == Action::Wake {
                self.wake(ctx);
            }
            return;
        }
        if facts.first_prompt
            && self.schedule.unconfirmed(ctx.now)
            && !self.session.prompt_unconfirmed
        {
            self.write(ctx, |session| session.prompt_unconfirmed = true);
        }
        match action {
            Action::Read | Action::Wake | Action::Capture if self.gate == Gate::Paused => {}
            Action::Read => self.read(ctx),
            Action::Wake => self.wake(ctx),
            Action::Capture => self.capture(ctx),
            Action::Stuck if self.session.state != SessionState::Stuck => {
                self.stuck_heard = self.schedule.heard();
                self.write(ctx, |session| session.state = SessionState::Stuck);
            }
            Action::Failed => {
                self.write(ctx, |session| session.state = SessionState::Failed);
                self.end_if_over();
            }
            Action::Stuck | Action::Nothing => {}
        }
        self.stop_by_hand(ctx);
    }

    pub fn stop(&mut self, ctx: &Ctx) -> Result<(), String> {
        self.settled_by_hand(ctx)?;
        if !matches!(self.plan.task, SessionTask::Manual) {
            return Err("only a manual session is stopped by hand".to_owned());
        }
        if self.session.stop_pending {
            self.end();
            return Ok(());
        }
        if self.over() || self.session.state.is_ended() {
            return Err("the session has already ended".to_owned());
        }
        self.change(ctx, |session| session.stop_pending = true)?;
        if !self.stop_unlaunched(ctx) {
            self.end();
        }
        Ok(())
    }

    pub fn resume(&mut self, ctx: &Ctx) -> Result<(), String> {
        self.settled_by_hand(ctx)?;
        if !matches!(self.plan.task, SessionTask::Manual) {
            return Err("only a manual session is resumed by hand".to_owned());
        }
        let ended = self.session.state.is_ended() || self.over();
        if self.session.stop_pending || !ended {
            return Err("only a finished or failed session is resumed".to_owned());
        }
        let dir = ctx.session_dir(self.plan.session);
        let generation = self.plan.generation;
        let Some(mut launch) = self
            .plan
            .launch
            .clone()
            .or_else(|| read_launched(&dir, generation))
        else {
            return Err(NOT_RESUMABLE.to_owned());
        };
        let id = read_claude_session(&dir, generation);
        launch.resume.clone_from(&id);
        let kept = Kept {
            generation,
            launch: Some(KeptLaunch::from(&launch)),
            prompt: None,
        };
        let floor = resumed_name(generation);
        let earlier = read_resumed(&dir, generation);
        store_text(&dir, &floor, &self.session.steps.launch.to_string())
            .and_then(|()| serde_json::to_string(&kept).map_err(std::io::Error::other))
            .and_then(|json| store_text(&dir, KEPT, &json))
            .map_err(|error| {
                tracing::warn!(
                    "relay: the resume of session {} could not be kept: {error}",
                    self.plan.session
                );
                "the resume could not be kept on this machine; try again".to_owned()
            })?;
        let fresh = id.is_none();
        let changed = self.change(ctx, |session| {
            session.fresh_resume = fresh;
            session.state = SessionState::Starting;
            session.failure = None;
            session.stop_pending = false;
        });
        if let Err(error) = changed {
            let _ = match earlier {
                Some(after) => store_text(&dir, &floor, &after.to_string()),
                None => std::fs::remove_file(dir.join(&floor)),
            };
            let _ = std::fs::remove_file(dir.join(KEPT));
            return Err(error);
        }
        self.plan.launch = Some(launch);
        self.plan.prompt = None;
        self.reach(Stage::Unlaunched);
        self.need = Need::None;
        self.waiting = None;
        self.reading = None;
        self.schedule.owe();
        Ok(())
    }

    pub fn rouse(&mut self, power: Power, ctx: &Ctx) -> Result<(), String> {
        self.settled_by_hand(ctx)?;
        self.set_power(power, ctx);
        if self.session.power != Power::Running {
            self.wake(ctx);
        }
        if self.session.power == Power::Running {
            return Ok(());
        }
        Err(self
            .waiting
            .clone()
            .unwrap_or_else(|| "the workspace is not awake yet".to_owned()))
    }

    pub fn checkout(&self, ctx: &Ctx) -> Option<String> {
        self.plan
            .launch
            .as_ref()
            .map(|launch| launch.checkout.clone())
            .or_else(|| {
                read_launched(&ctx.session_dir(self.plan.session), self.plan.generation)
                    .map(|launch| launch.checkout)
            })
    }

    pub fn kill(&mut self, ctx: &Ctx) -> Progress {
        if self.stopped() {
            return Progress::Overtaken;
        }
        if self.standing == Standing::Settling && self.lifecycle != Lifecycle::Unsettled {
            self.fence(ctx);
        }
        if self.standing != Standing::Owned {
            return Progress::Waiting;
        }
        let k = self.session.steps.kill + 1;
        let step = SessionStep::Kill(k);
        let exec = scripts::kill_exec(&self.caller(ctx));
        match self.run_keyed(ctx, &step, &exec) {
            Ran::Exited { code: 0, .. } => {
                self.need = Need::None;
                self.schedule.owe();
                self.write(ctx, |session| session.steps.kill = k);
                Progress::Done
            }
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => {
                self.overtaken();
                Progress::Overtaken
            }
            Ran::Exited { output, .. } => {
                self.next_attempt(&step);
                Progress::Failed(failure_text(&ctx.hide, &output))
            }
            Ran::Waiting => Progress::Waiting,
        }
    }

    fn stopped(&self) -> bool {
        matches!(self.standing, Standing::Elsewhere | Standing::Overtaken)
    }

    pub fn ends_without_kill(&self, ctx: &Ctx) -> bool {
        match self.standing {
            Standing::Owned => true,
            Standing::Settling => {
                self.lifecycle != Lifecycle::Unsettled
                    && self.settling_sound()
                    && !self.unwritten
                    && !self.fenced_elsewhere()
                    && !self.fence_in_flight(ctx)
                    && self.read_newest(ctx).is_ok_and(|newest| {
                        !newest.is_some_and(|newest| {
                            self.newer_known(&newest) || self.outranks(&newest, ctx.me)
                        })
                    })
            }
            Standing::Elsewhere | Standing::Overtaken => false,
        }
    }

    fn settled_by_hand(&mut self, ctx: &Ctx) -> Result<(), String> {
        if self.stopped()
            || self
                .newest(ctx)
                .is_some_and(|newest| self.newer_known(&newest))
        {
            return Err("the session is not owned here".to_owned());
        }
        if self.lifecycle == Lifecycle::Unsettled && !self.settle(ctx) {
            return Err("the session is still settling; try again".to_owned());
        }
        Ok(())
    }

    fn change(&mut self, ctx: &Ctx, change: impl FnOnce(&mut HostSession)) -> Result<(), String> {
        if self.standing != Standing::Owned && !self.ours() {
            return Err("the session is still settling; try again".to_owned());
        }
        let before = (self.session.clone(), self.unwritten);
        if self.write(ctx, change) {
            return Ok(());
        }
        (self.session, self.unwritten) = before;
        Err("the session could not be stored on this machine; try again".to_owned())
    }

    fn fence_in_flight(&self, ctx: &Ctx) -> bool {
        let step = self.fence_step(ctx);
        let key = keys::session_key(self.plan.session, &step, self.attempt(&step));
        self.inflight.contains_key(&key)
    }

    fn launch_in_flight(&self) -> bool {
        let step = SessionStep::Launch(self.session.steps.launch + 1);
        let key = keys::session_key(self.plan.session, &step, self.attempt(&step));
        self.inflight.contains_key(&key)
    }

    fn stop_unlaunched(&mut self, ctx: &Ctx) -> bool {
        if !self.session.stop_pending
            || self.stage() != Some(&Stage::Unlaunched)
            || (self.standing != Standing::Owned && !self.ours())
            || self.launch_in_flight()
        {
            return false;
        }
        self.need = Need::None;
        self.waiting = None;
        self.reach(Stage::Ended {
            failure: None,
            prompt: None,
        });
        self.write(ctx, |session| {
            session.stop_pending = false;
            session.state = SessionState::Finished;
        });
        true
    }

    fn stop_by_hand(&mut self, ctx: &Ctx) {
        if !self.session.stop_pending || !self.ready_to_end() {
            return;
        }
        let step = SessionStep::Kill(self.session.steps.kill + 1);
        match self.kill(ctx) {
            Progress::Done => {
                self.write(ctx, |session| {
                    session.stop_pending = false;
                    session.state = SessionState::Finished;
                });
                self.end_if_over();
            }
            Progress::Failed(reason) => self.wait_out(ctx, &step, &reason),
            Progress::Waiting | Progress::Overtaken => {}
        }
    }

    pub(super) fn overtaken(&mut self) {
        self.standing = Standing::Overtaken;
        for holder in self.holders.drain(..) {
            holder.close();
        }
    }

    fn newest(&self, ctx: &Ctx) -> Option<HostSession> {
        self.read_newest(ctx).ok().flatten()
    }

    fn read_newest(&self, ctx: &Ctx) -> Result<Option<HostSession>, ()> {
        let read = lock(&ctx.store).newest_host_session(self.plan.session);
        read.map_err(|error| {
            tracing::warn!(
                "relay: the record of session {} could not be read: {error}",
                self.plan.session
            );
        })
    }

    fn newer_known(&self, newest: &HostSession) -> bool {
        newest.generation > self.plan.generation
    }

    fn outranks(&self, newest: &HostSession, me: MachineId) -> bool {
        newest.generation == self.plan.generation && newest.owner != me && newest.failure.is_none()
    }

    fn note_outranked(&mut self, newest: &HostSession, me: MachineId) {
        if self.outranks(newest, me) {
            self.outranked = true;
        }
    }

    fn stage(&self) -> Option<&Stage> {
        match &self.lifecycle {
            Lifecycle::Unsettled => None,
            Lifecycle::Settled { stage, .. } => Some(stage),
        }
    }

    fn stage_mut(&mut self) -> Option<&mut Stage> {
        match &mut self.lifecycle {
            Lifecycle::Unsettled => None,
            Lifecycle::Settled { stage, .. } => Some(stage),
        }
    }

    fn reach(&mut self, next: Stage) {
        if let Some(stage) = self.stage_mut() {
            *stage = next;
        }
    }

    fn first_prompt(&self) -> Option<FirstPrompt> {
        match self.stage() {
            Some(
                Stage::Prompted(prompt)
                | Stage::Ended {
                    prompt: Some(prompt),
                    ..
                },
            ) => Some(*prompt),
            _ => None,
        }
    }

    fn failed(&self) -> bool {
        matches!(
            self.stage(),
            Some(
                Stage::FenceFailed
                    | Stage::Ended {
                        failure: Some(_),
                        ..
                    }
            )
        )
    }

    fn ours(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Settled { ours: true, .. })
    }

    fn settling_sound(&self) -> bool {
        self.unrecorded.is_none() && !self.outranked
    }

    fn fenced_elsewhere(&self) -> bool {
        matches!(
            self.lifecycle,
            Lifecycle::Settled {
                elsewhere: true,
                ..
            }
        )
    }

    fn over(&self) -> bool {
        matches!(self.stage(), Some(Stage::FenceFailed | Stage::Ended { .. }))
    }

    fn launch_owed(&self) -> bool {
        self.plan.launch.is_some() && matches!(self.stage(), None | Some(Stage::Unlaunched))
    }

    fn prompt_owed(&self) -> bool {
        self.plan.prompt.is_some()
            && !self.over()
            && !matches!(self.stage(), Some(Stage::Prompted(_)))
    }

    fn end_if_over(&mut self) {
        if !self.session.state.is_ended() {
            return;
        }
        let prompt = match self.stage() {
            Some(Stage::Launched | Stage::Started) => None,
            Some(Stage::Prompted(prompt)) => Some(*prompt),
            _ => return,
        };
        self.reach(Stage::Ended {
            failure: None,
            prompt,
        });
    }

    pub(super) fn caller(&self, ctx: &Ctx) -> Caller {
        Caller::new(
            self.plan.session,
            scripts::Owner {
                generation: self.plan.generation,
                machine: ctx.me,
            },
        )
    }

    fn fence_step(&self, ctx: &Ctx) -> SessionStep {
        SessionStep::Fence {
            generation: self.plan.generation,
            machine: ctx.me,
        }
    }

    fn detach_step(&self, ctx: &Ctx) -> SessionStep {
        SessionStep::Detach {
            generation: self.plan.generation,
            machine: ctx.me,
        }
    }

    fn detaching(&self) -> bool {
        self.detaching.is_some()
    }

    pub fn factory_keyboard(&self) -> Option<Keyboard> {
        self.record().map(|record| match record.keyboard {
            Keyboard::HandingBack { .. } if self.detaching() => Keyboard::Person,
            keyboard => keyboard,
        })
    }

    pub(super) fn given_back(&self, reason: &str) {
        tracing::warn!(
            "relay: the terminals of session {} could not be detached, so the keyboard is the person's again: {reason}",
            self.plan.session
        );
    }

    pub(super) fn detach_refused(&self, now: Duration) -> Option<String> {
        self.detach_refused
            .as_ref()
            .filter(|(until, _)| now < *until)
            .map(|(_, reason)| reason.clone())
    }

    pub(super) fn detach_entry(&self, ctx: &Ctx) -> (String, u32) {
        let step = self.detach_step(ctx);
        (step.to_string(), self.attempt(&step))
    }

    pub(super) fn detach(&mut self, ctx: &Ctx) -> Detach {
        let step = self.detach_step(ctx);
        let key = keys::session_key(self.plan.session, &step, self.attempt(&step));
        self.detaching = Some(key.clone());
        let exec = scripts::fence_exec(&self.caller(ctx));
        let keyed = self.exec_keyed(ctx, &step, &exec, key);
        self.detached(ctx, &step, keyed)
    }

    pub(super) fn read_detach(&mut self, ctx: &Ctx) -> Option<Detach> {
        let key = self.detaching.clone()?;
        let step = self.detach_step(ctx);
        let exec = scripts::fence_exec(&self.caller(ctx));
        let keyed = self.follow_keyed(ctx, &step, &exec, key);
        Some(self.detached(ctx, &step, keyed))
    }

    fn detached(&mut self, ctx: &Ctx, step: &SessionStep, keyed: Keyed) -> Detach {
        let reason = match keyed {
            Keyed::Running => return Detach::Running,
            Keyed::Exited { code, .. } => {
                self.detaching = None;
                self.next_attempt(step);
                return Detach::Exited(code);
            }
            Keyed::NoExit(reason) => {
                self.detaching = None;
                return Detach::Failed(failure_text(&ctx.hide, &reason));
            }
            Keyed::Refused(refusal) => {
                self.keep_attempt(step);
                refusal.to_string()
            }
            Keyed::NotRun(reason) => reason,
        };
        self.detaching = None;
        let reason = failure_text(&ctx.hide, &reason);
        self.detach_refused = Some((ctx.now + REFUSED_WAIT, reason.clone()));
        Detach::Failed(reason)
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(super) fn keyed(
        &self,
        step: &SessionStep,
    ) -> (u32, Option<Duration>, Option<Option<String>>) {
        let key = keys::session_key(self.plan.session, step, self.attempt(step));
        (
            self.attempt(step),
            self.held.get(&step.to_string()).copied(),
            self.inflight.get(&key).cloned(),
        )
    }

    fn keep(&mut self, ctx: &Ctx) {
        let dir = ctx.session_dir(self.plan.session);
        let generation = self.plan.generation;
        let wanted = self.launch_owed() || self.prompt_owed();
        let mine = read_kept(&dir).is_some_and(|kept| kept.generation == generation);
        let kept = Kept {
            generation,
            launch: self.plan.launch.as_ref().map(KeptLaunch::from),
            prompt: self.plan.prompt.clone(),
        };
        if let Some(launch) = &self.plan.launch {
            let name = launched_name(generation);
            if !dir.join(&name).exists() {
                let stored = serde_json::to_string(&KeptLaunch::from(launch))
                    .map_err(std::io::Error::other)
                    .and_then(|json| store_text(&dir, &name, &json));
                if let Err(error) = stored {
                    tracing::warn!(
                        "relay: the launch of session {} could not be kept: {error}",
                        self.plan.session
                    );
                }
            }
        }
        let done = match (wanted, mine) {
            (true, false) => serde_json::to_string(&kept)
                .map_err(std::io::Error::other)
                .and_then(|json| store_text(&dir, KEPT, &json)),
            (false, true) => std::fs::remove_file(dir.join(KEPT)),
            _ => Ok(()),
        };
        if let Err(error) = done {
            tracing::warn!(
                "relay: the plan of session {} could not be kept: {error}",
                self.plan.session
            );
        }
    }

    fn finish_hand_back(&mut self, previous: &HostSession, detach: &SessionStep, detached: &Found) {
        let handed_back = matches!(previous.keyboard, Keyboard::HandingBack { .. })
            && previous.power == Power::Running
            && previous.attempts.contains_key(&detach.to_string());
        if !handed_back {
            return;
        }
        let Some(newest) = detached.newest else {
            self.detaching = Some(keys::session_key(self.plan.session, detach, detached.next));
            return;
        };
        let ended = newest.map_or_else(|| Detach::Failed(NO_EXIT.to_owned()), Detach::Exited);
        if let Some(reason) = ended.failure() {
            self.given_back(&reason);
            self.session.keyboard = Keyboard::Person;
        }
    }

    fn pending(&self) -> bool {
        self.launch_owed() || (self.prompt_owed() && self.stage() == Some(&Stage::Started))
    }

    fn settle(&mut self, ctx: &Ctx) -> bool {
        let failed_state = self.failed_state();
        let ended_by = |previous: &HostSession| ends_session(previous, failed_state);
        let Some(Ranked {
            previous,
            dropped,
            unlisted,
        }) = self.rank_for_settle(ctx)
        else {
            return false;
        };
        let resumed_after = read_resumed(&ctx.session_dir(self.plan.session), self.plan.generation);
        let after = resumed_after.unwrap_or(0);
        let mut launched = previous.as_ref().is_some_and(|p| p.steps.launch > after);
        let mut steps = previous
            .as_ref()
            .map_or(dropped.steps, |p| highest_steps(p.steps, dropped.steps));
        let mut sent = previous
            .as_ref()
            .map_or(dropped.sent, |p| p.sent.max(dropped.sent));
        let mut recorded_attempts = dropped.attempts;
        if let Some(previous) = &previous {
            highest_attempts(&mut recorded_attempts, &previous.attempts);
        }
        let last_dropped = dropped.last;
        let mut attempts = BTreeMap::new();
        let mut prompted = false;
        let session = self.plan.session;
        let fence = self.fence_step(ctx);
        let detach = self.detach_step(ctx);
        let listed = &mut self.listed;
        let mut look = |step: &SessionStep| {
            let from = first_attempt(&recorded_attempts, step);
            let found = probe(ctx, listed, session, step, from)?;
            attempts.insert(step.to_string(), found.next);
            Some(found)
        };

        let Some(found) = look(&fence) else {
            return false;
        };
        let fenced = found.ran(0);
        let fenced_elsewhere = found.ran(EXIT_NOT_OWNER);
        let fence_failure = found
            .failure(&[0, EXIT_NOT_OWNER])
            .map(|operation| (fence.clone(), operation));
        let Some(detached) = look(&detach) else {
            return false;
        };

        let Some(found) = look(&SessionStep::Prompt) else {
            return false;
        };
        if found.ran(0) || found.ran(EXIT_SENT_ALREADY) {
            prompted = true;
        }
        let prompt_failure = found
            .failure(&[0, EXIT_NOT_OWNER, EXIT_NOT_READY, EXIT_SENT_ALREADY])
            .filter(|_| resumed_after.is_none())
            .map(|operation| (SessionStep::Prompt, operation));
        let mut launch_failure = None;

        for (counter, make) in [
            (
                &mut steps.launch,
                SessionStep::Launch as fn(u32) -> SessionStep,
            ),
            (&mut steps.capture, SessionStep::Capture),
            (&mut steps.kill, SessionStep::Kill),
            (&mut steps.wake, SessionStep::Wake),
        ] {
            let mut k = (*counter).max(1);
            let first = k;
            loop {
                let step = make(k);
                let Some(found) = look(&step) else {
                    return false;
                };
                if !found.any {
                    break;
                }
                if matches!(step, SessionStep::Launch(k) if k > after) {
                    if found
                        .finished
                        .iter()
                        .any(|(_, code)| code.is_some_and(|code| code != EXIT_NOT_OWNER))
                    {
                        launched = true;
                    }
                    launch_failure = found
                        .failure(&[0, EXIT_SESSION_EXISTS, EXIT_NOT_OWNER])
                        .map(|operation| (step.clone(), operation));
                }
                *counter = (*counter).max(k);
                if k - first >= PROBES {
                    break;
                }
                k += 1;
            }
        }

        let mut n = sent.unwrap_or(0) + 1;
        while let Ok(message) = u32::try_from(n) {
            let Some(found) = look(&SessionStep::Send(message)) else {
                return false;
            };
            if !found.any {
                break;
            }
            if !(found.ran(0) || found.ran(EXIT_SENT_ALREADY)) {
                break;
            }
            sent = Some(n);
            n += 1;
        }

        if let Some((kept_generation, writer)) = unlisted {
            tracing::warn!(
                "relay: session {} keeps the failed record of generation {kept_generation} written by {writer}, whose fence lists no operation",
                self.plan.session
            );
        }
        let previous = match previous {
            None if self.plan.launch.is_none() && !launched => {
                if let Some(kept) = &last_dropped {
                    tracing::warn!(
                        "relay: session {} keeps the failed record of generation {} written by {}, with nothing below it and nothing to launch",
                        self.plan.session,
                        kept.generation,
                        kept.owner
                    );
                }
                last_dropped
            }
            previous => previous,
        };
        let recorded = previous.as_ref().is_some_and(ended_by);
        let fence_recorded = previous.as_ref().is_some_and(|previous| {
            previous.owner == ctx.me
                && previous.generation == self.plan.generation
                && ended_by(previous)
        });
        let failed_by_key = launch_failure.is_some() || prompt_failure.is_some();
        self.unrecorded = match &fence_failure {
            Some(_) if fence_recorded => None,
            Some(operation) => Some(operation.clone()),
            None if recorded => None,
            None => launch_failure.or(prompt_failure),
        }
        .map(|(step, operation)| Unrecorded::Operation { step, operation });

        let state = previous
            .as_ref()
            .map_or(SessionState::Starting, |previous| previous.state);
        let failure = previous
            .as_ref()
            .and_then(|previous| previous.failure.clone());
        let confirmed = previous
            .as_ref()
            .is_some_and(|previous| previous.prompts > 0);
        prompted |= previous
            .as_ref()
            .is_some_and(|previous| previous.prompts > 0 || previous.prompt_unconfirmed);
        let prompt = prompted.then_some(FirstPrompt { at: 0, confirmed });
        let ended = failure.is_some() || state.is_ended();
        let stage = if fence_failure.is_some() {
            Stage::FenceFailed
        } else if failed_by_key {
            Stage::Ended { failure, prompt }
        } else if self.plan.launch.is_some() && !launched {
            Stage::Unlaunched
        } else if ended {
            Stage::Ended { failure, prompt }
        } else if let Some(prompt) = prompt {
            Stage::Prompted(prompt)
        } else if state != SessionState::Starting {
            Stage::Started
        } else {
            Stage::Launched
        };

        if let Some(previous) = previous {
            self.session.state = previous.state;
            self.session.since = previous.since;
            self.session.offset = previous.offset;
            self.session.prompts = previous.prompts;
            self.session.acted = previous.acted;
            self.session.keyboard = previous.keyboard;
            self.finish_hand_back(&previous, &detach, &detached);
            self.session.open = previous.open;
            self.session.pane = previous.pane;
            self.session.stop_pending = previous.stop_pending;
            self.session.prompt_unconfirmed = previous.prompt_unconfirmed;
            self.session.fresh_resume = previous.fresh_resume;
            self.session.failure = previous.failure;
        }
        self.session.attempts = recorded_attempts;
        self.session.owner = ctx.me;
        self.session.steps = steps;
        self.session.sent = sent;
        self.lifecycle = Lifecycle::Settled {
            ours: fenced,
            elsewhere: fenced_elsewhere,
            stage,
        };
        self.attempts = attempts;
        self.listed.clear();
        if self.session.stop_pending {
            self.end();
        }
        true
    }

    fn rank_for_settle(&mut self, ctx: &Ctx) -> Option<Ranked> {
        let (generation, me) = (self.plan.generation, ctx.me);
        let failed_state = self.failed_state();
        let mut dropped = Dropped::default();
        let mut unlisted = None;
        let previous = loop {
            let read = lock(&ctx.store).newest_host_session_generation(self.plan.session, |host| {
                (host.generation == generation && host.owner != me && host.failure.is_some())
                    || dropped.keys.contains(&(host.generation, host.owner))
            });
            let ranked = match read {
                Ok(ranked) => ranked,
                Err(error) => {
                    tracing::warn!(
                        "relay: session {} waits to settle, its record could not be read: {error}",
                        self.plan.session
                    );
                    return None;
                }
            };
            let settled_from = ranked
                .iter()
                .position(|host| {
                    host.owner == me
                        && host.generation == generation
                        && ends_session(host, failed_state)
                })
                .unwrap_or(0);
            let previous = ranked.into_iter().nth(settled_from);
            let Some(held) = previous.as_ref() else {
                break previous;
            };
            if held.failure.is_none() || held.generation >= generation {
                break previous;
            }
            match self.judge_failed_record(ctx, held) {
                FailedRecord::Wait => return None,
                FailedRecord::Drop => dropped.add(held),
                FailedRecord::Keep => break previous,
                FailedRecord::Unlisted => {
                    unlisted = Some((held.generation, held.owner));
                    break previous;
                }
            }
        };
        Some(Ranked {
            previous,
            dropped,
            unlisted,
        })
    }

    fn judge_failed_record(&mut self, ctx: &Ctx, failed: &HostSession) -> FailedRecord {
        let step = SessionStep::Fence {
            generation: failed.generation,
            machine: failed.owner,
        };
        let from = first_attempt(&failed.attempts, &step);
        let Some(found) = probe(ctx, &mut self.listed, self.plan.session, &step, from) else {
            return FailedRecord::Wait;
        };
        if !found.any {
            return FailedRecord::Unlisted;
        }
        let exited_non_zero = found
            .finished
            .iter()
            .any(|(_, code)| code.is_some_and(|code| code != 0));
        if exited_non_zero && !found.ran(0) {
            FailedRecord::Drop
        } else {
            FailedRecord::Keep
        }
    }

    fn fence(&mut self, ctx: &Ctx) -> bool {
        let step = self.fence_step(ctx);
        let exec = scripts::fence_exec(&self.caller(ctx));
        let ran = self.run_keyed(ctx, &step, &exec);
        if matches!(ran, Ran::Exited { .. }) {
            self.ran_under(&step);
        }
        match ran {
            Ran::Exited { code: 0, .. } => {
                self.standing = Standing::Owned;
                self.schedule.owe();
                self.write(ctx, |_| {})
            }
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => {
                self.standing = Standing::Elsewhere;
                false
            }
            Ran::Exited { output, .. } => {
                let failure = failure_text(&ctx.hide, &output);
                self.keep_attempt(&step);
                self.reach(Stage::FenceFailed);
                self.unrecorded = Some(Unrecorded::Output(failure.clone()));
                self.waiting = Some(failure);
                self.record_failure(ctx);
                false
            }
            Ran::Waiting => false,
        }
    }

    fn failed_state(&self) -> SessionState {
        match self.plan.task {
            SessionTask::Manual => SessionState::Failed,
            SessionTask::Factory { .. } => SessionState::Stuck,
        }
    }

    fn record_failure(&mut self, ctx: &Ctx) -> bool {
        let failure = match self.unrecorded.clone() {
            None => return true,
            Some(Unrecorded::Output(failure)) => failure,
            Some(Unrecorded::Operation { step, operation }) => {
                let Some((output, _)) = self.output(ctx, &step, &operation, Streams::Both) else {
                    return false;
                };
                self.waiting = None;
                failure_text(&ctx.hide, &output)
            }
        };
        self.unrecorded = None;
        if let Some(Stage::Ended { failure: held, .. }) = self.stage_mut() {
            *held = Some(failure.clone());
        }
        let state = self.failed_state();
        self.write(ctx, |session| {
            session.state = state;
            session.failure = Some(failure);
        });
        false
    }

    fn launch(&mut self, ctx: &Ctx) -> bool {
        if self.stage() != Some(&Stage::Unlaunched) {
            return true;
        }
        let Some(launch) = self.plan.launch.clone() else {
            return true;
        };
        let k = self.session.steps.launch + 1;
        let step = SessionStep::Launch(k);
        let exec = scripts::launch_exec(&self.caller(ctx), &launch);
        match self.run_keyed(ctx, &step, &exec) {
            Ran::Exited {
                code: 0 | EXIT_SESSION_EXISTS,
                ..
            } => {
                self.reach(Stage::Launched);
                let dir = ctx.session_dir(self.plan.session);
                let kept = serde_json::to_string(&KeptLaunch::from(&launch))
                    .map_err(std::io::Error::other)
                    .and_then(|json| store_text(&dir, &launched_name(self.plan.generation), &json));
                if let Err(error) = kept {
                    tracing::warn!(
                        "relay: the launch of session {} could not be kept: {error}",
                        self.plan.session
                    );
                }
                self.write(ctx, |session| {
                    session.steps.launch = k;
                    session.state = SessionState::Starting;
                    session.failure = None;
                });
                true
            }
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => {
                self.overtaken();
                false
            }
            Ran::Exited { output, .. } => {
                let failure = failure_text(&ctx.hide, &output);
                self.reach(Stage::Ended {
                    failure: Some(failure.clone()),
                    prompt: None,
                });
                let state = self.failed_state();
                self.write(ctx, |session| {
                    session.steps.launch = k;
                    session.state = state;
                    session.failure = Some(failure);
                });
                false
            }
            Ran::Waiting => false,
        }
    }

    fn prompt(&mut self, ctx: &Ctx) {
        let Some(prompt) = self.plan.prompt.clone() else {
            return;
        };
        if self.stage() != Some(&Stage::Started) {
            return;
        }
        let step = SessionStep::Prompt;
        let exec = scripts::prompt_exec(&self.caller(ctx), &prompt);
        match self.run_keyed(ctx, &step, &exec) {
            Ran::Exited {
                code: 0 | EXIT_SENT_ALREADY,
                ..
            } => self.reach(Stage::Prompted(FirstPrompt {
                at: self.session.prompts,
                confirmed: false,
            })),
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => self.overtaken(),
            Ran::Exited {
                code: EXIT_NOT_READY,
                ..
            } => self.next_attempt(&step),
            Ran::Exited { output, .. } => {
                let failure = failure_text(&ctx.hide, &output);
                self.reach(Stage::Ended {
                    failure: Some(failure.clone()),
                    prompt: None,
                });
                let state = self.failed_state();
                self.write(ctx, |session| {
                    session.state = state;
                    session.failure = Some(failure);
                });
            }
            Ran::Waiting => {}
        }
    }

    pub(super) fn facts(&self) -> Facts {
        let need = match self.need {
            Need::None if self.pending() => Need::Exec,
            need => need,
        };
        let state = if self.failed() {
            SessionState::Failed
        } else {
            self.session.state
        };
        Facts {
            state,
            power: self.session.power,
            terminals: self.holders.iter().filter(|holder| holder.open()).count(),
            background: self.background,
            send: self.send_ready() || self.awaiting.is_some(),
            first_prompt: self.first_prompt().is_some_and(|prompt| !prompt.confirmed),
            keyboard: self.session.keyboard,
            gate: self.gate,
            halted: self.halted,
            need,
        }
    }

    fn read(&mut self, ctx: &Ctx) {
        let operation = match self.reading.take() {
            Some(id) => ctx.vims.operation(&id),
            None => ctx.vims.run(
                &self.plan.vims,
                &scripts::read_exec(&self.caller(ctx), self.session.offset),
            ),
        };
        let operation = match operation {
            Ok(operation) => operation,
            Err(_) => return self.schedule.read(ctx.now, Outcome::Unreadable),
        };
        if operation.state == OpState::Running {
            self.reading = Some(operation.id);
            return;
        }
        match operation.exit_code {
            Some(0) => match ctx.vims.operation_stdout(&operation.id) {
                Ok(logs) => self.apply(ctx, &logs),
                Err(_) => self.schedule.read(ctx.now, Outcome::Unreadable),
            },
            Some(EXIT_NOT_OWNER) => self.overtaken(),
            _ => self.schedule.read(ctx.now, Outcome::Unreadable),
        }
    }

    fn apply(&mut self, ctx: &Ctx, logs: &str) {
        let Some(reading) = Reading::read(logs) else {
            return self.schedule.read(ctx.now, Outcome::Unreadable);
        };
        let from = Position {
            offset: self.session.offset,
            state: self.session.state,
            prompts: self.session.prompts,
            open: self.session.open,
        };
        let read = journal::read(from, reading.journal);
        let lines = read.position.offset != from.offset;
        let cut = reading.journal.len() as u64 >= scripts::READ_LIMIT;
        let heard = if cut {
            reading.pane.or(self.session.pane).or(Some(0))
        } else {
            reading.pane
        };
        let whole = &reading.journal[..usize::try_from(read.position.offset - from.offset)
            .unwrap_or(reading.journal.len())
            .min(reading.journal.len())];
        let mut started = read.position.state != SessionState::Starting;
        let mut background = self.background;
        for line in whole.lines() {
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let Ok(parsed) = serde_json::from_value::<JournalLine>(payload.clone()) else {
                continue;
            };
            match Hook::from_payload(&payload) {
                Some(Hook::SessionStart) => {
                    started = true;
                    if let Some(id) = &parsed.session_id {
                        let dir = ctx.session_dir(self.plan.session);
                        let name = claude_session_name(self.plan.generation);
                        if let Err(error) = store_text(&dir, &name, id) {
                            tracing::warn!(
                                "relay: the Claude Code session of session {} could not be kept: {error}",
                                self.plan.session
                            );
                        }
                    }
                }
                Some(Hook::Stop | Hook::StopFailure | Hook::StopAwaitingBackground) => {
                    background = parsed.background_tasks.iter().flatten().any(|task| {
                        task.status
                            .as_deref()
                            .is_some_and(|status| AT_WORK.contains(&status))
                    });
                }
                _ => {}
            }
        }
        let dir = ctx.session_dir(self.plan.session).join(TURNS);
        for result in &read.results {
            let stored =
                store_text(&dir, &format!("{}.txt", result.n), &result.message).and_then(|()| {
                    match &result.error {
                        Some(error) => store_text(&dir, &format!("{}.error", result.n), error),
                        None => Ok(()),
                    }
                });
            if let Err(error) = stored {
                tracing::warn!(
                    "relay: the turn text of message {} of session {} could not be stored: {error}",
                    result.n,
                    self.plan.session
                );
                return;
            }
        }
        let confirmed = self
            .first_prompt()
            .is_some_and(|prompt| prompt.confirmed || read.position.prompts > prompt.at);
        let pane = reading.pane.or(self.session.pane);
        let unconfirm = confirmed && self.session.prompt_unconfirmed;
        if lines || unconfirm {
            let position = read.position;
            self.write(ctx, |session| {
                session.offset = position.offset;
                if session.failure.is_none() {
                    session.state = position.state;
                    if read.moved {
                        session.since = Some(ctx.wall);
                    }
                }
                session.prompts = position.prompts;
                session.open = position.open;
                session.pane = pane;
                if confirmed {
                    session.prompt_unconfirmed = false;
                }
            });
        }
        self.background = background;
        self.recheck = false;
        if self
            .awaiting
            .is_some_and(|prompts| read.position.prompts > prompts)
        {
            self.awaiting = None;
        }
        match self.stage_mut() {
            Some(
                Stage::Prompted(prompt)
                | Stage::Ended {
                    prompt: Some(prompt),
                    ..
                },
            ) => prompt.confirmed = confirmed,
            Some(stage @ Stage::Launched) if started => *stage = Stage::Started,
            _ => {}
        }
        self.end_if_over();
        self.schedule
            .read(ctx.now, Outcome::Heard { lines, pane: heard });
        if cut {
            self.schedule.owe();
        }
    }

    fn wake_kind(&self) -> AskKind {
        let facts = self.facts();
        let working = matches!(facts.state, SessionState::Starting | SessionState::Working);
        if facts.terminals > 0 && facts.need == Need::None && !facts.send && !working {
            AskKind::TerminalOpen
        } else {
            AskKind::Wake
        }
    }

    fn wake(&mut self, ctx: &Ctx) {
        let k = self.session.steps.wake + 1;
        let step = SessionStep::Wake(k);
        let key = keys::session_key(self.plan.session, &step, self.attempt(&step));
        if let Some(lost) = self.wake_lost.take() {
            match ctx.vims.operations_by_key(&lost) {
                Ok(found) if found.is_empty() => {}
                Ok(_) => return self.woke(ctx, k),
                Err(_) => {
                    self.wake_lost = Some(lost);
                    return;
                }
            }
        }
        if self.held(&step, ctx.now) || !self.record_attempt(ctx, &step) {
            return;
        }
        let Some(asker) = &ctx.asker else {
            self.waiting = Some(NO_ASKER.to_owned());
            return;
        };
        let ask = RoomAsk {
            key: key.clone(),
            kind: self.wake_kind(),
            vcpu: self.plan.vcpu,
        };
        if let Admitted::Waiting(reason) = asker.ask(ask) {
            self.waiting = Some(reason);
            return;
        }
        self.waiting = None;
        match ctx.vims.start(&self.plan.vims, &key) {
            Ok(_) => self.woke(ctx, k),
            Err(VimsError::Refused { refusal, .. }) => {
                self.refused(ctx, &step, &refusal.to_string());
            }
            Err(VimsError::Timeout { .. } | VimsError::Unknown { .. }) => {
                self.wake_lost = Some(key);
            }
            Err(error @ VimsError::NotRun { .. }) => self.wait_out(ctx, &step, &error.to_string()),
        }
    }

    fn woke(&mut self, ctx: &Ctx, k: u32) {
        self.waiting = None;
        if self.standing == Standing::Owned {
            self.write(ctx, |session| {
                session.steps.wake = k;
                session.power = Power::Running;
            });
        } else {
            self.ran_under(&SessionStep::Wake(k));
            self.session.steps.wake = k;
            self.session.power = Power::Running;
        }
    }

    fn capture(&mut self, ctx: &Ctx) {
        let k = self.session.steps.capture + 1;
        let step = SessionStep::Capture(k);
        let exec = scripts::capture_exec(&self.caller(ctx));
        match self.run_keyed(ctx, &step, &exec) {
            Ran::Exited {
                code: 0,
                output,
                read: true,
            } => {
                let dir = ctx.session_dir(self.plan.session);
                if let Err(error) = store_text(&dir, SCREEN, &output) {
                    tracing::warn!(
                        "relay: the screen of session {} could not be kept: {error}",
                        self.plan.session
                    );
                }
                self.captured(ctx, k);
            }
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => self.overtaken(),
            Ran::Exited { .. } => self.captured(ctx, k),
            Ran::Waiting => {}
        }
    }

    fn captured(&mut self, ctx: &Ctx, k: u32) {
        self.need = Need::End { captured: true };
        self.write(ctx, |session| session.steps.capture = k);
    }

    fn attempt(&self, step: &SessionStep) -> u32 {
        attempt_held(&self.attempts, step)
    }

    fn record_attempt(&mut self, ctx: &Ctx, step: &SessionStep) -> bool {
        let attempt = self.attempt(step);
        let name = step.to_string();
        if attempt <= 1
            || !self.unlisted.contains(&name)
            || self.standing != Standing::Owned
            || (!self.unwritten && self.session.attempts.get(&name) == Some(&attempt))
        {
            return true;
        }
        self.write(ctx, |session| {
            session.attempts.insert(name, attempt);
        })
    }

    fn ran_under(&mut self, step: &SessionStep) {
        if self.unlisted.contains(&step.to_string()) {
            self.keep_attempt(step);
        }
    }

    fn keep_attempt(&mut self, step: &SessionStep) {
        let attempt = self.attempt(step);
        if attempt > 1 {
            self.session.attempts.insert(step.to_string(), attempt);
        }
    }

    pub(super) fn next_attempt(&mut self, step: &SessionStep) {
        let next = self.attempt(step) + 1;
        self.attempts.insert(step.to_string(), next);
        self.unlisted.remove(&step.to_string());
    }

    fn turned_away(&mut self, step: &SessionStep) {
        self.next_attempt(step);
        self.unlist(step);
    }

    fn unlist(&mut self, step: &SessionStep) {
        self.unlisted.insert(step.to_string());
    }

    pub(super) fn refused(&mut self, ctx: &Ctx, step: &SessionStep, reason: &str) {
        self.turned_away(step);
        self.wait_out(ctx, step, reason);
    }

    fn wait_out(&mut self, ctx: &Ctx, step: &SessionStep, reason: &str) {
        self.held.insert(step.to_string(), ctx.now + REFUSED_WAIT);
        self.waiting = Some(failure_text(&ctx.hide, reason));
    }

    fn held(&self, step: &SessionStep, now: Duration) -> bool {
        self.held
            .get(&step.to_string())
            .is_some_and(|until| now < *until)
    }

    pub(super) fn run_keyed(&mut self, ctx: &Ctx, step: &SessionStep, exec: &Exec) -> Ran {
        if self.held(step, ctx.now) {
            return Ran::Waiting;
        }
        let key = keys::session_key(self.plan.session, step, self.attempt(step));
        match self.follow_keyed(ctx, step, exec, key.clone()) {
            Keyed::Running => Ran::Waiting,
            Keyed::Exited { code, operation } => {
                let streams = if code == 0 {
                    Streams::Stdout
                } else {
                    Streams::Both
                };
                let Some((output, read)) = self.output(ctx, step, &operation, streams) else {
                    self.inflight.insert(key, Some(operation));
                    return Ran::Waiting;
                };
                self.held.remove(&step.to_string());
                self.waiting = None;
                Ran::Exited { code, output, read }
            }
            Keyed::NoExit(reason) | Keyed::NotRun(reason) => {
                self.wait_out(ctx, step, &reason);
                Ran::Waiting
            }
            Keyed::Refused(refusal) if refusal.code == PRECONDITION_FAILED => {
                self.unlist(step);
                self.waiting = Some(failure_text(&ctx.hide, &refusal.to_string()));
                if self.session.power != Power::Asleep {
                    self.set_power(Power::Paused, ctx);
                }
                Ran::Waiting
            }
            Keyed::Refused(refusal) => {
                self.unlist(step);
                self.wait_out(ctx, step, &refusal.to_string());
                Ran::Waiting
            }
        }
    }

    fn follow_keyed(&mut self, ctx: &Ctx, step: &SessionStep, exec: &Exec, key: String) -> Keyed {
        match self.look_up(ctx, &key) {
            Looked::Found(operation) => self.ended(step, key, operation),
            Looked::Unread => Keyed::Running,
            Looked::Missing => self.exec_keyed(ctx, step, exec, key),
        }
    }

    fn look_up(&self, ctx: &Ctx, key: &str) -> Looked {
        match self.inflight.get(key) {
            Some(Some(id)) => ctx.vims.operation(id).map_or(Looked::Unread, Looked::Found),
            Some(None) => match ctx.vims.operations_by_key(key) {
                Ok(found) => found
                    .into_iter()
                    .last()
                    .map_or(Looked::Missing, Looked::Found),
                Err(_) => Looked::Unread,
            },
            None => Looked::Missing,
        }
    }

    fn exec_keyed(&mut self, ctx: &Ctx, step: &SessionStep, exec: &Exec, key: String) -> Keyed {
        self.inflight.remove(&key);
        if !self.record_attempt(ctx, step) {
            return Keyed::Running;
        }
        match ctx.vims.exec(&self.plan.vims, exec, &key) {
            Ok(operation) => self.ended(step, key, operation),
            Err(VimsError::Refused { refusal, .. }) => {
                self.next_attempt(step);
                Keyed::Refused(refusal)
            }
            Err(VimsError::Timeout { .. } | VimsError::Unknown { .. }) => {
                self.inflight.insert(key, None);
                Keyed::Running
            }
            Err(error @ VimsError::NotRun { .. }) => Keyed::NotRun(error.to_string()),
        }
    }

    fn ended(&mut self, step: &SessionStep, key: String, operation: Operation) -> Keyed {
        if operation.state == OpState::Running {
            self.inflight.insert(key, Some(operation.id));
            return Keyed::Running;
        }
        self.inflight.remove(&key);
        let (OpState::Finished, Some(code)) = (&operation.state, operation.exit_code) else {
            self.next_attempt(step);
            return Keyed::NoExit(ended_reason(&operation));
        };
        Keyed::Exited {
            code,
            operation: operation.id,
        }
    }

    fn output(
        &mut self,
        ctx: &Ctx,
        step: &SessionStep,
        operation: &str,
        streams: Streams,
    ) -> Option<(String, bool)> {
        let error = match ctx.vims.operation_streams(operation, streams) {
            Ok(output) => {
                self.unread.remove(operation);
                return Some((output, true));
            }
            Err(error) => error,
        };
        let reads = self.unread.entry(operation.to_owned()).or_insert(0);
        *reads += 1;
        let reads = *reads;
        tracing::warn!(
            "relay: the output of the {step} step of session {} could not be read ({reads} of {LOG_READS} reads): {}",
            self.plan.session,
            failure_text(&ctx.hide, &error.to_string())
        );
        let named = named(step);
        if reads < LOG_READS {
            self.waiting = Some(format!(
                "the output of the {named} step could not be read yet"
            ));
            return None;
        }
        self.unread.remove(operation);
        Some((
            format!("the output of the {named} step could not be read in {LOG_READS} passes"),
            false,
        ))
    }

    pub(super) fn write(&mut self, ctx: &Ctx, change: impl FnOnce(&mut HostSession)) -> bool {
        let mut next = self.session.clone();
        change(&mut next);
        if next.state != self.session.state {
            next.since = Some(ctx.wall);
        }
        let own = [
            self.fence_step(ctx).to_string(),
            self.detach_step(ctx).to_string(),
        ];
        next.attempts
            .retain(|name, _| looked_up(name, &next.steps, next.sent, &own));
        let stored = {
            let mut store = lock(&ctx.store);
            store
                .write_own_factory(ctx.me, FactoryBody::HostSession(next.clone()))
                .map(|(_, applied)| applied)
        };
        let written = matches!(stored, Ok(Applied::Stored));
        if !written {
            tracing::warn!(
                "relay: the record of session {} was not stored: {stored:?}",
                self.plan.session
            );
        }
        self.session = next;
        self.unwritten = !written;
        written
    }
}

fn looked_up(name: &str, steps: &SessionSteps, sent: Option<u64>, own: &[String]) -> bool {
    let Some((kind, n)) = name.split_once(':') else {
        return true;
    };
    if kind == "fence" || kind == "detach" {
        return own.iter().any(|step| step == name);
    }
    let Ok(n) = n.parse::<u64>() else {
        return true;
    };
    n >= match kind {
        "launch" => u64::from(steps.launch),
        "capture" => u64::from(steps.capture),
        "kill" => u64::from(steps.kill),
        "wake" => u64::from(steps.wake),
        "send" => sent.unwrap_or(0) + 1,
        _ => return true,
    }
}

struct Found {
    any: bool,
    next: u32,
    finished: Vec<(String, Option<i32>)>,
    newest: Option<Option<i32>>,
}

impl Found {
    fn ran(&self, code: i32) -> bool {
        self.finished.iter().any(|(_, ended)| *ended == Some(code))
    }

    fn failure(&self, results: &[i32]) -> Option<String> {
        self.finished
            .iter()
            .rev()
            .find(|(_, code)| code.is_some_and(|code| !results.contains(&code)))
            .map(|(operation, _)| operation.clone())
    }
}

fn ends_session(previous: &HostSession, failed_state: SessionState) -> bool {
    previous.state.is_ended() || (previous.state == failed_state && previous.failure.is_some())
}

fn highest_steps(one: SessionSteps, other: SessionSteps) -> SessionSteps {
    let SessionSteps {
        launch,
        capture,
        kill,
        wake,
    } = one;
    SessionSteps {
        launch: launch.max(other.launch),
        capture: capture.max(other.capture),
        kill: kill.max(other.kill),
        wake: wake.max(other.wake),
    }
}

fn highest_attempts(into: &mut BTreeMap<String, u32>, from: &BTreeMap<String, u32>) {
    for (key, attempt) in from {
        let highest = into.entry(key.clone()).or_insert(*attempt);
        *highest = (*highest).max(*attempt);
    }
}

fn ended_reason(operation: &Operation) -> String {
    let reason = [&operation.error, &operation.error_message]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(": ");
    if reason.is_empty() {
        format!("Vims ended the operation as {:?}", operation.state)
    } else {
        reason
    }
}

fn first_attempt(recorded: &BTreeMap<String, u32>, step: &SessionStep) -> u32 {
    attempt_held(recorded, step).max(1)
}

fn probe(
    ctx: &Ctx,
    listed: &mut HashMap<String, Vec<Operation>>,
    session: SessionId,
    step: &SessionStep,
    from: u32,
) -> Option<Found> {
    let mut found = Found {
        any: false,
        next: from,
        finished: Vec::new(),
        newest: None,
    };
    for attempt in from..from.saturating_add(PROBES) {
        let key = keys::session_key(session, step, attempt);
        let operations = match listed.get(&key) {
            Some(operations) => operations.clone(),
            None => {
                let operations = ctx.vims.operations_by_key(&key).ok()?;
                if operations
                    .iter()
                    .any(|operation| operation.state == OpState::Running)
                {
                    return None;
                }
                listed.insert(key, operations.clone());
                operations
            }
        };
        if operations.is_empty() {
            break;
        }
        found.any = true;
        found.next = attempt + 1;
        found.newest = operations.last().map(|operation| {
            operation
                .exit_code
                .filter(|_| operation.state == OpState::Finished)
        });
        found.finished.extend(
            operations
                .iter()
                .filter(|operation| operation.state == OpState::Finished)
                .map(|operation| (operation.id.clone(), operation.exit_code)),
        );
    }
    Some(found)
}

fn named(step: &SessionStep) -> String {
    match step {
        SessionStep::Fence { generation, .. } => format!("fence:{generation}"),
        step => step.to_string(),
    }
}

pub(super) fn store_text(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let partial = dir.join(format!(".{name}.partial"));
    let mut file = std::fs::File::create(&partial)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&partial, dir.join(name))?;
    std::fs::File::open(dir)?.sync_all()
}

#[derive(Serialize, Deserialize)]
struct Kept {
    generation: u64,
    #[serde(default)]
    launch: Option<KeptLaunch>,
    #[serde(default)]
    prompt: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct KeptLaunch {
    checkout: String,
    model: String,
    #[serde(default)]
    resume: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    extra: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    builder: String,
    hooks: String,
}

impl From<&Launch> for KeptLaunch {
    fn from(launch: &Launch) -> Self {
        let (effort, extra, builder) = match &launch.kind {
            Kind::Manual => (None, Vec::new(), String::new()),
            Kind::Factory {
                effort,
                extra,
                builder,
            } => (Some(effort.clone()), extra.clone(), builder.clone()),
        };
        Self {
            checkout: launch.checkout.clone(),
            model: launch.model.clone(),
            resume: launch.resume.clone(),
            effort,
            extra,
            builder,
            hooks: launch.hooks.clone(),
        }
    }
}

impl From<KeptLaunch> for Launch {
    fn from(kept: KeptLaunch) -> Self {
        Self {
            checkout: kept.checkout,
            model: kept.model,
            resume: kept.resume,
            kind: match kept.effort {
                None => Kind::Manual,
                Some(effort) => Kind::Factory {
                    effort,
                    extra: kept.extra,
                    builder: kept.builder,
                },
            },
            hooks: kept.hooks,
        }
    }
}

pub fn kept(dir: &Path, session: SessionId, generation: u64) -> (Option<Launch>, Option<String>) {
    match read_kept(&dir.join(session.to_string())) {
        Some(kept) if kept.generation == generation => (kept.launch.map(Launch::from), kept.prompt),
        _ => (None, None),
    }
}

fn launched_name(generation: u64) -> String {
    format!("launch-{generation}.json")
}

fn claude_session_name(generation: u64) -> String {
    format!("{CLAUDE_SESSION_PREFIX}{generation}")
}

fn resumed_name(generation: u64) -> String {
    format!("resumed-{generation}")
}

fn read_resumed(dir: &Path, generation: u64) -> Option<u32> {
    std::fs::read_to_string(dir.join(resumed_name(generation)))
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

fn read_launched(dir: &Path, generation: u64) -> Option<Launch> {
    let json = std::fs::read_to_string(dir.join(launched_name(generation))).ok()?;
    serde_json::from_str::<KeptLaunch>(&json)
        .ok()
        .map(Launch::from)
}

fn read_claude_session(dir: &Path, generation: u64) -> Option<String> {
    std::fs::read_to_string(dir.join(claude_session_name(generation)))
        .ok()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
}

fn read_kept(dir: &Path) -> Option<Kept> {
    let path = dir.join(KEPT);
    let json = match std::fs::read_to_string(&path) {
        Ok(json) => json,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!("relay: {} cannot be read: {error}", path.display());
            return None;
        }
    };
    serde_json::from_str(&json)
        .inspect_err(|error| tracing::warn!("relay: {} cannot be read: {error}", path.display()))
        .ok()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
