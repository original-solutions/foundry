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
//! everything is found again from the `host_run` record, which names the attempt each step is
//! on, and from the keys, which Vims keeps. A step is never sent twice: the record is written
//! before a call, so a holder that dies after Vims took the call finds it by its key, and one
//! that dies before sends it once.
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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, HostKind, HostRun, HostRunBody, HostWorkspace, RunId, SessionTurn,
    VimsOptions, VimsRun, VimsWorkspace,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{Record, Session, Workspace};
use foundry_proto::state::{SessionState, TerminalState};

use super::ids::{session_id, setup_terminal, workspace_id};
use super::{
    Change, Egress, Exec, OpState, Operation, PRECONDITION_FAILED, Refusal, Role, Step, Template,
    Vims, VimsError, WorkspaceState, key,
};
use crate::factory::gate;
use crate::factory::github::read::{is_branch_path, is_plain_ref_name};
use crate::factory::github::{OtherKind, Tracker, TrackerError};
use crate::factory::ledger::Hide;
use crate::factory::messages::Message;
use crate::factory::runs::progress::{build_name, feedback_name, resume_name};
use crate::factory::vims::gate as vims_gate;
use crate::factory::worker::{
    CreateWorkspace, Guard, HostSource, HostWorker, Target, Worker, WorkerError,
};
use crate::factory::{config, github_repo, text};
use crate::sessions::factory::{FactoryStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::{Applied, Store, StoreError};
use crate::workspaces::{Checkout, Setup};

/// The error code Vims gives a command that ran past its limit, which is P2's timed-out command.
pub const HOST_COMMAND_TIMEOUT: &str = "HOST_COMMAND_TIMEOUT";

/// Why a gate with no GitHub connection to grant could not run.
const NO_CONNECTION: &str = "Vims gives no GitHub connection to grant";

/// Why a gate whose record names no connection could not run its grant or its removal.
const NO_RECORDED_CONNECTION: &str = "the record names no GitHub connection for the gate's grant";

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
/// - a `body` or a `turn` refused with `PRECONDITION_FAILED` says the workspace is not running,
///   and says nothing of the process ("Session state"): it is sent under the next attempt once
///   the workspace runs, a body only after the `vims start` has been taken. This is bounded:
///   it is sent again only while the step's attempt is below [`PRECONDITION_ATTEMPTS`], so the
///   third refused attempt is a refused launch.
///
/// Any other refusal ends the step with the refusal through P2's comment rule: for a setup
/// command, the setup, for a body or a turn, the launch, which is then a refused launch. A
/// `provision` that ran and failed is a result and is never run again. So are two steps of a
/// turn, since P2c names no retry for them:
///
/// - an `end-turn:<n>` that ran and failed, or that Vims refused, owes the workspace's one
///   `stop` instead, which ends what the end could not (P2c, `end_sessions`);
/// - a `start` sent for a workspace Vims put to sleep that ran and failed stands as a refusal
///   of it does, as a wake's does: done when the workspace runs after all, and otherwise a
///   refused launch with Vims's words.
fn retry(step: &Step, attempt: u32, refusal: &Refusal) -> Retry {
    let again = match step {
        Step::Create | Step::Start(_) => refusal.limit.is_some(),
        Step::Body(_) | Step::Turn(_) => {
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

/// How many attempts a body or a turn refused with `PRECONDITION_FAILED` gets before it is a
/// refused launch.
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

/// What a holder keeps in memory for the life of the factory service: since when `vims` has not
/// answered, and for each workspace how its setup stands, the operation of each key it has seen
/// taken and the path of its checkout. Nothing here is the only note of anything: after a
/// restart it is empty and the record and the keys give it all again.
#[derive(Debug, Default)]
pub struct VimsState {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    silent_since: Option<Duration>,
    workspaces: HashMap<WorkspaceId, Known>,
}

#[derive(Debug, Default)]
struct Known {
    setup: Option<SetupState>,
    ops: HashMap<String, String>,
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
}

impl VimsState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Forgets `workspace`, which Vims has removed.
    fn forget(&self, workspace: WorkspaceId) {
        self.lock().workspaces.remove(&workspace);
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
        let provisions = entry.provisions.map_or(0, |n| n as usize);
        return vims_gate::steps(entry.setup.len().saturating_sub(2), provisions);
    }
    let mut steps = vec![Step::Create];
    if entry.setup.len() >= 2 {
        steps.push(Step::Fetch);
        steps.push(Step::Checkout);
        steps.extend((1..=entry.setup.len() - 2).map(Step::Provision));
    }
    steps
}

/// The command of `step` in the record's `setup`.
fn command_of<'a>(entry: &'a VimsWorkspace, step: &Step) -> Option<&'a str> {
    let at = if is_gate(entry.role) {
        vims_gate::command_at(step, entry.provisions.map_or(0, |n| n as usize))?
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

/// The `owner/name` a template source names, as a URL or as `owner/name`.
fn source_repo(text: &str) -> String {
    github_repo(text).unwrap_or_else(|| {
        text.trim_end_matches('/')
            .trim_end_matches(".git")
            .to_owned()
    })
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

/// The operation Vims took under `key`: the one `state` kept, else the first `operation list`
/// gives for the key, kept from then on. `None` is a key Vims never took. The one rule for
/// finding the operation of a call whose answer was lost (P2c, "Keys"), for the worker and for
/// the view alike.
fn op_by_key(
    vims: &dyn Vims,
    state: &VimsState,
    workspace: WorkspaceId,
    key: &str,
) -> Result<Option<String>, VimsError> {
    if let Some(operation) = state.op(workspace, key) {
        return Ok(Some(operation));
    }
    // An entry that is a workspace (`wsp_…`) is a change Vims answered with the workspace,
    // not an operation: it has none to read, and the key is seen through another way.
    let found = vims
        .operations_by_key(key)?
        .into_iter()
        .find(|operation| !operation.id.starts_with("wsp_"));
    if let Some(operation) = &found {
        state.keep_op(workspace, key, &operation.id);
    }
    Ok(found.map(|operation| operation.id))
}

/// What an operation printed as words for a reason: its logs through P2's comment rule, or
/// `fallback` when it printed nothing or its logs cannot be read. Vims's output is not known to
/// hold no secret, so nothing else reaches an event or a comment.
fn logs_reason(vims: &dyn Vims, operation: &str, fallback: String) -> String {
    let logs = vims
        .operation_logs(operation)
        .map(|logs| text::for_comment(&logs))
        .unwrap_or_default();
    if logs.trim().is_empty() {
        fallback
    } else {
        logs
    }
}

/// What a send answered, for the caller to settle.
enum Sent {
    /// Vims answered, or did not.
    Answer(Result<Operation, VimsError>),
    /// Nothing was sent, and the setup's state was settled: it failed.
    Settled,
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
        Self {
            vims,
            state,
            store,
            guard,
            tracker,
            scope,
            runs: Mutex::new(runs),
        }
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

    fn snapshot(&self) -> MutexGuard<'_, Vec<HostRun>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first workspace the newest record of each run holds, with its run, that `pick`
    /// matches. Only the match is copied out of the snapshot.
    fn find_held(
        &self,
        pick: impl Fn(&RunId, &VimsWorkspace) -> bool,
    ) -> Option<(RunId, VimsWorkspace)> {
        self.snapshot().iter().find_map(|host| {
            let HostRunBody::Vims(vims) = &host.body;
            vims.workspaces
                .iter()
                .find(|w| pick(&host.run, w))
                .map(|w| (host.run.clone(), w.clone()))
        })
    }

    /// Whether the newest record of any run holds a workspace that `pick` matches.
    fn any_held(&self, pick: impl Fn(&RunId, &VimsWorkspace) -> bool) -> bool {
        self.snapshot().iter().any(|host| {
            let HostRunBody::Vims(vims) = &host.body;
            vims.workspaces.iter().any(|w| pick(&host.run, w))
        })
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
        let generation = self
            .guard
            .check()
            .map_err(|lost| WorkerError::Failed(lost.to_string()))?;
        let mut runs = self.snapshot();
        let mut body =
            runs.iter()
                .find(|host| host.run == *run)
                .map_or_else(VimsRun::default, |host| {
                    let HostRunBody::Vims(vims) = &host.body;
                    vims.clone()
                });
        change(&mut body);
        let host = HostRun {
            run: run.clone(),
            generation,
            body: HostRunBody::Vims(body.clone()),
        };
        {
            let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            let version = store
                .own_next_factory_version()
                .map_err(|e| from_store(&e))?;
            let record = FactoryRecord {
                owner: self.scope.me,
                version,
                body: FactoryBody::HostRun(host.clone()),
            };
            match store
                .apply_factory(&record, self.scope.me)
                .map_err(|e| from_store(&e))?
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

    /// The operation Vims took under `key`: the one this holder kept, else the first `operation
    /// list` gives for the key, kept from then on. `None` is a key Vims never took. The one rule
    /// for finding the operation of a call whose answer was lost (P2c, "Keys").
    fn op_for(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        key: &str,
    ) -> Result<Option<String>, VimsError> {
        op_by_key(vims, &self.state, workspace, key)
    }

    /// The checkout path of the project's repo in `template`: the source that names it, or the
    /// template's one source when that names no repo.
    fn path_in(&self, template: &Template) -> Option<String> {
        let named = template.sources.iter().find(|s| {
            s.repo
                .as_deref()
                .is_some_and(|repo| source_repo(repo).eq_ignore_ascii_case(&self.scope.repo))
        });
        let only = match template.sources.as_slice() {
            [only] if only.repo.is_none() => Some(only),
            _ => None,
        };
        named
            .or(only)
            .map(|s| s.path.trim_start_matches('/').to_owned())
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
        role: Role,
    ) -> Result<Result<String, String>, WorkerError> {
        if let Some(path) = self.state.checkout(workspace) {
            return Ok(Ok(path));
        }
        let named = if is_gate(role) {
            self.scope
                .options
                .gate_template()
                .or_else(|| self.scope.options.template())
        } else {
            self.scope.options.template()
        };
        let name = named.ok_or_else(|| {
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
        let key = key(run, entry.role, step, attempt);
        if *step == Step::Create {
            // Open on purpose for a build workspace (a new branch, an existing branch, a
            // resume): it runs the run's own Claude Code session, which needs the network, and
            // P2c's "How a run maps" makes it with `vims new <source key>` and no egress flag.
            // Only the gate's workspace is closed (V6): pull request code runs in it.
            let egress = if is_gate(entry.role) {
                Egress::Closed
            } else {
                Egress::Open
            };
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
        // A gate's path is the one recorded with its key; a record with none is read from the
        // template, as a build's is.
        let cwd = match entry.gate_path.clone().filter(|_| is_gate(entry.role)) {
            Some(path) => path,
            None => match self.checkout_path(vims, id, entry.role)? {
                Ok(cwd) => cwd,
                Err(why) => {
                    self.cannot(id, entry.role, step, &text::for_comment(&why));
                    return Ok(Sent::Settled);
                }
            },
        };
        let exec = Exec {
            cwd: Some(cwd),
            timeout_seconds: Some(COMMAND_SECONDS),
            no_wait: true,
            argv: vec!["bash".into(), "-lc".into(), command.into()],
            stdin: Vec::new(),
        };
        Ok(Sent::Answer(vims.exec(workspace, &exec, &key)))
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
            Sent::Settled => return Ok(()),
        };
        match answer {
            Ok(operation) => {
                self.state.keep_op(
                    workspace,
                    &key(run, entry.role, step, attempt),
                    &operation.id,
                );
                if *step == Step::Create
                    && let Some(vims_id) = operation.workspace
                {
                    self.write_entry(run, entry.role, |e| e.vims_id = Some(vims_id))?;
                }
            }
            Err(VimsError::Refused { refusal, .. }) => match retry(step, attempt, &refusal) {
                Retry::Again => {
                    self.next_attempt(run, entry.role, step, attempt)?;
                }
                Retry::Fail(output) => self.cannot(workspace, entry.role, step, &output),
            },
            Err(_) => {}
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
        let name = next.to_string();
        let written = self.write_entry(run, entry.role, |e| {
            if vims_id.is_some() {
                e.vims_id = vims_id;
            }
            e.attempts.insert(name, 1);
        })?;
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
        if !vims_gate::is_commit(sha) {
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
        // The newest round's own key and path: no key on an entry a takeover adopted from `vims
        // show`, and no path on a record written before paths were kept.
        let round = self
            .snapshot()
            .iter()
            .find(|host| host.run == *run)
            .and_then(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces
                    .iter()
                    .rev()
                    .find(|w| !is_gate(w.role))
                    .map(|w| (w.gate_source.clone(), w.gate_path.clone()))
            });
        let Some((Some(source), path)) = round else {
            return refuse("the round holds no source key for its gate");
        };
        let vims = self.client()?;
        let repo = &self.scope.repo;
        let branch = self
            .tracker
            .default_branch(repo)
            .map_err(|e| from_tracker("reading the default branch", &e))?;
        let tip = self
            .tracker
            .branch_tip(repo, &branch)
            .map_err(|e| from_tracker(&format!("reading the head of {branch}"), &e))?;
        let read = config::read_at(self.tracker, repo, &branch, &tip)
            .map_err(|e| from_tracker(&format!("reading the {} on {branch}", config::PATH), &e))?;
        let config = read.map_err(|why| WorkerError::Failed(text::for_comment(&why)))?;
        let Some(provisions) = vims_gate::provisions(commands, &config) else {
            return refuse("the gate's commands are not the default branch's provision then gate");
        };
        let connections = vims
            .connections()
            .map_err(|e| from_vims("reading the Vims connections", &e))?;
        // Chosen once: the grant and its removal both name this connection, whatever the list
        // says later.
        let Some(connection) = vims_gate::github_connection(&connections) else {
            return refuse(&format!("the gate could not run: {NO_CONNECTION}"));
        };
        let mut setup = vec![
            vims_gate::fetch_command(sha),
            vims_gate::checkout_command(sha),
        ];
        setup.extend(commands.iter().cloned());
        let entry = VimsWorkspace {
            role,
            source,
            commit: sha.clone(),
            setup,
            attempts: BTreeMap::from([(Step::Create.to_string(), 1)]),
            vims_id: None,
            session: None,
            model: None,
            effort: None,
            launch: None,
            sleep_starts: Default::default(),
            gate_source: None,
            provisions: Some(provisions),
            gate_path: path.clone(),
            grant_connection: Some(connection.id.clone()),
        };
        let id = workspace_id(run, role);
        self.write(run, |vims| vims.workspaces.push(entry.clone()))?;
        if let Some(path) = &path {
            self.state.keep_checkout(id, path);
        }
        let sent = self.send_step(vims, run, &entry, &Step::Create, 1)?;
        self.sent(run, &entry, &Step::Create, 1, sent)?;
        Ok(id)
    }

    /// Sends the grant, or its removal, on the first GitHub connection Vims gives. With none
    /// the gate could not run.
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
                "Vims answered with the workspace, which does not say the grant is gone",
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
            OpState::Running | OpState::Other(_) => {}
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
                    Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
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

    /// `step` ended with a command that ran and failed: a result, kept and never run again. Its
    /// output is its logs through P2's comment rule; with none to read, it names the step and the
    /// code.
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
        if is_gate(role) {
            // A gate's output is read through P2's comment rule too, and a tail is made of it
            // that the fleet's gate result reads: the failing command named, with its output.
            let logs = vims
                .operation_logs(operation)
                .map(|logs| text::for_comment(&logs))
                .unwrap_or_default();
            if vims_gate::before_commands(step) {
                let said = format!("ended with exit code {code}");
                let why = if logs.trim().is_empty() {
                    said
                } else {
                    format!("{said}: {}", logs.trim())
                };
                self.cannot(workspace_id(run, role), role, step, &why);
            } else {
                let command = command_of(entry, step).unwrap_or_default();
                self.state.set_setup(
                    workspace_id(run, role),
                    SetupState::Failed {
                        code: Some(code),
                        output: vims_gate::failed_tail(command, code, &logs),
                    },
                );
            }
            return;
        }
        let output = logs_reason(
            vims,
            operation,
            format!("the {step} step of the {role} workspace ended with exit code {code}"),
        );
        self.state.set_setup(
            workspace_id(run, role),
            SetupState::Failed {
                code: Some(code),
                output,
            },
        );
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
        let attempt = entry.attempts[&step.to_string()];
        if matches!(step, Step::Grant | Step::Ungrant) {
            return self.grant_step(vims, run, &entry, at, &step, attempt);
        }
        let key = key(run, entry.role, &step, attempt);
        let found = self
            .op_for(vims, workspace, &key)
            .map_err(|e| from_vims(&format!("looking up the {step} step"), &e))?;
        let Some(operation) = found else {
            // Vims never took it: sent now, under its key.
            let sent = self.send_step(vims, run, &entry, &step, attempt)?;
            return self.sent(run, &entry, &step, attempt, sent);
        };
        let shown = match vims.operation(&operation) {
            Ok(shown) => shown,
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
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
            OpState::Running => Ok(()),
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
                    Some(vims_id) => self.next(vims, run, &entry, at, Some(vims_id)),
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
        if self.entry(&run, role).is_some() {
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
        // Read before every round's first create, never copied from another role's.
        let chosen = self.template(vims)?;
        // The key the round's gates are made from, kept with the round's first create: the gate
        // template's, or the build template's own when the project names none.
        let gate = match self.scope.options.gate_template() {
            Some(name) => self.chosen(vims, name)?,
            None => Chosen {
                source: chosen.source.clone(),
                path: chosen.path.clone(),
            },
        };
        let (commit, setup) = self.setup(&shape)?;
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
        };
        self.write(&run, |vims| vims.workspaces.push(entry.clone()))?;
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
        self.step(self.client()?, &run, entry)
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

    /// Carries on the end of every workspace that is ending ([`ends`]).
    fn tidy(&self) {
        VimsWorker::tidy(self);
    }

    /// The workspaces that are ending, from the records as this worker has written them.
    fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
        Some(VimsWorker::to_remove(self))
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
}

/// What a pass reads of Vims: one read, whether `vims` answers and since when it has not, and
/// the workspaces of the `host_run` records with how each one's setup stands. It makes the
/// workspaces of the fleet's [`FleetView`](crate::factory::worker::FleetView) for a Vims run.
#[derive(Debug, Default)]
pub struct VimsView {
    online: bool,
    unreachable: Duration,
    workspaces: Vec<Record<Workspace>>,
    terminals: BTreeMap<TerminalId, (TerminalState, Option<i32>)>,
    sessions: BTreeMap<SessionId, turns::Seen>,
    session_by_workspace: BTreeMap<WorkspaceId, SessionId>,
}

impl VimsView {
    /// Reads Vims with `vims github`: `vims` answers when it gives an answer or a refusal,
    /// and does not when it times out, cannot run, gives nothing readable, or this machine
    /// holds no token (`vims` is `None`). A refusal, an unusable token's included, is an
    /// answer, as P2c's `FleetView` has it; whether the sign-in works is a condition of
    /// "Claiming", which #364 builds. While it answers, the newest turn of each workspace that
    /// this holder has not settled is read too ([`turns::read_session`]): its launch's
    /// operation, `vims show`, and one short probe `vims exec`, a few calls per workspace with
    /// a turn under way. What that read finds of a turn that runs or sleeps is left in `state`
    /// for the same pass's tidy, which takes it, so a tidy acts on one read once. `now` is the
    /// sleep-counting clock; `state` keeps since when `vims` has not answered. The workspaces
    /// are those of the newest `host_run` record of each run of `repo`, owned by `me`, so a run
    /// finds them by name as it finds a fleet workspace; a workspace's setup is read from
    /// `state`.
    pub fn read(
        vims: Option<&dyn Vims>,
        state: &VimsState,
        runs: &[HostRun],
        project: ProjectId,
        me: MachineId,
        now: Duration,
    ) -> VimsView {
        let online = vims
            .is_some_and(|vims| matches!(vims.github(), Ok(_) | Err(VimsError::Refused { .. })));
        let unreachable = state.heard(online, now);
        let mut workspaces = Vec::new();
        let mut terminals = BTreeMap::new();
        let mut sessions = BTreeMap::new();
        let mut session_by_workspace = BTreeMap::new();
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
                        setup: Some(terminal),
                    },
                });
                terminals.insert(terminal, as_terminal(&state.setup(id)));
                if let Some(seen) = turns::read_session(reading, state, host, w, project, me) {
                    session_by_workspace.insert(id, seen.session);
                    sessions.insert(seen.session, seen);
                }
            }
        }
        VimsView {
            online,
            unreachable,
            workspaces,
            terminals,
            sessions,
            session_by_workspace,
        }
    }

    /// Whether `vims` answered this pass.
    pub fn online(&self) -> bool {
        self.online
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
}

mod ends;
mod turns;

#[cfg(test)]
mod tests;
