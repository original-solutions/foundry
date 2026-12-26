//! The Vims host's worker, and the view of Vims a pass reads (P2c, "How a run maps").
//!
//! [`VimsWorker`] makes a run's build workspace in Vims and sets it up one keyed step per pass.
//! `create` writes the run's `host_run` record, then sends `vims new <source key>`; `advance`,
//! which the run calls each pass, reads the step under way with `vims operation show` and, once
//! it has finished, writes the next step's attempt into the record and sends it: `fetch`,
//! `checkout`, then each `provision` command. No pass waits on a workspace, and a call that
//! gets no answer within 30 seconds has failed for that pass: the next pass looks the step up
//! by its key, and sends it again only when Vims never took it.
//!
//! What this holder knows is [`VimsState`], in memory. After a restart it is empty and
//! everything but the waits is found again from the `host_run` record, which names the attempt
//! each step is on, and from the keys, which Vims keeps. A step is never sent twice: the record
//! is written before a call, so a holder that dies after Vims took the call finds it by its key,
//! and one that dies before sends it once.
//!
//! [`VimsView`] is what the pass reads of Vims, once: whether `vims` answers, how long it has
//! not, the workspaces the `host_run` records hold, and how each one's setup stands.
//!
//! Rest, wake, keep, the end of a workspace's sessions and its removal are [`ends`]'s: each is
//! a keyed step recorded before it is sent, and [`VimsWorker::tidy`] carries every one still
//! owed on, each pass, until Vims has done it. A session's turns are [`turns`]'s: Claude Code
//! launched once each by a supervisor in the workspace, and read from the result file it
//! publishes. A gate's workspace is made closed from the round's gate key and set up by
//! [`gate`](super::gate)'s steps: a read-only grant, the fetch, the grant taken away, the
//! checkout, then the coordinator's `provision` and `gate` commands.
//!
//! A worker given a [`Room`] (see [`VimsWorker::paced`]) starts a create or a start only when the
//! conditions of P2c's "Claiming" hold and the vCPU every Vims project's records hold as running
//! leaves room for the machine ([`room`](super::room)). A create or a start Vims refuses for quota,
//! credit or a member's limit, or that is held back, waits where it is: [`VimsState`] keeps the
//! wait, with Vims's reason, and [`HostWorker::host_place`] and [`HostWorker::host_state`] say it. Such a
//! wait spends no retry and holds no slot for a create that was refused.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, HostKind, HostRun, HostRunBody, HostWorkspace, OnHost, Power, RunId, SessionTurn,
    VimsOptions, VimsRun, VimsWorkspace,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::HOST_GATES_SINCE;
use foundry_proto::record::{Record, Session, Workspace};
use foundry_proto::state::{SessionState, TerminalState};

use super::admission::{AskKind, Asker};
use super::ids::{session_id, setup_terminal, workspace_id};
use super::room::{self, Ask, NotReady, Sizes};
use super::rules;
use super::{
    Change, Egress, Exec, LOG_READS, Limit, Listed, OpState, Operation, PRECONDITION_FAILED,
    Refusal, Role, Step, Template, Vims, VimsError, WorkspaceState, key,
};
use crate::factory::gate;
use crate::factory::github::read::{is_branch_path, is_plain_ref_name};
use crate::factory::github::{OtherKind, Tracker, TrackerError};
use crate::factory::ledger::{Hide, WallClock};
use crate::factory::messages::Message;
use crate::factory::runs::progress::{build_name, feedback_name, resume_name};
use crate::factory::vims::gate as vims_gate;
use crate::factory::worker::{
    CreateWorkspace, Guard, HostPlace, HostSource, HostState, HostWorker, Target, Turn, Worker,
    WorkerError,
};
use crate::factory::{config, text};
use crate::sessions::factory::{FactoryStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::{Applied, Store, StoreError};
use crate::wall::system_ms;
use crate::workspaces::{Checkout, Setup};

/// The error code Vims gives a command that ran past its limit, which is P2's timed-out command.
pub const HOST_COMMAND_TIMEOUT: &str = "HOST_COMMAND_TIMEOUT";

/// Why a gate with no GitHub connection to grant could not run.
const NO_CONNECTION: &str = "Vims gives no GitHub connection to grant";

/// Why a gate whose record names no connection could not run its grant or its removal.
const NO_RECORDED_CONNECTION: &str = "the record names no GitHub connection for the gate's grant";

/// Why a gate whose record has lost its provision count or its checkout path, as a build from
/// before them leaves a record it writes, is run no further: which of its commands ran, or where
/// they run, cannot be told.
const GATE_RECORD_INCOMPLETE: &str = "the gate's record holds no provision count or checkout path, so which of its commands ran, or where, cannot be told";

const GONE: &str = "Vims no longer has the workspace its create made";

const GATE_KEY_UNKNOWN: &str =
    "the round's gate key is not known: no record or workspace of the round shows it";

/// How long a setup command may run, in seconds.
pub const COMMAND_SECONDS: u64 = 1800;

/// The exit code of a command stopped at its limit, as P1's setup terminal exits with one.
const TIMED_OUT: i32 = 124;

/// What follows a call that Vims refused.
enum Retry {
    /// The next attempt number is sent, on a later pass.
    Again,
    /// The setup failed, with this as its output.
    Fail(String),
}

/// The one rule for what is sent again, from P2c, by step: a call Vims refused is tried again
/// under the next attempt number only where P2c says it is ("Keys"), since resending a key
/// Vims answered would only return the same answer. A refusal made nothing, so nothing is left
/// behind. The places:
///
/// - a `create` refused for quota, credit or a member's limit waits and is tried again, with no
///   end here (#364 adds when): "Claiming", V10;
/// - a `start` refused for the same limits waits the same way, whether it wakes a workspace put
///   at rest or starts one Vims put to sleep: V10 and V12;
/// - a `body`, a `turn` or the `skills` refused with `PRECONDITION_FAILED` says the workspace is
///   not running, and nothing of the process ("Session state"): it is sent under the next attempt
///   once the workspace runs, a body only after the `vims start` has been taken. It is sent again
///   only while the step's attempt is below [`PRECONDITION_ATTEMPTS`], so a third refused body or
///   turn is a refused launch, and a third refused `skills` is a failed delivery, as below.
///
/// Any other refusal ends the step. A setup command's ends the setup, and a body's or a turn's
/// the launch, a refused launch, each with the refusal through P2's comment rule; a `skills` one
/// is a failed delivery: the step stays and the run is stuck, so turn 1 never launches without it.
/// A `provision` that ran and failed is a result, never run again, and so are two turn steps:
///
/// - an `end-turn:<n>` that ran and failed, or that Vims refused, owes the workspace's one
///   `stop` instead, which ends what the end could not (P2c, `end_sessions`);
/// - a `start` sent for a workspace Vims put to sleep that ran and failed stands as a refusal
///   of it does, as a wake's does: done when the workspace runs after all, and otherwise a
///   refused launch with Vims's words.
fn retry(step: &Step, attempt: u32, refusal: &Refusal) -> Retry {
    let again = match step {
        Step::Create | Step::Start(_) => refusal.limit.is_some(),
        Step::Body(_) | Step::Turn(_) | Step::Skills => {
            refusal.code == PRECONDITION_FAILED && attempt < PRECONDITION_ATTEMPTS
        }
        _ => false,
    };
    if again {
        Retry::Again
    } else {
        Retry::Fail(text::for_comment(&format!("Vims refused it: {refusal}")))
    }
}

/// How many attempts a body, a turn or the skills refused with `PRECONDITION_FAILED` get before
/// it is a refused launch, or for the skills a failed delivery.
const PRECONDITION_ATTEMPTS: u32 = 3;

/// What this holder knows of one workspace's setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupState {
    /// Steps remain, or the one under way has not finished.
    Running,
    /// Every step finished well.
    Done,
    /// A command ran and failed: a result, never run again. `code` is its exit code, `124` for
    /// one past its limit. `output` is its logs through P2's comment rule.
    Failed { code: Option<i32>, output: String },
    /// The outcome of a step cannot be told, and nothing more is sent.
    Unknown { reason: String },
    /// A gate that could not run: a step before any command of the pull request failed. It is
    /// never a gate that failed.
    CouldNotRun { reason: String },
}

/// What a pass gives a worker to pace its creates and starts by (P2c, "Claiming").
#[derive(Clone, Debug)]
pub struct Room {
    /// Whether the conditions hold, as [`room::ready`] read them this pass, with the machines'
    /// sizes; or why not.
    pub ready: Result<Sizes, NotReady>,
    /// `host:vims.vcpu_limit`.
    pub vcpu_limit: u32,
    /// How long after a refusal for quota, credit or a member's limit a step waits before it is
    /// sent again: `feedback_seconds`.
    pub retry_after: Duration,
    /// Now on the sleep-counting clock.
    pub now: Duration,
    pub poll: Duration,
    pub asker: Option<Asker>,
}

/// What a create or a start waits on, as this holder knows it.
#[derive(Clone, Debug)]
struct Wait {
    run: RunId,
    /// Why, in Vims's words when Vims refused it, through P2's comment rule.
    reason: String,
    /// When the wait began, on the sleep-counting clock.
    since: Duration,
    /// The limit Vims last refused it for, and when.
    refused: Option<(Limit, Duration)>,
    /// When the wait began, on the ledger's wall clock.
    since_ms: u64,
    /// Whether `limits.minutes` leaves the wait out: a refusal for a limit began it, Foundry's
    /// vCPU count stands in for Vims's quota, or a gate not yet made waits on a machine behind,
    /// Vims ready. Any other wait counts, a made gate's held grant included, as V11 has it.
    excused: bool,
    /// Whether it is a gate's wait for room, which no record holds: it ends when the run goes on
    /// without that gate ([`VimsState::end_gate_waits`]).
    gate: bool,
    behind: Option<String>,
}

/// What the state keeps of a run's waits and of a refused create that has no record of a wait:
/// a create found after a restart, whose refusal this holder never saw.
pub const RESTART_WAIT: &str = "a create Vims refused waits to be sent again";

/// The lease generation a forgotten repo is noted under: no lease has it, so the next pass of
/// the project here lets go of any wait noted after the forget, with none of its time excused.
const FORGOTTEN: u64 = u64::MAX;

/// Why a step waits while an earlier step of the project's pass waits for room.
pub const HELD_FOR_ROOM: &str =
    "an earlier step of the project waits for room, which goes to it first";

impl Wait {
    /// A wait of `run` that begins at `now` on the sleep-counting clock and `now_ms` on the
    /// ledger's wall clock, for `reason`.
    fn new(run: &RunId, reason: &str, now: Duration, now_ms: u64, excused: bool) -> Self {
        Wait {
            run: run.clone(),
            reason: reason.to_owned(),
            since: now,
            refused: None,
            since_ms: now_ms,
            excused,
            gate: false,
            behind: None,
        }
    }

    /// Stops excusing the wait at `now_ms` on the ledger's wall clock, and answers the span it
    /// was excused for, if it was. A clock that stepped back gives an empty span, never an
    /// inverted one.
    fn close(&mut self, now_ms: u64) -> Option<(u64, u64)> {
        self.excused.then(|| {
            self.excused = false;
            (self.since_ms, now_ms.max(self.since_ms))
        })
    }
}

impl Inner {
    /// Keeps `span`, when there is one, among the spans `run` waited in that `limits.minutes`
    /// leaves out.
    fn keep_span(&mut self, run: RunId, span: Option<(u64, u64)>) {
        if let Some(span) = span {
            self.spans.entry(run).or_default().push(span);
        }
    }
}

fn merge(spans: impl IntoIterator<Item = (u64, u64)>) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u64, u64)> = spans.into_iter().filter(|(from, to)| from < to).collect();
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (from, to) in spans {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    merged
}

fn measure(merged: &[(u64, u64)]) -> u64 {
    merged.iter().map(|(from, to)| to - from).sum()
}

fn covered(merged: &[(u64, u64)], span: (u64, u64)) -> bool {
    span.0 >= span.1
        || merged
            .iter()
            .any(|(from, to)| *from <= span.0 && span.1 <= *to)
}

/// What a holder keeps in memory for the life of the factory service: since when `vims` has not
/// answered, and for each workspace how its setup stands, the operation of each key it has seen
/// taken and the path of its checkout. After a restart it is empty and the record and the keys
/// give all of that again. The waits are the exception: they are noted nowhere else, so a holder
/// that restarts, or takes the lease over, knows of no wait before its own passes.
#[derive(Debug, Default)]
pub struct VimsState {
    inner: Mutex<Inner>,
    listing: Mutex<Option<Listing>>,
}

type Listings = Option<Arc<Vec<Listed>>>;

#[derive(Debug)]
struct Listing {
    at: Duration,
    listed: Listings,
    served: HashSet<ProjectId>,
}

#[derive(Debug, Default)]
struct Inner {
    silent_since: Option<Duration>,
    workspaces: HashMap<WorkspaceId, Known>,
    /// What each workspace's create or start waits on, by the workspace's id, which a create
    /// not yet made has too: it is worked out from the run and the role.
    waits: HashMap<WorkspaceId, Wait>,
    /// The spans, in milliseconds on the ledger's wall clock, in which each run waited in waits
    /// that `limits.minutes` leaves out and that have ended. They are kept until the pass sees
    /// the run finished ([`HostWorker::ended`]), not when its workspaces are let go: a run's
    /// workspaces can all be let go while it goes on (a resume).
    spans: HashMap<RunId, Vec<(u64, u64)>>,
    holds: HashMap<WorkspaceId, (RunId, u64)>,
    /// The workspaces whose create or start this holder sent and Vims has not answered: each
    /// counts as running, since Vims may have taken it.
    unanswered: HashMap<WorkspaceId, (RunId, Unanswered)>,
    /// The passes of the workers made from this state so far.
    passes: u64,
    /// For each repo, the lease generation its waits were kept under and the wall-clock time of
    /// its last pass here.
    leases: HashMap<String, (u64, u64)>,
    stopped_elsewhere: HashSet<(WorkspaceId, String)>,
}

/// What a holder sent to a workspace and Vims has not answered, and how long it counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unanswered {
    /// A create, until a lookup or an end settles it. It holds its slot.
    Create,
    /// A start, for the pass that sent it: the next pass looks the start up by its key.
    Start {
        /// The pass, as [`VimsState::begin_pass`] numbered it.
        pass: u64,
    },
}

#[derive(Debug, Default)]
struct Known {
    setup: Option<SetupState>,
    ops: HashMap<String, String>,
    sent: HashMap<String, u64>,
    checkout: Option<String>,
    /// The keys whose operation has settled: a change Vims has done (a pause, a start, a cancel
    /// or a stop seen through), or a setup step's operation seen ended.
    done: HashSet<String>,
    /// The keys of changes Vims answered with the workspace in a state short of the change's
    /// end: seen through with `vims show`, since there is no operation to read.
    shown: HashSet<String>,
    /// What is still owed on a workspace that is ending, as its last carry-on found: `None`
    /// before one in this holder's life, and `Some(None)` once nothing is.
    owed: Option<Option<String>>,
    /// What this holder knows of the workspace's turns ([`turns`]).
    turns: turns::Turns,
    /// A setup step seen failed whose logs Vims has not yet answered.
    unread: Option<Unread>,
}

/// A setup step's operation seen ended in a failure whose logs no read has answered: the
/// failure settles once one does, or after [`LOG_READS`] passes (#702).
#[derive(Debug)]
struct Unread {
    operation: String,
    code: i32,
    /// The passes whose read of the logs got no answer.
    reads: u32,
    /// The last of them, as [`VimsState::begin_pass`] numbered it.
    pass: u64,
}

impl VimsState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn listed(
        &self,
        project: ProjectId,
        now: Duration,
        poll: Duration,
        list: impl FnOnce() -> Option<Vec<Listed>>,
    ) -> Listings {
        let mut listing = self.listing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(shared) = listing.as_mut()
            && now.saturating_sub(shared.at) < poll
            && shared.served.insert(project)
        {
            return shared.listed.clone();
        }
        let listed = list().map(Arc::new);
        *listing = Some(Listing {
            at: now,
            listed: listed.clone(),
            served: HashSet::from([project]),
        });
        listed
    }

    /// Notes whether `vims` answered at `now` on the sleep-counting clock, and says how long it
    /// has not: zero while it does, and counted from the first look that found it silent.
    fn heard(&self, answering: bool, now: Duration) -> Duration {
        let mut inner = self.lock();
        if answering {
            inner.silent_since = None;
            return Duration::ZERO;
        }
        let since = *inner.silent_since.get_or_insert(now);
        now.saturating_sub(since)
    }

    /// How `workspace`'s setup stands, as this holder knows it.
    pub fn setup(&self, workspace: WorkspaceId) -> SetupState {
        let inner = self.lock();
        inner
            .workspaces
            .get(&workspace)
            .and_then(|known| known.setup.clone())
            .unwrap_or(SetupState::Running)
    }

    fn set_setup(&self, workspace: WorkspaceId, setup: SetupState) {
        self.lock().workspaces.entry(workspace).or_default().setup = Some(setup);
    }

    /// Keeps the operation `operation` as the one Vims took for `key`.
    pub fn keep_op(&self, workspace: WorkspaceId, key: &str, operation: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .ops
            .insert(key.to_owned(), operation.to_owned());
    }

    fn op(&self, workspace: WorkspaceId, key: &str) -> Option<String> {
        self.lock()
            .workspaces
            .get(&workspace)?
            .ops
            .get(key)
            .cloned()
    }

    fn checkout(&self, workspace: WorkspaceId) -> Option<String> {
        self.lock().workspaces.get(&workspace)?.checkout.clone()
    }

    fn mark_sent(&self, workspace: WorkspaceId, key: &str, generation: u64) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .sent
            .insert(key.to_owned(), generation);
    }

    fn was_sent(&self, workspace: WorkspaceId, key: &str, generation: u64) -> bool {
        self.lock()
            .workspaces
            .get(&workspace)
            .is_some_and(|known| known.sent.get(key) == Some(&generation))
    }

    fn mark_done(&self, workspace: WorkspaceId, key: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .done
            .insert(key.to_owned());
    }

    fn mark_shown(&self, workspace: WorkspaceId, key: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .shown
            .insert(key.to_owned());
    }

    fn is_shown(&self, workspace: WorkspaceId, key: &str) -> bool {
        self.lock()
            .workspaces
            .get(&workspace)
            .is_some_and(|known| known.shown.contains(key))
    }

    fn mark_stopped_elsewhere(&self, workspace: WorkspaceId, key: &str) {
        self.lock()
            .stopped_elsewhere
            .insert((workspace, key.to_owned()));
    }

    fn forget_stopped_elsewhere(&self, held: &HashSet<(WorkspaceId, String)>) {
        self.lock()
            .stopped_elsewhere
            .retain(|pair| held.contains(pair));
    }

    fn is_stopped_elsewhere(&self, workspace: WorkspaceId, key: &str) -> bool {
        self.lock()
            .stopped_elsewhere
            .contains(&(workspace, key.to_owned()))
    }

    fn is_done(&self, workspace: WorkspaceId, key: &str) -> bool {
        self.lock()
            .workspaces
            .get(&workspace)
            .is_some_and(|known| known.done.contains(key))
    }

    fn set_owed(&self, workspace: WorkspaceId, owed: Option<String>) {
        self.lock().workspaces.entry(workspace).or_default().owed = Some(owed);
    }

    /// What is still owed on `workspace` before it is stopped or gone, as the last carry-on of
    /// its end found: `None` before one in this holder's life.
    fn owed(&self, workspace: WorkspaceId) -> Option<Option<String>> {
        self.lock()
            .workspaces
            .get(&workspace)
            .and_then(|known| known.owed.clone())
    }

    /// The code `operation` ended a step of `workspace` with, when its failure waits for its
    /// logs.
    fn unread_code(&self, workspace: WorkspaceId, operation: &str) -> Option<i32> {
        self.lock()
            .workspaces
            .get(&workspace)?
            .unread
            .as_ref()
            .filter(|unread| unread.operation == operation)
            .map(|unread| unread.code)
    }

    /// Notes that no read of the logs of `operation`, which ended a step of `workspace` with
    /// `code`, answered in pass `pass`, and says in how many passes none has: a pass counts
    /// once however often it reads.
    fn logs_unread(&self, workspace: WorkspaceId, operation: &str, code: i32, pass: u64) -> u32 {
        let mut inner = self.lock();
        let known = inner.workspaces.entry(workspace).or_default();
        match &mut known.unread {
            Some(unread) if unread.operation == operation => {
                if unread.pass != pass {
                    unread.reads += 1;
                    unread.pass = pass;
                }
                unread.reads
            }
            _ => {
                known.unread = Some(Unread {
                    operation: operation.to_owned(),
                    code,
                    reads: 1,
                    pass,
                });
                1
            }
        }
    }

    /// Forgets the failure of `workspace` that waited for its logs: they were read, or given up.
    fn logs_settled(&self, workspace: WorkspaceId) {
        if let Some(known) = self.lock().workspaces.get_mut(&workspace) {
            known.unread = None;
        }
    }

    /// Forgets `workspace`, which Vims has removed.
    fn forget(&self, workspace: WorkspaceId) {
        let mut inner = self.lock();
        inner.workspaces.remove(&workspace);
        inner.waits.remove(&workspace);
        inner.holds.remove(&workspace);
        inner.unanswered.remove(&workspace);
    }

    /// Notes that the create or start of `workspace` is held back for `reason`, at `now` on the
    /// sleep-counting clock and `now_ms` on the ledger's wall clock. `excuse` says whether the
    /// hold is for room, which `limits.minutes` leaves out. A wait that Vims's refusal began
    /// keeps Vims's reason and stays excused until the step is taken, but for the passes that
    /// cannot ask Vims or find a condition failing ([`stop_excusing`](Self::stop_excusing)).
    fn hold(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        reason: &str,
        now: Duration,
        now_ms: u64,
        excuse: bool,
    ) -> bool {
        let mut inner = self.lock();
        let before = inner.waits.get(&workspace).map(|wait| wait.reason.clone());
        let wait = inner
            .waits
            .entry(workspace)
            .or_insert_with(|| Wait::new(run, reason, now, now_ms, excuse));
        if excuse && !wait.excused {
            wait.excused = true;
            wait.since_ms = now_ms;
        }
        // A hold that is not for room, on a wait no refusal began, ends the excused span.
        let closed = if !excuse && wait.refused.is_none() {
            wait.close(now_ms)
        } else {
            None
        };
        if wait.refused.is_none() {
            reason.clone_into(&mut wait.reason);
        }
        wait.behind = None;
        let changed = before.as_deref() != Some(wait.reason.as_str());
        let run = wait.run.clone();
        inner.keep_span(run, closed);
        changed
    }

    /// Notes that Vims refused the create or start of `workspace` for `limit` at `now` on the
    /// sleep-counting clock and `now_ms` on the ledger's wall clock, with `reason`.
    fn refuse(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        reason: &str,
        limit: Limit,
        now: Duration,
        now_ms: u64,
    ) {
        let mut inner = self.lock();
        let wait = inner
            .waits
            .entry(workspace)
            .or_insert_with(|| Wait::new(run, reason, now, now_ms, true));
        if !wait.excused {
            wait.excused = true;
            wait.since_ms = now_ms;
        }
        reason.clone_into(&mut wait.reason);
        wait.refused = Some((limit, now));
        wait.behind = None;
    }

    fn hold_behind(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        reason: &str,
        now: Duration,
        now_ms: u64,
        excuse: bool,
    ) {
        self.hold(workspace, run, reason, now, now_ms, excuse);
        if let Some(wait) = self.lock().waits.get_mut(&workspace) {
            wait.behind = Some(reason.to_owned());
        }
    }

    fn caught_up(&self, workspace: WorkspaceId) {
        if let Some(wait) = self.lock().waits.get_mut(&workspace) {
            wait.behind = None;
        }
    }

    /// Notes a wait for room of `run`'s build workspace, for the service's tests.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn wait_for_test(&self, run: &RunId) {
        self.hold(
            workspace_id(run, Role::Build),
            run,
            "room",
            Duration::ZERO,
            0,
            true,
        );
    }

    /// Whether this holder keeps a wait of one of `repo`'s runs, for the service's tests.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn keeps_waits_of(&self, repo: &str) -> bool {
        self.lock()
            .waits
            .values()
            .any(|wait| of_repo(&wait.run, repo))
    }

    /// Forgets what this holder kept of `repo`'s runs: their waits, their spans and what it sent
    /// them that Vims has not answered. Called when this service stops running the project. A pass of the project still under way can
    /// note a wait after this; the lease left as never held makes the next pass here let it go
    /// ([`held_under`](Self::held_under)).
    pub fn forget_repo(&self, repo: &str) {
        let mut inner = self.lock();
        inner.waits.retain(|_, wait| !of_repo(&wait.run, repo));
        inner.spans.retain(|run, _| !of_repo(run, repo));
        inner.holds.retain(|_, (run, _)| !of_repo(run, repo));
        inner.unanswered.retain(|_, (run, _)| !of_repo(run, repo));
        inner.leases.insert(repo.to_owned(), (FORGOTTEN, 0));
    }

    /// Forgets `run`, which has finished: its waits and its spans.
    fn drop_run(&self, run: &RunId) {
        let mut inner = self.lock();
        inner.waits.retain(|_, wait| wait.run != *run);
        inner.spans.remove(run);
        inner.holds.retain(|_, (held, _)| held != run);
    }

    fn set_hold(&self, workspace: WorkspaceId, run: &RunId, held: bool, now_ms: u64) {
        let mut inner = self.lock();
        if held {
            inner
                .holds
                .entry(workspace)
                .or_insert_with(|| (run.clone(), now_ms));
        } else if let Some((run, since)) = inner.holds.remove(&workspace) {
            inner.keep_span(run, Some((since, now_ms.max(since))));
        }
    }

    /// Notes that the wait of `workspace` is a gate's.
    fn mark_gate(&self, workspace: WorkspaceId) {
        if let Some(wait) = self.lock().waits.get_mut(&workspace) {
            wait.gate = true;
        }
    }

    /// Ends every gate's wait of `run` but `keep`'s at `now_ms` on the ledger's wall clock, its
    /// excused span kept: the run went on without that gate, to a later gate, its session or a
    /// new workspace.
    fn end_gate_waits(&self, run: &RunId, keep: Option<WorkspaceId>, now_ms: u64) {
        let ended: Vec<WorkspaceId> = self
            .lock()
            .waits
            .iter()
            .filter(|(workspace, wait)| wait.gate && wait.run == *run && Some(**workspace) != keep)
            .map(|(workspace, _)| *workspace)
            .collect();
        for workspace in ended {
            self.clear_wait(workspace, now_ms);
        }
    }

    /// Ends the excused span of every wait of the runs of `repo` at `now_ms` on the ledger's
    /// wall clock: a pass of its project could not ask Vims, or found a condition of "Claiming"
    /// failing, and `limits.minutes` counts that time (P2c, V11), a wait on a refusal included.
    /// Other projects' waits are theirs to end.
    fn stop_excusing(&self, repo: &str, now_ms: u64) {
        let mut inner = self.lock();
        let closed: Vec<(RunId, Option<(u64, u64)>)> = inner
            .waits
            .values_mut()
            .filter(|wait| of_repo(&wait.run, repo))
            .map(|wait| (wait.run.clone(), wait.close(now_ms)))
            .collect();
        for (run, span) in closed {
            inner.keep_span(run, span);
        }
    }

    /// Excuses again, from `now_ms`, every wait of the runs of `repo` on a refusal that
    /// [`stop_excusing`](Self::stop_excusing) stopped excusing: a pass of its project found Vims
    /// ready again. A hold for room is excused again by the next hold for room.
    fn excuse_again(&self, repo: &str, now_ms: u64) {
        for wait in self.lock().waits.values_mut() {
            if wait.refused.is_some() && !wait.excused && of_repo(&wait.run, repo) {
                wait.excused = true;
                wait.since_ms = now_ms;
            }
        }
    }

    /// Ends the wait of `workspace` at `now_ms` on the ledger's wall clock: its step was taken,
    /// or it is no longer waiting. Its span is kept for the run when `limits.minutes` leaves it
    /// out.
    fn clear_wait(&self, workspace: WorkspaceId, now_ms: u64) {
        let mut inner = self.lock();
        if let Some(mut wait) = inner.waits.remove(&workspace) {
            let span = wait.close(now_ms);
            inner.keep_span(wait.run, span);
        }
    }

    /// Whether `workspace` waits on a refusal for a limit.
    fn has_refusal(&self, workspace: WorkspaceId) -> bool {
        self.lock()
            .waits
            .get(&workspace)
            .is_some_and(|wait| wait.refused.is_some())
    }

    /// The limit and the time of the refusal `workspace` waits on, when Vims refused it.
    fn refusal(&self, workspace: WorkspaceId) -> Option<(Limit, Duration)> {
        self.lock().waits.get(&workspace)?.refused
    }

    /// Notes a pass of `repo`'s project under lease `generation` at `now_ms`. When the lease
    /// moved away and came back since its last pass here, what this holder kept of the project's
    /// waits is stale: their excused spans end at that last pass, the time the lease was away
    /// counts as another holder's, and the waits are let go for this holder's passes to note
    /// again.
    fn held_under(&self, repo: &str, generation: u64, now_ms: u64) {
        let mut inner = self.lock();
        if let Some((held, last_ms)) = inner.leases.get(repo).copied()
            && held != generation
        {
            let stale: Vec<WorkspaceId> = inner
                .waits
                .iter()
                .filter(|(_, wait)| of_repo(&wait.run, repo))
                .map(|(workspace, _)| *workspace)
                .collect();
            for workspace in stale {
                if let Some(mut wait) = inner.waits.remove(&workspace) {
                    // A wait noted after the repo was forgotten was a pass's that no longer ran
                    // the project here: none of its time is this holder's to excuse.
                    if held != FORGOTTEN {
                        let span = wait.close(last_ms);
                        inner.keep_span(wait.run, span);
                    }
                }
            }
        }
        inner.leases.insert(repo.to_owned(), (generation, now_ms));
    }

    /// Numbers a new pass, for the starts it sends that Vims does not answer.
    fn begin_pass(&self) -> u64 {
        let mut inner = self.lock();
        inner.passes += 1;
        inner.passes
    }

    /// Notes that `sent`, to `workspace` of `run`, has no answer from Vims.
    fn unanswered(&self, workspace: WorkspaceId, run: &RunId, sent: Unanswered) {
        self.lock()
            .unanswered
            .insert(workspace, (run.clone(), sent));
    }

    /// Notes that the create of `workspace` is settled: Vims answered it, a lookup found it or
    /// found it never taken, or the workspace is ending.
    fn create_settled(&self, workspace: WorkspaceId) {
        let mut inner = self.lock();
        if inner
            .unanswered
            .get(&workspace)
            .is_some_and(|(_, sent)| *sent == Unanswered::Create)
        {
            inner.unanswered.remove(&workspace);
        }
    }

    /// What was sent to `workspace` that Vims has not answered, if anything.
    fn unanswered_of(&self, workspace: WorkspaceId) -> Option<Unanswered> {
        self.lock()
            .unanswered
            .get(&workspace)
            .map(|(_, sent)| *sent)
    }

    /// What the run waits on among the workspaces that are not `ignored`: Vims's reason when a
    /// refusal began a wait, else the reason of a step held back.
    fn waits_of(&self, run: &RunId, ignored: &HashSet<WorkspaceId>) -> Option<String> {
        let inner = self.lock();
        let mut of_run: Vec<&Wait> = inner
            .waits
            .iter()
            .filter(|(workspace, w)| w.run == *run && !ignored.contains(workspace))
            .map(|(_, w)| w)
            .collect();
        of_run.sort_by_key(|w| (w.refused.is_none(), w.since));
        of_run
            .first()
            .map(|w| w.behind.clone().unwrap_or_else(|| w.reason.clone()))
    }

    /// The reason of a refusal one of `workspaces` waits on, if one.
    fn refused_reason(&self, workspaces: &[WorkspaceId]) -> Option<String> {
        let inner = self.lock();
        workspaces
            .iter()
            .filter_map(|workspace| inner.waits.get(workspace))
            .filter(|w| w.refused.is_some())
            .map(|w| (w.since, w.reason.clone()))
            .min()
            .map(|(_, reason)| reason)
    }

    /// The spans `run` waited in that `limits.minutes` leaves out: the ones that ended and the
    /// ones still open, which end at `now` on the ledger's wall clock.
    fn excused(&self, run: &RunId, now: u64) -> Vec<(u64, u64)> {
        let inner = self.lock();
        let mut spans = inner.spans.get(run).cloned().unwrap_or_default();
        spans.extend(
            inner
                .waits
                .values()
                .filter(|w| w.run == *run && w.excused)
                .map(|w| (w.since_ms, now.max(w.since_ms))),
        );
        spans.extend(
            inner
                .holds
                .values()
                .filter(|(held, _)| held == run)
                .map(|(_, since)| (*since, now.max(*since))),
        );
        spans
    }

    fn closed_spans(&self, run: &RunId) -> Vec<(u64, u64)> {
        self.lock().spans.get(run).cloned().unwrap_or_default()
    }

    fn keep_checkout(&self, workspace: WorkspaceId, path: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .checkout = Some(path.to_owned());
    }
}

/// How a setup reads as a terminal: the run waits while it runs, and reads an exit code when it
/// ends. A command past its limit has no exit code of its own and reads as 124; a failure with
/// none otherwise reads as 1, and an unknown outcome as an exit with no code, which the run
/// takes as a failed setup too.
fn as_terminal(setup: &SetupState) -> (TerminalState, Option<i32>) {
    match setup {
        SetupState::Done => (TerminalState::Exited, Some(0)),
        SetupState::Failed { code, .. } => (TerminalState::Exited, code.or(Some(1))),
        SetupState::Unknown { .. } | SetupState::CouldNotRun { .. } => {
            (TerminalState::Exited, None)
        }
        SetupState::Running => (TerminalState::Running, None),
    }
}

/// The name of the workspace of `role`, as the run code names it: its own helpers, so the two
/// cannot drift apart.
fn workspace_name(run: &RunId, role: Role) -> String {
    match role {
        Role::Build => build_name(run),
        Role::Resume(k) => resume_name(run, k),
        Role::Feedback(n) => feedback_name(run, n),
        Role::Gate(k) => gate::name(run, k),
    }
}

/// The role of the workspace a create names, from its name: a build, a gate, or a resume or
/// feedback round of the run.
fn role_of(run: &RunId, name: &str) -> Result<Role, WorkerError> {
    let refuse = || {
        WorkerError::Failed(format!(
            "the Vims worker makes no workspace named {name:?} for run {run}"
        ))
    };
    let rest = name.strip_prefix(&build_name(run)).ok_or_else(refuse)?;
    if rest.is_empty() {
        return Ok(Role::Build);
    }
    match rest.strip_prefix('-').and_then(|round| round.parse().ok()) {
        Some(Role::Build) | None => Err(refuse()),
        Some(role) => Ok(role),
    }
}

/// Whether `run` is of `repo`, `owner/name` without case.
fn of_repo(run: &RunId, repo: &str) -> bool {
    run.repo().eq_ignore_ascii_case(repo)
}

/// Whether `role` is a gate's.
fn is_gate(role: Role) -> bool {
    matches!(role, Role::Gate(_))
}

/// Whether the workspace is ending: its stop or its removal is recorded, by `keep` or `archive`.
/// An ending workspace is never started again and sends no further setup step. Ending its
/// sessions alone does not make it ending, though it ends its turns for good
/// ([`turns::turns_ending`]).
fn ending(entry: &VimsWorkspace) -> bool {
    entry.attempts.contains_key(&Step::Stop.to_string())
        || entry.attempts.contains_key(&Step::Remove.to_string())
}

fn end_recorded(entry: &VimsWorkspace) -> bool {
    ending(entry) || turns::turns_ending(entry)
}

/// `text` as one shell word: in single quotes, a quote inside it closed, escaped and opened.
pub(super) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Foundry's own git calls run with hooks off, as `git_auth` runs the lease's.
pub(super) const GIT: &str = "git -c core.hooksPath=/dev/null";

/// Fetches `branch` of `origin`, the name after `--`.
fn fetch_command(branch: &str) -> String {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    format!(
        "{GIT} fetch --quiet --no-tags -- origin {}",
        quote(&refspec)
    )
}

/// Makes `branch` at `commit`, which `fetch_command` brought in, and switches to it. An existing
/// branch is moved to the commit. Every name is after `--`: `git switch` drops the `--` before
/// it reads its one branch (git keeps it only for `checkout`, which takes paths too), on every
/// git that has `switch`.
fn checkout_command(branch: &str, commit: &str, existing: bool) -> String {
    let force = if existing { " --force" } else { "" };
    let (branch, commit) = (quote(branch), quote(commit));
    format!(
        "{GIT} branch --quiet --no-track{force} -- {branch} {commit} && {GIT} switch --quiet -- {branch}"
    )
}

/// The steps of a workspace's setup, in order: the create, then one for each command of the
/// record's `setup`.
fn steps_of(entry: &VimsWorkspace) -> Vec<Step> {
    if is_gate(entry.role) {
        // With no count on record, as a build from before it writes the record, the `provision`
        // steps the record shows sent: the step under way keeps its name, so its end can find
        // and cancel it, though `advance` sends no step after it and no command is named.
        let provisions = gate_provisions(entry).unwrap_or_else(|| {
            (1..)
                .take_while(|i| {
                    entry
                        .attempts
                        .contains_key(&Step::Provision(*i).to_string())
                })
                .count()
        });
        return vims_gate::steps(gate_commands(entry).len(), provisions);
    }
    let mut steps = vec![Step::Create];
    if entry.setup.len() >= 2 {
        steps.push(Step::Fetch);
        steps.push(Step::Checkout);
        steps.extend((1..=entry.setup.len() - 2).map(Step::Provision));
    }
    steps
}

/// How many of a gate's commands are `provision` commands, as its record holds it: `None` for
/// a record with no count, where `provision` ends cannot be told.
fn gate_provisions(entry: &VimsWorkspace) -> Option<usize> {
    entry.provisions.map(|n| n as usize)
}

/// The command of `step` in the record's `setup`: none for a gate whose record has lost its
/// provision count.
fn command_of<'a>(entry: &'a VimsWorkspace, step: &Step) -> Option<&'a str> {
    let at = if is_gate(entry.role) {
        vims_gate::command_at(step, gate_provisions(entry)?)?
    } else {
        match step {
            Step::Fetch => 0,
            Step::Checkout => 1,
            Step::Provision(i) => 1 + i,
            _ => return None,
        }
    };
    entry.setup.get(at).map(String::as_str)
}

/// What `error` says, with no command line and through P2's comment rule: the command's text
/// holds the repo's own commands, and Vims's words are not known to hold no secret.
fn said(error: &VimsError) -> String {
    let said = match error {
        VimsError::Refused { refusal, .. } => format!("Vims refused it: {refusal}"),
        VimsError::Timeout { seconds, .. } => format!("Vims gave no answer within {seconds} s"),
        VimsError::NotRun { reason, .. } => format!("vims could not run: {reason}"),
        VimsError::Unknown { reason, .. } => format!("Vims gave no answer to read: {reason}"),
    };
    text::for_comment(&said)
}

/// A call to Vims that failed, as a worker's error: a refusal is a failure, and a call with no
/// answer is unreachable, so the run waits.
fn from_vims(doing: &str, error: &VimsError) -> WorkerError {
    match error {
        VimsError::Refused { .. } => WorkerError::Failed(format!("{doing}: {}", said(error))),
        _ => WorkerError::Unreachable(format!("{doing}: {}", said(error))),
    }
}

/// A read of GitHub that failed, as a worker's error: one that may go better later is
/// unreachable. The words go through P2's comment rule.
fn from_tracker(doing: &str, error: &TrackerError) -> WorkerError {
    let text = format!("{doing}: {}", text::for_comment(&error.to_string()));
    match error {
        TrackerError::Timeout { .. }
        | TrackerError::RateLimited { .. }
        | TrackerError::Paused { .. }
        | TrackerError::Other {
            kind: OtherKind::NotStarted | OtherKind::NoAnswer,
            ..
        } => WorkerError::Unreachable(text),
        _ => WorkerError::Failed(text),
    }
}

/// A store error, as a worker's failure.
fn from_store(error: &StoreError) -> WorkerError {
    WorkerError::Failed(format!("the host_run record could not be written: {error}"))
}

/// What the worker needs to know of the project it works for.
#[derive(Clone)]
pub struct Scope {
    /// This machine, the writer of the record.
    pub me: MachineId,
    /// The project's repo, `owner/name`.
    pub repo: String,
    /// The project.
    pub project: ProjectId,
    pub login: String,
    /// The project's Vims options: its templates.
    pub options: VimsOptions,
    /// Hides what the machine knows to be secret, as the fleet does for a message's body.
    pub hide: Hide,
}

/// The template a workspace is made from, as far as the worker needs it.
struct Chosen {
    source: String,
    path: String,
}

/// What a create does, once its names have passed P2's refusals.
struct Shape<'a> {
    /// The branch fetched: the base of a new branch, or the branch to check out.
    fetch: &'a str,
    /// The branch made or moved, and whether it exists already.
    branch: &'a str,
    existing: bool,
}

impl<'a> Shape<'a> {
    /// The shape of `checkout`, or why it is refused. A name P2 refuses is refused here: not
    /// empty, not an option, no whitespace, no `..`, and no empty or dot segment.
    fn of(checkout: &'a Checkout) -> Result<Self, WorkerError> {
        let shape = match checkout {
            Checkout::NewBranch {
                base,
                branch: Some(branch),
            } => Shape {
                fetch: base,
                branch,
                existing: false,
            },
            Checkout::NewBranch { branch: None, .. } => {
                return Err(WorkerError::Failed(
                    "a new branch on Vims needs the branch's name".into(),
                ));
            }
            Checkout::Branch { name } => Shape {
                fetch: name,
                branch: name,
                existing: true,
            },
            Checkout::Commit { .. } => {
                return Err(WorkerError::Failed(
                    "the Vims worker checks out a commit only in a gate's workspace".into(),
                ));
            }
        };
        for name in [shape.fetch, shape.branch] {
            if !is_plain_ref_name(name) || !is_branch_path(name) {
                return Err(WorkerError::Failed(format!(
                    "the branch name {:?} is refused: it cannot go into a git command",
                    text::for_comment(name)
                )));
            }
        }
        Ok(shape)
    }
}

enum Looked {
    Never,
    Refused(Refusal),
    Taken {
        id: String,
        workspace: Option<String>,
    },
}

impl Looked {
    fn taken(self) -> Option<String> {
        match self {
            Self::Taken { id, .. } => Some(id),
            Self::Never | Self::Refused(_) => None,
        }
    }
}

fn refusal_in(operation: &Operation) -> Option<Refusal> {
    match &operation.state {
        OpState::Refused => Some(Refusal::new(
            operation.error.clone().unwrap_or_default(),
            operation.error_message.clone().unwrap_or_default(),
        )),
        _ => None,
    }
}

fn round_at(vims: &VimsRun) -> Option<usize> {
    vims.workspaces.iter().rposition(|w| !is_gate(w.role))
}

fn gate_setup(sha: &str, commands: &[String]) -> Vec<String> {
    let mut setup = vec![
        vims_gate::fetch_command(sha),
        vims_gate::checkout_command(sha),
    ];
    setup.extend(commands.iter().cloned());
    setup
}

fn gate_commands(entry: &VimsWorkspace) -> &[String] {
    entry.setup.get(2..).unwrap_or_default()
}

fn fill_round(vims: &mut VimsRun, source: &str, path: Option<&str>) {
    if let Some(round) = round_at(vims).map(|at| &mut vims.workspaces[at])
        && round.gate_source.is_none()
    {
        round.gate_source = Some(source.to_owned());
        if round.gate_path.is_none() {
            round.gate_path = path.map(str::to_owned);
        }
    }
}

fn look_by_key(
    vims: &dyn Vims,
    state: &VimsState,
    workspace: WorkspaceId,
    key: &str,
) -> Result<Looked, VimsError> {
    if let Some(id) = state.op(workspace, key) {
        return Ok(Looked::Taken {
            id,
            workspace: None,
        });
    }
    // An entry that is a workspace (`wsp_…`) is a change Vims answered with the workspace,
    // not an operation: it has none to read, and the key is seen through another way.
    let found = vims
        .operations_by_key(key)?
        .into_iter()
        .find(|operation| !operation.is_workspace());
    let Some(operation) = found else {
        return Ok(Looked::Never);
    };
    if let Some(refusal) = refusal_in(&operation) {
        return Ok(Looked::Refused(refusal));
    }
    state.keep_op(workspace, key, &operation.id);
    Ok(Looked::Taken {
        id: operation.id,
        workspace: operation.workspace,
    })
}

fn op_by_key(
    vims: &dyn Vims,
    state: &VimsState,
    workspace: WorkspaceId,
    key: &str,
) -> Result<Option<String>, VimsError> {
    Ok(look_by_key(vims, state, workspace, key)?.taken())
}

enum Followed {
    Never(u32),
    Taken {
        attempt: u32,
        id: String,
        workspace: Option<String>,
    },
    Refused {
        attempt: u32,
        refusal: Refusal,
    },
}

impl Followed {
    fn attempt(&self) -> u32 {
        match self {
            Self::Never(attempt) | Self::Taken { attempt, .. } | Self::Refused { attempt, .. } => {
                *attempt
            }
        }
    }
}

enum Unfinished {
    Gone(String),
    Own(WorkerError),
    Halted(WorkerError),
}

impl Unfinished {
    fn into_worker(self) -> WorkerError {
        match self {
            Self::Gone(why) => WorkerError::Failed(why),
            Self::Own(error) | Self::Halted(error) => error,
        }
    }
}

fn source_of(vims: &dyn Vims, workspace: &str) -> Result<String, Unfinished> {
    let reading = "reading the workspace a create made";
    let shown = vims.show(workspace).map_err(|e| match &e {
        VimsError::Refused { refusal, .. } if refusal.is_not_found() => {
            Unfinished::Gone(format!("{GONE}: {}", said(&e)))
        }
        _ => Unfinished::Own(WorkerError::Unreachable(format!("{reading}: {}", said(&e)))),
    })?;
    shown.source_key.ok_or_else(|| {
        Unfinished::Own(WorkerError::Unreachable(format!(
            "{reading}: Vims gives no source key for it"
        )))
    })
}

fn no_longer_shown(run: &RunId, role: Role) -> WorkerError {
    WorkerError::Unreachable(format!(
        "the record of {run} holds the create of its {role} workspace, and Vims no longer shows it"
    ))
}

fn found_unfinished(entry: &VimsWorkspace) -> bool {
    if is_gate(entry.role) {
        entry.source.is_empty()
            && entry.provisions.is_none()
            && entry.grant_connection.is_none()
            && entry.attempts.len() == 1
            && entry.attempts.contains_key(&Step::Create.to_string())
    } else {
        entry.commit.is_empty()
    }
}

/// What an operation printed, through P2's comment rule: empty when its logs cannot be read.
/// Read once, for a turn's step; a failed setup step reads them with [`VimsWorker::printed`].
fn read_logs(vims: &dyn Vims, operation: &str) -> String {
    vims.operation_logs(operation)
        .map(|logs| text::for_comment(&logs))
        .unwrap_or_default()
}

/// What an operation printed as words for a reason: its logs through P2's comment rule, or
/// `fallback` when it printed nothing or its logs cannot be read. Vims's output is not known to
/// hold no secret, so nothing else reaches an event or a comment.
fn logs_reason(vims: &dyn Vims, operation: &str, fallback: String) -> String {
    let logs = read_logs(vims, operation);
    if logs.trim().is_empty() {
        fallback
    } else {
        logs
    }
}

/// What the operation of a failed setup step printed, for its failure to settle with.
enum Printed {
    /// Its logs, through P2's comment rule: empty when it printed nothing.
    Logs(String),
    /// No read of its logs answered in [`LOG_READS`] passes: a line that says so.
    Unread(String),
}

impl Printed {
    /// The text that stands for the step's output: its logs, or the line that says they could
    /// not be read.
    fn text(&self) -> &str {
        match self {
            Self::Logs(text) | Self::Unread(text) => text,
        }
    }

    /// `said`, which names the step and its code, then the logs after `join` when they hold
    /// anything, or the line that says they could not be read on a line of its own.
    fn after(&self, said: String, join: &str) -> String {
        match self {
            Self::Logs(logs) if logs.trim().is_empty() => said,
            Self::Logs(logs) => format!("{said}{join}{}", logs.trim()),
            Self::Unread(line) => format!("{said}\n{line}"),
        }
    }
}

/// What a send answered, for the caller to settle.
enum Sent {
    /// Vims answered, or did not.
    Answer(Result<Operation, VimsError>),
    /// Nothing was sent, and the setup's state was settled: it failed.
    Settled,
    Held,
    /// Vims answered a grant or its removal.
    Change(Result<Change, VimsError>),
}

/// The Vims host's [`Worker`], for one project's pass.
///
/// It reads the store only to write: the newest `host_run` record of each run is the snapshot
/// the pass began with, and its own writes are kept in it, so a call about an id never turns a
/// store error into "not mine". The store's lock is the whole daemon's and is never held across a
/// call to Vims or to GitHub: a record is written and the lock let go before the call it
/// describes is sent.
pub struct VimsWorker<'a> {
    vims: Option<Arc<dyn Vims>>,
    state: Arc<VimsState>,
    store: &'a Mutex<Store>,
    guard: &'a dyn Guard,
    tracker: &'a dyn Tracker,
    scope: Scope,
    runs: Mutex<Vec<HostRun>>,
    /// What paces its creates and starts this pass: `None` is a worker that asks nothing of
    /// the conditions or the room.
    paced: Option<Room>,
    /// The runs the pass took a run slot for, so a create Vims refused may be sent again.
    granted: Mutex<HashSet<RunId>>,
    /// This worker's pass, as [`VimsState::begin_pass`] numbered it: a start it sends that Vims
    /// does not answer counts as running for this pass only.
    pass: u64,
    /// The earliest [`Turn`] of a step of the project held back for room this pass, as its
    /// number, or `u8::MAX`: room goes to it before the steps of later turns.
    held_for_room: AtomicU8,
    claims: AtomicUsize,
    /// What this pass has already asked Vims, so a pass counts once however often room is asked:
    /// each workspace's answer to "does it run", and the keys looked up and found never taken. A
    /// record written or a call sent clears it.
    memo: Mutex<Memo>,
    listed: OnceLock<Listings>,
    /// The ledger's wall clock, which the spans `limits.minutes` leaves out are stamped by.
    wall: WallClock,
    skills: Option<PathBuf>,
    lessons: Option<crate::lessons::Sender>,
    relay: Option<Arc<super::relay::Relay>>,
}

#[derive(Debug, Default)]
struct Memo {
    running: HashMap<WorkspaceId, bool>,
    untaken: HashSet<String>,
    /// Whether each workspace whose newest pause or wake this holder had not seen runs, as the
    /// pass's one lookup found it: a call sent or a record written does not clear it, since
    /// what this holder sends or sees is in [`VimsState`] and read before it.
    rested: HashMap<WorkspaceId, bool>,
    elsewhere: HashMap<WorkspaceId, (VimsWorkspace, bool)>,
}

impl<'a> VimsWorker<'a> {
    /// A worker calling `vims`, which is `None` when this machine holds no Vims token: every
    /// call then waits. `runs` is the newest `host_run` record of each run of the project, as
    /// the pass read them. It writes records to `store` as `scope.me`, under the generation
    /// `guard` answers, and reads the branch heads and the config through `tracker`.
    pub fn new(
        vims: Option<Arc<dyn Vims>>,
        state: Arc<VimsState>,
        store: &'a Mutex<Store>,
        guard: &'a dyn Guard,
        tracker: &'a dyn Tracker,
        scope: Scope,
        runs: Vec<HostRun>,
    ) -> Self {
        let pass = state.begin_pass();
        Self {
            vims,
            state,
            store,
            guard,
            tracker,
            scope,
            runs: Mutex::new(runs),
            paced: None,
            granted: Mutex::default(),
            pass,
            held_for_room: AtomicU8::new(u8::MAX),
            claims: AtomicUsize::new(0),
            memo: Mutex::default(),
            listed: OnceLock::new(),
            wall: Arc::new(system_ms),
            skills: None,
            lessons: None,
            relay: None,
        }
    }

    #[must_use]
    pub fn with_relay(mut self, relay: Arc<super::relay::Relay>) -> Self {
        self.relay = Some(relay);
        self
    }

    #[must_use]
    pub fn with_lessons(mut self, sender: crate::lessons::Sender) -> Self {
        self.lessons = Some(sender);
        self
    }

    #[must_use]
    pub fn with_skills(mut self, hub: PathBuf) -> Self {
        self.skills = Some(hub);
        self
    }

    /// The same worker reading the wall clock from `wall`, for tests.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    #[must_use]
    pub(crate) fn with_wall(mut self, wall: WallClock) -> Self {
        self.wall = wall;
        self
    }

    /// The worker, paced by `room` for this pass: its creates, starts and retries wait for the
    /// conditions and the room, and [`HostWorker::room`] says whether a claim or a gate has any. A
    /// template whose machine is bigger than the vCPU limit is a condition that fails. A
    /// pass that could not ask Vims, found a condition failing or could not confirm its lease
    /// stops excusing the project's waits, and one that found Vims ready excuses the waits on a
    /// refusal again
    /// ([`VimsState::stop_excusing`], [`VimsState::excuse_again`]).
    #[must_use]
    pub fn paced(mut self, mut room: Room) -> Self {
        // A template whose machine is bigger than the limit is a condition that fails.
        room.ready = room
            .ready
            .and_then(|sizes| super::room::within_limit(sizes, room.vcpu_limit));
        let now_ms = self.now_ms();
        let repo = &self.scope.repo;
        // A lease that cannot be confirmed (a push that failed for a while, or the lease gone)
        // is not a lease to excuse time under: the waits stop being excused, and what was
        // excused stays, since nothing says another holder has the project. A later pass under
        // another generation lets the waits go ([`VimsState::held_under`]).
        let held = match self.guard.check() {
            Ok(generation) => {
                self.state.held_under(repo, generation, now_ms);
                true
            }
            Err(_) => false,
        };
        if held && room.ready.is_ok() {
            self.state.excuse_again(repo, now_ms);
        } else {
            self.state.stop_excusing(repo, now_ms);
        }
        self.paced = Some(room);
        self
    }

    fn machine_vcpu(&self, role: Role) -> Option<u32> {
        let room = self.paced.as_ref()?;
        room.ready
            .as_ref()
            .ok()
            .map(|sizes| sizes.of(is_gate(role)))
    }

    fn listing(&self) -> Listings {
        self.listed
            .get_or_init(|| {
                let room = self.paced.as_ref()?;
                self.guard.check().ok()?;
                let vims = self.client().ok()?;
                self.state
                    .listed(self.scope.project, room.now, room.poll, || {
                        vims.list()
                            .inspect_err(|error| {
                                tracing::warn!("factory: the Vims listing failed: {error}");
                            })
                            .ok()
                    })
            })
            .clone()
    }

    fn on_host(&self, run: &RunId, w: &VimsWorkspace, listing: Option<&[Listed]>) -> OnHost {
        let listed = w.vims_id.as_ref().and_then(|id| {
            listing.and_then(|listing| listing.iter().find(|listed| listed.vims_id == *id))
        });
        OnHost {
            name: workspace_name(run, w.role),
            role: w.role.to_string(),
            vcpu: w.vcpu.or_else(|| self.machine_vcpu(w.role)),
            power: listed.map_or(Power::Unknown, |listed| listed.power),
            created: listed.and_then(|listed| listed.created.clone()),
        }
    }

    /// Now on the sleep-counting clock, as the pass gave it.
    fn now(&self) -> Duration {
        self.paced.as_ref().map_or(Duration::ZERO, |room| room.now)
    }

    /// Now on the ledger's wall clock.
    fn now_ms(&self) -> u64 {
        (self.wall)()
    }

    fn excusing(&self) -> bool {
        self.paced.as_ref().is_some_and(|room| room.ready.is_ok())
    }

    /// [`new`](Self::new) with the records read from `store` now, the lock let go after.
    pub fn read(
        vims: Option<Arc<dyn Vims>>,
        state: Arc<VimsState>,
        store: &'a Mutex<Store>,
        guard: &'a dyn Guard,
        tracker: &'a dyn Tracker,
        scope: Scope,
    ) -> Result<Self, StoreError> {
        let runs = store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .host_runs(&scope.repo)?;
        Ok(Self::new(vims, state, store, guard, tracker, scope, runs))
    }

    fn client(&self) -> Result<&dyn Vims, WorkerError> {
        self.vims.as_deref().ok_or_else(|| {
            WorkerError::Unreachable(
                "this machine holds no Vims token, so Vims is not called".into(),
            )
        })
    }

    /// The records, locked: read where they are, never copied whole.
    fn snapshot(&self) -> MutexGuard<'_, Vec<HostRun>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first workspace the newest record of each run holds, with its run, that `pick`
    /// matches. Only the match is copied out of the snapshot.
    fn find_held(
        &self,
        pick: impl Fn(&RunId, &VimsWorkspace) -> bool,
    ) -> Option<(RunId, VimsWorkspace)> {
        Self::workspaces_of(&self.snapshot())
            .find(|(run, w)| pick(run, w))
            .map(|(run, w)| (run.clone(), w.clone()))
    }

    fn workspaces_of(records: &[HostRun]) -> impl Iterator<Item = (&RunId, &VimsWorkspace)> {
        records.iter().flat_map(|host| {
            let HostRunBody::Vims(vims) = &host.body;
            vims.workspaces.iter().map(move |w| (&host.run, w))
        })
    }

    /// Whether the newest record of any run holds a workspace that `pick` matches.
    fn any_held(&self, pick: impl Fn(&RunId, &VimsWorkspace) -> bool) -> bool {
        Self::workspaces_of(&self.snapshot()).any(|(run, w)| pick(run, w))
    }

    /// The workspace of `role` of `run`, in the newest record.
    fn entry(&self, run: &RunId, role: Role) -> Option<VimsWorkspace> {
        self.find_held(|held, w| held == run && w.role == role)
            .map(|(_, w)| w)
    }

    /// The run and workspace entry whose Foundry id is `id`.
    fn located(&self, id: WorkspaceId) -> Option<(RunId, VimsWorkspace)> {
        self.find_held(|run, w| workspace_id(run, w.role) == id)
    }

    /// Whether `id` is a workspace this worker holds.
    pub fn owns_workspace(&self, id: WorkspaceId) -> bool {
        self.any_held(|run, w| workspace_id(run, w.role) == id)
    }

    /// Whether `id` is the setup terminal of a workspace this worker holds.
    pub fn owns_terminal(&self, id: TerminalId) -> bool {
        self.any_held(|run, w| setup_terminal(run, w.role) == id)
    }

    /// Whether `id` is the session of a workspace this worker holds.
    pub fn owns_session(&self, id: SessionId) -> bool {
        self.any_held(|run, w| session_id(run, w.role) == id)
    }

    /// Writes the record of `run` after `change`, as this machine at its next factory version,
    /// under the generation the guard answers. The record starts from this generation's own, or
    /// else the newest of the run's, so a new holder carries what the old one wrote. A write
    /// that fails is a failure and the caller sends nothing. The store is locked only for the
    /// write itself.
    fn write(
        &self,
        run: &RunId,
        change: impl FnOnce(&mut VimsRun),
    ) -> Result<VimsRun, WorkerError> {
        let generation = self.lease_held()?;
        self.memo().running.clear();
        let mut runs = self.snapshot();
        let mut body = match runs.iter().find(|host| host.run == *run) {
            Some(host) => {
                let HostRunBody::Vims(vims) = &host.body;
                vims.clone()
            }
            None => VimsRun {
                placed_by: Some(self.scope.me),
                ..VimsRun::default()
            },
        };
        change(&mut body);
        let host = HostRun {
            run: run.clone(),
            generation,
            body: HostRunBody::Vims(body.clone()),
        };
        {
            let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            match store
                .write_own_factory(self.scope.me, FactoryBody::HostRun(host.clone()))
                .map_err(|e| from_store(&e))?
                .1
            {
                Applied::Stored => {}
                other => {
                    return Err(WorkerError::Failed(format!(
                        "the host_run record was not stored: {other:?}"
                    )));
                }
            }
        }
        match runs.iter_mut().find(|held| held.run == *run) {
            Some(held) => *held = host,
            None => runs.push(host),
        }
        Ok(body)
    }

    /// [`write`](Self::write) with `change` applied to the workspace of `role`, which answers as
    /// written.
    fn write_entry(
        &self,
        run: &RunId,
        role: Role,
        change: impl FnOnce(&mut VimsWorkspace),
    ) -> Result<VimsWorkspace, WorkerError> {
        let body = self.write(run, |vims| {
            if let Some(entry) = vims.workspaces.iter_mut().find(|w| w.role == role) {
                change(entry);
            }
        })?;
        body.workspaces
            .into_iter()
            .find(|w| w.role == role)
            .ok_or_else(|| {
                WorkerError::Failed(format!("the record of {run} holds no {role} workspace"))
            })
    }

    fn op_for(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        key: &str,
    ) -> Result<Option<String>, VimsError> {
        Ok(self.look(vims, workspace, key)?.taken())
    }

    fn look(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        key: &str,
    ) -> Result<Looked, VimsError> {
        if self.state.op(workspace, key).is_none() && self.memo().untaken.contains(key) {
            return Ok(Looked::Never);
        }
        let found = look_by_key(vims, &self.state, workspace, key)?;
        if matches!(found, Looked::Never) {
            self.memo().untaken.insert(key.to_owned());
        }
        Ok(found)
    }

    fn follow_create(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        from: u32,
    ) -> Result<Followed, VimsError> {
        self.follow(vims, run, role, &Step::Create, from)
    }

    fn follow(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        step: &Step,
        from: u32,
    ) -> Result<Followed, VimsError> {
        let workspace = workspace_id(run, role);
        let mut attempt = from;
        loop {
            let key = key(run, role, step, attempt);
            match self.look(vims, workspace, &key)? {
                Looked::Never => return Ok(Followed::Never(attempt)),
                Looked::Taken { id, workspace } => {
                    return Ok(Followed::Taken {
                        attempt,
                        id,
                        workspace,
                    });
                }
                Looked::Refused(refusal) => match retry(step, attempt, &refusal) {
                    Retry::Again => attempt += 1,
                    Retry::Fail(_) => return Ok(Followed::Refused { attempt, refusal }),
                },
            }
        }
    }

    fn create_from(&self, run: &RunId, role: Role) -> u32 {
        self.entry(run, role)
            .and_then(|held| held.attempts.get(&Step::Create.to_string()).copied())
            .unwrap_or(1)
    }

    fn followed(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        from: u32,
    ) -> Result<Followed, WorkerError> {
        self.follow_create(vims, run, role, from).map_err(|error| {
            WorkerError::Unreachable(format!(
                "looking up the create of the {role} workspace: {}",
                said(&error)
            ))
        })
    }

    fn adopt(
        &self,
        vims: &dyn Vims,
        operation: &str,
        named: Option<String>,
    ) -> Result<(Option<String>, Option<String>), Unfinished> {
        let workspace = match named {
            Some(named) => Some(named),
            None => {
                vims.operation(operation)
                    .map_err(|e| {
                        WorkerError::Unreachable(format!(
                            "reading the create Vims took: {}",
                            said(&e)
                        ))
                    })
                    .map_err(Unfinished::Own)?
                    .workspace
            }
        };
        let Some(workspace) = workspace else {
            return Ok((None, None));
        };
        let source = source_of(vims, &workspace)?;
        Ok((Some(workspace), Some(source)))
    }

    fn template_path(&self, vims: &dyn Vims, name: &str) -> Result<String, WorkerError> {
        let template = vims
            .template(name)
            .map_err(|error| from_vims("reading the Vims template", &error))?;
        self.path_in(&template).ok_or_else(|| {
            WorkerError::Failed(format!(
                "the Vims template {name} has no source for {}",
                self.scope.repo
            ))
        })
    }

    fn memo(&self) -> MutexGuard<'_, Memo> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A call that changes something is about to be sent under `key`: what this pass has counted
    /// is no longer so, and the key is no longer known untaken.
    fn sending(&self, key: &str) {
        let mut memo = self.memo();
        memo.untaken.remove(key);
        memo.running.clear();
    }

    /// The checkout path of the project's repo in `template`: that of the source that names it,
    /// by [`rules::repo_source`]. A source that names no repo is not the checkout.
    fn path_in(&self, template: &Template) -> Option<String> {
        rules::repo_source(template, &self.scope.repo)
            .map(|source| source.path.trim_start_matches('/').to_owned())
    }

    /// The template the project's workspaces are made from: its source key and the path of the
    /// checkout of the project's repo.
    fn template(&self, vims: &dyn Vims) -> Result<Chosen, WorkerError> {
        let name = self.scope.options.template().ok_or_else(|| {
            WorkerError::Failed("the project's host settings name no Vims template".into())
        })?;
        self.chosen(vims, name)
    }

    /// The template `name`: its source key and the path of the checkout of the project's repo.
    fn chosen(&self, vims: &dyn Vims, name: &str) -> Result<Chosen, WorkerError> {
        let template = vims
            .template(name)
            .map_err(|error| from_vims("reading the Vims template", &error))?;
        if template.retired {
            return Err(WorkerError::Failed(format!(
                "the Vims template {name} is retired"
            )));
        }
        let source = template.source_key.clone().ok_or_else(|| {
            WorkerError::Failed(format!("the Vims template {name} gives no source key"))
        })?;
        let path = self.path_in(&template).ok_or_else(|| {
            WorkerError::Failed(format!(
                "the Vims template {name} has no source for {}",
                self.scope.repo
            ))
        })?;
        Ok(Chosen { source, path })
    }

    /// The checkout's path for `workspace`: as it was read when the workspace was made, or else
    /// read again from the template, which needs only its source path for the repo: a retired
    /// template, or one whose build moved, still has the path of a workspace already made. A
    /// template that cannot be read waits; one that no longer names the repo fails the setup
    /// (`Ok(Err(why))`).
    fn checkout_path(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
    ) -> Result<Result<String, String>, WorkerError> {
        if let Some(path) = self.state.checkout(workspace) {
            return Ok(Ok(path));
        }
        let name = self.scope.options.template().ok_or_else(|| {
            WorkerError::Failed("the project's host settings name no Vims template".into())
        })?;
        let template = match vims.template(name) {
            Ok(template) => template,
            // A refusal is Vims's answer: the setup fails with it. No answer waits.
            Err(error @ VimsError::Refused { .. }) => {
                return Ok(Err(format!(
                    "the Vims template {name} could not be read for its checkout path: {}",
                    said(&error)
                )));
            }
            Err(error) => {
                return Err(WorkerError::Unreachable(format!(
                    "reading the Vims template for its checkout path: {}",
                    said(&error)
                )));
            }
        };
        Ok(match self.path_in(&template) {
            Some(path) => {
                self.state.keep_checkout(workspace, &path);
                Ok(path)
            }
            None => Err(format!(
                "the Vims template {name} no longer has a source for {}",
                self.scope.repo
            )),
        })
    }

    /// The head the setup checks out and the commands of the setup: fetch, checkout, then the
    /// `provision` of the config at that head, read through `gh api`. The file is read here and
    /// not with `config::read_at`, which cannot tell a file that is missing (no provision) from
    /// one that does not load (a failure).
    fn setup(&self, shape: &Shape<'_>) -> Result<(String, Vec<String>), WorkerError> {
        let repo = &self.scope.repo;
        let head = self
            .tracker
            .branch_tip(repo, shape.fetch)
            .map_err(|e| from_tracker(&format!("reading the head of {}", shape.fetch), &e))?;
        let provision = match self.tracker.file_at(repo, config::PATH, &head) {
            Ok(file) => {
                config::parse(&file)
                    .map_err(|errors| {
                        WorkerError::Failed(format!(
                            "the {} on {} does not load: {}",
                            config::PATH,
                            shape.fetch,
                            text::for_comment(&errors.to_string())
                        ))
                    })?
                    .provision
            }
            Err(TrackerError::NotFound { .. }) => Vec::new(),
            Err(error) => {
                return Err(from_tracker(
                    &format!("reading the {} on {}", config::PATH, shape.fetch),
                    &error,
                ));
            }
        };
        let mut setup = vec![
            fetch_command(shape.fetch),
            checkout_command(shape.branch, &head, shape.existing),
        ];
        setup.extend(provision);
        Ok((head, setup))
    }

    /// Sends `step` at `attempt` under its key, and answers what Vims said. Only a call that
    /// cannot be made at all is an error here.
    fn send_step(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        attempt: u32,
    ) -> Result<Sent, WorkerError> {
        if is_gate(entry.role) && *step == Step::Create {
            let workspace = workspace_id(run, entry.role);
            if self.held_for_fleet(workspace, run, false).is_some() {
                return Ok(Sent::Held);
            }
            if self.state.has_refusal(workspace) {
                self.state.caught_up(workspace);
            } else {
                self.state.clear_wait(workspace, self.now_ms());
            }
        }
        let key = key(run, entry.role, step, attempt);
        self.sending(&key);
        if *step == Step::Create {
            if entry.source.is_empty() {
                return Err(WorkerError::Failed(format!(
                    "the record of {run} holds no source key to make its {} workspace from",
                    entry.role
                )));
            }
            // Open on purpose for a build workspace (a new branch, an existing branch, a
            // resume): it runs the run's own Claude Code session, which needs the network, and
            // P2c's "How a run maps" makes it with `vims new <source key>` and no egress flag.
            // Only the gate's workspace is closed (V6): pull request code runs in it.
            let egress = if is_gate(entry.role) {
                Egress::Closed
            } else {
                Egress::Open
            };
            self.mark_sent(run, entry.role, &key)?;
            return Ok(Sent::Answer(vims.new_workspace(
                &entry.source,
                egress,
                &key,
            )));
        }
        if matches!(step, Step::Grant | Step::Ungrant) {
            return self.send_grant(vims, run, entry, step, &key);
        }
        let command = command_of(entry, step).ok_or_else(|| {
            WorkerError::Failed(format!(
                "the record of {run} has no command for step {step}"
            ))
        })?;
        let workspace = entry.vims_id.as_deref().ok_or_else(|| {
            WorkerError::Failed(format!(
                "the record of {run} holds no Vims id for step {step}"
            ))
        })?;
        let id = workspace_id(run, entry.role);
        // A gate's path is the one recorded with its key, never the template's now; a build's
        // is read from its template.
        let cwd = if is_gate(entry.role) {
            match entry.gate_path.clone() {
                Some(path) => path,
                None => {
                    self.cannot(id, entry.role, step, GATE_RECORD_INCOMPLETE);
                    return Ok(Sent::Settled);
                }
            }
        } else {
            match self.checkout_path(vims, id)? {
                Ok(cwd) => cwd,
                Err(why) => {
                    self.cannot(id, entry.role, step, &text::for_comment(&why));
                    return Ok(Sent::Settled);
                }
            }
        };
        let exec = Exec::shell(command).cwd(cwd).timeout(Some(COMMAND_SECONDS));
        self.mark_sent(run, entry.role, &key)?;
        Ok(Sent::Answer(vims.exec(workspace, &exec, &key)))
    }

    fn mark_sent(&self, run: &RunId, role: Role, key: &str) -> Result<(), WorkerError> {
        let generation = self.lease_held()?;
        self.state
            .mark_sent(workspace_id(run, role), key, generation);
        Ok(())
    }

    pub(super) fn lease_held(&self) -> Result<u64, WorkerError> {
        self.guard
            .check()
            .map_err(|lost| WorkerError::Failed(lost.to_string()))
    }

    /// What follows a send of `step` at `attempt`. An answer is kept by its key, and a create's
    /// answer gives the workspace's Vims id for the record, the one of this attempt. A refusal
    /// is settled by [`retry`]. A call with no answer waits: the next pass looks it up by its
    /// key, and sends it again, under the same key, only when Vims never took it.
    fn sent(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        attempt: u32,
        sent: Sent,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let answer = match sent {
            Sent::Answer(answer) => answer,
            Sent::Change(answer) => {
                self.grant_sent(workspace, entry.role, step, attempt, run, answer);
                return Ok(());
            }
            Sent::Settled | Sent::Held => return Ok(()),
        };
        match answer {
            Ok(operation) => {
                self.state.keep_op(
                    workspace,
                    &key(run, entry.role, step, attempt),
                    &operation.id,
                );
                if *step == Step::Create {
                    self.state.clear_wait(workspace, self.now_ms());
                    self.state.create_settled(workspace);
                }
                if *step == Step::Create
                    && let Some(vims_id) = operation.workspace
                {
                    self.write_entry(run, entry.role, |e| e.vims_id = Some(vims_id))?;
                }
            }
            Err(VimsError::Refused { refusal, .. }) => match retry(step, attempt, &refusal) {
                Retry::Again => {
                    self.state.create_settled(workspace);
                    self.next_attempt(run, entry.role, step, attempt)?;
                    self.refusal_waits(workspace, run, &refusal);
                }
                Retry::Fail(output) => self.cannot(workspace, entry.role, step, &output),
            },
            Err(_) => {
                // No answer: Vims may have taken the create, so this pass counts it as running.
                if *step == Step::Create {
                    self.state.unanswered(workspace, run, Unanswered::Create);
                }
            }
        }
        Ok(())
    }

    /// Moves `step` to the attempt after `attempt`, for the next pass to send. Only a create
    /// refused for a limit comes here, and a refusal made no workspace, so the record's Vims id
    /// is none and stays none.
    fn next_attempt(
        &self,
        run: &RunId,
        role: Role,
        step: &Step,
        attempt: u32,
    ) -> Result<VimsWorkspace, WorkerError> {
        let name = step.to_string();
        self.write_entry(run, role, |e| {
            e.attempts.insert(name, attempt + 1);
        })
    }

    /// The step after `at`, written then sent, or the end of the setup. `vims_id` is the
    /// workspace's as the finished create's operation names it, which replaces the record's.
    fn next(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        at: usize,
        vims_id: Option<String>,
    ) -> Result<(), WorkerError> {
        let steps = steps_of(entry);
        let workspace = workspace_id(run, entry.role);
        let Some(next) = steps.get(at + 1) else {
            self.state.set_setup(workspace, SetupState::Done);
            return Ok(());
        };
        if is_gate(entry.role) && *next == Step::Grant {
            if self.held_for_fleet(workspace, run, true).is_some() {
                return Ok(());
            }
            self.state.clear_wait(workspace, self.now_ms());
        }
        let name = next.to_string();
        let before = entry
            .attempts
            .get(&steps[at].to_string())
            .map(|attempt| key(run, entry.role, &steps[at], *attempt));
        let mut written = self.write_entry(run, entry.role, |e| {
            if vims_id.is_some() {
                e.vims_id = vims_id;
            }
            e.attempts.insert(name, 1);
        })?;
        let generation = self.lease_held()?;
        let next_key = key(run, written.role, next, 1);
        if !matches!(next, Step::Grant | Step::Ungrant)
            && (matches!(steps[at], Step::Grant | Step::Ungrant)
                || before
                    .is_some_and(|before| !self.state.was_sent(workspace, &before, generation)))
        {
            match self.op_for(vims, workspace, &next_key) {
                Ok(None) => written = self.sent_after_rederived(run, written)?,
                Ok(Some(_)) => {
                    self.foreign_setup(workspace, &written, next, &next_key, generation);
                    return Ok(());
                }
                Err(error) => {
                    return Err(from_vims(&format!("looking up the {next} step"), &error));
                }
            }
        }
        let sent = self.send_step(vims, run, &written, next, 1)?;
        self.sent(run, &written, next, 1, sent)?;
        // A grant, or its removal, that Vims answered with nothing to wait on is done: the
        // step after it is sent now.
        if matches!(next, Step::Grant | Step::Ungrant)
            && self
                .state
                .is_done(workspace, &key(run, written.role, next, 1))
        {
            return self.next(vims, run, &written, at + 1, None);
        }
        Ok(())
    }

    fn found_entry(&self, role: Role, attempt: u32, vims_id: Option<String>) -> VimsWorkspace {
        VimsWorkspace {
            role,
            source: String::new(),
            commit: String::new(),
            setup: Vec::new(),
            attempts: BTreeMap::from([(Step::Create.to_string(), attempt)]),
            vims_id,
            session: None,
            model: None,
            effort: None,
            launch: None,
            sleep_starts: Default::default(),
            gate_source: None,
            provisions: None,
            gate_path: None,
            grant_connection: None,
            rederived: false,
            vcpu: self.machine_vcpu(role),
        }
    }

    fn own_gate_source(&self, role: Role, source: &str) -> Option<String> {
        (!is_gate(role) && !source.is_empty() && self.scope.options.gate_template().is_none())
            .then(|| source.to_owned())
    }

    fn path_now(&self, vims: &dyn Vims, role: Role) -> Result<String, WorkerError> {
        let template = self.scope.options.template();
        let name = if is_gate(role) {
            self.scope.options.gate_template().or(template)
        } else {
            template
        };
        let name = name.ok_or_else(|| {
            WorkerError::Failed("the project's host settings name no Vims template".into())
        })?;
        self.template_path(vims, name)
    }

    fn after_found(
        &self,
        id: WorkspaceId,
        role: Role,
        done: Result<(), Unfinished>,
    ) -> Result<WorkspaceId, WorkerError> {
        self.settle_found(id, role, done).map(|()| id)
    }

    fn settle_found(
        &self,
        id: WorkspaceId,
        role: Role,
        done: Result<(), Unfinished>,
    ) -> Result<(), WorkerError> {
        match done {
            Ok(()) => Ok(()),
            Err(Unfinished::Gone(why)) => {
                self.state.set_setup(
                    id,
                    SetupState::Unknown {
                        reason: text::for_comment(&why),
                    },
                );
                Ok(())
            }
            Err(Unfinished::Own(WorkerError::Failed(why))) => {
                self.cannot(id, role, &Step::Create, &text::for_comment(&why));
                Ok(())
            }
            Err(Unfinished::Own(other) | Unfinished::Halted(other)) => Err(other),
        }
    }

    fn complete_gate(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let role = entry.role;
        let from = entry.attempts[&Step::Create.to_string()];
        let followed = self.followed(vims, run, role, from)?;
        if !matches!(followed, Followed::Taken { .. }) {
            return Err(no_longer_shown(run, role));
        }
        let commands = gate_commands(entry).to_vec();
        let done = self
            .gate_rest(vims, run, role, &entry.commit, &commands, &followed)
            .map(drop);
        self.settle_found(workspace_id(run, role), role, done)
    }

    fn held<T>(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        result: Result<T, WorkerError>,
    ) -> Result<T, WorkerError> {
        result.inspect_err(|error| {
            let reason = error.clone().into_reason();
            let changed =
                self.state
                    .hold(workspace, run, &reason, self.now(), self.now_ms(), false);
            if changed {
                tracing::warn!("factory: the create of {run} cannot go ahead: {reason}");
            }
        })
    }

    fn create_found(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        shape: &Shape<'_>,
        followed: Followed,
    ) -> Result<WorkspaceId, WorkerError> {
        let id = workspace_id(run, role);
        let attempt = followed.attempt();
        if let Followed::Taken {
            id: operation,
            workspace,
            ..
        } = &followed
        {
            self.state.clear_wait(id, self.now_ms());
            self.write(run, |vims| {
                if !vims.workspaces.iter().any(|w| w.role == role) {
                    vims.workspaces
                        .push(self.found_entry(role, attempt, workspace.clone()));
                }
            })?;
            self.state.create_settled(id);
            let done = self.complete_found(vims, run, role, shape, operation, workspace.clone());
            return self.after_found(id, role, done);
        }
        let (commit, setup) = self.held(id, run, self.setup(shape))?;
        let chosen = self.held(id, run, self.template(vims))?;
        let gate = match self.scope.options.gate_template() {
            Some(name) => self.held(id, run, self.chosen(vims, name))?,
            None => Chosen {
                source: chosen.source.clone(),
                path: chosen.path.clone(),
            },
        };
        let entry = VimsWorkspace {
            commit,
            setup,
            source: chosen.source,
            gate_source: Some(gate.source),
            gate_path: Some(gate.path),
            ..self.found_entry(role, attempt, None)
        };
        let written = self.write(run, |vims| vims.workspaces.push(entry));
        self.held(id, run, written)?;
        self.state.clear_wait(id, self.now_ms());
        self.state.keep_checkout(id, &chosen.path);
        if let Followed::Refused { refusal, .. } = followed {
            self.cannot(
                id,
                role,
                &Step::Create,
                &text::for_comment(&format!("Vims refused it: {refusal}")),
            );
        }
        Ok(id)
    }

    fn complete_found(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        shape: &Shape<'_>,
        operation: &str,
        named: Option<String>,
    ) -> Result<(), Unfinished> {
        let id = workspace_id(run, role);
        let (vims_id, shown) = self.adopt(vims, operation, named)?;
        let source = shown.unwrap_or_default();
        self.write_entry(run, role, |e| {
            if vims_id.is_some() {
                e.vims_id = vims_id;
            }
            e.source = source.clone();
        })
        .map_err(Unfinished::Halted)?;
        let (commit, setup) = self.setup(shape).map_err(Unfinished::Own)?;
        let path = match self.scope.options.gate_template() {
            Some(_) => None,
            None => Some(self.path_now(vims, role).map_err(Unfinished::Own)?),
        };
        let gate_source = self.own_gate_source(role, &source);
        self.write_entry(run, role, |e| {
            e.commit = commit;
            e.setup = setup;
            e.gate_source = gate_source;
            e.gate_path = path.clone();
            e.rederived = true;
        })
        .map_err(Unfinished::Halted)?;
        if let Some(path) = path {
            self.state.keep_checkout(id, &path);
        }
        Ok(())
    }

    /// Makes the workspace of a gate: a fresh one, closed, from the key the round's record holds
    /// for its gates, at the commit the gate checks out. Everything that can be refused is
    /// refused before the record is written or anything is sent: a name that is not a gate's
    /// at a full commit, commands that are not the default branch's `provision` then `gate` as
    /// they stand now, a round with no gate key (a build a takeover adopted), and no GitHub
    /// connection to grant. The setup's other steps are [`advance`](Worker::advance)'s.
    fn create_gate(
        &self,
        run: &RunId,
        role: Role,
        request: &CreateWorkspace,
    ) -> Result<WorkspaceId, WorkerError> {
        let refuse = |why: &str| Err(WorkerError::Failed(why.to_owned()));
        let Checkout::Commit { sha } = &request.checkout else {
            return refuse("a gate workspace is made at a commit");
        };
        if !text::is_commit_id(sha) {
            return refuse("a gate workspace is made at a full commit id");
        }
        let Setup::Commands {
            commands,
            limit_secs,
        } = &request.setup
        else {
            return refuse("a gate workspace is set up with the coordinator's commands");
        };
        if *limit_secs != COMMAND_SECONDS {
            return refuse("a gate's commands are stopped after the limit the Vims worker holds");
        }
        let vims = self.client()?;
        let followed = self.followed(vims, run, role, self.create_from(run, role))?;
        let id = workspace_id(run, role);
        if !matches!(followed, Followed::Taken { .. }) && self.entry(run, role).is_some() {
            return Err(no_longer_shown(run, role));
        }
        if let Followed::Taken {
            attempt, workspace, ..
        } = &followed
        {
            let setup = gate_setup(sha, commands);
            self.write(run, |vims| {
                if !vims.workspaces.iter().any(|w| w.role == role) {
                    vims.workspaces.push(VimsWorkspace {
                        commit: sha.clone(),
                        setup,
                        ..self.found_entry(role, *attempt, workspace.clone())
                    });
                }
            })?;
            self.state.create_settled(id);
            let done = self.gate_rest(vims, run, role, sha, commands, &followed);
            return self.after_found(id, role, done.map(drop));
        }
        self.gate_rest(vims, run, role, sha, commands, &followed)
            .map_err(Unfinished::into_worker)?;
        Ok(id)
    }

    fn gate_rest(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        role: Role,
        sha: &str,
        commands: &[String],
        followed: &Followed,
    ) -> Result<WorkspaceId, Unfinished> {
        let refuse = |why: &str| Err(Unfinished::Own(WorkerError::Failed(why.to_owned())));
        // The newest round's own key and path: neither on an entry a takeover adopted from `vims
        // show`, or on one a build from before them wrote.
        let round = self
            .snapshot()
            .iter()
            .find(|host| host.run == *run)
            .and_then(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                round_at(vims).map(|at| {
                    let round = &vims.workspaces[at];
                    (round.gate_source.clone(), round.gate_path.clone())
                })
            });
        let adopted = match followed {
            Followed::Taken {
                id: operation,
                workspace,
                ..
            } => Some(self.adopt(vims, operation, workspace.clone())?),
            Followed::Never(_) | Followed::Refused { .. } => None,
        };
        let (source, path) = match &adopted {
            Some((_, shown)) => {
                let path = match round.as_ref().and_then(|(_, path)| path.clone()) {
                    Some(path) => path,
                    None => self.path_now(vims, role).map_err(Unfinished::Own)?,
                };
                (shown.clone().unwrap_or_default(), path)
            }
            None => {
                let Some((Some(source), Some(path))) = round else {
                    return refuse("the round holds no source key and checkout path for its gate");
                };
                (source, path)
            }
        };
        let attempt = followed.attempt();
        let repo = &self.scope.repo;
        let branch = self
            .tracker
            .default_branch(repo)
            .map_err(|e| from_tracker("reading the default branch", &e))
            .map_err(Unfinished::Own)?;
        let tip = self
            .tracker
            .branch_tip(repo, &branch)
            .map_err(|e| from_tracker(&format!("reading the head of {branch}"), &e))
            .map_err(Unfinished::Own)?;
        let read = config::read_at(self.tracker, repo, &branch, &tip)
            .map_err(|e| from_tracker(&format!("reading the {} on {branch}", config::PATH), &e))
            .map_err(Unfinished::Own)?;
        let config = read
            .map_err(|why| WorkerError::Failed(text::for_comment(&why)))
            .map_err(Unfinished::Own)?;
        let Some(provisions) = vims_gate::provisions(commands, &config) else {
            return refuse("the gate's commands are not the default branch's provision then gate");
        };
        let connections = vims
            .connections()
            .map_err(|e| from_vims("reading the Vims connections", &e))
            .map_err(Unfinished::Own)?;
        // Chosen once: the grant and its removal both name this connection, whatever the list
        // says later.
        let Some(connection) = vims_gate::github_connection(&connections) else {
            return refuse(&format!("the gate could not run: {NO_CONNECTION}"));
        };
        let setup = gate_setup(sha, commands);
        let entry = VimsWorkspace {
            source: source.clone(),
            commit: sha.to_owned(),
            setup,
            provisions: Some(provisions),
            gate_path: Some(path.clone()),
            grant_connection: Some(connection.id.clone()),
            rederived: matches!(followed, Followed::Taken { .. }),
            ..self.found_entry(
                role,
                attempt,
                adopted.as_ref().and_then(|(vims_id, _)| vims_id.clone()),
            )
        };
        let id = workspace_id(run, role);
        let shown = adopted.as_ref().and_then(|(_, shown)| shown.clone());
        self.write(run, |vims| {
            if let Some(source) = &shown {
                fill_round(vims, source, Some(&path));
            }
            match vims.workspaces.iter_mut().find(|w| w.role == role) {
                Some(held) => *held = entry.clone(),
                None => vims.workspaces.push(entry.clone()),
            }
        })
        .map_err(Unfinished::Halted)?;
        match followed {
            Followed::Never(1) => {
                let sent = self
                    .send_step(vims, run, &entry, &Step::Create, 1)
                    .map_err(Unfinished::Halted)?;
                self.sent(run, &entry, &Step::Create, 1, sent)
                    .map_err(Unfinished::Halted)?;
            }
            Followed::Never(_) => {}
            Followed::Taken { .. } => self.state.create_settled(id),
            Followed::Refused { refusal, .. } => self.cannot(
                id,
                role,
                &Step::Create,
                &text::for_comment(&format!("Vims refused it: {refusal}")),
            ),
        }
        Ok(id)
    }

    fn fleet_behind_gates(&self) -> Option<String> {
        let store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let behind = store.fleet_behind(self.scope.me, HOST_GATES_SINCE);
        match behind {
            Ok(None) => None,
            Ok(Some((machine, Some(speaks)))) => Some(format!(
                "no gate is made while machine {machine} speaks protocol {speaks}, below \
                 {HOST_GATES_SINCE}"
            )),
            Ok(Some((machine, None))) => Some(format!(
                "no gate is made while the protocol of machine {machine} is not known"
            )),
            Err(error) => Some(format!(
                "no gate is made while the protocols of the machine list cannot be read: {error}"
            )),
        }
    }

    fn held_for_fleet(&self, workspace: WorkspaceId, run: &RunId, made: bool) -> Option<String> {
        let why = self.fleet_behind_gates()?;
        self.state.hold_behind(
            workspace,
            run,
            &why,
            self.now(),
            self.now_ms(),
            !made && self.excusing(),
        );
        Some(why)
    }

    /// Sends the grant, or its removal, on the connection the gate's create recorded: the first
    /// GitHub connection Vims gave then. With none recorded the gate could not run.
    fn send_grant(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        key: &str,
    ) -> Result<Sent, WorkerError> {
        let id = workspace_id(run, entry.role);
        let workspace = entry.vims_id.as_deref().ok_or_else(|| {
            WorkerError::Failed(format!(
                "the record of {run} holds no Vims id for step {step}"
            ))
        })?;
        // The connection the gate's create recorded, never one looked for afresh: with none, the
        // gate could not run, and nothing is checked out.
        let Some(connection) = entry.grant_connection.as_deref() else {
            self.cannot(id, entry.role, step, NO_RECORDED_CONNECTION);
            return Ok(Sent::Settled);
        };
        let turn = vims_gate::GRANT_TURN;
        self.mark_sent(run, entry.role, key)?;
        Ok(Sent::Change(if *step == Step::Grant {
            vims.grant(workspace, turn, connection, vims_gate::GRANT_FOR, key)
        } else {
            vims.ungrant(workspace, turn, connection, key)
        }))
    }

    /// What Vims answered to a grant or its removal: done when it says nothing to wait on or its
    /// operation has finished, waited on while that runs, and a gate that could not run when it
    /// refused, failed, or answered with the workspace, which says nothing of the grant.
    fn grant_sent(
        &self,
        workspace: WorkspaceId,
        role: Role,
        step: &Step,
        attempt: u32,
        run: &RunId,
        answer: Result<Change, VimsError>,
    ) {
        let key = key(run, role, step, attempt);
        match answer {
            Ok(Change::Done) => self.state.mark_done(workspace, &key),
            Ok(Change::Operation(operation)) => {
                self.state.keep_op(workspace, &key, &operation.id);
                self.grant_read(workspace, role, step, &key, &operation);
            }
            Ok(Change::Workspace(_)) => self.cannot(
                workspace,
                role,
                step,
                if *step == Step::Grant {
                    "Vims answered with the workspace, which does not say the grant was made"
                } else {
                    "Vims answered with the workspace, which does not say the grant is gone"
                },
            ),
            Err(VimsError::Refused { refusal, .. }) => self.cannot(
                workspace,
                role,
                step,
                &text::for_comment(&format!("Vims refused it: {refusal}")),
            ),
            // No answer: the next pass finds it by its key.
            Err(_) => {}
        }
    }

    /// The grant step's operation as read: done once it has finished.
    fn grant_read(
        &self,
        workspace: WorkspaceId,
        role: Role,
        step: &Step,
        key: &str,
        operation: &Operation,
    ) {
        match &operation.state {
            OpState::Finished => self.state.mark_done(workspace, key),
            OpState::Running | OpState::Refused | OpState::Other(_) => {}
            OpState::Failed | OpState::Cancelled => self.cannot(
                workspace,
                role,
                step,
                &text::for_comment(&format!(
                    "its operation ended {:?} ({})",
                    operation.state,
                    operation.error.as_deref().unwrap_or("no error given")
                )),
            ),
        }
    }

    /// The grant or its removal under way: sent when Vims never took it, else its operation
    /// read, and the step after it sent once it is done. A key whose operation cannot be read
    /// is sent again under the same key, which Vims answers with what it first answered.
    fn grant_step(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        at: usize,
        step: &Step,
        attempt: u32,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let key = key(run, entry.role, step, attempt);
        if !self.state.is_done(workspace, &key) {
            let found = match self.op_for(vims, workspace, &key) {
                Ok(found) => found,
                Err(VimsError::Unknown { .. }) => None,
                Err(error) => {
                    return Err(from_vims(&format!("looking up the {step} step"), &error));
                }
            };
            match found {
                None => {
                    let sent = self.send_step(vims, run, entry, step, attempt)?;
                    self.sent(run, entry, step, attempt, sent)?;
                }
                Some(operation) => match vims.operation(&operation) {
                    Ok(shown) => self.grant_read(workspace, entry.role, step, &key, &shown),
                    Err(VimsError::Refused { refusal, .. }) if refusal.is_not_found() => {
                        self.cannot(
                            workspace,
                            entry.role,
                            step,
                            "Vims no longer knows the operation",
                        );
                    }
                    Err(error) => {
                        return Err(from_vims(&format!("reading the {step} step"), &error));
                    }
                },
            }
        }
        if self.state.is_done(workspace, &key) {
            return self.next(vims, run, entry, at, None);
        }
        Ok(())
    }

    /// The setup of the workspace ended without running its commands, with `why`: a build's
    /// fails with it, and a gate is one that could not run, never one that failed.
    fn cannot(&self, workspace: WorkspaceId, role: Role, step: &Step, why: &str) {
        let setup = if is_gate(role) {
            SetupState::CouldNotRun {
                reason: format!("the {step} step of the {role} workspace could not be done: {why}"),
            }
        } else {
            SetupState::Failed {
                code: None,
                output: why.to_owned(),
            }
        };
        self.state.set_setup(workspace, setup);
    }

    /// What `operation`, which ended `step` of `workspace` with `code`, printed: its logs once a
    /// read answers. A read with no answer leaves the failure unsettled, `None`, for the next
    /// pass to read them again; after [`LOG_READS`] such passes it settles without them. The one
    /// rule for a build's setup and a gate's (#702).
    fn printed(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        step: &Step,
        operation: &str,
        code: i32,
    ) -> Option<Printed> {
        let printed = match vims.operation_logs(operation) {
            Ok(logs) => Printed::Logs(text::for_comment(&logs)),
            Err(error) => {
                let reads = self
                    .state
                    .logs_unread(workspace, operation, code, self.pass);
                tracing::warn!(
                    "factory: the logs of the failed {step} step could not be read ({reads} of {LOG_READS} passes): {}",
                    said(&error)
                );
                if reads < LOG_READS {
                    return None;
                }
                Printed::Unread(format!(
                    "the output of the {step} step could not be read in {LOG_READS} passes"
                ))
            }
        };
        self.state.logs_settled(workspace);
        Some(printed)
    }

    /// `step` ended with a command that ran and failed: a result, kept and never run again. Its
    /// output is its logs through P2's comment rule; with none to read, it names the step and the
    /// code, and says when they could not be read. It settles once [`printed`](Self::printed)
    /// says what the command printed, and waits for a later pass until then.
    fn failed(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        operation: &str,
        code: i32,
    ) {
        let role = entry.role;
        let workspace = workspace_id(run, role);
        let Some(printed) = self.printed(vims, workspace, step, operation, code) else {
            return;
        };
        if is_gate(role) {
            // A gate's output is read through P2's comment rule too, and a tail is made of it
            // that the fleet's gate result reads: the failing command named, with its output.
            if vims_gate::before_commands(step) {
                let why = printed.after(format!("ended with exit code {code}"), ": ");
                self.cannot(workspace, role, step, &why);
            } else {
                let command = command_of(entry, step).unwrap_or_default();
                self.state.set_setup(
                    workspace,
                    SetupState::Failed {
                        code: Some(code),
                        output: vims_gate::failed_tail(command, code, printed.text()),
                    },
                );
            }
            return;
        }
        // A build's output is its logs as printed when they hold anything; else the step and
        // its code name it.
        let output = match printed {
            Printed::Logs(logs) if !logs.trim().is_empty() => logs,
            other => other.after(
                format!("the {step} step of the {role} workspace ended with exit code {code}"),
                "",
            ),
        };
        self.state.set_setup(
            workspace,
            SetupState::Failed {
                code: Some(code),
                output,
            },
        );
    }

    fn sent_after_rederived(
        &self,
        run: &RunId,
        entry: VimsWorkspace,
    ) -> Result<VimsWorkspace, WorkerError> {
        if !entry.rederived {
            return Ok(entry);
        }
        self.write_entry(run, entry.role, |e| e.rederived = false)
    }

    fn foreign_setup(
        &self,
        workspace: WorkspaceId,
        entry: &VimsWorkspace,
        step: &Step,
        key: &str,
        generation: u64,
    ) -> bool {
        let setup_step = match step {
            Step::Provision(_) | Step::Gate(_) => true,
            Step::Fetch | Step::Checkout => !is_gate(entry.role),
            _ => false,
        };
        if !setup_step || !entry.rederived || self.state.was_sent(workspace, key, generation) {
            return false;
        }
        self.state.set_setup(
            workspace,
            SetupState::Unknown {
                reason: format!(
                    "the {step} step was sent by an earlier holder with commands this holder cannot know, so what it ran cannot be told"
                ),
            },
        );
        true
    }

    fn moved_to(
        &self,
        run: &RunId,
        entry: &mut VimsWorkspace,
        attempt: u32,
    ) -> Result<(), WorkerError> {
        let name = Step::Create.to_string();
        if entry.attempts.get(&name) != Some(&attempt) {
            *entry = self.write_entry(run, entry.role, |e| {
                e.attempts.insert(name, attempt);
            })?;
        }
        Ok(())
    }

    fn fill_source(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: VimsWorkspace,
        named: &str,
    ) -> Result<VimsWorkspace, Unfinished> {
        let shown = source_of(vims, named)?;
        let role = entry.role;
        let path = entry.gate_path.clone();
        let own = self.own_gate_source(role, &shown);
        let body = self
            .write(run, |vims| {
                if is_gate(role) {
                    fill_round(vims, &shown, path.as_deref());
                }
                if let Some(held) = vims.workspaces.iter_mut().find(|w| w.role == role) {
                    held.source = shown.clone();
                    if held.gate_source.is_none() {
                        held.gate_source = own;
                    }
                }
            })
            .map_err(Unfinished::Halted)?;
        body.workspaces
            .into_iter()
            .find(|w| w.role == role)
            .ok_or_else(|| {
                Unfinished::Halted(WorkerError::Failed(format!(
                    "the record of {run} holds no {role} workspace"
                )))
            })
    }

    /// The step under way: its operation looked up, read, and the step after it sent once it
    /// has finished.
    fn step(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        mut entry: VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let steps = steps_of(&entry);
        let Some(at) = steps
            .iter()
            .rposition(|step| entry.attempts.contains_key(&step.to_string()))
        else {
            return Err(WorkerError::Failed(format!(
                "the record of {run} holds no step of its {} workspace",
                entry.role
            )));
        };
        let step = steps[at].clone();
        let mut attempt = entry.attempts[&step.to_string()];
        if matches!(step, Step::Grant | Step::Ungrant) {
            return self.grant_step(vims, run, &entry, at, &step, attempt);
        }
        if step == Step::Create
            && is_gate(entry.role)
            && self
                .state
                .is_done(workspace, &key(run, entry.role, &step, attempt))
        {
            return self.next(vims, run, &entry, at, None);
        }
        let found = if step == Step::Create {
            let (led_to, found) = match self
                .follow_create(vims, run, entry.role, attempt)
                .map_err(|e| from_vims("looking up the create step", &e))?
            {
                Followed::Never(_) if entry.vims_id.is_some() => {
                    return Err(no_longer_shown(run, entry.role));
                }
                Followed::Never(led_to) => (led_to, None),
                Followed::Taken { attempt, id, .. } => (attempt, Some(id)),
                Followed::Refused { attempt, refusal } => {
                    self.moved_to(run, &mut entry, attempt)?;
                    self.cannot(
                        workspace,
                        entry.role,
                        &step,
                        &text::for_comment(&format!("Vims refused it: {refusal}")),
                    );
                    return Ok(());
                }
            };
            self.moved_to(run, &mut entry, led_to)?;
            attempt = led_to;
            found
        } else {
            self.op_for(vims, workspace, &key(run, entry.role, &step, attempt))
                .map_err(|e| from_vims(&format!("looking up the {step} step"), &e))?
        };
        let key = key(run, entry.role, &step, attempt);
        if found.is_some()
            && matches!(
                step,
                Step::Fetch | Step::Checkout | Step::Provision(_) | Step::Gate(_)
            )
        {
            let generation = self.lease_held()?;
            if self.foreign_setup(workspace, &entry, &step, &key, generation) {
                return Ok(());
            }
        }
        let Some(operation) = found else {
            if step == Step::Create {
                // The lookup settles a create sent with no answer: Vims never took it.
                self.state.create_settled(workspace);
                self.memo().running.remove(&workspace);
                // After a restart nothing is known of the refusal that moved the create on to
                // this attempt: it is recorded as one at this lookup, and sent once
                // `feedback_seconds` have passed since, with a slot and room.
                if attempt > 1 && self.paced.is_some() && !self.state.has_refusal(workspace) {
                    self.state.refuse(
                        workspace,
                        run,
                        RESTART_WAIT,
                        Limit::Quota,
                        self.now(),
                        self.now_ms(),
                    );
                    return Ok(());
                }
            }
            // A create Vims refused for a limit is tried again under the next attempt, once it
            // has a slot, its interval has passed and there is room (P2c, "Claiming").
            if step == Step::Create
                && attempt > 1
                && self.hold_retry(vims, run, workspace, key.clone())
            {
                return Ok(());
            }
            // Vims never took it: sent now, under its key.
            let entry = self.sent_after_rederived(run, entry)?;
            let sent = self.send_step(vims, run, &entry, &step, attempt)?;
            return self.sent(run, &entry, &step, attempt, sent);
        };
        // A failure seen whose logs no read has answered: only its logs are read again.
        if let Some(code) = self.state.unread_code(workspace, &operation) {
            self.failed(vims, run, &entry, &step, &operation, code);
            return Ok(());
        }
        // Vims took it: the create no longer waits to be sent.
        if step == Step::Create {
            self.state.clear_wait(workspace, self.now_ms());
            self.state.create_settled(workspace);
        }
        let shown = match vims.operation(&operation) {
            Ok(shown) => shown,
            Err(VimsError::Refused { refusal, .. }) if refusal.is_not_found() => {
                self.state.set_setup(
                    workspace,
                    SetupState::Unknown {
                        reason: format!(
                            "Vims no longer knows the operation of the {step} step of the {} workspace (key {key})",
                            entry.role
                        ),
                    },
                );
                return Ok(());
            }
            Err(error) => return Err(from_vims(&format!("reading the {step} step"), &error)),
        };
        // A workspace the create's operation names is recorded before anything else is
        // decided, whatever state the operation shows, so a failed or running create's
        // workspace is in the record for its removal (#361).
        if step == Step::Create
            && let Some(named) = shown.workspace.clone()
            && entry.vims_id.as_deref() != Some(named.as_str())
        {
            entry = self.write_entry(run, entry.role, |e| e.vims_id = Some(named))?;
        }
        if step == Step::Create
            && entry.source.is_empty()
            && let Some(named) = entry.vims_id.clone()
        {
            let role = entry.role;
            entry = match self.fill_source(vims, run, entry, &named) {
                Ok(filled) => filled,
                Err(error) => {
                    return self.settle_found(workspace, role, Err(error));
                }
            };
        }
        let unknown = |why: &str| {
            self.state.set_setup(
                workspace,
                SetupState::Unknown {
                    reason: format!("the {step} step of the {} workspace {why}", entry.role),
                },
            );
            Ok(())
        };
        match shown.state {
            OpState::Running | OpState::Refused => Ok(()),
            OpState::Other(state) => {
                tracing::warn!(
                    "factory: the {step} step of {run} is in a state this build does not know, so it is waited on: {}",
                    text::for_comment(&state)
                );
                Ok(())
            }
            // The workspace of this attempt's operation, which replaces any the record holds.
            OpState::Finished if step == Step::Create => {
                match shown.workspace.or(entry.vims_id.clone()) {
                    Some(vims_id) => {
                        if is_gate(entry.role) {
                            self.state.mark_done(workspace, &key);
                        }
                        self.next(vims, run, &entry, at, Some(vims_id))
                    }
                    None => unknown("finished and Vims named no workspace for it"),
                }
            }
            OpState::Finished => match shown.exit_code {
                Some(0) => self.next(vims, run, &entry, at, None),
                Some(code) => {
                    self.failed(vims, run, &entry, &step, &shown.id, code);
                    Ok(())
                }
                None => unknown("finished with no exit code"),
            },
            // A create that ended without making a workspace is never sent again: Vims may have
            // taken it. The record keeps the workspace its attempt named, if any, so that its
            // removal (#361) can find it.
            OpState::Failed | OpState::Cancelled if step == Step::Create => {
                self.cannot(
                    workspace,
                    entry.role,
                    &step,
                    &format!(
                        "the workspace could not be made: its create operation ended {:?}",
                        shown.state
                    ),
                );
                Ok(())
            }
            OpState::Failed | OpState::Cancelled => {
                if shown.error.as_deref() == Some(HOST_COMMAND_TIMEOUT) {
                    self.failed(vims, run, &entry, &step, &shown.id, TIMED_OUT);
                    return Ok(());
                }
                match shown.exit_code {
                    // An exit code of 0 on a call that failed is no success.
                    Some(code) => {
                        let code = if code == 0 { 1 } else { code };
                        self.failed(vims, run, &entry, &step, &shown.id, code);
                        Ok(())
                    }
                    // Whether the command ran cannot be told, so it is never run again.
                    None => unknown(&format!(
                        "ended without an exit code (error {}), so whether the command ran cannot be told",
                        shown.error.as_deref().unwrap_or("none")
                    )),
                }
            }
        }
    }
}

impl Worker for VimsWorker<'_> {
    /// Makes the workspace of a run's build, or of a feedback or resume round, on Vims. The
    /// record is written before `vims new` is sent; the rest of the setup is sent by
    /// [`advance`](Worker::advance), one step a pass. A repeat create is answered with the
    /// first and sends nothing. The answer is the workspace's id once the create is recorded,
    /// whatever Vims answered, since a call with no answer is found by its key later.
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        if target != Target::Host(HostKind::Vims) {
            return Err(WorkerError::Failed(format!(
                "the Vims worker makes no workspace at {target}"
            )));
        }
        let run: RunId = request.tag.run.parse().map_err(|why: String| {
            WorkerError::Failed(format!("{:?} is not a run id: {why}", request.tag.run))
        })?;
        let role = role_of(&run, &request.name)?;
        let id = workspace_id(&run, role);
        // A run that makes a new workspace has gone on without the gate it waited for, if any.
        self.state.end_gate_waits(&run, None, self.now_ms());
        if self
            .entry(&run, role)
            .is_some_and(|held| is_gate(held.role) || !found_unfinished(&held))
        {
            return Ok(id);
        }
        if is_gate(role) {
            return self.create_gate(&run, role, &request);
        }
        // No stale push (P2c, "When things go wrong"): a workspace that may still run, or whose
        // removal Vims has not confirmed, is replaced by none, whether the replacement is a round
        // of this run or a later attempt of the issue. The record keeps a workspace until Vims
        // says it has gone, so a remove that timed out is no success.
        if let Some((held, earlier)) = self.find_held(|held, w| {
            held.issue() == run.issue() && !is_gate(w.role) && !(*held == run && w.role == role)
        }) {
            return Err(WorkerError::Unreachable(format!(
                "the {role} workspace of {run} is made once the {} workspace of {held} is removed",
                earlier.role
            )));
        }
        let shape = Shape::of(&request.checkout)?;
        let vims = self.client()?;
        let followed = self.held(
            id,
            &run,
            self.followed(vims, &run, role, self.create_from(&run, role)),
        )?;
        if !matches!(followed, Followed::Taken { .. }) && self.entry(&run, role).is_some() {
            self.state.clear_wait(id, self.now_ms());
            return Err(no_longer_shown(&run, role));
        }
        if !matches!(followed, Followed::Never(1)) {
            return self.create_found(vims, &run, role, &shape, followed);
        }
        // The conditions and the room first: nothing is written or sent for a create that waits.
        let turn = if role == Role::Build {
            Turn::Claim
        } else {
            Turn::Round
        };
        let asked = key(&run, role, &Step::Create, 1);
        self.start_room(vims, &run, id, None, (turn, asked), |sizes| sizes.build)?;
        // Read before every round's first create, never copied from another role's.
        let chosen = self.held(id, &run, self.template(vims))?;
        // The key the round's gates are made from, kept with the round's first create: the gate
        // template's, or the build template's own when the project names none.
        let gate = match self.scope.options.gate_template() {
            Some(name) => self.held(id, &run, self.chosen(vims, name))?,
            None => Chosen {
                source: chosen.source.clone(),
                path: chosen.path.clone(),
            },
        };
        let (commit, setup) = self.held(id, &run, self.setup(&shape))?;
        let entry = VimsWorkspace {
            role,
            source: chosen.source,
            commit,
            setup,
            attempts: BTreeMap::from([(Step::Create.to_string(), 1)]),
            vims_id: None,
            session: None,
            model: None,
            effort: None,
            launch: None,
            sleep_starts: Default::default(),
            gate_source: Some(gate.source),
            provisions: None,
            gate_path: Some(gate.path),
            grant_connection: None,
            rederived: false,
            vcpu: self.machine_vcpu(role),
        };
        let written = self.write(&run, |vims| {
            vims.workspaces.push(entry.clone());
            if !request.turn_mode.is_headless() {
                vims.turn_mode = request.turn_mode;
            }
        });
        self.held(id, &run, written)?;
        self.state.clear_wait(id, self.now_ms());
        self.state.keep_checkout(id, &chosen.path);
        let sent = self.send_step(vims, &run, &entry, &Step::Create, 1)?;
        self.sent(&run, &entry, &Step::Create, 1, sent)?;
        Ok(id)
    }

    /// Writes the session's first body and starts turn 1 ([`turns`]).
    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        self.start_session_of(workspace, start, first)
    }

    fn start_gate_session(
        &self,
        _: WorkspaceId,
        _: crate::sessions::factory::GateStart,
        _: Message,
    ) -> Result<SessionId, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host does not start a gate session".into(),
        ))
    }

    fn factory_file(
        &self,
        _: WorkspaceId,
        _: crate::factory::worker::FactoryFile,
        _: &str,
    ) -> Result<crate::factory::worker::FileRead, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host does not read a factory file".into(),
        ))
    }

    fn start_review(
        &self,
        _: WorkspaceId,
        _: crate::factory::worker::ReviewStart,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no review session".into(),
        ))
    }

    fn review_state(
        &self,
        _: WorkspaceId,
        _: &str,
    ) -> Result<crate::factory::worker::ReviewRead, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no review session".into(),
        ))
    }

    fn start_arbiter(
        &self,
        _: WorkspaceId,
        _: crate::factory::worker::RulingStart,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no arbiter session".into(),
        ))
    }

    fn arbiter_state(
        &self,
        _: WorkspaceId,
        _: &str,
    ) -> Result<crate::factory::worker::RulingRead, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no arbiter session".into(),
        ))
    }

    fn stop_arbiter(
        &self,
        _: WorkspaceId,
    ) -> Result<crate::factory::worker::RulingStop, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no arbiter session".into(),
        ))
    }

    fn start_director(
        &self,
        _: WorkspaceId,
        _: crate::factory::worker::DirectorStart,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no director session".into(),
        ))
    }

    fn director_state(
        &self,
        _: WorkspaceId,
        _: &str,
        _: &str,
    ) -> Result<crate::factory::worker::DirectorRead, WorkerError> {
        Err(WorkerError::Failed(
            "a Vims host runs no director session".into(),
        ))
    }

    fn already_resumed(
        &self,
        _: SessionId,
        _: &RunId,
    ) -> Result<Option<crate::factory::worker::Resumed>, crate::factory::worker::ResumeRefused>
    {
        Err(crate::factory::worker::ResumeRefused::Refused(
            "a run on Vims cannot be resumed".into(),
        ))
    }

    fn resume_session(
        &self,
        _: SessionId,
        _: FactoryStart,
        _: Message,
        _: Option<u64>,
    ) -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
        Err(crate::factory::worker::ResumeRefused::Refused(
            "a run on Vims cannot be resumed".into(),
        ))
    }

    /// Writes the message's body, if it has one, and starts the next turn with `--resume`, once
    /// per ledger message ([`turns`]).
    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        self.send_of(session, message, only_if_prompts)
    }

    /// Turn `n`'s final message, from what the view read of its result file ([`turns`]).
    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        self.turn_of(session, n)
    }

    /// The output of a failed setup, which went through P2's comment rule when it was read, or
    /// the reason an unknown outcome is unknown.
    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        let Some((run, w)) = self.find_held(|run, w| setup_terminal(run, w.role) == terminal)
        else {
            return Err(WorkerError::Failed(
                "the Vims worker holds no such terminal".into(),
            ));
        };
        Ok(match self.state.setup(workspace_id(&run, w.role)) {
            SetupState::Failed { output, .. } => output,
            SetupState::Unknown { reason } | SetupState::CouldNotRun { reason } => {
                text::for_comment(&reason)
            }
            SetupState::Running | SetupState::Done => String::new(),
        })
    }

    /// Records that the workspace's sessions are to end, then cancels what still runs in it and
    /// ends its turn ([`ends`]).
    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.end_sessions_of(workspace)
    }

    /// Records the workspace's `end_sessions` and `remove`, then carries them on ([`ends`]).
    /// The record keeps the workspace until Vims says it has gone.
    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.archive_of(workspace)
    }

    /// Reads the step under way and, once it has finished, sends the next, at most one a pass.
    /// A workspace whose setup is done, failed or unknown is left alone, and one this worker
    /// does not hold is not its to advance.
    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        // A workspace that is ending sends no further setup step.
        if self.state.setup(workspace) != SetupState::Running || ending(&entry) {
            return Ok(());
        }
        if found_unfinished(&entry) {
            if is_gate(entry.role) {
                return self.complete_gate(self.client()?, &run, &entry);
            }
            return Ok(());
        }
        // Read with no provision count, a gate's steps would be numbered afresh, and a command
        // that ran would be sent again under another step's key.
        if is_gate(entry.role) && gate_provisions(&entry).is_none() {
            self.state.set_setup(
                workspace,
                SetupState::CouldNotRun {
                    reason: GATE_RECORD_INCOMPLETE.to_owned(),
                },
            );
            return Ok(());
        }
        let stepped = self.step(self.client()?, &run, entry);
        // A setup that failed or whose outcome is unknown waits on nothing.
        if self.state.setup(workspace) != SetupState::Running {
            self.state.clear_wait(workspace, self.now_ms());
        }
        stepped
    }

    /// `vims pause`, keyed `pause:<k>` for the workspace's k-th ([`ends`]).
    fn rest(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.rest_of(workspace)
    }

    /// `vims start`, keyed `start:<k>` for the start after the k-th pause ([`ends`]).
    fn wake(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.wake_of(workspace)
    }

    /// `end_sessions`, then `vims stop`, keyed `stop` ([`ends`]).
    fn keep(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.keep_of(workspace)
    }

    fn host(&self) -> Option<&dyn HostWorker> {
        Some(self)
    }
}

impl HostWorker for VimsWorker<'_> {
    fn kind(&self) -> HostKind {
        HostKind::Vims
    }

    fn owns_workspace(&self, id: WorkspaceId) -> bool {
        VimsWorker::owns_workspace(self, id)
    }

    fn owns_terminal(&self, id: TerminalId) -> bool {
        VimsWorker::owns_terminal(self, id)
    }

    fn owns_session(&self, id: SessionId) -> bool {
        VimsWorker::owns_session(self, id)
    }

    fn tidy(&self) {
        VimsWorker::tidy(self);
    }

    fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
        Some(VimsWorker::to_remove(self))
    }

    fn room(&self, gate: bool) -> Result<(), String> {
        let Some(room) = &self.paced else {
            return Ok(());
        };
        let sizes = room.ready.clone().map_err(|why| why.reason().to_owned())?;
        if !gate && room.asker.is_none() && self.behind(Turn::Claim) {
            return Err(HELD_FOR_ROOM.to_owned());
        }
        let vims = self.client().map_err(WorkerError::into_reason)?;
        let vcpu = sizes.of(gate);
        let kind = if gate { AskKind::Gate } else { AskKind::Claim };
        self.room_for(vims, room, sizes, vcpu, None, (self.claim_key(gate), kind))
            .map_err(pacing::Hold::into_reason)
    }

    fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String> {
        let workspace = workspace_id(run, Role::Gate(k));
        if let Some(why) = self.held_for_fleet(workspace, run, false) {
            self.state
                .end_gate_waits(run, Some(workspace), self.now_ms());
            self.state.mark_gate(workspace);
            return Err(why);
        }
        let unknown = self.scope.options.gate_template().is_some()
            && self
                .snapshot()
                .iter()
                .find(|host| host.run == *run)
                .is_some_and(|host| {
                    let HostRunBody::Vims(vims) = &host.body;
                    round_at(vims).is_some_and(|at| vims.workspaces[at].gate_source.is_none())
                        && !vims.workspaces.iter().any(|w| w.role == Role::Gate(k))
                });
        if unknown {
            let vims = self.client().map_err(WorkerError::into_reason)?;
            match self.follow_create(vims, run, Role::Gate(k), 1) {
                Ok(Followed::Taken { .. }) => return Ok(()),
                Ok(_) => {
                    return Err(GATE_KEY_UNKNOWN.to_owned());
                }
                Err(error) => {
                    return Err(format!(
                        "{GATE_KEY_UNKNOWN}, and Vims could not be asked for its gate: {}",
                        said(&error)
                    ));
                }
            }
        }
        if self.paced.is_none() {
            return Ok(());
        }
        let vims = self.client().map_err(WorkerError::into_reason)?;
        self.state
            .end_gate_waits(run, Some(workspace), self.now_ms());
        let asked = key(run, Role::Gate(k), &Step::Create, 1);
        if let Err(error) =
            self.start_room(vims, run, workspace, None, (Turn::Gate, asked), |sizes| {
                sizes.gate
            })
        {
            self.state.mark_gate(workspace);
            return Err(error.into_reason());
        }
        self.state.clear_wait(workspace, self.now_ms());
        Ok(())
    }

    fn host_state(&self) -> Option<HostState> {
        Some(self.state_of())
    }

    fn host_place(&self, run: &RunId) -> Option<HostPlace> {
        self.place_of(run)
    }

    fn grant(&self, run: &RunId) {
        self.granted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(run.clone());
    }

    fn revoke(&self, run: &RunId) {
        self.granted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(run);
    }

    fn ended(&self, run: &RunId) {
        self.state.drop_run(run);
    }
}

/// What a pass reads of Vims: one read, whether `vims` answers and since when it has not, and
/// the workspaces of the `host_run` records with how each one's setup stands. It makes the
/// workspaces of the fleet's [`FleetView`](crate::factory::worker::FleetView) for a Vims run.
#[derive(Debug, Default)]
pub struct VimsView {
    online: bool,
    ready: Option<Result<Sizes, NotReady>>,
    unreachable: Duration,
    workspaces: Vec<Record<Workspace>>,
    terminals: BTreeMap<TerminalId, (TerminalState, Option<i32>)>,
    sessions: BTreeMap<SessionId, turns::Seen>,
    session_by_workspace: BTreeMap<WorkspaceId, SessionId>,
    ended: BTreeSet<SessionId>,
}

impl VimsView {
    /// Reads Vims with `vims github`: `vims` answers when it gives an answer or a refusal, and does
    /// not when it times out, cannot run, fails with no answer, or this machine holds no token
    /// (`vims` is `None`). An answer that cannot be read and a refusal, an unusable token's
    /// included, are answers, as P2c's `FleetView` has it; whether the answer can be read and the
    /// sign-in works are conditions of "Claiming", which #364 builds. While it answers, the newest
    /// turn of each workspace that this holder has not settled is read too
    /// ([`turns::read_session`]): its launch's operation, `vims show`, and one short probe
    /// `vims exec`, a few calls per workspace with a turn under way. What that read finds of a turn
    /// that runs or sleeps is left in `state` for the same pass's tidy, which takes it, so a tidy
    /// acts on one read once. `now` is the sleep-counting clock; `state` keeps since when `vims`
    /// has not answered. The workspaces are those of the newest `host_run` record of each run of
    /// `repo`, owned by `me`, so a run finds them by name as it finds a fleet workspace; a
    /// workspace's setup is read from `state`.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn read(
        vims: Option<&dyn Vims>,
        state: &VimsState,
        runs: &[HostRun],
        project: ProjectId,
        me: MachineId,
        now: Duration,
    ) -> VimsView {
        Self::read_with(vims, state, runs, project, me, now, None)
    }

    /// [`read`](Self::read) that also checks the conditions of P2c's "Claiming" for the project
    /// `ask` names, from the same one `vims github` and the templates' reads:
    /// [`readiness`](Self::readiness) says what they found.
    pub fn read_asked(
        vims: Option<&dyn Vims>,
        state: &VimsState,
        runs: &[HostRun],
        project: ProjectId,
        me: MachineId,
        now: Duration,
        ask: &Ask<'_>,
    ) -> VimsView {
        Self::read_with(vims, state, runs, project, me, now, Some(ask))
    }

    fn read_with(
        vims: Option<&dyn Vims>,
        state: &VimsState,
        runs: &[HostRun],
        project: ProjectId,
        me: MachineId,
        now: Duration,
        ask: Option<&Ask<'_>>,
    ) -> VimsView {
        let answer = vims.map(|vims| vims.github_answer());
        let online = matches!(answer, Some(Ok(_) | Err(VimsError::Refused { .. })));
        let github = answer.map(Result::flatten);
        let ready = ask.map(|ask| match (vims, &github) {
            (Some(vims), Some(github)) => room::ready(vims, ask, github),
            // The holder's sign-in cannot work: a condition that fails, said at once.
            _ => Err(NotReady::Refused(
                "this machine holds no Vims token, so Vims is not asked".into(),
            )),
        });
        let unreachable = state.heard(online, now);
        let mut workspaces = Vec::new();
        let mut terminals = BTreeMap::new();
        let mut sessions = BTreeMap::new();
        let mut session_by_workspace = BTreeMap::new();
        let mut ended = BTreeSet::new();
        // The turns are read only while Vims answers; otherwise from what this holder knows.
        let reading = vims.filter(|_| online);
        for host in runs {
            let HostRunBody::Vims(vims) = &host.body;
            for w in &vims.workspaces {
                let id = workspace_id(&host.run, w.role);
                let terminal = setup_terminal(&host.run, w.role);
                let name = workspace_name(&host.run, w.role);
                workspaces.push(Record {
                    owner: me,
                    version: host.generation,
                    deleted: false,
                    body: Workspace {
                        id,
                        project,
                        branch: name.clone(),
                        name,
                        base: String::new(),
                        setup: (is_gate(w.role)
                            || !found_unfinished(w)
                            || state.setup(id) != SetupState::Running)
                            .then_some(terminal),
                    },
                });
                terminals.insert(terminal, as_terminal(&state.setup(id)));
                if online && end_recorded(w) {
                    ended.insert(session_id(&host.run, w.role));
                }
                if let Some(seen) = turns::read_session(reading, state, host, w, project, me) {
                    session_by_workspace.insert(id, seen.session);
                    sessions.insert(seen.session, seen);
                }
            }
        }
        VimsView {
            online,
            ready,
            unreachable,
            workspaces,
            terminals,
            sessions,
            session_by_workspace,
            ended,
        }
    }

    /// Whether `vims` answered this pass.
    pub fn online(&self) -> bool {
        self.online
    }

    /// Whether the conditions of "Claiming" held when the view was read, with the machines'
    /// sizes, or why not. `None` for a view read with no project to ask about.
    pub fn readiness(&self) -> Option<Result<Sizes, NotReady>> {
        self.ready.clone()
    }

    /// How long `vims` has not answered: zero while it does.
    pub fn unreachable_for(&self) -> Duration {
        self.unreachable
    }

    /// The workspaces of `project` named `name`, from the `host_run` records.
    pub fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        self.workspaces
            .iter()
            .filter(|r| r.body.project == project && r.body.name == name)
            .collect()
    }

    /// The state and exit code of a workspace's setup terminal, when it is one of these.
    pub fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        self.terminals.get(&terminal).copied()
    }
}

impl HostSource for VimsView {
    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        VimsView::workspaces_named(self, project, name)
    }

    fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        VimsView::terminal(self, terminal)
    }

    fn online(&self) -> bool {
        VimsView::online(self)
    }

    fn unreachable_for(&self) -> Duration {
        VimsView::unreachable_for(self)
    }

    fn session_state(&self, session: SessionId) -> Option<SessionState> {
        self.sessions.get(&session).map(|seen| seen.state)
    }

    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
        self.sessions.get(&session).map(|seen| &seen.turn)
    }

    fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>> {
        let session = self.session_by_workspace.get(&workspace)?;
        self.sessions.get(session).map(|seen| seen.record.clone())
    }

    fn session_refused(&self, session: SessionId) -> Option<String> {
        self.sessions.get(&session)?.refused.clone()
    }

    fn session_ended(&self, session: SessionId) -> bool {
        self.ended.contains(&session) && !self.sessions.contains_key(&session)
    }
}

mod ends;
mod pacing;
mod relay;
mod turns;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
