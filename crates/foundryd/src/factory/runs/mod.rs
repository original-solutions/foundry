//! A run: one issue built in a workspace, from claim to its end.
//!
//! This file ports the runner's `src/runner/run.ts`: what every step that stops or finishes a
//! run shares. [`RunContext`] is what a step calls: the tracker, the worker, what the fleet
//! shows, the ledger and the guard. The stuck path ([`go_stuck`]) with its session stop
//! ([`stop_session`]), the move to `factory:building` ([`finish_building`]), the actions a
//! lifecycle transition asks for ([`apply_actions`]) and the three ways a run ends without a
//! gate ([`end_run`], [`abandon`], [`end_own_merge`]) live here, so the building, gating,
//! resume and feedback steps of tasks 23 to 28 call them and add nothing to this file.
//!
//! Where it differs from the runner:
//!
//! - A session is stopped through the worker: [`stop_session`] ends the factory sessions of the
//!   run's build workspace and keeps the workspace, as the spec says of a stuck run. The
//!   runner's archive of a thread and removal of its worktree have no counterpart: no step of
//!   Foundry writes `worktree_removed`, though `read_progress` still reads those lines of a
//!   ledger the runner wrote.
//! - [`Guard::check`] runs before every change on GitHub and every call to the worker, in the
//!   methods of [`RunContext`] that make them. A lost lease is an error with nothing done.
//! - A step that sends a message to the session sends a [`Message`] (a line and a body file),
//!   which its caller builds, in place of the runner's text under a command id. (The relaunch
//!   command ids of `progress` are the runner's, kept for the ledgers it wrote.)
//! - The tracker has no `closedBy`, so [`abandon`] names no actor in its cause.
//! - The status comment names the machine as its id, since a [`RunContext`] holds no machine
//!   names.
//! - A [`RunContext`] carries the pass's issue snapshot (P2d). An issue the snapshot holds is
//!   open, and [`closed_issue`] answers from it with no call; only one the snapshot does not
//!   hold, or a context with none, is read live. What a run's steps keep from one pass to the
//!   next ([`RunReads`]) lets a read about its issue repeat only when the issue's `updatedAt`
//!   in the snapshot moves, or when its timer comes due.

pub mod activity;
pub mod answering;
mod base_merge;
mod binding;
pub mod building;
mod calls;
pub mod directing;
pub mod feedback;
pub mod gating;
pub mod merging;
pub mod progress;
pub mod question;
mod redraft;
pub mod release_managing;
pub mod resume;
pub mod resumed;
mod round;
pub mod ruling;
pub mod shadow;
pub mod start;
pub mod stop;
pub mod stuck;

pub use calls::Calls;
pub use stuck::StuckCode;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::factory::{FactorySettings, ProjectFactory, RunEvent, RunId, TurnMode};
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::messages::{CREATE_LOGIN_SINCE, SUITE_ELSEWHERE_SINCE};
use foundry_proto::settings::{DirectorSettings, Machine};

use super::config::ProjectConfig;
use super::decision;
use super::github::read::factory_state;
use super::github::{
    self, Commenting, FactoryIdentity, IssueDetail, IssueSnapshot, MARKER, OwnComment, PullRequest,
    SnapshotIssue, TrackerError, as_posted_body,
};
use super::ledger::events::{Cause, CauseStep, Event, Outcome, PrEnd, causes};
use super::ledger::{Ledger, LedgerError};
use super::lifecycle::{Action, Event as LifecycleEvent, InvalidTransition, State, transition};
use super::messages::{self, Message, WorkLeft};
use super::placing;
use super::text;
use super::worker::{
    CreateWorkspace, FleetView, HostWorker, LeaseLost, Target, Worker, WorkerError,
};
use crate::clock::Clock;
use crate::factory::director_thread::Happened;
use crate::factory::ledger::steps::Step;
use crate::lock::lock;
use crate::sessions::factory::SendRefused;
use crate::sessions::result_line::SAID_STUCK;
use crate::store::StoreError;
use crate::store::factory::StoredResumeAsk;
use crate::workspaces::{Checkout, FactoryTag, Setup};
use progress::{Current, Seen, SendTries};

fn not_this_steps_state(run: &RunId, state: Option<State>) -> String {
    format!(
        "run {run} is in state {}, which another step owns",
        state.map_or("none", State::name)
    )
}

/// What a step of a run can fail with.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error(transparent)]
    Tracker(#[from] TrackerError),
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Transition(#[from] InvalidTransition),
    #[error(transparent)]
    Worker(#[from] WorkerError),
    #[error(transparent)]
    Send(#[from] SendRefused),
    /// The lease is lost: nothing was done.
    #[error(transparent)]
    LeaseLost(#[from] LeaseLost),
    /// A send to a session waits for the send `key` to it, which may have typed and is not
    /// known typed. Nothing was asked of the worker; the pending key is to be sent again first.
    #[error("a send to the session waits for its send {key}, which may have been typed")]
    SendPending { key: String },
    /// A send to `session` waits for the fleet to show its turn, whose prompt count guards the
    /// send. Nothing was written or asked of the worker.
    #[error("the fleet shows no turn for session {session}: no prompt count to send under")]
    NoPromptCount { session: SessionId },
    /// An older run of the issue has its gate running, so nothing was called or written.
    #[error("the gate of run {run} is running")]
    GateRunning { run: RunId },
    /// A record that cannot be what it must be: a session id that is not one, say.
    #[error("{0}")]
    Invalid(String),
}

/// The project a run belongs to: its id in P1, its repo and who the factory is there: the login
/// it acts as, the project's other logins and, when the repo owner's GitHub App is held, its bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunProject {
    pub id: ProjectId,
    /// `owner/name`.
    pub repo: String,
    pub fleet_login: String,
    pub logins: Vec<String>,
    /// The bot login (`<slug>[bot]`) of the GitHub App held for the repo's owner, which is the
    /// factory as the login is: its comments, its claim and its pull requests are the
    /// factory's own. It is also trusted as an instructor is: its `factory:ready` label
    /// approves an issue and its edits and renames leave the text approved, which the login's
    /// do not unless the login is an instructor. `None` when no App is held for the owner or
    /// its slug could not be read: the factory is its logins alone.
    pub bot: Option<String>,
    /// The host kind new claims are placed at with no machine asked for, `None` for a fleet
    /// project. A claim marker naming it is the project's own, and so is one that names a run of
    /// `finishing`, each run there not yet finished, at the host kind it was claimed at.
    pub host: Option<foundry_proto::factory::HostKind>,
    pub finishing: BTreeMap<RunId, foundry_proto::factory::HostKind>,
    pub host_login: Option<String>,
    pub overflow: Option<foundry_proto::factory::HostKind>,
}

impl RunProject {
    pub fn claims_on(&self) -> Option<foundry_proto::factory::HostKind> {
        self.host.or(self.overflow)
    }

    pub fn owns_host_claim(&self, kind: foundry_proto::factory::HostKind, run: &RunId) -> bool {
        self.host == Some(kind)
            || self.overflow == Some(kind)
            || self.finishing.get(run) == Some(&kind)
    }

    pub fn login_on(&self, host: Option<foundry_proto::factory::HostKind>) -> &str {
        match (host, &self.host_login) {
            (Some(_), Some(login)) => login,
            _ => &self.fleet_login,
        }
    }

    pub fn identity(&self) -> FactoryIdentity {
        let mut logins: Vec<String> = Vec::new();
        let on_host = self.host.is_some() || self.overflow.is_some() || !self.finishing.is_empty();
        for login in std::iter::once(&self.fleet_login)
            .chain(&self.logins)
            .chain(self.host_login.iter().filter(|_| on_host))
        {
            if !crate::secrets::lists_login(&logins, login) {
                logins.push(login.clone());
            }
        }
        FactoryIdentity {
            logins,
            bots: self.bot.clone().into_iter().collect(),
        }
    }

    fn read_only_workspace(
        &self,
        view: &dyn FleetView,
        target: Target,
        name: String,
        sha: &str,
        run: String,
    ) -> CreateWorkspace {
        CreateWorkspace {
            project: self.id,
            name,
            checkout: Checkout::Commit {
                sha: sha.to_owned(),
            },
            setup: Setup::None,
            tag: FactoryTag {
                project: self.id,
                run,
            },
            turn_mode: TurnMode::default(),
            login: view
                .protocol(target)
                .is_some_and(|since| since >= CREATE_LOGIN_SINCE)
                .then(|| self.fleet_login.clone()),
        }
    }
}

/// The factory settings a run reads: the fleet's (the model and effort a session starts with,
/// whether claims are paused), the project's (its own pause) and the fleet's machines, whose
/// names its comments show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunSettings {
    pub fleet: FactorySettings,
    pub project: ProjectFactory,
    /// The fleet's machines as the shared settings name them.
    pub machines: Vec<Machine>,
    pub claim_mode: TurnMode,
    pub director: DirectorSettings,
}

pub fn turn_mode(events: &[RunEvent]) -> TurnMode {
    if events
        .iter()
        .filter_map(progress::step_text)
        .any(|step| Step::parse(&step) == Step::TurnModeRelay)
    {
        TurnMode::Relay
    } else {
        TurnMode::Headless
    }
}

/// What a step of a run calls. Everything is borrowed for one pass.
pub struct RunContext<'a> {
    pub calls: Calls<'a>,
    /// What the fleet shows this pass.
    pub view: &'a dyn FleetView,
    pub ledger: &'a Ledger,
    pub project: &'a RunProject,
    /// The project's `factory` config: its instructors, base and limits.
    pub config: &'a ProjectConfig,
    pub settings: &'a RunSettings,
    /// The clock that counts through sleep, for every wait the factory measures.
    pub clock: &'a dyn Clock,
    /// The project's open `factory:*` issues as the pass's snapshot read them; `None` when the
    /// pass has none, as in a test that builds a context by hand.
    pub snapshot: Option<Arc<IssueSnapshot>>,
    /// What the run steps keep from one pass to the next: held in the project's pass memo.
    pub reads: Arc<Mutex<RunReads>>,
    pub director: crate::factory::director_records::DirectorRecords,
}

/// How long a building run's reads that repeat on a change of its issue (`text_stop`'s
/// approval read, `activity_since`) are kept while the issue's `updatedAt` stays put: a change
/// `updatedAt` does not show cannot last a whole build.
pub const RUN_READS_BACKSTOP: Duration = Duration::from_secs(30 * 60);

const PULL_REQUEST_UNREAD: &str = "Reading the pull request…";

/// What the run steps keep from one pass to the next, by run, so that a read about the run's
/// issue repeats only when the issue's `updatedAt` in the snapshot moves or its timer comes
/// due. The project's pass memo holds it, and forgets each run that is no longer unfinished.
#[derive(Debug, Default)]
pub struct RunReads {
    runs: BTreeMap<RunId, Kept>,
    pub(super) shadows: shadow::Shadows,
    archive_owed: bool,
    pub(in crate::factory) queue: super::queue::members::Queues,
    unanswered: BTreeMap<RunId, Unanswered>,
}

#[derive(Debug)]
struct Unanswered {
    version: u64,
    since: Duration,
}

#[derive(Debug, Clone, Copy)]
struct NotShown {
    online: bool,
    since: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CiRead {
    Pull,
    Checks,
}

/// What one run keeps.
#[derive(Debug, Default)]
struct Kept {
    /// `text_stop`'s last answer.
    text_stop: Option<KeptRead<TextAnswer>>,
    /// An `activity_since` read of a building run that found nothing new.
    activity: Option<KeptRead<()>>,
    /// A `pr-open` run's pull request as it was last read and found open.
    pull_request: Option<KeptPull>,
    last_merge: Option<MergeAnswer>,
    not_shown: Option<NotShown>,
    council_start: Option<Duration>,
    council_fault: Option<String>,
    merge_comment_tries: u32,
    merge_comment_tried: bool,
    merge_look: Option<MergeLook>,
    gate_session_stalled: Option<(SessionId, Duration)>,
    ci_failing: BTreeMap<CiRead, CiFailing>,
    carry_refused: Option<(u32, String)>,
}

#[derive(Debug, Clone, Copy)]
struct CiFailing {
    attempt: u32,
    since: Duration,
    this_pass: bool,
}

impl Kept {
    fn read_pull_request_again(&mut self) {
        if let Some(kept) = self.pull_request.take() {
            self.last_merge = Some(MergeAnswer {
                auto_resolve: false,
                ..kept.merge
            });
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MergeLook {
    pub(super) head: String,
    pub(super) left: bool,
    pub(super) at: Option<Duration>,
}

#[derive(Debug, Clone, Copy)]
struct KeptPull {
    at: Duration,
    merge: MergeAnswer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MergeAnswer {
    pub(super) conflicting: bool,
    pub(super) auto_resolve: bool,
    pub(super) blocked: Option<&'static str>,
    pub(super) again_after: Duration,
}

/// What one read about an issue found, kept with the issue's `updatedAt` in the snapshot it was
/// read beside and when it was read, on the clock. The run steps' kept reads, and the pass's
/// kept blockers and claims, all answer by it ([`KeptRead::holds`]).
#[derive(Debug)]
pub(crate) struct KeptRead<T> {
    /// What the read found.
    pub(crate) found: T,
    updated_at: String,
    at: Duration,
}

/// `text_stop`'s answer as one read gave it: the code and the public reason of a stop, or
/// `None` while the text stands.
pub(super) type TextAnswer = Option<(StuckCode, &'static str)>;

impl<T> KeptRead<T> {
    pub(crate) fn new(found: T, updated_at: &str, at: Duration) -> Self {
        Self {
            found,
            updated_at: updated_at.to_owned(),
            at,
        }
    }

    /// Whether this read still answers for an issue whose `updatedAt` is `updated_at`, at `now`:
    /// only a move of `updatedAt`, or `every` passing since the read, has it read again.
    pub(crate) fn holds(&self, updated_at: &str, now: Duration, every: Duration) -> bool {
        self.updated_at == updated_at && now.saturating_sub(self.at) < every
    }
}

impl RunReads {
    pub(crate) fn begin_pass(&mut self) {
        for kept in self.runs.values_mut() {
            kept.ci_failing
                .retain(|_, failing| std::mem::take(&mut failing.this_pass));
        }
    }

    /// Keeps only the runs `keep` answers true for.
    pub fn retain(&mut self, mut keep: impl FnMut(&RunId) -> bool) {
        self.runs.retain(|run, _| keep(run));
    }

    pub(super) fn owe_an_archive(&mut self) {
        self.archive_owed = true;
    }

    pub(in crate::factory) fn take_owed_archive(&mut self) -> bool {
        std::mem::take(&mut self.archive_owed)
    }

    pub(super) fn not_shown_for(&mut self, run: &RunId, online: bool, now: Duration) -> Duration {
        let kept = self.runs.entry(run.clone()).or_default();
        let wait = kept
            .not_shown
            .filter(|wait| wait.online == online)
            .unwrap_or(NotShown { online, since: now });
        kept.not_shown = Some(wait);
        now.saturating_sub(wait.since)
    }

    pub(super) fn is_shown(&mut self, run: &RunId) {
        if let Some(kept) = self.runs.get_mut(run) {
            kept.not_shown = None;
        }
    }

    pub(super) fn gate_session_stalled_for(
        &mut self,
        run: &RunId,
        session: SessionId,
        now: Duration,
    ) -> Duration {
        let kept = self.runs.entry(run.clone()).or_default();
        let stalled = kept
            .gate_session_stalled
            .filter(|(held, _)| *held == session)
            .unwrap_or((session, now));
        kept.gate_session_stalled = Some(stalled);
        now.saturating_sub(stalled.1)
    }

    pub(super) fn clear_gate_session_stalled(&mut self, run: &RunId) {
        if let Some(kept) = self.runs.get_mut(run) {
            kept.gate_session_stalled = None;
        }
    }

    pub(super) fn ci_read_failing_for(
        &mut self,
        run: &RunId,
        read: CiRead,
        attempt: u32,
        now: Duration,
    ) -> Duration {
        let kept = self.runs.entry(run.clone()).or_default();
        let since = kept
            .ci_failing
            .get(&read)
            .filter(|failing| failing.attempt == attempt)
            .map_or(now, |failing| failing.since);
        kept.ci_failing.insert(
            read,
            CiFailing {
                attempt,
                since,
                this_pass: true,
            },
        );
        now.saturating_sub(since)
    }

    pub(super) fn ci_read_answered(&mut self, run: &RunId, read: CiRead) {
        if let Some(kept) = self.runs.get_mut(run) {
            kept.ci_failing.remove(&read);
        }
    }

    pub(super) fn unanswered_for(&mut self, ask: &StoredResumeAsk, now: Duration) -> Duration {
        let kept = self
            .unanswered
            .entry(ask.record.run.clone())
            .or_insert(Unanswered {
                version: ask.version,
                since: now,
            });
        if kept.version != ask.version {
            *kept = Unanswered {
                version: ask.version,
                since: now,
            };
        }
        now.saturating_sub(kept.since)
    }

    pub(super) fn forget_unanswered(&mut self, run: &RunId) {
        self.unanswered.remove(run);
    }

    pub(crate) fn retain_unanswered(&mut self, starting: &[StoredResumeAsk]) {
        self.unanswered
            .retain(|run, _| starting.iter().any(|ask| ask.record.run == *run));
    }

    /// Whether anything is kept for `run`.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn holds_run(&self, run: &RunId) -> bool {
        self.runs.contains_key(run)
    }

    /// `text_stop`'s kept answer for `run`, when it was read beside the same `updated_at`,
    /// less than [`RUN_READS_BACKSTOP`] before `now`.
    pub(super) fn text_stop(
        &self,
        run: &RunId,
        updated_at: &str,
        now: Duration,
    ) -> Option<TextAnswer> {
        let kept = self.runs.get(run)?.text_stop.as_ref()?;
        kept.holds(updated_at, now, RUN_READS_BACKSTOP)
            .then(|| kept.found.clone())
    }

    pub(super) fn keep_text_stop(
        &mut self,
        run: &RunId,
        updated_at: &str,
        now: Duration,
        answer: TextAnswer,
    ) {
        self.runs.entry(run.clone()).or_default().text_stop =
            Some(KeptRead::new(answer, updated_at, now));
    }

    /// Whether `run`'s last `activity_since` read, which found nothing new, still answers.
    pub(super) fn activity_holds(&self, run: &RunId, updated_at: &str, now: Duration) -> bool {
        self.runs
            .get(run)
            .and_then(|kept| kept.activity.as_ref())
            .is_some_and(|read| read.holds(updated_at, now, RUN_READS_BACKSTOP))
    }

    pub(super) fn keep_activity(&mut self, run: &RunId, updated_at: &str, now: Duration) {
        self.runs.entry(run.clone()).or_default().activity =
            Some(KeptRead::new((), updated_at, now));
    }

    pub(super) fn pull_request_holds(&self, run: &RunId, now: Duration) -> bool {
        self.kept_pull(run)
            .is_some_and(|kept| now.saturating_sub(kept.at) < kept.merge.again_after)
    }

    pub(super) fn keep_pull_request(&mut self, run: &RunId, now: Duration, merge: MergeAnswer) {
        let kept = self.runs.entry(run.clone()).or_default();
        kept.pull_request = Some(KeptPull { at: now, merge });
        kept.last_merge = None;
    }

    pub(in crate::factory) fn forget_pull_request(&mut self, run: &RunId) {
        if let Some(kept) = self.runs.get_mut(run) {
            kept.pull_request = None;
            kept.last_merge = None;
        }
    }

    pub(super) fn read_pull_request_again(&mut self, run: &RunId) {
        if let Some(kept) = self.runs.get_mut(run) {
            kept.read_pull_request_again();
        }
    }

    pub(in crate::factory) fn forget_all_pull_requests(&mut self) {
        for kept in self.runs.values_mut() {
            kept.read_pull_request_again();
        }
    }

    fn kept_pull(&self, run: &RunId) -> Option<KeptPull> {
        self.runs.get(run)?.pull_request
    }

    pub(super) fn merge_answer(&self, run: &RunId) -> Option<MergeAnswer> {
        let kept = self.runs.get(run)?;
        kept.pull_request.map(|kept| kept.merge).or(kept.last_merge)
    }

    pub(super) fn council_start_holds(&self, run: &RunId, now: Duration, every: Duration) -> bool {
        self.runs
            .get(run)
            .and_then(|kept| kept.council_start)
            .is_some_and(|at| now.saturating_sub(at) < every)
    }

    pub(super) fn merge_comment_tries(&self, run: &RunId) -> u32 {
        self.runs
            .get(run)
            .map_or(0, |kept| kept.merge_comment_tries)
    }

    pub(super) fn keep_merge_comment_try(&mut self, run: &RunId) -> u32 {
        let kept = self.runs.entry(run.clone()).or_default();
        kept.merge_comment_tries += 1;
        kept.merge_comment_tries
    }

    pub(super) fn keep_merge_comment_tried(&mut self, run: &RunId, tried: bool) {
        if tried || self.runs.contains_key(run) {
            let kept = self.runs.entry(run.clone()).or_default();
            kept.merge_comment_tried = tried;
        }
    }

    pub(super) fn take_merge_comment_tried(&mut self, run: &RunId) -> bool {
        self.runs
            .get_mut(run)
            .is_some_and(|kept| std::mem::take(&mut kept.merge_comment_tried))
    }

    pub(super) fn merge_look(&self, run: &RunId) -> Option<MergeLook> {
        self.runs.get(run)?.merge_look.clone()
    }

    pub(super) fn keep_merge_look(&mut self, run: &RunId, look: Option<MergeLook>) {
        self.runs.entry(run.clone()).or_default().merge_look = look;
    }

    pub fn merge_left(&self, run: &RunId) -> bool {
        self.merge_look(run).is_some_and(|look| look.left)
    }

    pub(super) fn carry_refused(&self, run: &RunId, attempt: u32, sha: &str) -> bool {
        self.runs
            .get(run)
            .and_then(|kept| kept.carry_refused.as_ref())
            .is_some_and(|(refused, head)| *refused == attempt && head.eq_ignore_ascii_case(sha))
    }

    pub(super) fn keep_carry_refused(&mut self, run: &RunId, attempt: u32, sha: &str) {
        self.runs.entry(run.clone()).or_default().carry_refused = Some((attempt, sha.to_owned()));
    }

    pub(super) fn keep_council_start(&mut self, run: &RunId, now: Duration) {
        let kept = self.runs.entry(run.clone()).or_default();
        kept.council_start = Some(now);
        kept.council_fault = None;
    }

    pub(super) fn council_fault(&self, run: &RunId) -> Option<String> {
        self.runs.get(run)?.council_fault.clone()
    }

    pub(super) fn keep_council_fault(&mut self, run: &RunId, fault: &str) {
        self.runs.entry(run.clone()).or_default().council_fault = Some(fault.to_owned());
    }

    pub(crate) fn conflicting(&self, run: &RunId) -> bool {
        self.merge_answer(run)
            .is_some_and(|merge| merge.conflicting)
    }

    pub(in crate::factory) fn should_auto_resolve(&self, run: &RunId) -> bool {
        self.merge_answer(run)
            .is_some_and(|merge| merge.auto_resolve)
    }

    pub(crate) fn merge_blocked(&self, run: &RunId) -> Option<String> {
        self.merge_answer(run)
            .map_or(Some(PULL_REQUEST_UNREAD), |merge| merge.blocked)
            .map(str::to_owned)
    }
}

impl<'a> RunContext<'a> {
    pub fn target_name(&self, target: Target) -> String {
        messages::target_name(target, &self.settings.machines)
    }

    pub(super) fn not_heard(&self, target: Target) -> Option<String> {
        placing::has_not_heard(self.view.held(target), self.project.id)
            .then(|| placing::not_heard(&self.target_name(target)))
    }

    /// The issue numbered `issue` as the pass's snapshot holds it: `None` with no snapshot, or
    /// for an issue it does not hold.
    pub fn snapped(&self, issue: u64) -> Option<&SnapshotIssue> {
        self.snapshot.as_deref()?.issue(issue)
    }

    /// What the run steps keep from one pass to the next.
    pub(in crate::factory) fn reads(&self) -> MutexGuard<'_, RunReads> {
        lock(&self.reads)
    }

    /// Passes while the lease is held.
    pub fn held(&self) -> Result<u64, RunError> {
        self.calls.held()
    }

    pub fn tracker(&self) -> Result<&'a dyn Commenting, RunError> {
        self.calls.tracker()
    }

    pub fn worker(&self) -> Result<&'a dyn Worker, RunError> {
        self.calls.worker()
    }

    pub(super) fn suite_elsewhere(&self, target: Target) -> bool {
        self.config.review_gate
            && self
                .view
                .protocol(target)
                .is_some_and(|speaks| speaks >= SUITE_ELSEWHERE_SINCE)
    }

    pub fn host(&self) -> Result<Option<&'a dyn HostWorker>, RunError> {
        Ok(self.calls.worker()?.host())
    }

    pub fn hide(&self, text: &str) -> String {
        self.calls.hide(text)
    }

    /// The repo, `owner/name`.
    pub fn repo(&self) -> &str {
        &self.project.repo
    }

    /// The label of `issue` moved to `state`.
    pub fn set_state(&self, issue: u64, state: State) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.set_state(self.repo(), issue, state)?)
    }

    /// The project's login assigned to `issue`.
    pub fn assign(&self, issue: u64, login: &str) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.assign(self.repo(), issue, login)?)
    }

    pub fn acting_login(&self, seen: &Seen) -> &str {
        self.project
            .login_on(foundry_proto::factory::Target::claimed_host(
                seen.machine.as_deref(),
            ))
    }

    pub fn claiming_login(&self, target: &Target) -> &str {
        self.project.login_on(match target {
            Target::Host(kind) => Some(*kind),
            Target::Machine(_) => None,
        })
    }

    /// Every login of the project taken off `issue`, since a claim may have been made as
    /// another than the acting one. A project with one login takes it off with no read. With
    /// more, the issue is read and only those of them that are its assignees are taken off, one
    /// call each, so a fallback login GitHub cannot assign there is never asked off it.
    pub fn unassign(&self, issue: u64) -> Result<(), RunError> {
        let tracker = self.calls.tracker()?;
        let own = self.project.identity().logins;
        if let [login] = own.as_slice() {
            return Ok(tracker.unassign(self.repo(), issue, login)?);
        }
        let assignees = tracker.issue(self.repo(), issue)?.assignees;
        for login in &own {
            if crate::secrets::lists_login(&assignees, login) {
                self.calls.tracker()?.unassign(self.repo(), issue, login)?;
            }
        }
        Ok(())
    }

    /// A comment on `issue`.
    pub fn post_comment(&self, issue: u64, body: &str) -> Result<(), RunError> {
        Ok(self
            .calls
            .tracker()?
            .post_comment(self.repo(), issue, body)?)
    }

    pub fn post_decision(&self, issue: u64, run: &RunId, body: &str) -> Result<(), RunError> {
        Ok(self
            .calls
            .tracker()?
            .post_decision(self.repo(), issue, run, body)?)
    }

    /// The issue's status comment, written or edited.
    pub fn upsert_status(&self, issue: u64, body: &str) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.upsert_status_comment(
            self.repo(),
            issue,
            &self.project.identity(),
            body,
        )?)
    }

    /// A comment on pull request `pr`.
    pub fn comment_on_pr(&self, pr: u64, body: &str) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.comment_on_pr(self.repo(), pr, body)?)
    }

    /// Pull request `pr` taken out of draft.
    pub fn mark_pr_ready(&self, pr: u64) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.mark_pr_ready(self.repo(), pr)?)
    }

    /// Pull request `pr` put back to draft.
    pub fn mark_pr_draft(&self, pr: u64) -> Result<(), RunError> {
        Ok(self.calls.tracker()?.mark_pr_draft(self.repo(), pr)?)
    }

    /// A workspace made at `target`.
    pub fn create(
        &self,
        target: Target,
        request: super::worker::CreateWorkspace,
    ) -> Result<WorkspaceId, RunError> {
        Ok(self.calls.worker()?.create(target, request)?)
    }

    /// A factory session started in `workspace` with `first` as its first message.
    pub fn start_session(
        &self,
        workspace: WorkspaceId,
        start: crate::sessions::factory::FactoryStart,
        first: Message,
    ) -> Result<SessionId, RunError> {
        Ok(self
            .calls
            .worker()?
            .start_session(workspace, start, first)?)
    }

    /// The output of `terminal`, from its end.
    pub fn tail(&self, terminal: foundry_proto::ids::TerminalId) -> Result<String, RunError> {
        Ok(self.calls.worker()?.tail(terminal)?)
    }

    /// `message` sent to `session`, when its count of prompts is not above `only_if_prompts`.
    pub fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, RunError> {
        Ok(self
            .calls
            .worker()?
            .send(session, message, only_if_prompts)?)
    }

    /// Every factory session of `workspace` ended. One the fleet shows archived has none left,
    /// and its owner, which no longer knows it, would refuse the call on every pass.
    pub fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        let worker = self.calls.worker()?;
        if self.view.archived(workspace) {
            return Ok(());
        }
        Ok(worker.end_sessions(workspace)?)
    }

    /// `workspace` archived, forced. One the fleet shows archived already is: its owner's
    /// record says so.
    pub fn archive(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        let worker = self.calls.worker()?;
        if self.view.archived(workspace) {
            return Ok(());
        }
        Ok(worker.archive(workspace)?)
    }

    /// One more step of the setup of `workspace` taken.
    pub fn advance(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        Ok(self.calls.worker()?.advance(workspace)?)
    }

    /// `workspace` put at rest.
    pub fn rest(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        Ok(self.calls.worker()?.rest(workspace)?)
    }

    /// `workspace` woken from rest.
    pub fn wake(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        Ok(self.calls.worker()?.wake(workspace)?)
    }

    /// `workspace` kept, with its files, and what it runs ended.
    pub fn keep(&self, workspace: WorkspaceId) -> Result<(), RunError> {
        Ok(self.calls.worker()?.keep(workspace)?)
    }

    /// `event` written to `run`'s ledger.
    pub fn record(&self, run: &RunId, event: Event, cause: &Cause) -> Result<(), RunError> {
        self.ledger.write(run, &event, cause)?;
        Ok(())
    }

    pub fn record_all(&self, run: &RunId, events: &[(Event, Cause)]) -> Result<(), RunError> {
        self.ledger.write_all(run, events)?;
        Ok(())
    }

    pub fn write_step(&self, run: &RunId, step: &Step, cause: &Cause) -> Result<(), RunError> {
        self.record(
            run,
            Event::StepChanged {
                step: step.to_string(),
            },
            cause,
        )
    }

    pub fn write_step_telling(
        &self,
        run: &RunId,
        step: &Step,
        cause: &Cause,
        happened: Happened,
    ) -> Result<(), RunError> {
        let event = Event::StepChanged {
            step: step.to_string(),
        };
        self.ledger
            .write_telling(run, &event, cause, Some(happened))?;
        Ok(())
    }

    /// The events of `run`, read as a [`Seen`].
    pub fn seen(&self, run: &RunId) -> Result<Seen, RunError> {
        Ok(progress::read_progress(&self.ledger.read(run)?))
    }
}

/// Where the issue stands while the stuck actions are applied. `thread_id` and `worktree` start
/// from the ledger and move as this call launches and stops the session.
#[derive(Clone, Debug)]
pub struct Progress {
    /// The run, whose ledger every line is written to.
    pub run: RunId,
    /// The step running, for the cause of every line written here.
    pub step: CauseStep,
    pub state: State,
    /// The session's id, once launched.
    pub thread_id: Option<String>,
    pub worktree: Option<String>,
    pub launch_sent: bool,
    /// The machine of the run's newest workspace as the ledger writes it
    /// ([`progress::run_machine`]), which the status comment names; a relaunch sets it to its
    /// target.
    pub machine: Option<String>,
    /// The run's newest pull request, for the status comment; none when absent.
    pub pr: Option<u64>,
    /// Why the run is stopping, set by [`go_stuck`] for the stuck comment; none otherwise.
    pub stop: Option<Stop>,
    /// What the ledger said when the step began: the comment-once guards read it.
    pub seen: Seen,
    /// The ledger already says the gate results are on the pull request.
    pub gate_results_posted: bool,
}

/// A message to the session that a forwarded comment or body edit carries, and for a body edit
/// the `body-edit-forwarded <edited_at>` step that records it. An action whose part is missing
/// is an [`InvalidTransition`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardPayload {
    pub message: Message,
    pub step: Option<Step>,
}

/// What a failure sent back carries that the ledger does not: the message, and the attempt and
/// run ordinal recorded as sent back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendPayload {
    pub message: Message,
    pub attempt: u32,
    pub run_ordinal: u32,
}

/// What the gate's and the forwards' actions carry that the ledger does not. An action whose
/// part is missing is an [`InvalidTransition`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionPayload {
    /// What `forward-comment` and `forward-body-edit` send.
    pub forward: Option<ForwardPayload>,
    /// The results comment `post-gate-results` posts on the pull request.
    pub comment: Option<String>,
    /// The failure `send-gate-failure` sends back.
    pub send: Option<SendPayload>,
}

/// Where the issue stands, from what the ledger says. `fallback` is the state of a run that has none yet.
pub fn progress_from(run: &RunId, step: CauseStep, seen: &Seen, fallback: State) -> Progress {
    let current = seen.current.as_ref();
    Progress {
        run: run.clone(),
        step,
        state: seen.state.unwrap_or(fallback),
        thread_id: current.and_then(|current| current.session.clone()),
        worktree: current.map(|current| current.workspace.clone()),
        launch_sent: current.is_some_and(|current| current.launch_sent),
        machine: progress::run_machine(seen),
        pr: seen.last_pr.as_ref().map(|pull| pull.pr),
        stop: None,
        seen: seen.clone(),
        gate_results_posted: seen.results_posted,
    }
}

/// `config` with the base the run's launch recorded (`Seen.base`, the issue's `## Base`), else
/// its own. Where a run's context is built, so every reader of `config.base` follows the run's
/// base.
pub fn run_config(config: &ProjectConfig, base: Option<&str>) -> ProjectConfig {
    match base {
        Some(base) if base != config.base => ProjectConfig {
            base: base.to_owned(),
            ..config.clone()
        },
        _ => config.clone(),
    }
}

/// The label, the status comment and the ledger line that follow a launch. Safe to repeat.
pub fn finish_building(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
) -> Result<(), RunError> {
    let (_, actions) = transition(at.state, &LifecycleEvent::SessionStarting)?;
    let cause = Cause::new(at.step, "session-started");
    apply_actions(ctx, issue, at, &actions, &cause, &ActionPayload::default())
}

/// Carries out the actions a transition asks for, in order. The label, release and status
/// comment are repeated safely; the two comments are posted once, as `at.seen` says.
/// `state_changed` is written last, so a ledger showing the old state means the transition may
/// be unfinished and runs again. Gate and forward actions without their payload are an
/// [`InvalidTransition`].
pub fn apply_actions(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
    actions: &[Action],
    cause: &Cause,
    payload: &ActionPayload,
) -> Result<(), RunError> {
    let invalid = |at: &Progress, action: &Action| {
        RunError::Transition(InvalidTransition {
            state: at.state,
            event: action.name(),
        })
    };
    let mut moved_to: Option<State> = None;
    for action in actions {
        match action {
            // Launched already.
            Action::LaunchSession => {}
            Action::PostQuestions { questions } => {
                if !at.seen.questions_posted {
                    post_once(
                        ctx,
                        &at.run,
                        issue,
                        |above| Step::QuestionsCommenting {
                            above: Some(above.to_string()),
                        },
                        at.seen.questions_commenting,
                        &messages::questions(questions),
                        cause,
                    )?;
                    ctx.record(
                        &at.run,
                        Event::QuestionsPosted {
                            questions: questions.clone(),
                        },
                        cause,
                    )?;
                }
            }
            Action::PostStuckComment { reason } => {
                if at.seen.stuck.is_none() {
                    if at.seen.stuck_stop.is_none()
                        && let Some(stop) = &at.stop
                    {
                        // The detail goes in a plain step of its own, which the ledger hides
                        // as it hides the `stuck` line. The decision holds short fields only:
                        // no detail and no output of a session or a setup, which the ledger's
                        // hiding cannot see through a JSON escape and cuts from its front past
                        // 64 KB. A resumed path reads the detail step back and the output again
                        // from where it came (`setup-failed` reads the tail; a session's text
                        // is its turn's, task 23's to read).
                        if let Some(detail) = &stop.detail {
                            ctx.write_step(
                                &at.run,
                                &Step::StuckDetail {
                                    detail: detail.clone(),
                                },
                                cause,
                            )?;
                        }
                        let decision = StuckStop {
                            code: StuckCode::from(cause.reason.as_str()),
                            stop: Stop {
                                reason: stop.reason.clone(),
                                detail: None,
                                session_text: None,
                                recorded_text: None,
                                branch: stop.branch.clone(),
                                commits_ahead: stop.commits_ahead,
                                api_error: stop.api_error.clone(),
                                sandbox: stop.sandbox,
                            },
                        };
                        let json = serde_json::to_string(&decision)
                            .map_err(|error| RunError::Invalid(error.to_string()))?;
                        ctx.write_step(&at.run, &Step::StuckStop { decision: json }, cause)?;
                    }
                    // The lifecycle's reason is the recorded one and may hold detail the public
                    // must not read, so without a stop the comment says only this.
                    let work = at.stop.as_ref().and_then(|stop| {
                        stop.branch.as_ref().map(|branch| WorkLeft {
                            branch: branch.clone(),
                            commits_ahead: stop.commits_ahead,
                            base: ctx.config.base.clone(),
                        })
                    });
                    let machine = progress::stuck_machine(&at.seen).map(|m| ctx.target_name(m));
                    let asked =
                        question::asked_of(ctx, &at.run, &StuckCode::from(cause.reason.as_str()))?;
                    let (why, said) = match &at.stop {
                        None => ("the factory stopped this run", None),
                        Some(stop) => (stop.reason.as_str(), stop.session_text.as_deref()),
                    };
                    // A run claimed at a host keeps its stopped workspace for a while (P2c, V7).
                    let host = Target::claimed_host(at.machine.as_deref());
                    let kept = host
                        .filter(|_| at.worktree.is_some())
                        .map(|kind| messages::kept_on_host(kind, stop::HOST_KEPT_FOR));
                    // The intent is found: the post may have landed, with text this pass no
                    // longer holds (the session's), so a newer comment of ours that opens as a
                    // stuck comment does is taken as it.
                    if asked.is_none() && !at.seen.resume_by_comment {
                        ctx.write_step(&at.run, &Step::ResumeByComment, cause)?;
                    }
                    let post = || match &asked {
                        Some(asked) => {
                            let mut notes =
                                messages::stuck_notes(why, said, work.as_ref(), machine.as_deref());
                            notes.extend(kept.clone());
                            let body = decision::comment(asked, &notes);
                            ctx.post_decision(issue, &at.run, &body)
                        }
                        None => {
                            let body =
                                messages::stuck(why, said, work.as_ref(), machine.as_deref());
                            let body = match &kept {
                                Some(kept) => format!("{body}\n\n{kept}"),
                                None => body,
                            };
                            ctx.post_comment(issue, &body)
                        }
                    };
                    match at.seen.stuck_commenting {
                        None => {
                            let above = newest_own_id(ctx, issue)?;
                            ctx.write_step(
                                &at.run,
                                &Step::StuckCommenting { above: Some(above) },
                                cause,
                            )?;
                            post()?;
                        }
                        Some(above) => {
                            let landed = match &asked {
                                Some(_) => decision_above(ctx, issue, &at.run, above)?,
                                None => {
                                    let own = own_comments(ctx, issue)?;
                                    github::newest_opening(own, STUCK_HEADER, above).is_some()
                                }
                            };
                            if !landed {
                                post()?;
                            }
                        }
                    }
                    ctx.record(
                        &at.run,
                        Event::Stuck {
                            reason: reason.clone(),
                            branch: work.as_ref().map(|work| work.branch.clone()),
                            commits_ahead: work.as_ref().and_then(|work| work.commits_ahead),
                        },
                        cause,
                    )?;
                }
            }
            Action::SetLabel { state } => {
                ctx.set_state(issue, *state)?;
                moved_to = Some(*state);
            }
            Action::AssignToMachine => ctx.assign(issue, ctx.acting_login(&at.seen))?,
            Action::Unassign => ctx.unassign(issue)?,
            Action::MarkPrDraft { pr } => ctx.mark_pr_draft(*pr)?,
            Action::MarkPrReady { pr } => ctx.mark_pr_ready(*pr)?,
            Action::PostGateResults { pr } => {
                if at.gate_results_posted {
                    continue;
                }
                let Some(body) = &payload.comment else {
                    return Err(invalid(at, action));
                };
                post_once_on_pr(
                    ctx,
                    &at.run,
                    *pr,
                    at.seen.gate_commenting,
                    body,
                    &Cause::new(at.step, "gate-results-commenting"),
                )?;
                ctx.write_step(
                    &at.run,
                    &Step::GateResultsPosted,
                    &Cause::new(at.step, "gate-results-posted"),
                )?;
                at.gate_results_posted = true;
            }
            Action::SendGateFailure { .. } => {
                let (Some(thread), Some(send)) = (&at.thread_id, &payload.send) else {
                    return Err(invalid(at, action));
                };
                let session = session_id(thread)?;
                if let Some(forward) = pending_forward(&at.seen) {
                    settle_send(ctx, &at.run, at.step, &mut at.seen, session, &forward)?;
                }
                send_once(
                    ctx,
                    at,
                    session,
                    send.message.clone(),
                    &format!("gate-failure {} {}", send.attempt, send.run_ordinal),
                )?;
                ctx.record(
                    &at.run,
                    Event::GateSentBack {
                        attempt: send.attempt,
                        run_ordinal: send.run_ordinal,
                    },
                    &Cause::new(at.step, cause.reason.clone()).attempt(send.attempt),
                )?;
            }
            Action::ForwardComment { comment_id } => {
                let (Some(thread), Some(send)) = (&at.thread_id, &payload.forward) else {
                    return Err(invalid(at, action));
                };
                let forward = Forward::Comment(comment_id.clone());
                send_once(
                    ctx,
                    at,
                    session_id(thread)?,
                    send.message.clone(),
                    &forward.key(),
                )?;
                forward.record(ctx, &at.run, &mut at.seen, cause)?;
            }
            Action::ForwardBodyEdit => {
                let (Some(thread), Some(send)) = (&at.thread_id, &payload.forward) else {
                    return Err(invalid(at, action));
                };
                let Some(Step::BodyEditForwarded { edited_at }) = &send.step else {
                    return Err(invalid(at, action));
                };
                let forward = Forward::BodyEdit(edited_at.clone());
                send_once(
                    ctx,
                    at,
                    session_id(thread)?,
                    send.message.clone(),
                    &forward.key(),
                )?;
                forward.record(ctx, &at.run, &mut at.seen, cause)?;
            }
            Action::UpdateStatusComment => {
                let machine = match at.machine.as_deref() {
                    None => "none".to_owned(),
                    Some(text) => text
                        .parse::<Target>()
                        .map_or_else(|_| text.to_owned(), |target| ctx.target_name(target)),
                };
                let body = messages::status(
                    moved_to.unwrap_or(at.state),
                    &machine,
                    at.thread_id.as_deref(),
                    at.pr,
                );
                ctx.upsert_status(issue, &body)?;
            }
            Action::PostUnapproved { .. } => return Err(invalid(at, action)),
        }
    }
    if let Some(to) = moved_to
        && to != at.state
    {
        ctx.record(&at.run, Event::StateChanged { from: at.state, to }, cause)?;
        at.state = to;
    }
    Ok(())
}

/// The key of a send other than `key` that may have typed and is not known typed: the one
/// [`send_once`] refuses every other send for ([`RunError::SendPending`]). The first in the
/// order `seen.sends` keeps them, if there are several.
pub(super) fn pending_send<'a>(seen: &'a Seen, key: &str) -> Option<&'a str> {
    seen.sends
        .iter()
        .find(|(other, sent)| other.as_str() != key && sent.pending())
        .map(|(other, _)| other.as_str())
}

pub(super) fn pending_forward(seen: &Seen) -> Option<String> {
    pending_send(seen, "")
        .filter(|key| crate::factory::ledger::steps::is_forward(key))
        .map(str::to_owned)
}

pub(super) enum Forward {
    Comment(String),
    BodyEdit(String),
}

impl Forward {
    pub(super) fn key(&self) -> String {
        match self {
            Forward::Comment(comment_id) => format!("forward-comment {comment_id}"),
            Forward::BodyEdit(edited_at) => format!(
                "forward-body-edit {}",
                Step::BodyEditForwarded {
                    edited_at: edited_at.clone(),
                }
            ),
        }
    }

    fn of_key(key: &str) -> Option<Self> {
        if let Some(comment_id) = key.strip_prefix("forward-comment ") {
            return Some(Forward::Comment(comment_id.to_owned()));
        }
        match Step::parse(key.strip_prefix("forward-body-edit ")?) {
            Step::BodyEditForwarded { edited_at } => Some(Forward::BodyEdit(edited_at)),
            _ => None,
        }
    }

    fn record(
        &self,
        ctx: &RunContext<'_>,
        run: &RunId,
        seen: &mut Seen,
        cause: &Cause,
    ) -> Result<(), RunError> {
        match self {
            Forward::Comment(comment_id) => {
                ctx.record(
                    run,
                    Event::CommentForwarded {
                        comment_id: comment_id.clone(),
                    },
                    cause,
                )?;
                seen.forwarded.insert(comment_id.clone());
            }
            Forward::BodyEdit(edited_at) => {
                ctx.write_step(
                    run,
                    &Step::BodyEditForwarded {
                        edited_at: edited_at.clone(),
                    },
                    cause,
                )?;
                seen.body_edits.insert(edited_at.clone());
            }
        }
        seen.idle_forward_wait = None;
        Ok(())
    }
}

pub(super) fn settle_pending_sends(
    ctx: &RunContext<'_>,
    run: &RunId,
    step: CauseStep,
    seen: &Seen,
    session: SessionId,
    key: &str,
) -> Result<Option<String>, RunError> {
    let prompts = ctx.view.session_turn(session).map(|turn| turn.prompts);
    for (other, sent) in &seen.sends {
        if other.as_str() == key || !sent.pending() {
            continue;
        }
        if prompts.is_some_and(|prompts| prompts > sent.count) {
            record_send_typed(ctx, run, step, other)?;
            continue;
        }
        return Ok(Some(other.clone()));
    }
    Ok(None)
}

/// Records that the message under `key` is known typed: the step `send-typed <key>`, written
/// by `step` of the runner.
pub(super) fn record_send_typed(
    ctx: &RunContext<'_>,
    run: &RunId,
    step: CauseStep,
    key: &str,
) -> Result<(), RunError> {
    ctx.write_step(
        run,
        &Step::SendTyped {
            key: key.to_owned(),
        },
        &Cause::new(step, "send-typed"),
    )
}

pub(super) fn record_send_refused(
    ctx: &RunContext<'_>,
    run: &RunId,
    step: CauseStep,
    key: &str,
) -> Result<(), RunError> {
    ctx.write_step(
        run,
        &Step::SendRefused {
            key: key.to_owned(),
        },
        &Cause::new(step, "send-refused"),
    )
}

pub(super) fn settle_send(
    ctx: &RunContext<'_>,
    run: &RunId,
    step: CauseStep,
    seen: &mut Seen,
    session: SessionId,
    key: &str,
) -> Result<bool, RunError> {
    let (Some(sent), Some(turn)) = (seen.sends.get_mut(key), ctx.view.session_turn(session)) else {
        return Ok(false);
    };
    if turn.prompts > sent.count {
        record_send_typed(ctx, run, step, key)?;
        sent.typed = true;
        if let Some(forward) = Forward::of_key(key) {
            forward.record(ctx, run, seen, &Cause::new(step, "send-typed"))?;
        }
        return Ok(true);
    }
    for _ in sent.refused..sent.tries {
        record_send_refused(ctx, run, step, key)?;
    }
    sent.refused = sent.tries;
    Ok(false)
}

/// A message sent once to a session that has taken its launch (the launch and its resend by
/// count are sent by start.rs, before the session shows a turn). Every try goes under the
/// session's prompt count, so that a try whose line was typed is refused instead of typed again.
/// The `key` names the message in the ledger: each try writes `send-intent <key> <count>` before
/// the worker is asked, `send-refused <key>` after a refusal that typed nothing, and
/// `send-typed <key>` once the message is known typed.
///
/// The rule:
/// - A try that may have typed (its answer was lost, or the worker failed) keeps the key
///   pending. Every later try of the key goes under that try's count, and a count risen above
///   it is the message typed. A later try's refusal is of that try only.
/// - One message at a time per session: while a key is pending, a send of any other key waits
///   ([`RunError::SendPending`] names it), so no other send can raise the count the pending one
///   is judged by. A key stops being pending once it is known typed, or when its only tries were
///   refused.
/// - A key with no try that may have typed reads the count anew, and a count risen above it is
///   other prompts: the risen count is recorded and the next pass sends under it.
/// - No count, no send: a session the fleet shows no turn for waits
///   ([`RunError::NoPromptCount`]). A lost lease stops a try before its intent is written.
///
/// A prompt the session gets from anywhere else (a person typing in its terminal) also raises
/// the count, and reads as the pending message typed: the count cannot tell them apart.
/// `apply_actions` makes at most one send per session per call.
fn send_once(
    ctx: &RunContext<'_>,
    at: &Progress,
    session: SessionId,
    message: Message,
    key: &str,
) -> Result<(), RunError> {
    let before = at.seen.sends.get(key);
    if before.is_some_and(|sent| sent.typed) {
        return Ok(());
    }
    if let Some(other) = settle_pending_sends(ctx, &at.run, at.step, &at.seen, session, key)? {
        return Err(RunError::SendPending { key: other });
    }
    let may_have_typed = before.is_some_and(SendTries::may_have_typed);
    let count = match before {
        Some(sent) if may_have_typed => sent.count,
        _ => {
            let Some(turn) = ctx.view.session_turn(session) else {
                return Err(RunError::NoPromptCount { session });
            };
            before.map_or(turn.prompts, |sent| turn.prompts.max(sent.count))
        }
    };
    let step = |name: &str, step: Step| ctx.write_step(&at.run, &step, &Cause::new(at.step, name));
    let intent = |count: u64| {
        step(
            "send-intent",
            Step::SendIntent {
                key: key.to_owned(),
                count,
            },
        )
    };
    let refused = || record_send_refused(ctx, &at.run, at.step, key);
    let typed = || record_send_typed(ctx, &at.run, at.step, key);
    // A workspace put at rest is woken before anything is sent to its session. The wake checks
    // the lease as the send does, and comes before the intent, so a wake that fails leaves no
    // try that may have typed.
    if let Some(workspace) = &at.worktree {
        ctx.wake(workspace_id(workspace)?)?;
    }
    let worker = ctx.worker()?;
    intent(count)?;
    // The lease was checked just above, so no lost lease can follow the intent and leave a try
    // that asked nothing of the worker looking like one that may have typed.
    match worker.send(session, message, Some(count)) {
        Ok(_) => typed(),
        Err(SendRefused::CountRose { .. }) if may_have_typed => typed(),
        Err(SendRefused::CountRose { now }) => {
            intent(now)?;
            refused()?;
            Err(SendRefused::CountRose { now }.into())
        }
        Err(
            error @ (SendRefused::NotIdle
            | SendRefused::NoSuchSession
            | SendRefused::BodyWithoutPath
            | SendRefused::SecretsUnreadable),
        ) => {
            refused()?;
            Err(error.into())
        }
        // It may have typed: the key stays pending under `count`.
        Err(error @ SendRefused::Failed { .. }) => Err(error.into()),
    }
}

/// A comment on pull request `pr`, posted once, as [`post_once`] posts one on the issue: the
/// intent is recorded first, and a pass that finds it posts only when no newer comment of the
/// factory on the pull request is already this text.
fn post_once_on_pr(
    ctx: &RunContext<'_>,
    run: &RunId,
    pr: u64,
    intended: Option<u64>,
    body: &str,
    cause: &Cause,
) -> Result<(), RunError> {
    match intended {
        None => {
            let above = newest_own_id(ctx, pr)?;
            let step = Step::GateResultsCommenting { above: Some(above) };
            ctx.write_step(run, &step, cause)?;
        }
        Some(above) => {
            if posted_above(ctx, pr, body, above)? {
                return Ok(());
            }
        }
    }
    ctx.comment_on_pr(pr, body)
}

/// A comment on `issue`, posted once. The `intent` step is recorded before the post, with the id
/// of the newest marked comment of the factory. A pass that finds the intent (`intended`) and not
/// the line that follows the post does not know whether the post landed (an answer lost to a
/// timeout or a 5xx), so it posts only when no comment of the factory newer than that id is
/// already this text.
fn post_once(
    ctx: &RunContext<'_>,
    run: &RunId,
    issue: u64,
    intent: fn(u64) -> Step,
    intended: Option<u64>,
    body: &str,
    cause: &Cause,
) -> Result<(), RunError> {
    match intended {
        None => {
            let above = newest_own_id(ctx, issue)?;
            ctx.write_step(run, &intent(above), cause)?;
        }
        Some(above) => {
            if posted_above(ctx, issue, body, above)? {
                return Ok(());
            }
        }
    }
    ctx.post_comment(issue, body)
}

fn decision_above(
    ctx: &RunContext<'_>,
    issue: u64,
    run: &RunId,
    above: u64,
) -> Result<bool, RunError> {
    let marker = decision::marker(run);
    Ok(own_comments(ctx, issue)?
        .iter()
        .any(|own| own.id > above && own.body.lines().last() == Some(marker.as_str())))
}

/// The first line of every stuck comment, as [`messages::stuck`] opens it.
const STUCK_HEADER: &str = "The factory could not finish this issue and has released it.";

const QUESTIONS_HEADER: &str = "The factory needs answers before it can build this.";

pub(crate) fn newest_own(ctx: &RunContext<'_>, issue: u64) -> Result<Option<OwnComment>, RunError> {
    Ok(ctx
        .tracker()?
        .newest_own(ctx.repo(), issue, &ctx.project.identity())?)
}

/// `said` as the factory's comment holds it once posted, in the form [`newest_own`] gives.
pub(crate) fn as_posted(ctx: &RunContext<'_>, said: &str) -> String {
    as_posted_body(&format!(
        "{}\n\n{MARKER}",
        text::for_comment(&ctx.hide(said))
    ))
}

pub(crate) fn own_comments(ctx: &RunContext<'_>, issue: u64) -> Result<Vec<OwnComment>, RunError> {
    Ok(github::own_comments(
        ctx.tracker()?,
        ctx.repo(),
        issue,
        &ctx.project.identity(),
    )?)
}

/// The id of the newest comment of the factory with the marker, 0 when there is none.
fn newest_own_id(ctx: &RunContext<'_>, issue: u64) -> Result<u64, RunError> {
    Ok(newest_own(ctx, issue)?.map_or(0, |own| own.id))
}

/// Whether a comment of the factory ([`own_comments`]) that carries its marker, newer than
/// comment `above`, is `said` as it is posted.
fn posted_above(
    ctx: &RunContext<'_>,
    issue: u64,
    said: &str,
    above: u64,
) -> Result<bool, RunError> {
    let expected = as_posted(ctx, said);
    Ok(own_comments(ctx, issue)?
        .iter()
        .any(|own| own.id > above && own.body == expected))
}

/// Stops the run's session before it goes stuck: ends the factory sessions of its build
/// workspace, which is kept. A run with no session, or no workspace, has nothing to stop. A
/// failed call fails the step with nothing written and the next pass stops again.
pub fn stop_session(ctx: &RunContext<'_>, at: &Progress) -> Result<(), RunError> {
    if at.thread_id.is_none() && !at.launch_sent {
        return Ok(());
    }
    let Some(workspace) = &at.worktree else {
        return Ok(());
    };
    let workspace = workspace_id(workspace)?;
    if machine_gone(ctx, workspace, at.machine.as_deref()) {
        return ctx.held().map(drop);
    }
    ctx.end_sessions(workspace)
}

pub(super) fn machine_gone(
    ctx: &RunContext<'_>,
    workspace: WorkspaceId,
    machine: Option<&str>,
) -> bool {
    ctx.view
        .session_of(workspace)
        .map(|session| session.owner)
        .or_else(|| machine.and_then(progress::parse_machine))
        .is_some_and(|machine| round::unreachable_long(ctx, machine))
}

/// Why a run goes stuck. `reason` is the public one: a fixed factory line, the only text that
/// goes in the comment's `Reason:`. `detail` holds what the public must not read and stays in
/// the ledger. `session_text` and `branch` are already through `prepare_session_text` or
/// `prepare_output_tail` and left out when empty. `recorded_text` is what the ledger keeps in
/// place of `session_text` when it holds more of it than the comment does: a setup's output is
/// quoted by its last 20,000 characters and recorded by its last 64 KB.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stop {
    pub reason: String,
    pub detail: Option<String>,
    pub session_text: Option<String>,
    pub recorded_text: Option<String>,
    pub branch: Option<String>,
    pub commits_ahead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sandbox: bool,
}

impl Stop {
    /// A stop for the public `reason` alone.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            ..Self::default()
        }
    }
}

/// The decision to go stuck as the ledger keeps it before the comment is posted: the code that
/// caused the lines and the stop, so a later pass finishes the path with the same words.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct StuckStop {
    pub code: StuckCode,
    pub stop: Stop,
}

/// The codes of the stuck paths a run takes because its issue text was changed by someone who
/// is not an instructor, or could not be shown to be as an instructor approved it. The factory's
/// word for those is to review the text and apply `factory:ready` again, so a run stopped by one
/// is not retried from its attention item ([`retryable`]).
pub const TEXT_STOP_CODES: [StuckCode; 5] = [
    StuckCode::TextChangedDuringBuild,
    StuckCode::TextChangedBeforeStart,
    StuckCode::EditsUnverifiable,
    StuckCode::ApprovalUnconfirmed,
    StuckCode::ResumeApprovalUnconfirmed,
];

/// Whether a person may retry the stuck run `seen` reads from its attention item: only when its
/// stuck-stop decision is recorded, reads, and has a code that is none of [`TEXT_STOP_CODES`].
/// The code decides, not the reason: a stop can record another stop's words as its reason.
pub fn retryable(seen: &Seen) -> bool {
    recorded_code(seen).is_some_and(|code| !TEXT_STOP_CODES.contains(&code))
}

/// The reason as the ledger stores it and the caller gets it: the factory's words, then the session's.
pub fn recorded_reason(stop: &Stop) -> String {
    let session = stop.recorded_text.as_ref().or(stop.session_text.as_ref());
    let words = stop.detail.as_deref().unwrap_or(&stop.reason);
    match session {
        None => words.to_owned(),
        Some(text) => format!("{words}\n\n{text}"),
    }
}

/// The stuck path. The session is stopped first (see [`stop_session`]) and the run's workspace
/// kept, so a failure leaves the issue as it was and the next pass retries. Then `after_stop`,
/// the actions [`transition`] asks for, `state_changed` and the summary line. A comment the
/// ledger already records is skipped, a ready pull request goes back to draft first, and
/// `code` is the reason of every line written. With a snapshot in the context the issue is read
/// live first: a closed one is neither labelled nor commented on, and the run ends as the
/// closed-issue path ends it (merged for its own merged pull request, abandoned otherwise). A
/// run the ledger has at `pr-open` or `stuck` is not read, and goes stuck as before. The
/// result says which of these ended the run ([`StuckEnd`]).
pub fn go_stuck(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
    code: StuckCode,
    stop: Stop,
    after_stop: Option<&dyn Fn() -> Result<(), RunError>>,
) -> Result<StuckEnd, RunError> {
    go_stuck_after(ctx, issue, at, code, stop, after_stop, Ending::Stop)
}

pub fn recorded_decision(run: &RunId, seen: &Seen) -> Result<Option<StuckStop>, RunError> {
    seen.stuck_stop
        .as_deref()
        .map(|raw| {
            serde_json::from_str::<StuckStop>(raw)
                .map_err(|error| RunError::Invalid(format!("the stuck decision of {run}: {error}")))
        })
        .transpose()
}

fn readable_decision(seen: &Seen) -> Option<StuckStop> {
    seen.stuck_stop
        .as_deref()
        .and_then(|raw| serde_json::from_str::<StuckStop>(raw).ok())
}

pub fn recorded_code(seen: &Seen) -> Option<StuckCode> {
    readable_decision(seen).map(|decision| decision.code)
}

pub fn council_stopped(seen: &Seen, findings: &[String]) -> bool {
    let Some(decision) = readable_decision(seen) else {
        return false;
    };
    let said = match decision.code {
        StuckCode::ReviewRoundsSpent | StuckCode::ReviewNoProgress | StuckCode::ReviewNoChange => {
            Some(decision.stop.reason.as_str())
        }
        StuckCode::SessionStuck => seen.stuck.as_deref(),
        _ => None,
    };
    said.is_some_and(|said| !crate::factory::arbiter::disputed(said, findings).is_empty())
}

pub fn stopped_for_sandbox(seen: &Seen) -> bool {
    readable_decision(seen).is_some_and(|decision| decision.stop.sandbox)
}

pub fn finish_decision(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
    decision: StuckStop,
    detail: Option<String>,
    session_text: Option<String>,
) -> Result<(String, StuckEnd), RunError> {
    let mut stop = decision.stop;
    stop.detail = detail;
    stop.session_text = session_text;
    let reason = recorded_reason(&stop);
    let end = go_stuck(ctx, issue, at, decision.code, stop, None)?;
    Ok((reason, end))
}

pub fn finish_reason(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
    reason: &str,
) -> Result<StuckEnd, RunError> {
    go_stuck(
        ctx,
        issue,
        at,
        StuckCode::StuckResumed,
        Stop::new(reason),
        None,
    )
}

/// How [`go_stuck_after`] ended the run. Every caller reports it as its own step (the gate's
/// stuck path maps it in `gating.rs`), so it is `#[must_use]`: a caller that drops it says so.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StuckEnd {
    /// The run went stuck: labelled, commented on, and finished as stuck.
    Stuck,
    /// A person closed the issue: the run was abandoned.
    Abandoned,
    /// The issue closed with the run's own pull request merged: the run ended as merged.
    Ended,
}

/// Who ends the session of a run going stuck, and so which workspace [`go_stuck_after`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The stuck path stops the session (see [`stop_session`]) and keeps the run's worktree.
    Stop,
    /// The caller ended the session itself: nothing is stopped, and `keep` is kept, if any.
    Ended { keep: Option<WorkspaceId> },
}

/// What a closed issue means for a run about to go stuck, [`Closing::Open`] when it goes stuck:
/// with no snapshot in the context, for a run that reads nothing ([`reads_nothing`]), for an
/// open issue, and when the issue cannot be read, which is no answer; a lost lease is an error.
/// The rules of [`closed_issue_live`], except that once the issue reads closed, a failed read of
/// the run's pull requests is an error (nothing is written or stopped), not [`Closing::Open`].
fn closing_before_stuck(ctx: &RunContext<'_>, at: &Progress) -> Result<Closing, RunError> {
    if ctx.snapshot.is_none() || reads_nothing(&at.seen) {
        return Ok(Closing::Open);
    }
    let issue = match issue_detail(ctx, at.run.issue()) {
        Ok(issue) => issue,
        Err(error @ RunError::LeaseLost(_)) => return Err(error),
        Err(_) => return Ok(Closing::Open),
    };
    let detail = match issue.live(ctx) {
        Ok(detail) => detail,
        Err(error @ RunError::LeaseLost(_)) => return Err(error),
        Err(_) => return Ok(Closing::Open),
    };
    moved_on_by_closing(ctx, &at.seen, detail.closed)
}

/// `seen` as of a run whose session cannot be asked to end, or was ended already: the steps
/// that end one find none.
fn without_session(seen: &Seen) -> Seen {
    Seen {
        current: seen.current.clone().map(|current| Current {
            session: None,
            launch_sent: false,
            ..current
        }),
        ..seen.clone()
    }
}

/// [`go_stuck`], with the session ended as `ending` says. A run already stuck is only finished,
/// after the `pr_left` line its own stop may owe; a failed lookup is an error. A closed issue
/// (read live when the context holds a snapshot, and not for a run at `pr-open` or `stuck`; a
/// failed read of the issue changes nothing, a lost lease is an error) ends the run with nothing
/// written and nothing kept: the session is stopped as `ending` says, and `after_stop` does not
/// run. Once it reads closed, a failed read of the run's pull requests writes and stops nothing.
pub fn go_stuck_after(
    ctx: &RunContext<'_>,
    issue: u64,
    at: &mut Progress,
    code: StuckCode,
    stop: Stop,
    after_stop: Option<&dyn Fn() -> Result<(), RunError>>,
    ending: Ending,
) -> Result<StuckEnd, RunError> {
    let cause = Cause::new(at.step, code.as_str());
    if at.state == State::Stuck {
        record_left_by_stop(ctx, &at.run, at.step)?;
        ctx.ledger
            .finish(&at.run, Outcome::Stuck, None, None, &cause, None)?;
        return Ok(StuckEnd::Stuck);
    }
    // An issue that has closed is not labelled or commented on: the run ends as the closed-issue
    // path ends it. A failed read of the issue is no answer, and the run goes stuck as it would
    // have; a lost lease, or a failed read of its pull requests once the issue reads closed, is
    // an error with nothing written, and the next pass retries. The session is stopped here or
    // was by the caller, so the helpers are given none to stop again. A recorded gate pass
    // changes nothing: `advance` and the gate leave an own merge after one to the gate's finish,
    // but a run going stuck has no gate left to finish it.
    match closing_before_stuck(ctx, at)? {
        Closing::Open => {}
        Closing::OwnMerge(pull) => {
            if ending == Ending::Stop {
                stop_session(ctx, at)?;
            }
            end_own_merge(ctx, &at.run, &without_session(&at.seen), at.step, &pull)?;
            return Ok(StuckEnd::Ended);
        }
        Closing::PersonsMove => {
            if ending == Ending::Stop {
                stop_session(ctx, at)?;
            }
            abandon(ctx, &at.run, &without_session(&at.seen), at.step)?;
            return Ok(StuckEnd::Abandoned);
        }
    }
    let keep = match ending {
        Ending::Stop => {
            stop_session(ctx, at)?;
            at.worktree.as_deref().map(workspace_id).transpose()?
        }
        Ending::Ended { keep } => keep,
    };
    if let Some(workspace) = keep {
        ctx.keep(workspace)?;
    }
    if let Some(after_stop) = after_stop {
        after_stop()?;
    }
    // A pull request that was ready for review is not left looking ready: the factory no
    // longer vouches for it. Safe to repeat.
    if at.state == State::PrOpen
        && let Some(pr) = at.pr
    {
        ctx.mark_pr_draft(pr)?;
    }
    let (_, actions) = transition(
        at.state,
        &LifecycleEvent::Failed {
            reason: recorded_reason(&stop),
        },
    )?;
    at.stop = Some(stop);
    apply_actions(ctx, issue, at, &actions, &cause, &ActionPayload::default())?;
    record_left_by_stop(ctx, &at.run, at.step)?;
    ctx.ledger
        .finish(&at.run, Outcome::Stuck, None, None, &cause, None)?;
    Ok(StuckEnd::Stuck)
}

fn record_left_by_stop(ctx: &RunContext<'_>, run: &RunId, step: CauseStep) -> Result<(), RunError> {
    let seen = ctx.seen(run)?;
    let by_a_person = recorded_code(&seen) == Some(StuckCode::StopRequested);
    let asked = seen.state == Some(State::NeedsInfo) || (seen.questions_posted && !by_a_person);
    let said_stuck = readable_decision(&seen).is_some_and(|decision| {
        decision.code == StuckCode::SessionWrongAccount
            || decision.code == StuckCode::SessionStuck
                && decision.stop.reason.starts_with(SAID_STUCK)
    });
    if asked || said_stuck {
        building::record_left_pull(ctx, run, &seen, step)?;
    }
    Ok(())
}

/// Ends a run whose pull request was merged or closed, from `pr-open` or from `building` (a
/// person ended it before the gate marked it ready). The session is stopped first; then the
/// summary line, the only write, caused by `step`. Nothing is posted. A gone or unmerged pull
/// request is closed.
pub fn end_run(
    ctx: &RunContext<'_>,
    at: &Progress,
    pr_url: &str,
    pull: Option<&PullRequest>,
    step: CauseStep,
) -> Result<(), RunError> {
    stop_session(ctx, at)?;
    let end = if pull.is_some_and(|pull| pull.merged) {
        PrEnd::Merged
    } else {
        PrEnd::Closed
    };
    ctx.ledger.finish(
        &at.run,
        Outcome::PrOpen,
        None,
        Some(pr_url),
        &Cause::new(step, "pull-request-ended"),
        Some(end),
    )?;
    Ok(())
}

/// What a closed issue means for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closing {
    /// The issue is open, or the run has nothing left to write and was not asked.
    Open,
    /// A person closed it: a move, and the run is abandoned.
    PersonsMove,
    /// The run's own pull request was merged, which closed the issue.
    OwnMerge(PullRequest),
}

/// Whether a closed issue is a person's move for this run, or the run's own finish: the latter
/// when a pull request the run reported (`pr_opened` lines) is merged, gate passed or not. A
/// merge before the first `advance` after the session's report still reads as a person's move.
/// `closed` is what GitHub says about the issue. A failed read is an error, never an answer.
pub fn moved_on_by_closing(
    ctx: &RunContext<'_>,
    seen: &Seen,
    closed: bool,
) -> Result<Closing, RunError> {
    if !closed {
        return Ok(Closing::Open);
    }
    for pr in &seen.opened {
        if let Some(pull) = ctx.tracker()?.pull_request(ctx.repo(), *pr)?
            && pull.merged
        {
            return Ok(Closing::OwnMerge(pull));
        }
    }
    Ok(Closing::PersonsMove)
}

/// What the run's issue being closed means for it, with the issue as read for that (`None`
/// when it was not read), so a caller that needs to read the issue too does not read it again.
/// A run that has nothing left to write (`pr-open`, `stuck`) asks nothing of GitHub, and
/// neither does a step that would skip the run (the caller checks that first). An issue the
/// pass's snapshot holds is open, with its detail from the snapshot ([`issue_detail`]): a caller
/// that writes or stops the run on its labels, assignees or state judges a live one
/// ([`Issue::live`]).
pub fn closed_issue(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<(Closing, Option<Issue>), RunError> {
    if reads_nothing(seen) {
        return Ok((Closing::Open, None));
    }
    let detail = issue_detail(ctx, run.issue())?;
    let closing = moved_on_by_closing(ctx, seen, detail.read().closed)?;
    Ok((closing, Some(detail)))
}

/// Whether the run has nothing left to write (`pr-open`, `stuck`), so that [`closed_issue`]
/// asks nothing of GitHub about its issue.
fn reads_nothing(seen: &Seen) -> bool {
    matches!(seen.state, Some(State::PrOpen | State::Stuck))
}

/// [`closed_issue`] for a step about to stop the run: an issue the snapshot holds is read
/// live first, since the snapshot's search can trail a close, the run's own merge's among
/// them, and a stop must not rest on it.
pub fn closed_issue_live(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<Closing, RunError> {
    let (closing, issue) = closed_issue(ctx, run, seen)?;
    match issue {
        Some(issue) if issue.snapped() => {
            let detail = issue.live(ctx)?;
            moved_on_by_closing(ctx, seen, detail.closed)
        }
        _ => Ok(closing),
    }
}

/// A run's issue as a step has it, saying where it came from: built from the pass's snapshot,
/// or read live. A detail from the snapshot, whose search can trail a write (the factory's own
/// among them), is good for reading ([`Issue::read`]); a write or a stop judged on the issue's
/// labels, assignees or state takes a live one from [`Issue::live`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    detail: IssueDetail,
    snapped: bool,
}

impl Issue {
    /// Whether the detail was built from the pass's snapshot rather than read live.
    pub fn snapped(&self) -> bool {
        self.snapped
    }

    /// The detail, to read: never the ground for a write or a stop, which takes [`Issue::live`].
    pub fn read(&self) -> &IssueDetail {
        &self.detail
    }

    /// The detail, to read, given up: as [`Issue::read`].
    pub fn into_read(self) -> IssueDetail {
        self.detail
    }

    /// The issue read live: this detail when it was, else a fresh read.
    pub fn live(self, ctx: &RunContext<'_>) -> Result<IssueDetail, RunError> {
        if self.snapped {
            return Ok(ctx.tracker()?.issue(ctx.repo(), self.detail.number)?);
        }
        Ok(self.detail)
    }
}

/// The issue numbered `issue`: built from the pass's snapshot when it holds the issue, which
/// is then open, with no call; read live otherwise, and with no snapshot.
pub fn issue_detail(ctx: &RunContext<'_>, issue: u64) -> Result<Issue, RunError> {
    let Some(snapped) = ctx.snapped(issue) else {
        return Ok(Issue {
            detail: ctx.tracker()?.issue(ctx.repo(), issue)?,
            snapped: false,
        });
    };
    let detail = IssueDetail {
        number: snapped.number,
        title: snapped.title.clone(),
        body: snapped.body.clone(),
        labels: snapped.labels.clone(),
        assignees: snapped.assignees.clone(),
        author: snapped.author.clone(),
        state: factory_state(&snapped.labels),
        closed: false,
    };
    Ok(Issue {
        detail,
        snapped: true,
    })
}

/// Finishes a run whose issue a person closed: ends its session first (an error is an error
/// with nothing written), then finishes the ledger as `needs-info` for a run left in that state
/// and `stuck` otherwise. Nothing is written on GitHub. Returns true when a session may exist
/// that this could not end: a launch was sent but no session recorded.
pub fn abandon(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    step: CauseStep,
) -> Result<bool, RunError> {
    let at = progress_from(run, step, seen, State::Triage);
    stop_session(ctx, &at)?;
    let outcome = if seen.state == Some(State::NeedsInfo) {
        Outcome::NeedsInfo
    } else {
        Outcome::Stuck
    };
    ctx.ledger.finish(
        run,
        outcome,
        None,
        None,
        &Cause::new(step, causes::ISSUE_CLOSED),
        None,
    )?;
    Ok(at.launch_sent && at.thread_id.is_none())
}

pub(super) fn orphaned(ctx: &RunContext<'_>, detail: &IssueDetail) -> Option<StuckCode> {
    let held = detail.labels.iter().any(|label| {
        matches!(
            State::from_label(label),
            Some(State::Triage | State::Building)
        )
    });
    let identity = ctx.project.identity();
    if !held {
        Some(StuckCode::LabelRemoved)
    } else if detail
        .assignees
        .iter()
        .any(|login| !identity.is_own_login(login))
    {
        Some(StuckCode::AssigneeChanged)
    } else {
        None
    }
}

pub(super) fn wind_up_orphaned(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    step: CauseStep,
    code: &StuckCode,
    detail: &IssueDetail,
) -> Result<(), RunError> {
    let events = ctx.ledger.read(run)?;
    if let stop::Wound::Waiting(workspaces) =
        stop::wind_up(ctx, run, &events, seen, step, stop::NoRecord::AskItsMachine)?
    {
        let ids: Vec<String> = workspaces.iter().map(|id| id.0.to_string()).collect();
        return Err(RunError::Worker(WorkerError::Unreachable(format!(
            "the machine of workspace {} did not answer, so run {run} is wound up on a later pass",
            ids.join(", ")
        ))));
    }
    let identity = ctx.project.identity();
    if detail
        .assignees
        .iter()
        .any(|login| identity.is_own_login(login))
    {
        ctx.unassign(run.issue())?;
    }
    ctx.ledger.finish(
        run,
        Outcome::Stuck,
        None,
        None,
        &Cause::new(step, code.as_str()),
        None,
    )?;
    Ok(())
}

/// Ends a run whose own merged pull request closed its issue, when no gate is left to finish
/// it: before a gate pass was recorded, or, pass or not, on a run going stuck
/// ([`go_stuck_after`]). [`end_run`] with the URL the session wrote for that pull request (or
/// the one GitHub would give it, for a pull request the ledger holds under another number).
/// `step` is the step that found it.
pub fn end_own_merge(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    step: CauseStep,
    pull: &PullRequest,
) -> Result<(), RunError> {
    let url = match &seen.last_pr {
        Some(last) if last.pr == pull.number => last.url.clone(),
        _ => super::pull_url(run.repo(), pull.number),
    };
    end_run(
        ctx,
        &progress_from(run, step, seen, State::Triage),
        &url,
        Some(pull),
        step,
    )
}

/// How long a wait has lasted on the sleep-counting clock: from `since`, the lease generation
/// and clock reading (ms) recorded at its start, to `now` under `generation`. `None` when the
/// count starts again: no record, one of another generation (a takeover), or one above the
/// clock now (a reboot that reset the clock). A takeover can lengthen a wait, never end it
/// early. Every wait the runs count on that clock reads it here.
pub fn time_waited(
    since: Option<(u64, u64)>,
    generation: u64,
    now: u64,
) -> Option<std::time::Duration> {
    match since {
        Some((from, at)) if from == generation && now >= at => {
            Some(std::time::Duration::from_millis(now - at))
        }
        _ => None,
    }
}

/// The id of `text` as a session, or why it is not one.
pub fn session_id(text: &str) -> Result<SessionId, RunError> {
    uuid::Uuid::parse_str(text)
        .map(SessionId)
        .map_err(|_| RunError::Invalid(format!("the ledger's session id {text:?} is not an id")))
}

/// The id of `text` as a workspace, or why it is not one.
pub fn workspace_id(text: &str) -> Result<WorkspaceId, RunError> {
    uuid::Uuid::parse_str(text)
        .map(WorkspaceId)
        .map_err(|_| RunError::Invalid(format!("the ledger's workspace id {text:?} is not an id")))
}

/// What the run tests share: GitHub in memory, the worker's fake, a ledger in a store of its
/// own and a context built from them.
#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod testing {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentModel,
        FactorySettings, IdentityKey, MachineHeld, Plan, ProjectFactory, Provider, RunEvent, RunId,
    };
    use foundry_proto::ids::{AccountId, MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::{MachineSample, Record, Session, Workspace};
    use foundry_proto::settings::SharedSettings;
    use foundry_proto::state::SessionState;
    use foundry_proto::units::Bytes;
    use serde_json::{Value, json};

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::config::{Autonomy, Limits, MergeConfig, Review};
    use crate::factory::github::fake::Op;
    pub use crate::factory::github::fake::approval_history;
    use crate::factory::github::{
        FakeGitHub, FakeIssue, Hider, Hiding, IssueSnapshot, OtherKind, SnapshotIssue,
    };
    use crate::factory::ledger::testing::{T0, open_store, ticking};
    use crate::factory::worker::{AlwaysHeld, FakeWorker, Guard, StoreView, Target};
    use foundry_proto::hex::Hex;

    /// A machine of the fleet as the shared settings name it.
    pub fn named_machine(id: MachineId, name: &str) -> foundry_proto::settings::Machine {
        foundry_proto::settings::Machine {
            id,
            name: name.into(),
            address: String::new(),
            key: Hex::default(),
        }
    }

    pub const ON_CODEX: &str = "launch-provider codex gpt-5.5-codex medium";

    pub fn codex_choice() -> AgentModel {
        AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "medium".into(),
        }
    }

    pub fn holds_codex(build: AgentCan) -> MachineHeld {
        MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            sandbox: Some(true),
            agents: vec![AgentHeld {
                provider: Provider::Codex,
                version: Some("0.180.0".into()),
                models: Vec::new(),
                seat: AgentCan::default(),
                build,
                signed_in: None,
            }],
            ..Default::default()
        }
    }

    pub fn codex_key(owner: MachineId, status: AccountStatus) -> AccountRecord {
        let id = AccountId::random();
        AccountRecord {
            id,
            owner,
            provider: Provider::Codex,
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", "main"),
            email: "main".into(),
            plan: Plan::default(),
            directory: format!("/accounts/{id}"),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        }
    }

    pub fn first_codex_key(settings: &mut SharedSettings) {
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .order = vec![IdentityKey::new("key", "main")];
    }

    pub const REPO: &str = "rawphp/softfac";
    pub const LOGIN: &str = "softfac-bot";
    pub const ISSUE: u64 = 8;
    /// When the instructor applied `factory:ready`.
    pub const LABELED_AT: &str = "2026-10-04T10:00:00Z";
    pub const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    /// The GitHub App bot of the project a test gives one, as REST names it.
    pub const APP_BOT: &str = "original-solutions-foundry[bot]";
    /// The same bot's login as GraphQL names it (`__typename: "Bot"`).
    pub const APP_SLUG: &str = "original-solutions-foundry";

    /// `answer`, an approval read, with every actor or editor whose login is [`APP_SLUG`] a
    /// `Bot`, as GraphQL gives the App's own acts.
    pub fn with_the_bot(answer: &str) -> String {
        fn walk(value: &mut Value) {
            match value {
                Value::Object(map) => {
                    if map.get("login").and_then(Value::as_str) == Some(APP_SLUG) {
                        map.insert("__typename".into(), json!("Bot"));
                    }
                    map.values_mut().for_each(walk);
                }
                Value::Array(items) => items.iter_mut().for_each(walk),
                _ => {}
            }
        }
        let mut value: Value = serde_json::from_str(answer).unwrap();
        walk(&mut value);
        value.to_string()
    }

    /// A pull request GitHub shows.
    #[derive(Clone, Debug)]
    pub struct SimPull {
        pub state: &'static str,
        pub draft: bool,
        pub head: String,
        pub base: String,
        pub cross: bool,
    }

    struct SimState {
        title: String,
        body: String,
        labels: Vec<String>,
        assignees: Vec<String>,
        closed: bool,
        /// The comments in the order GitHub lists them: id, author, body.
        comments: Vec<(u64, String, String)>,
        typed: BTreeMap<u64, (String, String)>,
        edits: BTreeMap<u64, (String, String)>,
        reviews: Vec<(u64, String, String)>,
        next_comment: u64,
        approval: String,
        pulls: BTreeMap<u64, SimPull>,
        listed: Vec<Value>,
        closing: Vec<Value>,
        branches: BTreeSet<String>,
        failures: Vec<(String, usize)>,
        /// Once this many calls containing the needle were made, the issue reads closed.
        close_after: Option<(String, usize)>,
        lost: Vec<(String, usize)>,
        /// Calls containing one of these are refused as an invalid argument, as a branch name
        /// the tracker will not take is.
        refused: Vec<String>,
        calls: Vec<Vec<String>>,
    }

    /// GitHub in memory for one issue of [`REPO`], answering the `gh` calls the factory makes by
    /// their arguments, as the fake tracker does, and keeping what the writes change. A call can
    /// be made to fail with [`Sim::fail`].
    pub struct Sim {
        state: Mutex<SimState>,
    }

    fn created_at(id: u64) -> String {
        format!("2026-10-04T11:{:02}:{:02}Z", (id / 60) % 60, id % 60)
    }

    /// The approval answer for a label applied at `labeled_at` by `by`, with every edit since
    /// by the logins in `edits_by`.
    pub fn approval_answer(labeled_at: &str, by: &str, edits_by: &[(&str, &str)]) -> String {
        let actor = |login: &str| json!({"__typename": "User", "login": login});
        let nodes: Vec<Value> = edits_by
            .iter()
            .rev()
            .map(|(at, who)| json!({"editedAt": at, "editor": actor(who)}))
            .collect();
        let last = edits_by.last();
        json!({"data": {"repository": {"issue": {
            "timelineItems": {"totalCount": 1, "nodes": [{
                "__typename": "LabeledEvent",
                "createdAt": labeled_at,
                "actor": actor(by),
                "label": {"name": "factory:ready"},
            }]},
            "lastEditedAt": last.map(|(at, _)| *at),
            "editor": last.map_or(Value::Null, |(_, who)| actor(who)),
            "userContentEdits": {"totalCount": nodes.len(), "nodes": nodes},
        }}}})
        .to_string()
    }

    impl Sim {
        /// An open issue labelled `factory:ready`, nobody assigned, approved by `tom` at
        /// [`LABELED_AT`].
        pub fn new() -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(SimState {
                    title: "Make it faster".into(),
                    body: "Do the thing.".into(),
                    labels: vec!["factory:ready".into()],
                    assignees: vec![],
                    closed: false,
                    comments: vec![],
                    typed: BTreeMap::new(),
                    edits: BTreeMap::new(),
                    reviews: vec![],
                    next_comment: 100,
                    approval: approval_answer(LABELED_AT, "tom", &[]),
                    pulls: BTreeMap::new(),
                    listed: vec![],
                    closing: vec![],
                    branches: BTreeSet::new(),
                    failures: vec![],
                    close_after: None,
                    lost: vec![],
                    refused: vec![],
                    calls: vec![],
                }),
            })
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, SimState> {
            lock(&self.state)
        }

        pub fn set_labels(&self, labels: &[&str]) {
            self.lock().labels = labels.iter().map(|l| l.to_string()).collect();
        }

        pub fn set_assignees(&self, assignees: &[&str]) {
            self.lock().assignees = assignees.iter().map(|l| l.to_string()).collect();
        }

        pub fn set_body(&self, body: &str) {
            self.lock().body = body.into();
        }

        pub fn set_closed(&self, closed: bool) {
            self.lock().closed = closed;
        }

        fn merges_answer(state: &SimState, args: &[String]) -> String {
            let approval: Value = serde_json::from_str(&state.approval).unwrap_or_default();
            let issue = &approval["data"]["repository"]["issue"];
            let mut repository = serde_json::Map::new();
            repository.insert(
                "issue".into(),
                json!({
                    "lastEditedAt": issue["lastEditedAt"],
                    "editor": issue["editor"],
                    "userContentEdits": issue["userContentEdits"],
                }),
            );
            let merged = |pull: &SimPull| pull.state == "MERGED";
            for pr in args
                .join(" ")
                .split("pullRequest(number: ")
                .skip(1)
                .filter_map(|rest| rest.split_once(')')?.0.parse::<u64>().ok())
            {
                let pull = state.pulls.get(&pr);
                repository.insert(
                    format!("p{pr}"),
                    json!({
                        "number": pr,
                        "state": pull.map_or("OPEN", |pull| pull.state),
                        "mergedAt": pull.is_some_and(merged).then_some(LABELED_AT),
                    }),
                );
            }
            for flag in Self::flag_values(args, "-f") {
                let Some((name, branch)) = flag.split_once('=') else {
                    continue;
                };
                if !name
                    .strip_prefix('b')
                    .is_some_and(|rest| rest.parse::<u64>().is_ok())
                {
                    continue;
                }
                let nodes: Vec<Value> = state
                    .pulls
                    .iter()
                    .filter(|(_, pull)| merged(pull) && pull.head == branch)
                    .map(|(pr, pull)| {
                        json!({
                            "number": pr,
                            "mergedAt": LABELED_AT,
                            "isCrossRepository": pull.cross,
                        })
                    })
                    .collect();
                repository.insert(
                    name.into(),
                    json!({"totalCount": nodes.len(), "nodes": nodes}),
                );
            }
            json!({"data": {"repository": repository}}).to_string()
        }

        pub fn set_approval(&self, answer: String) {
            self.lock().approval = answer;
        }

        pub fn add_branch(&self, branch: &str) {
            self.lock().branches.insert(branch.into());
        }

        pub fn set_pull(&self, number: u64, pull: SimPull) {
            self.lock().pulls.insert(number, pull);
        }

        /// What the closing-pull-requests query answers: one open pull request closing the
        /// issue, by `author`.
        pub fn closing_pull(&self, number: u64, head: &str, base: &str, author: &str, cross: bool) {
            self.lock().closing.push(json!({
                "number": number,
                "url": format!("https://github.com/{REPO}/pull/{number}"),
                "state": "OPEN",
                "headRefName": head,
                "baseRefName": base,
                "isCrossRepository": cross,
                "author": {"__typename": "User", "login": author},
            }));
        }

        /// What the closing-pull-requests query answers: one open pull request closing the
        /// issue, by the GitHub App bot [`APP_SLUG`].
        pub fn closing_pull_by_the_bot(&self, number: u64, head: &str, base: &str) {
            self.lock().closing.push(json!({
                "number": number,
                "url": format!("https://github.com/{REPO}/pull/{number}"),
                "state": "OPEN",
                "headRefName": head,
                "baseRefName": base,
                "isCrossRepository": false,
                "author": {"__typename": "Bot", "login": APP_SLUG},
            }));
        }

        pub fn listed_pull(&self, number: u64, head: &str, base: &str, author: &str, cross: bool) {
            self.lock().listed.push(json!({
                "number": number,
                "url": format!("https://github.com/{REPO}/pull/{number}"),
                "headRefName": head,
                "baseRefName": base,
                "isCrossRepository": cross,
                "author": {"login": author},
            }));
        }

        /// A comment by `author`, as if posted on GitHub.
        pub fn comment_as(&self, author: &str, body: &str) -> u64 {
            let mut state = self.lock();
            let id = state.next_comment;
            state.next_comment += 1;
            state
                .comments
                .push((id, author.to_string(), body.to_string()));
            id
        }

        pub fn comment_typed(&self, author: &str, typename: &str, at: &str, body: &str) {
            let id = self.comment_as(author, body);
            self.lock()
                .typed
                .insert(id, (typename.to_string(), at.to_string()));
        }

        pub fn edit_last_comment(&self, editor: &str, at: &str, body: &str) {
            let mut state = self.lock();
            let last = state.comments.last_mut().expect("a comment to edit");
            last.2 = body.to_string();
            let id = last.0;
            state.edits.insert(id, (editor.to_string(), at.to_string()));
        }

        pub fn review_as(&self, author: &str, body: &str) {
            let mut state = self.lock();
            let id = state.next_comment;
            state.next_comment += 1;
            state
                .reviews
                .push((id, author.to_string(), body.to_string()));
        }

        pub fn edit_comment(&self, id: u64, body: &str) {
            let mut state = self.lock();
            if let Some(row) = state.comments.iter_mut().find(|row| row.0 == id) {
                row.2 = body.to_string();
            }
        }

        /// The next `times` calls whose arguments hold `needle` take effect, and answer an
        /// error all the same: a timeout or a 5xx after GitHub applied the change.
        pub fn lose(&self, needle: &str, times: usize) {
            self.lock().lost.push((needle.into(), times));
        }

        /// Makes the next `times` calls whose arguments contain `needle` fail.
        pub fn fail(&self, needle: &str, times: usize) {
            self.lock().failures.push((needle.into(), times));
        }

        /// Closes the issue once `times` calls whose arguments contain `needle` were answered, as
        /// a person closing it between two reads of one pass does.
        pub fn close_after(&self, needle: &str, times: usize) {
            self.lock().close_after = Some((needle.into(), times));
        }

        /// Makes every call whose arguments contain `needle` fail as an invalid argument.
        pub fn refuse(&self, needle: &str) {
            self.lock().refused.push(needle.into());
        }

        pub fn calls(&self) -> Vec<Vec<String>> {
            self.lock().calls.clone()
        }

        /// The calls that changed something, as one line each.
        pub fn writes(&self) -> Vec<String> {
            self.calls()
                .iter()
                .filter(|call| {
                    let first = call.first().map(String::as_str);
                    let second = call.get(1).map(String::as_str);
                    matches!(
                        (first, second),
                        (Some("issue"), Some("edit" | "comment"))
                            | (Some("pr"), Some("ready" | "comment"))
                    ) || call.iter().any(|a| a == "PATCH")
                })
                .map(|call| call.join(" "))
                .collect()
        }

        pub fn labels(&self) -> Vec<String> {
            self.lock().labels.clone()
        }

        pub fn assignees(&self) -> Vec<String> {
            self.lock().assignees.clone()
        }

        /// The bodies of the comments on the issue, in the order listed.
        pub fn comments(&self) -> Vec<String> {
            self.lock()
                .comments
                .iter()
                .map(|(_, _, body)| body.clone())
                .collect()
        }

        fn other(args: &[String], message: &str) -> TrackerError {
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!("`gh {}` failed: {message}", args.join(" ")),
            }
        }

        fn not_found(args: &[String]) -> TrackerError {
            TrackerError::NotFound {
                command: format!("gh {}", args.join(" ")),
                status: 1,
                stderr: "HTTP 404: Not Found".into(),
            }
        }

        fn flag_values(args: &[String], flag: &str) -> Vec<String> {
            args.windows(2)
                .filter(|pair| pair[0] == flag)
                .map(|pair| pair[1].clone())
                .collect()
        }

        fn answer(&self, args: &[String]) -> Result<String, TrackerError> {
            let lost = {
                let mut state = self.lock();
                let joined = args.join(" ");
                match state
                    .lost
                    .iter()
                    .position(|(needle, times)| *times > 0 && joined.contains(needle.as_str()))
                {
                    Some(at) => {
                        state.lost[at].1 -= 1;
                        true
                    }
                    None => false,
                }
            };
            let result = self.answer_once(args);
            if lost && result.is_ok() {
                // The change landed and the answer did not.
                return Err(Self::other(args, "answer lost"));
            }
            result
        }

        fn answer_once(&self, args: &[String]) -> Result<String, TrackerError> {
            let mut state = self.lock();
            if let Some((needle, times)) = &state.close_after {
                let made = state
                    .calls
                    .iter()
                    .filter(|call| call.join(" ").contains(needle.as_str()))
                    .count();
                if made >= *times {
                    state.closed = true;
                }
            }
            state.calls.push(args.to_vec());
            let joined = args.join(" ");
            if let Some(at) = state
                .failures
                .iter()
                .position(|(needle, times)| *times > 0 && joined.contains(needle.as_str()))
            {
                state.failures[at].1 -= 1;
                return Err(Self::other(args, "injected failure"));
            }
            if state
                .refused
                .iter()
                .any(|needle| joined.contains(needle.as_str()))
            {
                return Err(TrackerError::Other {
                    kind: OtherKind::InvalidArgument,
                    message: format!("`gh {joined}` was refused: not a name"),
                });
            }
            let word = |at: usize| args.get(at).map(String::as_str);
            match (word(0), word(1)) {
                (Some("issue"), Some("view")) => {
                    if args.iter().any(|a| a == "labels") {
                        let labels: Vec<Value> =
                            state.labels.iter().map(|n| json!({"name": n})).collect();
                        return Ok(json!({"labels": labels}).to_string());
                    }
                    Ok(json!({
                        "number": ISSUE,
                        "title": state.title,
                        "body": state.body,
                        "labels": state.labels.iter().map(|n| json!({"name": n})).collect::<Vec<_>>(),
                        "assignees": state.assignees.iter().map(|n| json!({"login": n})).collect::<Vec<_>>(),
                        "state": if state.closed { "CLOSED" } else { "OPEN" },
                        "author": {"login": "tom"},
                    })
                    .to_string())
                }
                (Some("issue"), Some("edit")) => {
                    for label in Self::flag_values(args, "--add-label") {
                        if !state.labels.contains(&label) {
                            state.labels.push(label);
                        }
                    }
                    for label in Self::flag_values(args, "--remove-label") {
                        state.labels.retain(|l| *l != label);
                    }
                    for login in Self::flag_values(args, "--add-assignee") {
                        if !state.assignees.contains(&login) {
                            state.assignees.push(login);
                        }
                    }
                    for login in Self::flag_values(args, "--remove-assignee") {
                        state.assignees.retain(|l| *l != login);
                    }
                    Ok(String::new())
                }
                (Some("issue"), Some("comment")) => {
                    let body = Self::flag_values(args, "--body").pop().unwrap_or_default();
                    let id = state.next_comment;
                    state.next_comment += 1;
                    state.comments.push((id, LOGIN.to_string(), body));
                    Ok(String::new())
                }
                (Some("api"), Some("graphql")) if joined.contains("closedByPullRequestsReferences") => {
                    Ok(json!({"data": {"repository": {"issue": {"closedByPullRequestsReferences": {
                        "nodes": state.closing.clone(),
                    }}}}})
                    .to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("reviews(last: 50)") => {
                    let comments: Vec<Value> = state
                        .comments
                        .iter()
                        .map(|(id, author, body)| json!({
                            "fullDatabaseId": id.to_string(),
                            "body": body,
                            "createdAt": created_at(*id),
                            "author": {"__typename": "User", "login": author},
                            "lastEditedAt": null,
                            "editor": null,
                        }))
                        .collect();
                    let reviews: Vec<Value> = state
                        .reviews
                        .iter()
                        .map(|(id, author, body)| json!({
                            "fullDatabaseId": id.to_string(),
                            "state": "COMMENTED",
                            "body": body,
                            "submittedAt": created_at(*id),
                            "author": {"__typename": "User", "login": author},
                            "lastEditedAt": null,
                            "editor": null,
                            "comments": {"nodes": []},
                        }))
                        .collect();
                    Ok(json!({"data": {"repository": {"pullRequest": {
                        "reviews": {"nodes": reviews},
                        "comments": {"nodes": comments},
                    }}}})
                    .to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("mergedAt") => {
                    Ok(Self::merges_answer(&state, args))
                }
                (Some("api"), Some("graphql")) if joined.contains("nodes(ids:") => {
                    let nodes: Vec<Value> = state
                        .edits
                        .iter()
                        .filter(|(id, _)| args.contains(&format!("ids[]=IC_{id}")))
                        .map(|(id, (editor, at))| {
                            let editor = json!({"__typename": "User", "login": editor});
                            json!({
                                "id": format!("IC_{id}"),
                                "lastEditedAt": at,
                                "editor": editor,
                                "userContentEdits": {
                                    "totalCount": 1,
                                    "nodes": [{"editedAt": at, "editor": editor}],
                                },
                            })
                        })
                        .collect();
                    Ok(json!({"data": {"nodes": nodes}}).to_string())
                }
                (Some("api"), Some("graphql")) => Ok(state.approval.clone()),
                (Some("api"), Some("-X")) if word(3).is_some_and(|path| path.contains("/issues/comments/")) => {
                    let path = word(3).unwrap_or_default();
                    let id: u64 = path
                        .rsplit('/')
                        .next()
                        .and_then(|id| id.parse().ok())
                        .unwrap_or(0);
                    let body = Self::flag_values(args, "-f")
                        .pop()
                        .and_then(|f| f.strip_prefix("body=").map(str::to_owned))
                        .unwrap_or_default();
                    if let Some(row) = state.comments.iter_mut().find(|row| row.0 == id) {
                        row.2 = body;
                    }
                    Ok(String::new())
                }
                (Some("api"), Some(path))
                    if path.contains("/issues/") && path.contains("/comments") =>
                {
                    let rows: Vec<Value> = state
                        .comments
                        .iter()
                        .map(|(id, author, body)| {
                            let (typename, at) = state
                                .typed
                                .get(id)
                                .cloned()
                                .unwrap_or_else(|| ("User".to_string(), created_at(*id)));
                            let updated = state.edits.get(id).map_or(&at, |(_, edited)| edited);
                            json!({
                                "id": id,
                                "node_id": format!("IC_{id}"),
                                "user": {"login": author, "type": typename},
                                "body": body,
                                "created_at": at,
                                "updated_at": updated,
                            })
                        })
                        .collect();
                    Ok(Value::Array(rows).to_string())
                }
                (Some("api"), Some(path)) if path.contains("/git/ref/heads/") => {
                    let branch = path.split("/git/ref/heads/").nth(1).unwrap_or_default();
                    if state.branches.contains(branch) {
                        Ok(json!({"object": {"sha": SHA, "type": "commit"}}).to_string())
                    } else {
                        Err(Self::not_found(args))
                    }
                }
                (Some("pr"), Some("view")) => {
                    let number: u64 = word(2).and_then(|n| n.parse().ok()).unwrap_or(0);
                    match state.pulls.get(&number) {
                        Some(pull) => Ok(json!({
                            "number": number,
                            "isDraft": pull.draft,
                            "state": pull.state,
                            "headRefName": pull.head,
                            "isCrossRepository": pull.cross,
                            "baseRefName": pull.base,
                            "headRefOid": SHA,
                            "mergeable": "MERGEABLE",
                            "mergeStateStatus": "CLEAN",
                            "createdAt": LABELED_AT,
                        })
                        .to_string()),
                        None => Err(Self::other(args, "Could not resolve to a PullRequest")),
                    }
                }
                (Some("pr"), Some("list")) => {
                    let heads = Self::flag_values(args, "--head");
                    let on_head: Vec<Value> = state
                        .listed
                        .iter()
                        .filter(|pull| heads.iter().any(|head| pull["headRefName"] == **head))
                        .cloned()
                        .collect();
                    Ok(Value::Array(on_head).to_string())
                }
                (Some("pr"), Some("comment")) => {
                    let body = Self::flag_values(args, "--body").pop().unwrap_or_default();
                    let id = state.next_comment;
                    state.next_comment += 1;
                    state.comments.push((id, LOGIN.to_string(), body));
                    Ok(String::new())
                }
                (Some("pr"), Some("ready")) => Ok(String::new()),
                _ => Err(Self::other(args, "the simulator does not know this call")),
            }
        }
    }

    impl crate::factory::github::Gh for Sim {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.answer(args)
        }
    }

    pub struct HeldFor {
        left: std::sync::atomic::AtomicUsize,
        generation: u64,
        lost: Option<Arc<std::sync::atomic::AtomicBool>>,
    }

    impl HeldFor {
        pub fn new(checks: usize) -> Self {
            Self {
                left: std::sync::atomic::AtomicUsize::new(checks),
                generation: 1,
                lost: None,
            }
        }

        pub fn at(self, generation: u64) -> Self {
            Self { generation, ..self }
        }

        pub fn telling(self, lost: Arc<std::sync::atomic::AtomicBool>) -> Self {
            Self {
                lost: Some(lost),
                ..self
            }
        }
    }

    impl Guard for HeldFor {
        fn check(&self) -> Result<u64, crate::factory::worker::LeaseLost> {
            use std::sync::atomic::Ordering;
            match self
                .left
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                }) {
                Ok(_) => Ok(self.generation),
                Err(_) => {
                    if let Some(lost) = &self.lost {
                        lost.store(true, Ordering::SeqCst);
                    }
                    Err(crate::factory::worker::LeaseLost {
                        reason: "the test's guard ran out of checks".into(),
                    })
                }
            }
        }
    }

    pub fn workspace_record(owner: MachineId, id: WorkspaceId, name: &str) -> Record<Workspace> {
        Record {
            owner,
            version: 1,
            deleted: false,
            body: Workspace {
                id,
                project: project_id(),
                name: name.into(),
                branch: name.into(),
                base: "main".into(),
                setup: None,
            },
        }
    }

    pub fn session_record(
        owner: MachineId,
        id: SessionId,
        workspace: WorkspaceId,
        state: SessionState,
    ) -> Record<Session> {
        Record {
            owner,
            version: 1,
            deleted: false,
            body: Session {
                provider: foundry_proto::factory::Provider::Claude,
                id,
                workspace,
                terminal: TerminalId(uuid::Uuid::from_u128(0x5e6)),
                model: "opus".into(),
                ran_model: None,
                state,
                name: None,
                since: None,
                folder: None,
                conversation: None,
                transcript: None,
                resumed_from: None,
                account: None,
                run: None,
                origin: None,
                director_thread: false,
                cut_off: false,
            },
        }
    }

    pub fn sample(owner: MachineId, sessions: u32) -> Record<MachineSample> {
        Record {
            owner,
            version: 3,
            deleted: false,
            body: MachineSample {
                load_per_core: 0.1,
                free_memory: Bytes(8_000_000_000),
                free_data_volume: Bytes(100_000_000_000),
                sessions,
                ..MachineSample::fixture()
            },
        }
    }

    pub trait Revise<T>: Sized {
        fn at(self, version: u64) -> Self;
        fn gone(self) -> Self;
        fn with(self, change: impl FnOnce(&mut T)) -> Self;
    }

    impl<T> Revise<T> for Record<T> {
        fn at(self, version: u64) -> Self {
            Record { version, ..self }
        }

        fn gone(self) -> Self {
            Record {
                deleted: true,
                ..self
            }
        }

        fn with(mut self, change: impl FnOnce(&mut T)) -> Self {
            change(&mut self.body);
            self
        }
    }

    fn identity_hider() -> Hider {
        Arc::new(|text: &str| text.to_string())
    }

    pub const NOT_ROUTED: &str = "the record of what /api/workspaces/x/factory/end names has not \
        reached this machine yet, so its owner is not known; nothing was sent";

    pub fn refused_for() -> u64 {
        u64::try_from(progress::UNREACHABLE_FOR.as_millis()).unwrap()
    }

    pub fn refuse_the_end(rig: &Rig) {
        rig.worker
            .on_end_sessions(Err(WorkerError::NotRouted(NOT_ROUTED.into())));
    }

    pub fn refusals(rig: &Rig, run: &RunId) -> Vec<u64> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter(|e| {
                progress::step_text(e).is_some_and(|step| step.starts_with("reconcile-end-refused"))
            })
            .map(|e| e.ms)
            .collect()
    }

    /// Everything a step of a run needs, built from fakes.
    pub struct Rig {
        pub _dir: tempfile::TempDir,
        pub ledger: Ledger,
        pub sim: Arc<Sim>,
        pub fake: Arc<FakeGitHub>,
        pub tracker: Hiding,
        pub worker: FakeWorker,
        pub view: StoreView,
        pub guard: Box<dyn Guard>,
        pub clock: FakeClock,
        pub project: RunProject,
        pub config: ProjectConfig,
        pub settings: RunSettings,
        /// The machine the build is placed on.
        pub machine: MachineId,
        /// The pass's snapshot the context carries: none unless a test sets one.
        pub snapshot: Option<Arc<IssueSnapshot>>,
        /// What the run steps keep from one pass to the next, as the project's memo holds it.
        pub reads: Arc<Mutex<RunReads>>,
    }

    /// When GitHub last changed [`ISSUE`], as a snapshot a test builds says.
    pub const UPDATED: &str = "2026-10-04T10:30:00Z";

    /// A snapshot of [`REPO`] read at `read_at` that holds [`ISSUE`], open, with `labels` and
    /// `assignees`, last changed at `updated_at`.
    pub fn snapshot_holding(
        labels: &[&str],
        assignees: &[&str],
        updated_at: &str,
    ) -> Arc<IssueSnapshot> {
        Arc::new(IssueSnapshot {
            read_at: std::time::Duration::ZERO,
            label_writes: 0,
            issues: vec![SnapshotIssue {
                number: ISSUE,
                title: "Make it faster".into(),
                body: "Do the thing.".into(),
                updated_at: updated_at.into(),
                author: Some("tom".into()),
                assignees: assignees.iter().map(|a| (*a).to_owned()).collect(),
                labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            }],
            cut: false,
        })
    }

    /// A snapshot of [`REPO`] that holds no issue: [`ISSUE`] has left it.
    pub fn snapshot_without_the_issue() -> Arc<IssueSnapshot> {
        Arc::new(IssueSnapshot {
            read_at: std::time::Duration::ZERO,
            label_writes: 0,
            issues: vec![],
            cut: false,
        })
    }

    /// Whether `args` are a `gh issue view` call: of issue `issue` when one is named.
    fn issue_view(args: &[String], issue: Option<u64>) -> bool {
        args.first().is_some_and(|w| w == "issue")
            && args.get(1).is_some_and(|w| w == "view")
            && issue.is_none_or(|issue| args.get(2).is_some_and(|w| *w == issue.to_string()))
    }

    /// Whether `args` read a whole issue (`read::issue`), not only its labels.
    pub fn whole_issue_read(args: &[String]) -> bool {
        issue_view(args, None) && args.iter().any(|arg| arg.starts_with("number,title,"))
    }

    /// The `gh issue view` calls made of issue `issue`.
    pub fn issue_views(calls: &[Vec<String>], issue: u64) -> usize {
        calls
            .iter()
            .filter(|args| issue_view(args, Some(issue)))
            .count()
    }

    /// The `gh issue view` calls made, of any issue.
    pub fn any_issue_views(calls: &[Vec<String>]) -> usize {
        calls.iter().filter(|args| issue_view(args, None)).count()
    }

    /// The reads of a whole issue made, of any issue: not the reads of only its labels.
    pub fn issue_reads(calls: &[Vec<String>]) -> usize {
        calls.iter().filter(|args| whole_issue_read(args)).count()
    }

    /// The `gh pr view` calls made.
    pub fn pull_views(calls: &[Vec<String>]) -> usize {
        calls
            .iter()
            .filter(|args| {
                args.first().is_some_and(|w| w == "pr") && args.get(1).is_some_and(|w| w == "view")
            })
            .count()
    }

    pub fn counted(fake: &FakeGitHub, op: Op, target: u64) -> usize {
        let target = target.to_string();
        fake.calls()
            .iter()
            .filter(|(made, said)| *made == op && said.split(' ').next() == Some(target.as_str()))
            .count()
    }

    pub fn approval_reads(fake: &FakeGitHub, target: u64) -> usize {
        [
            Op::Approval,
            Op::ClaimedApproval,
            Op::TextCheck,
            Op::TextEditedSince,
        ]
        .into_iter()
        .map(|op| counted(fake, op, target))
        .sum()
    }

    pub fn project_id() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x7001))
    }

    pub fn run_id(attempt: u32) -> RunId {
        RunId::new(REPO, ISSUE, attempt).unwrap()
    }

    pub fn config() -> ProjectConfig {
        ProjectConfig {
            instructors: vec!["tom".into()],
            base: "main".into(),
            provision: vec![],
            gate: vec!["cargo test".into()],
            required_checks: vec![],
            gate_in_ci: false,
            review_gate: false,
            review: Review::Off,
            autonomy: Autonomy::Pr,
            autonomy_asked: Autonomy::Pr,
            merge: MergeConfig {
                max_lines: 400,
                protected: vec![],
            },
            merge_notes: vec![],
            arbiter_set: false,
            limits: Limits {
                minutes: 90,
                gate_retries: 2,
                checks_minutes: 30,
                interruption_resumes: 2,
                review_rounds: 5,
                stuck_rounds: 0,
                stuck_window_hours: 24,
            },
            owner_set: false,
        }
    }

    pub const SANDBOX_LAST_WAIT: u64 = 15 * 60 * 1000;

    pub const SANDBOX_REFUSAL: &str = "the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces; bwrap: No permissions to create new namespace";

    pub fn clocked(rig: &mut Rig) -> Arc<std::sync::atomic::AtomicU64> {
        let cell = Arc::new(std::sync::atomic::AtomicU64::new(rig.ledger.now_ms()));
        let read = cell.clone();
        rig.ledger = rig.ledger.clone().with_wall(Arc::new(move || {
            read.load(std::sync::atomic::Ordering::SeqCst)
        }));
        cell
    }

    impl Rig {
        pub fn new() -> Self {
            let (dir, store) = open_store();
            let me = MachineId(uuid::Uuid::from_u128(0x1));
            let ledger = crate::factory::ledger::testing::ledger(&store, me, 1, ticking(T0, 1000));
            let sim = Sim::new();
            let tracker = Hiding::new(sim.clone(), identity_hider());
            Self {
                _dir: dir,
                ledger,
                sim,
                fake: Arc::new(FakeGitHub::new(LOGIN, identity_hider())),
                tracker,
                worker: FakeWorker::new(),
                view: StoreView::default(),
                guard: Box::new(AlwaysHeld(1)),
                clock: FakeClock::new(),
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
                config: config(),
                settings: RunSettings {
                    fleet: FactorySettings::default(),
                    project: ProjectFactory {
                        on: true,
                        logins: vec![LOGIN.into()],
                        paused: false,
                        ..Default::default()
                    },
                    machines: Vec::new(),
                    claim_mode: TurnMode::Headless,
                    director: DirectorSettings::default(),
                },
                machine: MachineId(uuid::Uuid::from_u128(0x2)),
                snapshot: None,
                reads: Arc::default(),
            }
        }

        pub fn on_fake() -> Self {
            let fake = Arc::new(FakeGitHub::new(LOGIN, identity_hider()));
            fake.add_repo(REPO, "main");
            fake.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "Make it faster".into(),
                    body: "Do the thing.".into(),
                    author: Some("tom".into()),
                    labels: vec!["factory:ready".into()],
                    history: approval_history(LABELED_AT, "tom", &[]),
                    ..FakeIssue::default()
                },
            );
            Self {
                tracker: Hiding::new(fake.clone(), identity_hider()),
                fake,
                ..Self::new()
            }
        }

        pub fn ctx(&self) -> RunContext<'_> {
            RunContext {
                calls: Calls::new(&self.tracker, &self.worker, self.guard.as_ref()),
                view: &self.view,
                ledger: &self.ledger,
                project: &self.project,
                config: &self.config,
                settings: &self.settings,
                clock: &self.clock,
                snapshot: self.snapshot.clone(),
                reads: self.reads.clone(),
                director: self.ledger.director_records(),
            }
        }

        /// The events `run` holds, in the ledger's order.
        pub fn events(&self, run: &RunId) -> Vec<RunEvent> {
            self.ledger.read(run).unwrap()
        }

        /// The names of the events `run` holds, in order.
        pub fn names(&self, run: &RunId) -> Vec<String> {
            self.events(run).into_iter().map(|e| e.event).collect()
        }

        /// The `step_changed` texts of `run`, in order.
        pub fn steps(&self, run: &RunId) -> Vec<String> {
            self.events(run)
                .into_iter()
                .filter(|e| e.event == "step_changed")
                .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
                .collect()
        }

        /// Writes `event` to `run` as a step of the test.
        pub fn write(&self, run: &RunId, event: Event) {
            self.ledger
                .write(run, &event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        }

        pub fn step(&self, run: &RunId, text: &str) {
            self.write(run, Event::StepChanged { step: text.into() });
        }

        pub fn moved(&self, run: &RunId, from: State, to: State) {
            self.write(run, Event::StateChanged { from, to });
        }

        pub fn finished(&self, run: &RunId) -> bool {
            self.events(run).iter().any(|e| e.event == "finished")
        }

        /// The claim comment as Foundry posts it, as the project's login.
        pub fn foundry_claim(&self, run: &RunId, machine: MachineId) -> u64 {
            self.sim.comment_as(
                LOGIN,
                &crate::factory::github::claim_comment(run, &Target::Machine(machine)),
            )
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod shared_fixtures {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::state::SessionState;

    use super::testing::*;
    use crate::factory::worker::Guard;

    fn owner() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x9))
    }

    #[test]
    fn a_workspace_record_is_the_project_s_first_version_on_a_branch_of_its_name() {
        let id = WorkspaceId(uuid::Uuid::from_u128(0xa11));
        let record = workspace_record(owner(), id, "fac/8-1");
        assert_eq!(record.owner, owner());
        assert_eq!((record.version, record.deleted), (1, false));
        assert_eq!(record.body.id, id);
        assert_eq!(record.body.project, project_id());
        assert_eq!(record.body.name, "fac/8-1");
        assert_eq!(record.body.branch, "fac/8-1");
        assert_eq!(record.body.base, "main");
        assert_eq!(record.body.setup, None);
    }

    #[test]
    fn a_session_record_is_the_first_version_of_the_session_in_its_workspace() {
        let id = SessionId(uuid::Uuid::from_u128(0x5e5));
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0xa11));
        let record = session_record(owner(), id, workspace, SessionState::Idle);
        assert_eq!(record.owner, owner());
        assert_eq!((record.version, record.deleted), (1, false));
        assert_eq!(record.body.id, id);
        assert_eq!(record.body.workspace, workspace);
        assert_eq!(record.body.state, SessionState::Idle);
        assert_eq!(
            record.body.terminal,
            TerminalId(uuid::Uuid::from_u128(0x5e6))
        );
        assert_eq!(record.body.name, None);
        assert_eq!(record.body.since, None);
    }

    #[test]
    fn a_sample_counts_the_machine_s_sessions_with_room_to_spare() {
        let record = sample(owner(), 2);
        assert_eq!(record.owner, owner());
        assert_eq!(record.version, 3);
        assert_eq!(record.body.sessions, 2);
        assert!(record.body.load_per_core < 1.0);
    }

    #[test]
    fn a_revised_record_keeps_its_body_and_takes_the_version_the_deletion_and_the_change() {
        let id = WorkspaceId(uuid::Uuid::from_u128(0xa11));
        let record = workspace_record(owner(), id, "fac/8-1")
            .at(4)
            .gone()
            .with(|workspace| workspace.branch = "feat/pr-12".into());
        assert_eq!((record.version, record.deleted), (4, true));
        assert_eq!(record.body.name, "fac/8-1");
        assert_eq!(record.body.branch, "feat/pr-12");
    }

    #[test]
    fn held_for_holds_the_lease_for_its_checks_at_its_generation_and_then_tells_of_the_loss() {
        let lost = Arc::new(AtomicBool::new(false));
        let guard = HeldFor::new(2).at(3).telling(lost.clone());
        assert_eq!(guard.check().unwrap(), 3);
        assert_eq!(guard.check().unwrap(), 3);
        assert!(!lost.load(Ordering::SeqCst));
        let gone = guard.check().unwrap_err();
        assert!(gone.to_string().contains("ran out of checks"), "{gone}");
        assert!(lost.load(Ordering::SeqCst));
    }

    #[test]
    fn held_for_holds_at_generation_one_by_default() {
        let guard = HeldFor::new(1);
        assert_eq!(guard.check().unwrap(), 1);
        assert!(guard.check().is_err());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::HostKind;
    use foundry_proto::ids::MachineId;

    use super::testing::*;
    use super::*;
    use crate::factory::github::STATUS_MARKER;
    use crate::factory::ledger::events::ResumedFrom;
    use crate::factory::worker::{Call, HostCall, Lost, StoreView, Target};

    const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
    const WORKSPACE: &str = "00000000-0000-0000-0000-000000000a11";

    fn machine() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x2))
    }

    /// A run that was claimed and launched, and is building.
    fn building(rig: &Rig, run: &RunId) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.write(
            run,
            Event::Claimed {
                machine: machine().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(run, State::Ready, State::Triage);
        rig.step(run, &format!("workspace-created {WORKSPACE}"));
        rig.write(
            run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(WORKSPACE.into()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None::<ResumedFrom>,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            },
        );
        rig.moved(run, State::Triage, State::Building);
        rig.sim.set_labels(&["factory:building"]);
        rig.sim.set_assignees(&[LOGIN]);
    }

    fn progress(rig: &Rig, run: &RunId, fallback: State) -> Progress {
        let seen = rig.ctx().seen(run).unwrap();
        progress_from(run, CauseStep::Start, &seen, fallback)
    }

    fn stuck_stop() -> Stop {
        Stop::new("the session said stuck")
    }

    mod the_stop_a_run_records {
        use super::*;

        #[test]
        fn is_the_factorys_words_then_the_sessions() {
            let stop = Stop {
                reason: "public".into(),
                detail: Some("private detail".into()),
                session_text: Some("what the session said".into()),
                ..Stop::default()
            };
            assert_eq!(
                recorded_reason(&stop),
                "private detail\n\nwhat the session said"
            );
            let plain = Stop {
                session_text: None,
                ..stop.clone()
            };
            assert_eq!(recorded_reason(&plain), "private detail");
            let no_detail = Stop {
                detail: None,
                ..stop.clone()
            };
            assert_eq!(
                recorded_reason(&no_detail),
                "public\n\nwhat the session said"
            );
        }

        #[test]
        fn keeps_the_longer_text_when_the_comment_quotes_less_of_it() {
            let stop = Stop {
                reason: "setup failed".into(),
                session_text: Some("last 20000".into()),
                recorded_text: Some("last 64 KB".into()),
                ..Stop::default()
            };
            assert_eq!(recorded_reason(&stop), "setup failed\n\nlast 64 KB");
        }
    }

    mod a_stuck_decision_replayed {
        use super::*;

        fn with_decision(raw: &str) -> Seen {
            Seen {
                stuck_stop: Some(raw.into()),
                ..Seen::default()
            }
        }

        #[test]
        fn the_recorded_decision_is_none_with_no_decision() {
            assert!(
                recorded_decision(&run_id(1), &Seen::default())
                    .unwrap()
                    .is_none()
            );
        }

        #[test]
        fn the_recorded_decision_is_the_code_and_the_stop_the_ledger_keeps() {
            let seen = with_decision(
                r#"{"code":"session-stuck","stop":{"reason":"said so","branch":"fac/8-1"}}"#,
            );
            let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
            assert_eq!(decision.code.as_str(), "session-stuck");
            assert_eq!(
                decision.stop,
                Stop {
                    branch: Some("fac/8-1".into()),
                    ..Stop::new("said so")
                }
            );
        }

        #[test]
        fn a_recorded_decision_that_is_not_json_is_invalid_and_names_the_run() {
            let run = run_id(1);
            let parse = serde_json::from_str::<StuckStop>("not json").err().unwrap();
            match recorded_decision(&run, &with_decision("not json")) {
                Err(RunError::Invalid(text)) => {
                    assert_eq!(text, format!("the stuck decision of {run}: {parse}"));
                }
                Err(other) => panic!("{other}"),
                Ok(_) => panic!("a decision that is not JSON was read"),
            }
        }

        #[test]
        fn finishing_a_decision_records_its_detail_and_session_text_under_its_code() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let decision = StuckStop {
                code: StuckCode::Other("test-stuck".into()),
                stop: stuck_stop(),
            };
            let (reason, end) = finish_decision(
                &rig.ctx(),
                ISSUE,
                &mut at,
                decision,
                Some("the private detail".into()),
                Some("what the session said".into()),
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            assert_eq!(reason, "the private detail\n\nwhat the session said");
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            assert_eq!(stuck.data["reason"], reason.as_str());
            let comments = rig.sim.comments();
            assert!(
                comments[0].contains("Reason: the session said stuck"),
                "{comments:?}"
            );
            assert!(!comments[0].contains("the private detail"), "{comments:?}");
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.cause.unwrap()["reason"], "test-stuck");
        }

        #[test]
        fn finishing_a_reason_alone_goes_stuck_as_resumed_with_those_words() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let end = finish_reason(&rig.ctx(), ISSUE, &mut at, "the words it recorded").unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            assert_eq!(StuckCode::StuckResumed.as_str(), "stuck-resumed");
            let comments = rig.sim.comments();
            assert!(
                comments[0].contains("Reason: the words it recorded"),
                "{comments:?}"
            );
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(
                finished.cause.unwrap()["reason"],
                StuckCode::StuckResumed.as_str()
            );
        }
    }

    mod director {
        use super::*;

        const OLD_DECISION: &str = r#"{"code":"session-api-error","stop":{"reason":"the build session's model request failed","detail":null,"session_text":null,"recorded_text":null,"branch":"fac/8-1","commits_ahead":2}}"#;

        fn api_error_stop(api_error: Option<&str>) -> Stop {
            Stop {
                reason: "the build session's model request failed".into(),
                detail: Some("the private detail".into()),
                session_text: Some("API Error: the server failed".into()),
                api_error: api_error.map(Into::into),
                ..Stop::default()
            }
        }

        fn stuck_with(api_error: Option<&str>) -> (String, Vec<String>) {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::SessionApiError,
                api_error_stop(api_error),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            let steps = rig.steps(&run);
            let decision = steps
                .iter()
                .find_map(|s| s.strip_prefix("stuck-stop "))
                .unwrap_or_else(|| panic!("{steps:?}"))
                .to_owned();
            (decision, rig.sim.comments())
        }

        #[test]
        fn a_stuck_stop_keeps_its_model_error_kind_and_blanks_the_text() {
            let (raw, _) = stuck_with(Some("server_error"));
            let seen = Seen {
                stuck_stop: Some(raw.clone()),
                ..Seen::default()
            };
            let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
            assert_eq!(decision.code, StuckCode::SessionApiError);
            assert_eq!(decision.stop.api_error.as_deref(), Some("server_error"));
            assert_eq!(decision.stop.session_text, None);
            assert_eq!(decision.stop.detail, None);
            assert_eq!(decision.stop.recorded_text, None);
            assert!(!raw.contains("the private detail"), "{raw}");
            assert!(!raw.contains("API Error"), "{raw}");
        }

        #[test]
        fn a_stuck_stop_with_no_model_error_writes_no_kind() {
            let (raw, _) = stuck_with(None);
            assert!(!raw.contains("api_error"), "{raw}");
            assert!(!raw.contains("sandbox"), "{raw}");
        }

        #[test]
        fn the_stuck_comment_is_the_same_with_or_without_the_kind() {
            let (_, with_kind) = stuck_with(Some("server_error"));
            let (_, without) = stuck_with(None);
            assert_eq!(with_kind, without);
            assert!(
                with_kind.iter().all(|c| !c.contains("server_error")),
                "{with_kind:?}"
            );
        }

        #[test]
        fn a_stuck_stop_written_before_the_kind_was_recorded_reads_back_with_no_kind() {
            let seen = Seen {
                stuck_stop: Some(OLD_DECISION.into()),
                ..Seen::default()
            };
            let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
            assert_eq!(decision.code, StuckCode::SessionApiError);
            assert_eq!(
                decision.stop,
                Stop {
                    branch: Some("fac/8-1".into()),
                    commits_ahead: Some(2),
                    ..Stop::new("the build session's model request failed")
                }
            );
            assert_eq!(decision.stop.api_error, None);
            assert_eq!(recorded_code(&seen), Some(StuckCode::SessionApiError));
            assert!(retryable(&seen));
        }
    }

    mod recorded_code {
        use super::*;

        fn with_stuck_stop(raw: Option<&str>) -> Seen {
            Seen {
                stuck_stop: raw.map(Into::into),
                ..Seen::default()
            }
        }

        #[test]
        fn the_code_of_a_readable_decision_is_given() {
            let decision = StuckStop {
                code: StuckCode::SessionGone,
                stop: Stop::new("the session is gone"),
            };
            let raw = serde_json::to_string(&decision).unwrap();
            assert_eq!(
                recorded_code(&with_stuck_stop(Some(&raw)))
                    .as_ref()
                    .map(StuckCode::as_str),
                Some("session-gone")
            );
        }

        #[test]
        fn no_decision_gives_no_code() {
            assert_eq!(recorded_code(&with_stuck_stop(None)), None);
        }

        #[test]
        fn a_decision_that_is_not_json_gives_no_code() {
            assert_eq!(recorded_code(&with_stuck_stop(Some("not json"))), None);
        }
    }

    mod where_a_run_stands {
        use super::*;

        #[test]
        fn is_read_from_the_ledger_with_the_fallback_for_a_run_with_no_state() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            let at = progress(&rig, &run, State::Triage);
            assert_eq!(at.state, State::Triage);
            assert_eq!(at.thread_id, None);
            building(&rig, &run);
            let at = progress(&rig, &run, State::Triage);
            assert_eq!(at.state, State::Building);
            assert_eq!(at.thread_id.as_deref(), Some(SESSION));
            assert_eq!(at.worktree.as_deref(), Some(WORKSPACE));
            assert_eq!(at.machine.as_deref(), Some(machine().to_string().as_str()));
            assert_eq!(at.pr, None);
            assert!(at.stop.is_none());
        }

        #[test]
        fn the_config_follows_the_base_the_launch_recorded() {
            let rig = Rig::new();
            assert_eq!(run_config(&rig.config, None).base, "main");
            assert_eq!(run_config(&rig.config, Some("main")).base, "main");
            assert_eq!(run_config(&rig.config, Some("release/2")).base, "release/2");
            assert_eq!(rig.config.base, "main");
        }
    }

    mod finishing_a_launch {
        use super::*;

        #[test]
        fn moves_the_label_posts_the_status_and_writes_the_state_last() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            rig.moved(&run, State::Ready, State::Triage);
            rig.sim.set_labels(&["factory:triage"]);
            let mut at = progress(&rig, &run, State::Triage);
            at.thread_id = Some(SESSION.into());
            finish_building(&rig.ctx(), ISSUE, &mut at).unwrap();
            assert_eq!(rig.sim.labels(), vec!["factory:building"]);
            let comments = rig.sim.comments();
            assert_eq!(comments.len(), 1);
            assert!(comments[0].contains("**Factory status:** building"));
            // A comment hides what looks like a token, so the id itself is not shown.
            assert!(!comments[0].contains("Session: none"));
            assert!(comments[0].ends_with(STATUS_MARKER));
            assert_eq!(at.state, State::Building);
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(last.event, "state_changed");
            assert_eq!(last.data["to"], "building");
            assert_eq!(last.cause.unwrap()["reason"], "session-started");
        }

        #[test]
        fn from_building_is_an_invalid_transition_the_caller_guards() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Triage);
            assert!(matches!(
                finish_building(&rig.ctx(), ISSUE, &mut at),
                Err(RunError::Transition(_))
            ));
        }
    }

    mod applying_actions {
        use super::*;

        fn cause() -> Cause {
            Cause::new(CauseStep::Start, "test")
        }

        #[test]
        fn a_forward_without_its_payload_is_an_invalid_transition() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let actions = [Action::ForwardComment {
                comment_id: "c1".into(),
            }];
            let result = apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &actions,
                &cause(),
                &ActionPayload::default(),
            );
            assert!(matches!(result, Err(RunError::Transition(_))));
            assert!(rig.worker.calls().is_empty());
        }

        #[test]
        fn a_forward_goes_to_the_session_and_is_recorded() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let message = Message {
                line: "see this".into(),
                body: None,
            };
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: message.clone(),
                    step: None,
                }),
                ..ActionPayload::default()
            };
            let actions = [Action::ForwardComment {
                comment_id: "c1".into(),
            }];
            rig.view = StoreView::builder()
                .turn(foundry_proto::factory::SessionTurn {
                    session: session_id(SESSION).unwrap(),
                    workspace: workspace_id(WORKSPACE).unwrap(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            rig.worker.on_send(Ok(1));
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            assert_eq!(
                rig.worker.calls(),
                vec![Call::Send {
                    session: session_id(SESSION).unwrap(),
                    message,
                    only_if_prompts: Some(1),
                }]
            );
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
        }

        #[test]
        fn a_forward_wakes_the_runs_workspace_before_it_is_sent() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: Message {
                        line: "see this".into(),
                        body: None,
                    },
                    step: None,
                }),
                ..ActionPayload::default()
            };
            let actions = [Action::ForwardComment {
                comment_id: "c1".into(),
            }];
            rig.view = StoreView::builder()
                .turn(foundry_proto::factory::SessionTurn {
                    session: session_id(SESSION).unwrap(),
                    workspace: workspace_id(WORKSPACE).unwrap(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            rig.worker.on_send(Ok(1));
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            assert_eq!(
                rig.worker.host_calls(),
                [(
                    0,
                    HostCall::Wake {
                        workspace: workspace_id(WORKSPACE).unwrap()
                    }
                )]
            );
            assert!(matches!(rig.worker.calls()[0], Call::Send { .. }));
        }

        #[test]
        fn the_gate_results_are_posted_once() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let actions = [Action::PostGateResults { pr: 12 }];
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let posted: Vec<String> = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .collect();
            assert_eq!(posted.len(), 1);
            assert_eq!(
                rig.steps(&run)
                    .iter()
                    .filter(|s| *s == "gate-results-posted")
                    .count(),
                1
            );
        }

        /// The gate-results comment is recorded as intended before it is posted: a post whose
        /// answer was lost (the comment may be on the pull request) is looked for, not posted
        /// again.
        #[test]
        fn the_gate_results_whose_answer_was_lost_are_not_posted_twice() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let actions = [Action::PostGateResults { pr: 12 }];
            rig.sim.lose("pr comment", 1);
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).is_err()
            );
            let steps = rig.steps(&run);
            assert!(
                steps
                    .iter()
                    .any(|s| s.starts_with("gate-results-commenting"))
            );
            assert!(!steps.contains(&"gate-results-posted".to_string()));
            // The comment is on the pull request, as the lost answer left it.
            rig.tracker
                .post_comment(REPO, 12, &payload.comment.clone().unwrap())
                .unwrap();
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let posted = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .count();
            assert_eq!(posted, 1);
            assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
        }

        #[test]
        fn gate_results_under_a_later_comment_of_the_factory_are_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "gate-results-commenting 0");
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            for body in ["gate passed", "A comment was dropped."] {
                rig.tracker.post_comment(REPO, 12, body).unwrap();
            }
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostGateResults { pr: 12 }],
                &cause(),
                &payload,
            )
            .unwrap();
            let posted = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .count();
            assert_eq!(posted, 0);
            assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
        }

        /// A second round's results, intended and not landed, are posted though the first
        /// round's identical comment is the newest on the pull request.
        #[test]
        fn a_second_rounds_gate_results_intended_and_not_landed_are_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let actions = [Action::PostGateResults { pr: 12 }];
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let id = rig
                .ctx()
                .tracker()
                .unwrap()
                .issue_comments(REPO, 12)
                .unwrap()
                .iter()
                .map(|c| c.id)
                .max()
                .unwrap();
            rig.step(&run, &format!("gate-results-commenting {id}"));
            let mut at = progress(&rig, &run, State::Building);
            at.gate_results_posted = false;
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let posted = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .count();
            assert_eq!(posted, 2);
        }

        #[test]
        fn the_gate_results_intended_and_not_on_the_pull_request_are_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "gate-results-commenting");
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostGateResults { pr: 12 }],
                &cause(),
                &payload,
            )
            .unwrap();
            let posted = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .count();
            assert_eq!(posted, 1);
            assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
        }

        /// A lookalike of the gate results by another login on the pull request, posted after
        /// the intent, does not stand in for the factory's own.
        #[test]
        fn gate_results_pasted_by_another_login_are_still_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let actions = [Action::PostGateResults { pr: 12 }];
            rig.sim.fail("pr comment", 1);
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).is_err()
            );
            rig.sim
                .comment_as("mallory", &as_posted(&rig.ctx(), "gate passed"));
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let posted = rig
                .sim
                .writes()
                .into_iter()
                .filter(|w| w.starts_with("pr comment 12"))
                .count();
            assert_eq!(posted, 2, "the failed post and the one after it");
            assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
        }

        /// The intent names the newest marked comment of the login on the pull request, so a
        /// later pass looks only at comments newer than it.
        #[test]
        fn the_gate_results_intent_records_the_newest_own_comments_id() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.tracker
                .post_comment(REPO, 12, "an earlier comment")
                .unwrap();
            let id = newest_own_id(&rig.ctx(), 12).unwrap();
            assert!(id > 0);
            let payload = ActionPayload {
                comment: Some("gate passed".into()),
                ..ActionPayload::default()
            };
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostGateResults { pr: 12 }],
                &cause(),
                &payload,
            )
            .unwrap();
            assert!(
                rig.steps(&run)
                    .contains(&format!("gate-results-commenting {id}"))
            );
        }

        /// A forward sent under the session's prompt count, recorded before the send: a repeat
        /// after a lost answer goes under the same count and is delivered when the count rose.
        #[test]
        fn a_forward_repeated_after_a_lost_answer_is_not_typed_twice() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let turn = |prompts| foundry_proto::factory::SessionTurn {
                session: session_id(SESSION).unwrap(),
                workspace: workspace_id(WORKSPACE).unwrap(),
                project: project_id(),
                turn: 1,
                prompts,
                question: false,
            };
            let message = Message {
                line: "see this".into(),
                body: None,
            };
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: message.clone(),
                    step: None,
                }),
                ..ActionPayload::default()
            };
            let actions = [Action::ForwardComment {
                comment_id: "c1".into(),
            }];
            rig.view = StoreView::builder().turn(turn(3)).build();
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).is_err()
            );
            assert!(
                rig.steps(&run)
                    .contains(&"send-intent forward-comment c1 3".to_string())
            );
            // The worker typed it and its answer was lost: the count has risen.
            rig.view = StoreView::builder().turn(turn(4)).build();
            rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            let counts: Vec<Option<u64>> = rig
                .worker
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Send {
                        only_if_prompts, ..
                    } => Some(only_if_prompts),
                    _ => None,
                })
                .collect();
            assert_eq!(counts, vec![Some(3), Some(3)]);
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
        }

        fn forward_rig(prompts: u64) -> (Rig, RunId, ActionPayload, [Action; 1]) {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: Message {
                        line: "see this".into(),
                        body: None,
                    },
                    step: None,
                }),
                ..ActionPayload::default()
            };
            let actions = [Action::ForwardComment {
                comment_id: "c1".into(),
            }];
            let mut rig = rig;
            set_prompts(&mut rig, prompts);
            (rig, run, payload, actions)
        }

        fn set_prompts(rig: &mut Rig, prompts: u64) {
            rig.view = StoreView::builder()
                .turn(foundry_proto::factory::SessionTurn {
                    session: session_id(SESSION).unwrap(),
                    workspace: workspace_id(WORKSPACE).unwrap(),
                    project: project_id(),
                    turn: 1,
                    prompts,
                    question: false,
                })
                .build();
        }

        fn send_counts(rig: &Rig) -> Vec<Option<u64>> {
            rig.worker
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Send {
                        only_if_prompts, ..
                    } => Some(only_if_prompts),
                    _ => None,
                })
                .collect()
        }

        /// A send answered Ok whose delivery event was not written is not typed again.
        #[test]
        fn a_send_answered_ok_with_no_delivery_line_is_not_typed_again() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            let at = progress(&rig, &run, State::Building);
            rig.worker.on_send(Ok(4));
            send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                payload.forward.clone().unwrap().message,
                "forward-comment c1",
            )
            .unwrap();
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
        }

        /// A first send refused with a count risen has no earlier try with an unknown outcome:
        /// nothing of it was typed by this send, so it is not delivered.
        #[test]
        fn a_first_send_refused_count_rose_is_not_delivered() {
            let (rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).is_err()
            );
            assert!(!rig.names(&run).contains(&"comment_forwarded".to_string()));
            assert!(
                rig.steps(&run)
                    .contains(&"send-intent forward-comment c1 4".to_string())
            );
        }

        /// A refusal that typed nothing leaves no unknown: the next try reads the count anew
        /// and is sent under it.
        #[test]
        fn a_send_refused_not_idle_is_sent_under_the_new_count_when_retried() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).is_err()
            );
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Ok(5));
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, &actions, &cause(), &payload).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
        }

        /// A gate failure goes to the session under its prompt count, keyed by its attempt and
        /// run ordinal, and is recorded with its attempt in the cause.
        #[test]
        fn a_gate_failure_goes_to_the_session_under_its_count_and_is_recorded_with_its_attempt() {
            let (rig, run, _, _) = forward_rig(3);
            let message = Message {
                line: "the gate failed".into(),
                body: None,
            };
            let payload = ActionPayload {
                send: Some(SendPayload {
                    message: message.clone(),
                    attempt: 2,
                    run_ordinal: 3,
                }),
                ..ActionPayload::default()
            };
            let actions = [Action::SendGateFailure {
                output: "boom".into(),
            }];
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(
                rig.worker.calls(),
                vec![Call::Send {
                    session: session_id(SESSION).unwrap(),
                    message,
                    only_if_prompts: Some(3),
                }]
            );
            assert!(
                rig.steps(&run)
                    .contains(&"send-intent gate-failure 2 3 3".to_string())
            );
            let sent = rig
                .events(&run)
                .into_iter()
                .find(|event| event.event == "gate_sent_back")
                .unwrap();
            assert_eq!(sent.data["attempt"], 2);
            assert_eq!(sent.data["run_ordinal"], 3);
            assert_eq!(sent.cause.unwrap()["attempt"], 2);
        }

        /// A body edit goes to the session under its prompt count and its
        /// `body-edit-forwarded <edited_at>` step is recorded after it.
        #[test]
        fn a_body_edit_goes_to_the_session_and_its_step_is_recorded() {
            let (rig, run, _, _) = forward_rig(3);
            let step = "body-edit-forwarded 2026-10-04T11:00:00Z";
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: Message {
                        line: "the body changed".into(),
                        body: None,
                    },
                    step: Some(Step::BodyEditForwarded {
                        edited_at: "2026-10-04T11:00:00Z".into(),
                    }),
                }),
                ..ActionPayload::default()
            };
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &payload, &[Action::ForwardBodyEdit]).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3)]);
            let steps = rig.steps(&run);
            let intent = steps
                .iter()
                .position(|s| s == &format!("send-intent forward-body-edit {step} 3"))
                .unwrap();
            let recorded = steps.iter().position(|s| s == step).unwrap();
            assert!(intent < recorded, "{steps:?}");
        }

        /// A gate failure with no payload or no session, and a body edit with no step, are
        /// invalid transitions that ask nothing of the worker.
        #[test]
        fn a_send_missing_its_payload_session_or_step_is_an_invalid_transition() {
            let (rig, run, _, _) = forward_rig(3);
            let gate = [Action::SendGateFailure {
                output: "boom".into(),
            }];
            let send = ActionPayload {
                send: Some(SendPayload {
                    message: Message {
                        line: "the gate failed".into(),
                        body: None,
                    },
                    attempt: 1,
                    run_ordinal: 1,
                }),
                ..ActionPayload::default()
            };
            let edit = ActionPayload {
                forward: Some(ForwardPayload {
                    message: Message {
                        line: "the body changed".into(),
                        body: None,
                    },
                    step: None,
                }),
                ..ActionPayload::default()
            };
            assert!(matches!(
                forward(&rig, &run, &ActionPayload::default(), &gate),
                Err(RunError::Transition(_))
            ));
            assert!(matches!(
                forward(&rig, &run, &edit, &[Action::ForwardBodyEdit]),
                Err(RunError::Transition(_))
            ));
            let mut at = progress(&rig, &run, State::Building);
            at.thread_id = None;
            assert!(matches!(
                apply_actions(&rig.ctx(), ISSUE, &mut at, &gate, &cause(), &send),
                Err(RunError::Transition(_))
            ));
            assert!(rig.worker.calls().is_empty());
        }

        fn forward(
            rig: &Rig,
            run: &RunId,
            payload: &ActionPayload,
            actions: &[Action],
        ) -> Result<(), RunError> {
            let mut at = progress(rig, run, State::Building);
            apply_actions(&rig.ctx(), ISSUE, &mut at, actions, &cause(), payload)
        }

        /// A try that may have typed keeps its count through a refused repeat: the session is
        /// busy with the line it took, so its count rose, and a try under the risen count would
        /// type the line a second time.
        #[test]
        fn a_refused_repeat_of_a_send_that_may_have_typed_keeps_its_count() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(3)]);
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
        }

        /// A send stopped by a lost lease asked nothing of the worker and records no try: the
        /// next try reads the count anew, so a count another prompt raised is not taken as this
        /// message typed.
        #[test]
        fn a_send_stopped_by_a_lost_lease_records_no_try() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.guard = Box::new(Lost);
            assert!(matches!(
                forward(&rig, &run, &payload, &actions),
                Err(RunError::LeaseLost(_))
            ));
            assert!(rig.worker.calls().is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-intent ")),
                "{:?}",
                rig.steps(&run)
            );
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Ok(4));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(4)]);
        }

        mod a_lease_lost_at_each_check_of_a_send {
            use super::*;

            #[test]
            fn leaves_no_try_that_asked_nothing_of_the_worker_and_the_next_try_reads_the_count_anew()
             {
                let mut checks = 0;
                loop {
                    let (mut rig, run, payload, actions) = forward_rig(3);
                    rig.guard = Box::new(HeldFor::new(checks));
                    let result = forward(&rig, &run, &payload, &actions);
                    if !send_counts(&rig).is_empty() {
                        break;
                    }
                    assert!(
                        matches!(result, Err(RunError::LeaseLost(_))),
                        "{checks}: {result:?}"
                    );
                    assert!(
                        !rig.steps(&run)
                            .iter()
                            .any(|step| step.starts_with("send-intent ")),
                        "{checks}: {:?}",
                        rig.steps(&run)
                    );
                    rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
                    set_prompts(&mut rig, 4);
                    rig.worker.on_send(Ok(4));
                    forward(&rig, &run, &payload, &actions).unwrap();
                    assert_eq!(send_counts(&rig), vec![Some(4)], "{checks}");
                    checks += 1;
                    assert!(checks < 20, "the send was never made");
                }
                assert!(checks > 0, "the lease was never lost");
            }
        }

        /// A wake that fails sends nothing and records no try, so the next pass wakes again and
        /// sends under the count it reads then.
        #[test]
        fn a_send_whose_wake_fails_records_no_try_and_sends_nothing() {
            let (rig, run, payload, actions) = forward_rig(3);
            rig.worker
                .on_wake(Err(crate::factory::worker::WorkerError::Failed(
                    "still asleep".into(),
                )));
            assert!(matches!(
                forward(&rig, &run, &payload, &actions),
                Err(RunError::Worker(_))
            ));
            assert!(rig.worker.calls().is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-intent ")),
                "{:?}",
                rig.steps(&run)
            );
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3)]);
            assert_eq!(rig.worker.host_calls().len(), 2);
        }

        /// A send with no count to go under (the fleet shows no turn for the session) waits:
        /// nothing is written and nothing is asked of the worker, and the next pass that shows
        /// a turn sends under its count.
        #[test]
        fn a_send_to_a_session_that_shows_no_turn_waits_for_one() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.view = StoreView::builder().build();
            assert!(matches!(
                forward(&rig, &run, &payload, &actions),
                Err(RunError::NoPromptCount { .. })
            ));
            assert!(rig.worker.calls().is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-intent ")),
                "{:?}",
                rig.steps(&run)
            );
            set_prompts(&mut rig, 5);
            rig.worker.on_send(Ok(5));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(5)]);
        }

        fn gate_failure() -> (ActionPayload, [Action; 1]) {
            (
                ActionPayload {
                    send: Some(SendPayload {
                        message: Message {
                            line: "the gate failed".into(),
                            body: None,
                        },
                        attempt: 1,
                        run_ordinal: 1,
                    }),
                    ..ActionPayload::default()
                },
                [Action::SendGateFailure {
                    output: "boom".into(),
                }],
            )
        }

        /// One send to a session at a time: while a forward may have typed, a reminder waits
        /// for it, naming it, with nothing asked of the worker; so the count the reminder would
        /// raise cannot be read as the forward typed.
        #[test]
        fn a_send_waits_while_another_to_the_session_may_have_typed() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            let at = progress(&rig, &run, State::Building);
            match send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                payload.forward.clone().unwrap().message,
                "result-line-reminder 1",
            ) {
                Err(RunError::SendPending { key }) => assert_eq!(key, "forward-comment c1"),
                other => panic!("{other:?}"),
            }
            assert_eq!(send_counts(&rig), vec![Some(3)]);
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Ok(4));
            let at = progress(&rig, &run, State::Building);
            send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                payload.forward.clone().unwrap().message,
                "result-line-reminder 1",
            )
            .unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(4)]);
        }

        #[test]
        fn a_gate_failure_settles_a_forward_whose_count_did_not_rise_and_goes() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            let (gate, gate_actions) = gate_failure();
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &gate, &gate_actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(3)]);
            assert!(rig.names(&run).contains(&"gate_sent_back".to_string()));
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(!seen.sends["forward-comment c1"].pending());
            assert!(!seen.sends["forward-comment c1"].typed);
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Ok(4));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(4)]);
        }

        #[test]
        fn a_gate_failure_settles_a_forward_whose_count_rose_as_typed_and_goes() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            set_prompts(&mut rig, 4);
            let (gate, gate_actions) = gate_failure();
            rig.worker.on_send(Ok(4));
            forward(&rig, &run, &gate, &gate_actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.sends["forward-comment c1"].typed);
            assert!(seen.forwarded.contains("c1"));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
        }

        #[test]
        fn a_gate_failure_records_a_body_edit_whose_count_rose_as_forwarded() {
            let (mut rig, run, payload, _) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            let at = progress(&rig, &run, State::Building);
            assert!(
                send_once(
                    &rig.ctx(),
                    &at,
                    session_id(SESSION).unwrap(),
                    payload.forward.clone().unwrap().message,
                    "forward-body-edit body-edit-forwarded 2026-10-04T10:15:00Z",
                )
                .is_err()
            );
            set_prompts(&mut rig, 4);
            let (gate, gate_actions) = gate_failure();
            rig.worker.on_send(Ok(4));
            forward(&rig, &run, &gate, &gate_actions).unwrap();
            assert!(
                rig.steps(&run)
                    .contains(&"body-edit-forwarded 2026-10-04T10:15:00Z".to_owned()),
                "{:?}",
                rig.steps(&run)
            );
            assert!(
                rig.ctx()
                    .seen(&run)
                    .unwrap()
                    .body_edits
                    .contains("2026-10-04T10:15:00Z")
            );
        }

        #[test]
        fn a_gate_failure_settles_no_forward_while_the_session_shows_no_turn() {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            rig.view = StoreView::builder().build();
            let (gate, gate_actions) = gate_failure();
            assert!(forward(&rig, &run, &gate, &gate_actions).is_err());
            assert_eq!(send_counts(&rig), vec![Some(3)]);
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-refused ")),
                "{:?}",
                rig.steps(&run)
            );
            assert!(rig.ctx().seen(&run).unwrap().sends["forward-comment c1"].pending());
        }

        #[test]
        fn a_gate_failure_waits_for_a_pending_send_that_is_not_a_forward() {
            let (rig, run, payload, _) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: Some(3),
            }));
            let at = progress(&rig, &run, State::Building);
            assert!(
                send_once(
                    &rig.ctx(),
                    &at,
                    session_id(SESSION).unwrap(),
                    payload.forward.clone().unwrap().message,
                    "result-line-reminder 1",
                )
                .is_err()
            );
            let (gate, gate_actions) = gate_failure();
            match forward(&rig, &run, &gate, &gate_actions) {
                Err(RunError::SendPending { key }) => assert_eq!(key, "result-line-reminder 1"),
                other => panic!("{other:?}"),
            }
            assert_eq!(send_counts(&rig), vec![Some(3)]);
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-refused ")),
                "{:?}",
                rig.steps(&run)
            );
        }

        mod send_once_recovery {
            use super::*;

            #[test]
            fn a_pending_send_the_turn_count_shows_typed_is_settled_and_the_next_send_goes() {
                let (mut rig, run, payload, actions) = forward_rig(3);
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: Some(3),
                }));
                assert!(forward(&rig, &run, &payload, &actions).is_err());
                set_prompts(&mut rig, 4);
                rig.worker.on_send(Ok(4));
                let (gate, gate_actions) = gate_failure();
                forward(&rig, &run, &gate, &gate_actions).unwrap();
                assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
                assert!(
                    rig.steps(&run)
                        .contains(&"send-typed forward-comment c1".to_string())
                );
                assert!(rig.names(&run).contains(&"gate_sent_back".to_string()));
            }

            #[test]
            fn a_settled_send_is_not_typed_again() {
                let (mut rig, run, payload, actions) = forward_rig(3);
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: Some(3),
                }));
                assert!(forward(&rig, &run, &payload, &actions).is_err());
                set_prompts(&mut rig, 4);
                rig.worker.on_send(Ok(4));
                let (gate, gate_actions) = gate_failure();
                forward(&rig, &run, &gate, &gate_actions).unwrap();
                forward(&rig, &run, &payload, &actions).unwrap();
                assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
            }

            #[test]
            fn a_pending_send_whose_session_shows_no_turn_still_holds_the_next_back() {
                let (mut rig, run, payload, actions) = forward_rig(3);
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: Some(3),
                }));
                assert!(forward(&rig, &run, &payload, &actions).is_err());
                rig.view = StoreView::builder().online(rig.machine).build();
                let (gate, gate_actions) = gate_failure();
                assert!(matches!(
                    forward(&rig, &run, &gate, &gate_actions),
                    Err(RunError::SendPending { key }) if key == "forward-comment c1"
                ));
                assert!(
                    !rig.steps(&run)
                        .contains(&"send-typed forward-comment c1".to_string())
                );
                assert_eq!(send_counts(&rig), vec![Some(3)]);
            }

            #[test]
            fn a_pending_send_whose_count_has_not_risen_still_holds_the_next_back() {
                let (rig, run, payload, actions) = forward_rig(3);
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: Some(3),
                }));
                assert!(forward(&rig, &run, &payload, &actions).is_err());
                let at = progress(&rig, &run, State::Building);
                assert!(matches!(
                    send_once(
                        &rig.ctx(),
                        &at,
                        session_id(SESSION).unwrap(),
                        payload.forward.clone().unwrap().message,
                        "result-line-reminder 1",
                    ),
                    Err(RunError::SendPending { .. })
                ));
                assert!(
                    !rig.steps(&run)
                        .contains(&"send-typed forward-comment c1".to_string())
                );
            }
        }

        /// A refusal that typed nothing leaves nothing pending: another send goes ahead.
        #[test]
        fn a_refused_send_holds_back_no_other() {
            let (rig, run, payload, actions) = forward_rig(3);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            assert!(forward(&rig, &run, &payload, &actions).is_err());
            let (gate, gate_actions) = gate_failure();
            rig.worker.on_send(Ok(3));
            forward(&rig, &run, &gate, &gate_actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3), Some(3)]);
        }

        /// A send known typed is not typed again, though the line that records its delivery
        /// was not written.
        #[test]
        fn a_send_known_typed_is_not_sent_again() {
            let (rig, run, payload, _) = forward_rig(3);
            let message = payload.forward.clone().unwrap().message;
            let at = progress(&rig, &run, State::Building);
            rig.worker.on_send(Ok(3));
            send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                message.clone(),
                "forward-comment c1",
            )
            .unwrap();
            let at = progress(&rig, &run, State::Building);
            send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                message,
                "forward-comment c1",
            )
            .unwrap();
            assert_eq!(send_counts(&rig), vec![Some(3)]);
        }

        #[test]
        fn a_label_that_does_not_move_the_state_writes_no_state_changed() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let before = rig.names(&run).len();
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::SetLabel {
                    state: State::Building,
                }],
                &cause(),
                &ActionPayload::default(),
            )
            .unwrap();
            assert_eq!(rig.names(&run).len(), before);
        }

        #[test]
        fn an_action_the_runner_does_not_apply_is_an_invalid_transition() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let actions = [Action::PostUnapproved {
                refusal: crate::factory::lifecycle::approval::Refusal::LabelNotFound,
            }];
            assert!(matches!(
                apply_actions(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    &actions,
                    &cause(),
                    &ActionPayload::default()
                ),
                Err(RunError::Transition(_))
            ));
        }
    }

    mod the_send_helpers {
        use super::*;

        fn sends(tries: &[(&str, SendTries)]) -> Seen {
            Seen {
                sends: tries
                    .iter()
                    .map(|(key, sent)| ((*key).to_owned(), sent.clone()))
                    .collect(),
                ..Seen::default()
            }
        }

        fn may_have_typed() -> SendTries {
            SendTries {
                count: 3,
                tries: 1,
                refused: 0,
                typed: false,
            }
        }

        #[test]
        fn pending_send_names_another_key_that_may_have_typed() {
            let seen = sends(&[("a", may_have_typed()), ("b", may_have_typed())]);
            assert_eq!(pending_send(&seen, "b"), Some("a"));
            assert_eq!(pending_send(&seen, "c"), Some("a"));
        }

        #[test]
        fn pending_send_does_not_name_the_key_asked_about() {
            let seen = sends(&[("a", may_have_typed())]);
            assert_eq!(pending_send(&seen, "a"), None);
        }

        #[test]
        fn pending_send_does_not_name_a_typed_or_refused_key() {
            let typed = SendTries {
                typed: true,
                ..may_have_typed()
            };
            let refused = SendTries {
                refused: 1,
                ..may_have_typed()
            };
            let seen = sends(&[("a", typed), ("b", refused)]);
            assert_eq!(pending_send(&seen, "c"), None);
            assert_eq!(pending_send(&Seen::default(), "c"), None);
        }

        #[test]
        fn record_send_typed_writes_the_step_with_its_cause() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            record_send_typed(&rig.ctx(), &run, CauseStep::Forward, "forward-comment c1").unwrap();
            assert_eq!(
                rig.steps(&run).last().map(String::as_str),
                Some("send-typed forward-comment c1")
            );
            let last = rig.events(&run).pop().unwrap();
            let cause = last.cause.unwrap();
            assert_eq!(cause["step"], "forward");
            assert_eq!(cause["reason"], "send-typed");
            assert!(
                rig.ctx().seen(&run).unwrap().sends.is_empty(),
                "a typed step for a key never tried creates no entry"
            );
        }
    }

    mod stopping_a_session {
        use super::*;

        #[test]
        fn ends_the_sessions_of_the_build_workspace_and_keeps_it() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            stop_session(&rig.ctx(), &progress(&rig, &run, State::Building)).unwrap();
            assert_eq!(
                rig.worker.calls(),
                vec![Call::EndSessions {
                    workspace: workspace_id(WORKSPACE).unwrap()
                }]
            );
        }

        #[test]
        fn has_nothing_to_stop_for_a_run_that_launched_nothing() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            stop_session(&rig.ctx(), &progress(&rig, &run, State::Triage)).unwrap();
            assert!(rig.worker.calls().is_empty());
        }

        #[test]
        fn a_launch_that_was_sent_may_have_a_session_in_the_workspace_so_it_is_stopped() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "launch-sending");
            stop_session(&rig.ctx(), &progress(&rig, &run, State::Triage)).unwrap();
            assert_eq!(rig.worker.calls().len(), 1);
        }

        #[test]
        fn a_lost_lease_calls_nothing() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.guard = Box::new(Lost);
            let result = stop_session(&rig.ctx(), &progress(&rig, &run, State::Building));
            assert!(matches!(result, Err(RunError::LeaseLost(_))));
            assert!(rig.worker.calls().is_empty());
        }
    }

    /// Every method of the context that changes GitHub or calls a worker checks the lease first:
    /// with it lost, each is an error, and nothing reached GitHub or the worker. Taking any one
    /// check out of the context fails this.
    #[test]
    fn a_lost_lease_stops_every_change_on_github_and_every_call_to_a_worker() {
        use crate::workspaces::{Checkout, FactoryTag, Setup};
        let mut rig = Rig::new();
        rig.guard = Box::new(Lost);
        let ctx = rig.ctx();
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0xa11));
        let session = SessionId(uuid::Uuid::from_u128(0x5e5));
        let terminal = foundry_proto::ids::TerminalId(uuid::Uuid::from_u128(0x7e));
        let message = Message::new("line".into(), "body".into());
        let request = crate::factory::worker::CreateWorkspace {
            project: project_id(),
            name: "fac/8-1".into(),
            checkout: Checkout::NewBranch {
                base: "main".into(),
                branch: None,
            },
            setup: Setup::Own,
            tag: FactoryTag {
                project: project_id(),
                run: "run".into(),
            },
            turn_mode: Default::default(),
            login: None,
        };
        let start = crate::sessions::factory::FactoryStart {
            project: project_id(),
            login: LOGIN.into(),
            model: "m".into(),
            effort: "e".into(),
            run: None,
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        };
        let results: Vec<(&str, Result<(), RunError>)> = vec![
            ("set_state", ctx.set_state(ISSUE, State::Triage)),
            ("assign", ctx.assign(ISSUE, LOGIN)),
            ("unassign", ctx.unassign(ISSUE)),
            ("post_comment", ctx.post_comment(ISSUE, "x")),
            ("upsert_status", ctx.upsert_status(ISSUE, "x")),
            ("comment_on_pr", ctx.comment_on_pr(1, "x")),
            ("mark_pr_ready", ctx.mark_pr_ready(1)),
            ("mark_pr_draft", ctx.mark_pr_draft(1)),
            (
                "create",
                ctx.create(Target::Machine(machine()), request).map(|_| ()),
            ),
            (
                "start_session",
                ctx.start_session(workspace, start, message.clone())
                    .map(|_| ()),
            ),
            ("tail", ctx.tail(terminal).map(|_| ())),
            ("send", ctx.send(session, message, None).map(|_| ())),
            ("end_sessions", ctx.end_sessions(workspace)),
            ("archive", ctx.archive(workspace)),
            ("advance", ctx.advance(workspace)),
            ("rest", ctx.rest(workspace)),
            ("wake", ctx.wake(workspace)),
            ("keep", ctx.keep(workspace)),
            ("tracker", ctx.tracker().map(|_| ())),
            ("worker", ctx.worker().map(|_| ())),
            ("host", ctx.host().map(|_| ())),
        ];
        for (name, result) in results {
            assert!(matches!(result, Err(RunError::LeaseLost(_))), "{name}");
        }
        assert!(rig.sim.calls().is_empty());
        assert!(rig.worker.calls().is_empty());
        assert!(rig.worker.host_calls().is_empty());
    }

    /// A workspace the fleet shows archived has no session left and nothing to archive: ending
    /// its sessions and archiving it are done with nothing asked of a machine, which no longer
    /// knows it and would refuse on every pass.
    #[test]
    fn an_archived_workspace_is_ended_and_archived_with_nothing_asked() {
        let mut rig = Rig::new();
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0xa11));
        rig.view = StoreView::builder()
            .workspace(foundry_proto::record::Record {
                owner: machine(),
                version: 1,
                deleted: true,
                body: foundry_proto::record::Workspace {
                    id: workspace,
                    project: project_id(),
                    name: "fac/8-1".into(),
                    branch: "fac/8-1".into(),
                    base: "main".into(),
                    setup: None,
                },
            })
            .build();
        let ctx = rig.ctx();
        assert!(ctx.end_sessions(workspace).is_ok());
        assert!(ctx.archive(workspace).is_ok());
        assert!(rig.worker.calls().is_empty());
    }

    mod going_stuck {
        use super::*;

        /// The stuck comment is posted after its intent is recorded: a post whose answer was
        /// lost (the comment may be on the issue) is not posted twice.
        #[test]
        fn the_stuck_comment_is_recorded_as_intended_before_it_is_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let steps = rig.steps(&run);
            assert!(
                steps.iter().any(|s| s.starts_with("stuck-commenting")),
                "{steps:?}"
            );
            let names = rig.names(&run);
            let intent = names.iter().rposition(|n| n == "step_changed").unwrap();
            let stuck = names.iter().position(|n| n == "stuck").unwrap();
            assert!(intent < stuck);
        }

        #[test]
        fn a_stuck_comment_says_when_a_kept_host_workspace_is_removed_and_only_then() {
            // A run claimed at Vims with a workspace kept says so; a fleet run, and a Vims run
            // that has no workspace, do not.
            for (claimed, worktree, says) in [
                (None, true, false),
                (Some("vims"), true, true),
                (Some("vims"), false, false),
            ] {
                let mut rig = Rig::new();
                rig.project.host = Some(HostKind::Vims);
                let run = run_id(1);
                building(&rig, &run);
                let mut at = progress(&rig, &run, State::Building);
                if let Some(claimed) = claimed {
                    at.machine = Some(claimed.into());
                }
                if !worktree {
                    at.worktree = None;
                }
                let _ = go_stuck(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    StuckCode::Other("c".into()),
                    stuck_stop(),
                    None,
                )
                .unwrap();
                let comments = rig.sim.comments();
                let stuck = comments
                    .iter()
                    .find(|c| c.contains("Reason: the session said stuck"))
                    .expect("a stuck comment");
                assert!(stuck.starts_with(STUCK_HEADER), "{stuck}");
                assert_eq!(
                    stuck.contains(
                        "Its Vims workspace is being stopped and is kept. It is removed when this issue leaves `factory:stuck`, or 14 days after this run stopped, whichever comes first."
                    ),
                    says,
                    "{claimed:?} {worktree}: {stuck}"
                );
            }
        }

        #[test]
        fn a_stuck_comment_names_the_machine_the_runs_session_ran_on() {
            let mut rig = Rig::new();
            rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comments = rig.sim.comments();
            let comment = comments
                .iter()
                .find(|c| c.contains("could not finish"))
                .expect("a stuck comment");
            assert!(
                comment.contains("Reason: the session said stuck\n\nMachine: foundry-w2\n\n"),
                "{comment}"
            );
        }

        /// The stuck comment the run's last go_stuck posted.
        fn stuck_comment(rig: &Rig) -> String {
            rig.sim
                .comments()
                .into_iter()
                .find(|c| c.contains("could not finish"))
                .expect("a stuck comment")
        }

        #[test]
        fn a_stuck_comment_of_a_machine_the_settings_do_not_name_shows_its_id() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(
                comment.contains(&format!("\n\nMachine: {}\n\n", machine())),
                "{comment}"
            );
        }

        #[test]
        fn a_stuck_comment_of_a_run_on_a_host_names_the_host() {
            let rig = Rig::new();
            // A run claimed on the vims host.
            let host = run_id(2);
            rig.step(&host, &format!("approved {LABELED_AT}"));
            rig.write(
                &host,
                Event::Claimed {
                    machine: "vims".into(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&host, State::Ready, State::Triage);
            rig.write(
                &host,
                Event::SessionLaunched {
                    thread_id: SESSION.into(),
                    worktree: None,
                    branch: None,
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None::<ResumedFrom>,
                    base: None,
                    title: None,
                },
            );
            rig.moved(&host, State::Triage, State::Building);
            let mut at = progress(&rig, &host, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(comment.contains("\n\nMachine: vims\n\n"), "{comment}");
        }

        #[test]
        fn a_stuck_comment_without_a_recorded_stop_names_the_machine_too() {
            let mut rig = Rig::new();
            rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            assert!(at.stop.is_none());
            let actions = [Action::PostStuckComment {
                reason: "unknown".into(),
            }];
            let cause = Cause::new(CauseStep::Start, "test");
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &actions,
                &cause,
                &ActionPayload::default(),
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(
                comment.contains("Reason: the factory stopped this run\n\nMachine: foundry-w2\n\n"),
                "{comment}"
            );
        }

        #[test]
        fn a_stuck_comment_of_a_claim_that_moved_names_the_machine_it_moved_to() {
            let mut rig = Rig::new();
            let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
            rig.settings.machines = vec![
                named_machine(machine(), "foundry-w2"),
                named_machine(moved_to, "foundry-w7"),
            ];
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, &format!("claim-moved {moved_to}"));
            let mut at = progress(&rig, &run, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
            assert!(!comment.contains("foundry-w2"), "{comment}");
        }

        #[test]
        fn a_run_resumed_onto_another_machine_names_it_in_the_stuck_comment_and_the_status_after() {
            let mut rig = Rig::new();
            let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
            rig.settings.machines = vec![
                named_machine(machine(), "foundry-w2"),
                named_machine(moved_to, "foundry-w7"),
            ];
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, &format!("resume-machine 1 {moved_to}"));
            rig.step(
                &run,
                "resume-workspace 1 00000000-0000-0000-0000-000000000b22",
            );
            let mut at = progress(&rig, &run, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            // The status written for the run names the new machine, not the claim's.
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::UpdateStatusComment],
                &cause,
                &ActionPayload::default(),
            )
            .unwrap();
            let status = rig.sim.comments().pop().unwrap();
            assert!(status.contains("- Machine: foundry-w7\n"), "{status}");
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
            // The status the stuck path then writes still names it.
            let status = rig
                .sim
                .comments()
                .into_iter()
                .rfind(|c| c.contains("Factory status:"))
                .unwrap();
            assert!(status.contains("- Machine: foundry-w7\n"), "{status}");
        }

        #[test]
        fn a_run_whose_last_round_was_feedback_on_another_machine_names_it_in_the_stuck_comment() {
            let mut rig = Rig::new();
            let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
            rig.settings.machines = vec![
                named_machine(machine(), "foundry-w2"),
                named_machine(moved_to, "foundry-w7"),
            ];
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, &format!("feedback-machine 1 {moved_to}"));
            rig.step(
                &run,
                "feedback-workspace 1 00000000-0000-0000-0000-000000000b22",
            );
            let mut at = progress(&rig, &run, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
            assert!(!comment.contains("foundry-w2"), "{comment}");
        }

        #[test]
        fn a_stuck_comment_of_a_run_that_placed_no_session_names_no_machine() {
            let mut rig = Rig::new();
            rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(
                &run,
                Event::Claimed {
                    machine: machine().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            let mut at = progress(&rig, &run, State::Triage);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let comments = rig.sim.comments();
            let comment = comments
                .iter()
                .find(|c| c.contains("could not finish"))
                .expect("a stuck comment");
            assert!(!comment.contains("Machine:"), "{comment}");
        }

        #[test]
        fn the_status_comment_the_runner_updates_names_the_machine() {
            let mut rig = Rig::new();
            rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            let actions = [Action::UpdateStatusComment];
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &actions,
                &cause,
                &ActionPayload::default(),
            )
            .unwrap();
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|c| c.contains("- Machine: foundry-w2\n")),
                "{:?}",
                rig.sim.comments()
            );
        }

        #[test]
        fn the_status_comment_names_a_host_as_its_kind_and_a_ledger_text_that_is_no_target_as_written()
         {
            for (written, shown) in [("vims", "vims"), ("not a target", "not a target")] {
                let rig = Rig::new();
                let run = run_id(1);
                building(&rig, &run);
                let mut at = progress(&rig, &run, State::Building);
                at.machine = Some(written.to_owned());
                let cause = Cause::new(CauseStep::Start, "test");
                apply_actions(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    &[Action::UpdateStatusComment],
                    &cause,
                    &ActionPayload::default(),
                )
                .unwrap();
                let wanted = format!("- Machine: {shown}\n");
                assert!(
                    rig.sim.comments().iter().any(|c| c.contains(&wanted)),
                    "{written}: {:?}",
                    rig.sim.comments()
                );
            }
        }

        #[test]
        fn a_stuck_comment_intended_and_already_the_newest_is_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "stuck-commenting");
            let said = messages::stuck(&stuck_stop().reason, None, None, None);
            rig.tracker.post_comment(REPO, ISSUE, &said).unwrap();
            let before = rig.sim.comments().len();
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("Reason: the session said stuck"))
                .count();
            assert_eq!(posted, 1);
            assert!(
                rig.sim.comments().len() <= before + 1,
                "only the status comment"
            );
            assert!(rig.names(&run).contains(&"stuck".to_string()));
            assert!(rig.finished(&run));
        }

        /// The recorded decision holds the short fields only: a setup tail, which the ledger's
        /// hiding cannot see through a JSON escape, is in no step.
        #[test]
        fn the_stuck_decision_step_holds_no_session_or_setup_text() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let stop = Stop {
                session_text: Some("ghp_abcdef\nghijkl".into()),
                recorded_text: Some("ghp_abcdef\nghijkl".into()),
                detail: Some("ghp_abcdef\nghijkl".into()),
                ..stuck_stop()
            };
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stop,
                None,
            )
            .unwrap();
            let steps = rig.steps(&run);
            let decision = steps
                .iter()
                .find(|s| s.starts_with("stuck-stop "))
                .unwrap_or_else(|| panic!("{steps:?}"));
            assert!(
                !decision.contains("ghp_abc") && !decision.contains("ghijkl"),
                "{decision}"
            );
        }

        /// The detail of a stop is kept for a later pass as a plain step, written before the
        /// decision: the ledger hides it as it hides the `stuck` line, which holds the same
        /// detail, a secret wrapped across lines included.
        #[test]
        fn the_stuck_detail_is_a_plain_step_hidden_as_the_stuck_line_holds_it() {
            let mut rig = Rig::new();
            use crate::factory::ledger::testing::{T0, hiding, open_store, ticking};
            let (dir, store) = open_store();
            rig.ledger = Ledger::new(
                store,
                MachineId(uuid::Uuid::from_u128(0x1)),
                1,
                hiding("ghp_abcdefghijkl"),
            )
            .with_wall(ticking(T0, 1000));
            rig._dir = dir;
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let stop = Stop {
                detail: Some("the start was refused: ghp_abcdef\nghijkl".into()),
                ..stuck_stop()
            };
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stop,
                None,
            )
            .unwrap();
            let steps = rig.steps(&run);
            let detail = steps
                .iter()
                .position(|s| s.starts_with("stuck-detail "))
                .unwrap_or_else(|| panic!("{steps:?}"));
            let decision = steps
                .iter()
                .position(|s| s.starts_with("stuck-stop "))
                .unwrap();
            assert!(detail < decision, "{steps:?}");
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let reason = stuck.data["reason"].as_str().unwrap();
            assert_eq!(steps[detail], format!("stuck-detail {reason}"));
            assert!(
                !reason.contains("ghp_abc") && !reason.contains("ghijkl"),
                "{reason}"
            );
            assert!(reason.starts_with("the start was refused: "), "{reason}");
        }

        /// An earlier run's stuck comment is not this run's: the intent records the newest
        /// comment's id and only a newer one counts.
        #[test]
        fn an_earlier_runs_stuck_comment_is_not_taken_as_this_runs() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let said = messages::stuck(&stuck_stop().reason, None, None, None);
            rig.tracker.post_comment(REPO, ISSUE, &said).unwrap();
            let id = rig
                .ctx()
                .tracker()
                .unwrap()
                .issue_comments(REPO, ISSUE)
                .unwrap()
                .iter()
                .map(|c| c.id)
                .max()
                .unwrap();
            rig.step(&run, &format!("stuck-commenting {id}"));
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("Reason: the session said stuck"))
                .count();
            assert_eq!(posted, 2);
        }

        #[test]
        fn a_stuck_comment_under_a_later_comment_of_the_factory_is_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "stuck-commenting 0");
            let said = messages::stuck(&stuck_stop().reason, None, None, None);
            for body in [said.as_str(), "A comment was dropped."] {
                rig.tracker.post_comment(REPO, ISSUE, body).unwrap();
            }
            let mut at = progress(&rig, &run, State::Building);
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("Reason: the session said stuck"))
                .count();
            assert_eq!(posted, 1);
        }

        mod a_decision_comment {
            use super::*;
            use crate::factory::decision::{self, Asked, Choice, ChoiceKind, Question};

            fn asked() -> Asked {
                let choice = |kind, text: &str| Choice {
                    kind,
                    text: text.into(),
                };
                Asked {
                    k: 1,
                    head: "0123456789abcdef0123456789abcdef01234567".into(),
                    pr: 12,
                    url: "https://github.com/o/r/pull/12".into(),
                    questions: vec![Question {
                        id: "F1".into(),
                        text: "Should an empty name be kept?".into(),
                        choices: vec![
                            choice(ChoiceKind::Settle, "Keep it empty."),
                            choice(ChoiceKind::Fix, "Refuse an empty name."),
                        ],
                    }],
                    decided: Vec::new(),
                    ..Asked::default()
                }
            }

            fn posted_after(before: impl Fn(&Rig, &RunId)) -> usize {
                let rig = Rig::new();
                let run = run_id(1);
                building(&rig, &run);
                let kept = serde_json::to_string(&asked()).unwrap();
                rig.step(&run, &format!("director-asked {kept}"));
                rig.step(&run, "stuck-commenting 0");
                before(&rig, &run);
                let mut at = progress(&rig, &run, State::Building);
                let _ = go_stuck(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    StuckCode::ArbiterUnsure,
                    stuck_stop(),
                    None,
                )
                .unwrap();
                let marker = decision::marker(&run);
                let comments = rig.sim.comments();
                comments.iter().filter(|c| c.contains(&marker)).count()
            }

            fn decision_of(rig: &Rig, run: &RunId) {
                let body = decision::comment(&asked(), &[]);
                rig.tracker.post_decision(REPO, ISSUE, run, &body).unwrap();
            }

            #[test]
            fn that_did_not_land_is_posted() {
                assert_eq!(posted_after(|_, _| {}), 1);
            }

            #[test]
            fn that_landed_is_not_posted_again() {
                assert_eq!(posted_after(decision_of), 1);
            }

            #[test]
            fn under_a_later_comment_of_the_factory_is_not_posted_again() {
                let posted = posted_after(|rig, run| {
                    decision_of(rig, run);
                    rig.tracker
                        .post_comment(REPO, ISSUE, "A comment was dropped.")
                        .unwrap();
                });
                assert_eq!(posted, 1);
            }
        }

        #[test]
        fn a_stuck_comment_intended_and_not_on_the_issue_is_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "stuck-commenting");
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("Reason: the session said stuck"))
                .count();
            assert_eq!(posted, 1);
        }

        #[test]
        fn the_questions_comment_intended_and_already_the_newest_is_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "questions-commenting");
            rig.tracker
                .post_comment(REPO, ISSUE, &messages::questions("which one?"))
                .unwrap();
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostQuestions {
                    questions: "which one?".into(),
                }],
                &Cause::new(CauseStep::Start, "t"),
                &ActionPayload::default(),
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("which one?"))
                .count();
            assert_eq!(posted, 1);
            assert!(rig.names(&run).contains(&"questions_posted".to_string()));
        }

        fn ask(rig: &Rig, run: &RunId) -> Result<(), RunError> {
            let mut at = progress(rig, run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostQuestions {
                    questions: "which one?".into(),
                }],
                &Cause::new(CauseStep::Start, "t"),
                &ActionPayload::default(),
            )
        }

        #[test]
        fn a_questions_comment_under_a_later_comment_of_the_factory_is_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "questions-commenting 0");
            let questions = messages::questions("which one?");
            for body in [questions.as_str(), "A comment was dropped."] {
                rig.tracker.post_comment(REPO, ISSUE, body).unwrap();
            }
            ask(&rig, &run).unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("which one?"))
                .count();
            assert_eq!(posted, 1);
            assert!(rig.names(&run).contains(&"questions_posted".to_string()));
        }

        #[test]
        fn another_comment_of_the_factory_is_not_taken_as_the_questions_that_never_landed() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "questions-commenting 0");
            rig.tracker
                .post_comment(REPO, ISSUE, "A comment was dropped.")
                .unwrap();
            ask(&rig, &run).unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("which one?"))
                .count();
            assert_eq!(posted, 1);
            assert!(rig.names(&run).contains(&"questions_posted".to_string()));
        }

        /// An earlier stop's identical questions are not this stop's: the intent records the
        /// newest comment's id, and a post that failed is made on the next pass.
        #[test]
        fn an_earlier_identical_questions_comment_is_not_taken_as_this_ones() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.tracker
                .post_comment(REPO, ISSUE, &messages::questions("which one?"))
                .unwrap();
            rig.sim.fail("issue comment", 1);
            assert!(ask(&rig, &run).is_err());
            ask(&rig, &run).unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("which one?"))
                .count();
            assert_eq!(posted, 2);
            assert!(rig.names(&run).contains(&"questions_posted".to_string()));
        }

        #[test]
        fn each_stop_comment_opens_as_the_header_it_is_found_by() {
            let questions = messages::questions("which one?");
            assert!(questions.starts_with(QUESTIONS_HEADER), "{questions}");
            let stuck = messages::stuck("why", None, None, None);
            assert!(stuck.starts_with(STUCK_HEADER), "{stuck}");
        }

        /// Anyone can paste the factory's marker: a lookalike of the stuck or questions comment
        /// by another login, posted after the intent, does not stand in for the factory's own.
        #[test]
        fn a_lookalike_by_another_login_does_not_stand_in_for_the_factorys_comment() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let questions = messages::questions("which one?");
            rig.sim.fail("issue comment", 1);
            assert!(ask(&rig, &run).is_err());
            rig.sim
                .comment_as("mallory", &as_posted(&rig.ctx(), &questions));
            ask(&rig, &run).unwrap();
            let asked = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("which one?"))
                .count();
            assert_eq!(asked, 2, "mallory's and the factory's");
            let stuck = messages::stuck(&stuck_stop().reason, None, None, None);
            rig.sim.fail("issue comment", 1);
            let mut at = progress(&rig, &run, State::Building);
            assert!(
                go_stuck(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    StuckCode::Other("c".into()),
                    stuck_stop(),
                    None
                )
                .is_err()
            );
            rig.sim
                .comment_as("mallory", &as_posted(&rig.ctx(), &stuck));
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let posted = rig
                .sim
                .comments()
                .iter()
                .filter(|c| c.contains("Reason: the session said stuck"))
                .count();
            assert_eq!(posted, 2, "mallory's and the factory's");
        }

        /// The stuck and questions intents name the newest marked comment of the login on the
        /// issue, so a later pass looks only at comments newer than it.
        #[test]
        fn the_stuck_and_questions_intents_record_the_newest_own_comments_id() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.tracker
                .post_comment(REPO, ISSUE, "an earlier comment")
                .unwrap();
            let id = newest_own_id(&rig.ctx(), ISSUE).unwrap();
            assert!(id > 0);
            ask(&rig, &run).unwrap();
            assert!(
                rig.steps(&run)
                    .contains(&format!("questions-commenting {id}")),
                "{:?}",
                rig.steps(&run)
            );
            let newest = newest_own_id(&rig.ctx(), ISSUE).unwrap();
            assert!(newest > id);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(
                rig.steps(&run)
                    .contains(&format!("stuck-commenting {newest}")),
                "{:?}",
                rig.steps(&run)
            );
        }

        #[test]
        fn the_questions_comment_is_recorded_as_intended_before_it_is_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::PostQuestions {
                    questions: "which one?".into(),
                }],
                &Cause::new(CauseStep::Start, "t"),
                &ActionPayload::default(),
            )
            .unwrap();
            assert!(
                rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("questions-commenting ")),
                "{:?}",
                rig.steps(&run)
            );
        }

        #[test]
        fn ends_the_session_posts_the_reason_labels_releases_and_finishes() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("test-stuck".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert_eq!(rig.worker.calls().len(), 1);
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(rig.sim.assignees().is_empty());
            let comments = rig.sim.comments();
            assert!(comments[0].contains("Reason: the session said stuck"));
            assert!(comments[1].contains("**Factory status:** stuck"));
            let names = rig.names(&run);
            assert_eq!(
                names[names.len() - 3..],
                ["stuck", "state_changed", "finished"]
            );
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            assert_eq!(finished.cause.unwrap()["reason"], "test-stuck");
            assert_eq!(at.state, State::Stuck);
        }

        #[test]
        fn a_session_that_cannot_be_ended_writes_nothing() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            let before = rig.names(&run);
            let mut at = progress(&rig, &run, State::Building);
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            );
            assert!(matches!(result, Err(RunError::Worker(_))));
            assert!(rig.sim.writes().is_empty());
            assert_eq!(rig.names(&run), before);
        }

        /// A keep that fails writes nothing either: the run is not stuck yet, and the next try
        /// stops the session and keeps the workspace again.
        #[test]
        fn a_workspace_that_cannot_be_kept_writes_nothing_and_the_next_try_keeps_it() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.worker
                .on_keep(Err(WorkerError::Failed("no room".into())));
            let before = rig.names(&run);
            let mut at = progress(&rig, &run, State::Building);
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            );
            assert!(matches!(result, Err(RunError::Worker(_))));
            assert!(rig.sim.writes().is_empty());
            assert_eq!(rig.names(&run), before);
            assert!(!rig.finished(&run));
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.finished(&run));
            assert_eq!(rig.worker.host_calls().len(), 2);
        }

        #[test]
        fn a_lost_lease_changes_nothing() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.guard = Box::new(Lost);
            let before = rig.names(&run);
            let mut at = progress(&rig, &run, State::Building);
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            );
            assert!(matches!(result, Err(RunError::LeaseLost(_))));
            assert!(rig.worker.calls().is_empty());
            assert!(rig.sim.writes().is_empty());
            assert_eq!(rig.names(&run), before);
        }

        #[test]
        fn the_stuck_comment_the_ledger_already_records_is_not_posted_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::Stuck {
                    reason: "earlier".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .all(|c| !c.contains("could not finish"))
            );
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_run_going_stuck_keeps_its_build_workspace_once_its_session_is_stopped() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let workspace = workspace_id(WORKSPACE).unwrap();
            let kept = rig.worker.host_calls();
            assert_eq!(kept.len(), 1, "{kept:?}");
            let (before, call) = kept[0];
            assert_eq!(call, HostCall::Keep { workspace });
            assert!(
                rig.worker.calls()[..before]
                    .iter()
                    .any(|call| matches!(call, Call::EndSessions { .. })),
                "the session is stopped before the workspace is kept"
            );
        }

        #[test]
        fn a_run_with_no_workspace_keeps_nothing_when_it_goes_stuck() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            let mut at = progress(&rig, &run, State::Triage);
            assert_eq!(at.worktree, None);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.worker.host_calls().is_empty());
        }

        #[test]
        fn a_run_already_stuck_is_not_kept_again() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.moved(&run, State::Building, State::Stuck);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.worker.host_calls().is_empty());
        }

        #[test]
        fn a_run_already_stuck_only_finishes() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.moved(&run, State::Building, State::Stuck);
            let mut at = progress(&rig, &run, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            assert!(rig.sim.writes().is_empty());
            assert!(rig.worker.calls().is_empty());
            assert!(rig.finished(&run));
        }

        /// A rig whose pass snapshot holds the issue, open, as a run being driven has it.
        fn snapped_rig() -> (Rig, RunId) {
            let mut rig = Rig::new();
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            let run = run_id(1);
            building(&rig, &run);
            (rig, run)
        }

        fn own_merge(rig: &Rig, run: &RunId) {
            rig.write(
                run,
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
            );
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "MERGED",
                    draft: false,
                    head: "fac/8-1".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
        }

        fn end_sessions(rig: &Rig) -> usize {
            rig.worker
                .calls()
                .iter()
                .filter(|call| matches!(call, Call::EndSessions { .. }))
                .count()
        }

        #[test]
        fn an_open_issue_in_the_snapshot_goes_stuck_after_one_live_read() {
            let (rig, run) = snapped_rig();
            let mut at = progress(&rig, &run, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|c| c.contains("the session said stuck"))
            );
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            // The stuck path's own read of the labels, and the one live read before it.
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 2);
        }

        #[test]
        fn an_issue_closed_by_the_runs_own_merge_ends_the_run_as_merged_and_writes_nothing() {
            let (rig, run) = snapped_rig();
            own_merge(&rig, &run);
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Ended);
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
            assert_eq!(end_sessions(&rig), 1);
            assert!(rig.worker.host_calls().is_empty());
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        #[test]
        fn an_issue_closed_by_a_person_abandons_the_run_and_writes_nothing() {
            let (rig, run) = snapped_rig();
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            let ran = std::cell::Cell::new(false);
            let after_stop = || {
                ran.set(true);
                Ok(())
            };
            let end = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                Some(&after_stop),
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Abandoned);
            assert!(!ran.get(), "after_stop ran");
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "stuck");
            assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
            assert_eq!(end_sessions(&rig), 1);
            assert!(rig.worker.host_calls().is_empty());
        }

        #[test]
        fn a_failed_live_read_leaves_the_run_going_stuck_as_today() {
            let (rig, run) = snapped_rig();
            rig.sim.set_closed(true);
            rig.sim.fail("issue view", 1);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
            assert!(!rig.sim.comments().is_empty());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            assert_ne!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
        }

        /// The issue reads closed but the run's pull request cannot be read: nothing is stopped
        /// or written, and the error is the pass's, so the next pass retries.
        #[test]
        fn a_closed_issue_whose_pull_request_cannot_be_read_changes_nothing_and_fails() {
            let (rig, run) = snapped_rig();
            own_merge(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim.fail("pr view 12", 1);
            let mut at = progress(&rig, &run, State::Building);
            let ran = std::cell::Cell::new(false);
            let after_stop = || {
                ran.set(true);
                Ok(())
            };
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                Some(&after_stop),
            );
            assert!(result.is_err());
            assert!(!ran.get());
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            assert_eq!(end_sessions(&rig), 0);
            assert!(rig.worker.host_calls().is_empty());
            assert!(!rig.finished(&run));
        }

        /// An issue that has left the snapshot is read live inside `issue_detail`, and that read
        /// is the one the stuck path judges: a closed one abandons the run with nothing written,
        /// and it is not read again.
        #[test]
        fn a_closed_issue_that_left_the_snapshot_is_read_once_and_abandons_the_run() {
            let mut rig = Rig::new();
            rig.snapshot = Some(snapshot_without_the_issue());
            let run = run_id(1);
            building(&rig, &run);
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "stuck");
            assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        /// The same with the run's own pull request merged: the run ends as merged.
        #[test]
        fn an_own_merge_whose_issue_left_the_snapshot_ends_the_run_as_merged_and_writes_nothing() {
            let mut rig = Rig::new();
            rig.snapshot = Some(snapshot_without_the_issue());
            let run = run_id(1);
            building(&rig, &run);
            own_merge(&rig, &run);
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        /// An issue that has left the snapshot is read inside `issue_detail`: a failure of that
        /// read is no answer either, and the run goes stuck as today.
        #[test]
        fn a_stuck_run_whose_issue_left_the_snapshot_and_cannot_be_read_goes_stuck_as_today() {
            let mut rig = Rig::new();
            rig.snapshot = Some(snapshot_without_the_issue());
            let run = run_id(1);
            building(&rig, &run);
            rig.sim.set_closed(true);
            // The first issue view is the one `issue_detail` makes; the stuck path's own labels
            // read comes after it and is not failed.
            rig.sim.fail("issue view", 1);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 2);
            assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|c| c.contains("the session said stuck"))
            );
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            assert_ne!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
        }

        #[test]
        fn a_lost_lease_at_the_read_of_the_issue_writes_nothing_whatever_the_snapshot_holds() {
            for snapshot in [
                snapshot_holding(&["factory:building"], &[LOGIN], UPDATED),
                snapshot_without_the_issue(),
            ] {
                let mut rig = Rig::new();
                rig.snapshot = Some(snapshot);
                let run = run_id(1);
                building(&rig, &run);
                rig.sim.set_closed(true);
                rig.guard = Box::new(Lost);
                let before = rig.names(&run);
                let mut at = progress(&rig, &run, State::Building);
                let result = go_stuck_after(
                    &rig.ctx(),
                    ISSUE,
                    &mut at,
                    StuckCode::Other("c".into()),
                    stuck_stop(),
                    None,
                    Ending::Ended { keep: None },
                );
                assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
                assert!(rig.sim.calls().is_empty(), "{:?}", rig.sim.calls());
                assert!(rig.worker.calls().is_empty());
                assert!(rig.worker.host_calls().is_empty());
                assert_eq!(rig.names(&run), before);
            }
        }

        #[test]
        fn a_closed_issue_with_the_session_already_ended_stops_nothing_and_writes_nothing() {
            let (rig, run) = snapped_rig();
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck_after(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
                Ending::Ended {
                    keep: Some(workspace_id(WORKSPACE).unwrap()),
                },
            )
            .unwrap();
            assert_eq!(end_sessions(&rig), 0);
            assert!(rig.worker.host_calls().is_empty());
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            assert!(rig.finished(&run));
        }

        /// The gate's own stuck path ends the session before it goes stuck: an own merge ends
        /// the run as merged with nothing stopped again and nothing kept.
        #[test]
        fn an_own_merge_with_the_session_already_ended_ends_the_run_as_merged_and_stops_nothing() {
            let (rig, run) = snapped_rig();
            own_merge(&rig, &run);
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck_after(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
                Ending::Ended {
                    keep: Some(workspace_id(WORKSPACE).unwrap()),
                },
            )
            .unwrap();
            assert_eq!(end_sessions(&rig), 0);
            assert!(rig.worker.host_calls().is_empty());
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
        }

        /// A session that cannot be stopped on a closed issue is an error with nothing written:
        /// the run is not finished over a live session, and the next pass stops it again.
        #[test]
        fn a_closed_issue_whose_session_cannot_be_stopped_writes_nothing_and_fails() {
            let (rig, run) = snapped_rig();
            rig.sim.set_closed(true);
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            let mut at = progress(&rig, &run, State::Building);
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            );
            assert!(matches!(result, Err(RunError::Worker(_))), "{result:?}");
            assert_eq!(end_sessions(&rig), 1);
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            assert!(rig.worker.host_calls().is_empty());
            assert!(!rig.finished(&run));
        }

        /// The same on an issue closed by the run's own merge: no merged finish over a live
        /// session.
        #[test]
        fn an_own_merge_whose_session_cannot_be_stopped_writes_nothing_and_fails() {
            let (rig, run) = snapped_rig();
            own_merge(&rig, &run);
            rig.sim.set_closed(true);
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            let mut at = progress(&rig, &run, State::Building);
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            );
            assert!(matches!(result, Err(RunError::Worker(_))), "{result:?}");
            assert_eq!(end_sessions(&rig), 1);
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            assert!(rig.worker.host_calls().is_empty());
            assert!(!rig.finished(&run));
        }

        /// A recorded gate pass does not hand an own merge to the gate here, as `advance` does:
        /// the run is going stuck, so no gate is left to finish it, and it ends as merged.
        #[test]
        fn an_own_merge_after_a_recorded_gate_pass_ends_the_run_as_merged_and_writes_nothing() {
            let (rig, run) = snapped_rig();
            own_merge(&rig, &run);
            rig.write(
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 5,
                },
            );
            rig.step(&run, &format!("gate-passed {SHA} 1"));
            assert!(rig.ctx().seen(&run).unwrap().pass.is_some());
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck_after(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
                Ending::Ended { keep: None },
            )
            .unwrap();
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
        }

        /// A run the ledger has at `pr-open` is not read: the issue's closing is no concern of
        /// the stuck path there, and nothing new is asked of GitHub.
        #[test]
        fn a_pr_open_run_with_a_snapshot_goes_stuck_without_reading_its_issue() {
            let mut rig = Rig::new();
            rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[LOGIN], UPDATED));
            let run = run_id(1);
            building(&rig, &run);
            own_merge(&rig, &run);
            rig.moved(&run, State::Building, State::PrOpen);
            rig.sim.set_closed(true);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
            assert!(
                !rig.sim
                    .calls()
                    .iter()
                    .any(|args| args.first().is_some_and(|w| w == "pr")
                        && args.get(1).is_some_and(|w| w == "view")),
                "{:?}",
                rig.sim.calls()
            );
            // The stuck path's own read of the labels, and no other.
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        #[test]
        fn without_a_snapshot_going_stuck_reads_no_issue() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            // The stuck path's own read of the labels, and no other.
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
            assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
        }
        #[test]
        fn a_ready_pull_request_goes_back_to_draft_before_anything_is_posted() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
                },
            );
            rig.moved(&run, State::Building, State::PrOpen);
            let mut at = progress(&rig, &run, State::Building);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            let writes = rig.sim.writes();
            assert!(writes[0].starts_with("pr ready 12"));
            assert!(writes[0].ends_with("--undo"));
            assert!(writes[1].starts_with("issue comment"));
        }

        #[test]
        fn the_work_left_names_the_branch_and_the_base() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let stop = Stop {
                branch: Some("fac/8-1".into()),
                commits_ahead: Some(2),
                ..stuck_stop()
            };
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stop,
                None,
            )
            .unwrap();
            assert!(rig.sim.comments()[0].contains("2 commits ahead of `main`"));
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            assert_eq!(stuck.data["branch"], "fac/8-1");
            assert_eq!(stuck.data["commits_ahead"], 2);
        }

        #[test]
        fn what_runs_after_the_stop_runs_before_the_label_moves() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let mut at = progress(&rig, &run, State::Building);
            let failing = || Err(RunError::Invalid("after the stop".into()));
            let result = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                Some(&failing),
            );
            assert!(matches!(result, Err(RunError::Invalid(_))));
            assert_eq!(rig.worker.calls().len(), 1);
            assert!(rig.sim.writes().is_empty());
        }

        #[test]
        fn an_unlaunched_run_in_triage_goes_stuck_with_no_session_to_end() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            rig.moved(&run, State::Ready, State::Triage);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            let mut at = progress(&rig, &run, State::Triage);
            // Only what it wrote is checked here, not how it ended the run.
            let _ = go_stuck(
                &rig.ctx(),
                ISSUE,
                &mut at,
                StuckCode::Other("c".into()),
                stuck_stop(),
                None,
            )
            .unwrap();
            assert!(rig.worker.calls().is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }
    }

    mod a_run_that_ends_without_a_gate {
        use super::*;

        fn pull(state: &'static str) -> PullRequest {
            PullRequest {
                number: 12,
                is_draft: false,
                open: state == "OPEN",
                merged: state == "MERGED",
                head_ref: "fac/8-1".into(),
                cross_repository: false,
                base_ref: "main".into(),
                head_sha: SHA.into(),
                mergeable: crate::factory::github::Mergeable::Mergeable,
                merge_state: crate::factory::github::MergeState::Clean,
                created_at: LABELED_AT.into(),
            }
        }

        #[test]
        fn a_merged_pull_request_ends_it_as_merged_after_the_session_is_stopped() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let at = progress(&rig, &run, State::Building);
            end_run(
                &rig.ctx(),
                &at,
                "https://github.com/rawphp/softfac/pull/12",
                Some(&pull("MERGED")),
                CauseStep::Watch,
            )
            .unwrap();
            assert_eq!(rig.worker.calls().len(), 1);
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
            assert_eq!(
                finished.data["pr_url"],
                "https://github.com/rawphp/softfac/pull/12"
            );
            assert_eq!(finished.cause.unwrap()["step"], "watch");
            assert!(rig.sim.writes().is_empty());
        }

        #[test]
        fn a_closed_or_gone_one_ends_it_as_closed() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let at = progress(&rig, &run, State::Building);
            end_run(
                &rig.ctx(),
                &at,
                "url",
                Some(&pull("CLOSED")),
                CauseStep::Watch,
            )
            .unwrap();
            assert_eq!(rig.events(&run).pop().unwrap().data["pr_end"], "closed");
            let other = run_id(2);
            building(&rig, &other);
            let at = progress(&rig, &other, State::Building);
            end_run(&rig.ctx(), &at, "url", None, CauseStep::Watch).unwrap();
            assert_eq!(rig.events(&other).pop().unwrap().data["pr_end"], "closed");
        }

        #[test]
        fn an_own_merge_names_the_url_the_session_wrote_else_the_one_github_gives() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "https://example.test/the-sessions-link".into(),
                },
            );
            let seen = rig.ctx().seen(&run).unwrap();
            end_own_merge(&rig.ctx(), &run, &seen, CauseStep::Start, &pull("MERGED")).unwrap();
            assert_eq!(
                rig.events(&run).pop().unwrap().data["pr_url"],
                "https://example.test/the-sessions-link"
            );
            let other = run_id(2);
            building(&rig, &other);
            let seen = rig.ctx().seen(&other).unwrap();
            end_own_merge(&rig.ctx(), &other, &seen, CauseStep::Start, &pull("MERGED")).unwrap();
            assert_eq!(
                rig.events(&other).pop().unwrap().data["pr_url"],
                "https://github.com/rawphp/softfac/pull/12"
            );
        }

        #[test]
        fn a_closed_issue_whose_run_a_person_stopped_is_abandoned_with_its_session_ended() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let seen = rig.ctx().seen(&run).unwrap();
            let may_exist = abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap();
            assert!(!may_exist);
            assert_eq!(rig.worker.calls().len(), 1);
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
            assert!(finished.cause.unwrap().get("actor").is_none());
            assert!(rig.sim.writes().is_empty());
        }

        #[test]
        fn a_run_left_in_needs_info_is_abandoned_as_needs_info() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.moved(&run, State::Building, State::NeedsInfo);
            let seen = rig.ctx().seen(&run).unwrap();
            abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap();
            assert_eq!(
                rig.events(&run).pop().unwrap().data["outcome"],
                "needs-info"
            );
        }

        #[test]
        fn a_launch_sent_with_no_session_recorded_says_a_session_may_exist() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "launch-sending");
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
            assert_eq!(rig.worker.calls().len(), 1);
        }

        #[test]
        fn a_launch_sent_with_nothing_live_ends_nothing_and_says_no_session_may_exist() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, "approved x");
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "launch-sending");
            let seen = rig.ctx().seen(&run).unwrap().nothing_live();
            assert!(!abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
            assert!(rig.worker.calls().is_empty());
        }

        #[test]
        fn a_resume_whose_start_was_sent_ends_its_workspaces_sessions_and_says_one_may_exist() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: None,
                    branch: Some("fac/8-1".into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            let resume_ws = WorkspaceId(uuid::Uuid::from_u128(0xb11));
            rig.step(&run, "resume-requested 1 fac/8-1-r1");
            rig.step(&run, &format!("resume-workspace 1 {resume_ws}"));
            rig.step(&run, "resume-sending 1");
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
            assert_eq!(
                rig.worker.calls(),
                vec![Call::EndSessions {
                    workspace: resume_ws
                }]
            );
        }

        #[test]
        fn a_session_that_cannot_be_ended_leaves_the_run_unfinished() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).is_err());
            assert!(!rig.finished(&run));
        }
    }

    mod a_closed_issue {
        use super::*;

        #[test]
        fn an_open_issue_is_open_and_asks_of_no_pull_request() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(
                moved_on_by_closing(&rig.ctx(), &seen, false).unwrap(),
                Closing::Open
            );
            assert!(rig.sim.calls().is_empty());
        }

        #[test]
        fn is_a_persons_move_when_no_reported_pull_request_was_merged() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "u".into(),
                },
            );
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "CLOSED",
                    draft: false,
                    head: "fac/8-1".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(
                moved_on_by_closing(&rig.ctx(), &seen, true).unwrap(),
                Closing::PersonsMove
            );
        }

        #[test]
        fn is_the_runs_own_merge_when_a_reported_pull_request_was_merged() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "u".into(),
                },
            );
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "MERGED",
                    draft: false,
                    head: "fac/8-1".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
            let seen = rig.ctx().seen(&run).unwrap();
            let closing = moved_on_by_closing(&rig.ctx(), &seen, true).unwrap();
            assert!(matches!(closing, Closing::OwnMerge(pull) if pull.number == 12));
        }

        #[test]
        fn a_failed_read_of_a_pull_request_is_an_error_never_an_answer() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "u".into(),
                },
            );
            rig.sim.fail("pr view 12", 1);
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(moved_on_by_closing(&rig.ctx(), &seen, true).is_err());
        }

        #[test]
        fn a_run_with_nothing_left_to_write_asks_nothing_of_github() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.moved(&run, State::Building, State::PrOpen);
            let seen = rig.ctx().seen(&run).unwrap();
            let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(closing, Closing::Open);
            assert!(detail.is_none());
            assert!(rig.sim.calls().is_empty());
        }

        #[test]
        fn is_read_with_its_detail_for_a_run_that_has_more_to_write() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.sim.set_closed(true);
            let seen = rig.ctx().seen(&run).unwrap();
            let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(closing, Closing::PersonsMove);
            assert_eq!(detail.unwrap().read().number, ISSUE);
        }

        /// The snapshot holds the issue: it is open, and its detail is the snapshot's, with no
        /// call to GitHub.
        #[test]
        fn an_issue_the_snapshot_holds_is_open_with_its_detail_and_no_read() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            // GitHub would say closed: the snapshot is what is asked.
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(
                &["factory:building", "bug"],
                &[LOGIN],
                UPDATED,
            ));
            let seen = rig.ctx().seen(&run).unwrap();
            let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(closing, Closing::Open);
            let detail = detail.unwrap().into_read();
            assert_eq!(detail.number, ISSUE);
            assert_eq!(detail.title, "Make it faster");
            assert_eq!(detail.body, "Do the thing.");
            assert_eq!(detail.labels, vec!["factory:building", "bug"]);
            assert_eq!(detail.assignees, vec![LOGIN]);
            assert_eq!(detail.author.as_deref(), Some("tom"));
            assert_eq!(detail.state, Some(State::Building));
            assert!(!detail.closed);
            assert!(rig.sim.calls().is_empty(), "{:?}", rig.sim.calls());
        }

        /// An issue that has left the snapshot is read live, as with no snapshot.
        #[test]
        fn an_issue_that_left_the_snapshot_is_read_live() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_without_the_issue());
            let seen = rig.ctx().seen(&run).unwrap();
            let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(closing, Closing::PersonsMove);
            assert!(detail.unwrap().read().closed);
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        /// The state of a snapshot entry is its one `factory:*` label's, as a live read gives
        /// it: none for two, and none for none.
        #[test]
        fn an_issue_the_snapshot_holds_with_two_factory_labels_or_none_has_no_state() {
            for labels in [
                &["factory:building", "factory:needs-info"][..],
                &["bug"][..],
                &[][..],
            ] {
                let mut rig = Rig::new();
                let run = run_id(1);
                building(&rig, &run);
                rig.snapshot = Some(snapshot_holding(labels, &[LOGIN], UPDATED));
                let seen = rig.ctx().seen(&run).unwrap();
                let (_, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
                assert_eq!(detail.unwrap().read().state, None, "{labels:?}");
            }
        }

        /// A run with nothing left to write asks nothing, whatever the snapshot holds.
        #[test]
        fn a_run_with_nothing_left_to_write_asks_nothing_with_a_snapshot_either() {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.moved(&run, State::Building, State::PrOpen);
            rig.snapshot = Some(snapshot_without_the_issue());
            let seen = rig.ctx().seen(&run).unwrap();
            let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(closing, Closing::Open);
            assert!(detail.is_none());
            assert!(rig.sim.calls().is_empty());
        }
    }

    mod the_time_a_wait_has_lasted {
        use std::time::Duration;

        use super::*;

        #[test]
        fn is_the_clock_since_the_record_under_the_same_generation() {
            assert_eq!(
                time_waited(Some((3, 1_000)), 3, 4_500),
                Some(Duration::from_millis(3_500))
            );
            assert_eq!(
                time_waited(Some((3, 1_000)), 3, 1_000),
                Some(Duration::ZERO)
            );
        }

        #[test]
        fn starts_again_under_another_generation() {
            assert_eq!(time_waited(Some((3, 1_000)), 4, 9_000), None);
            assert_eq!(time_waited(Some((4, 1_000)), 3, 9_000), None);
        }

        #[test]
        fn starts_again_when_the_clock_reads_below_the_record() {
            assert_eq!(time_waited(Some((3, 5_000)), 3, 4_999), None);
        }

        #[test]
        fn starts_again_with_no_record() {
            assert_eq!(time_waited(None, 3, 9_000), None);
        }
    }

    mod the_status_comment_of_a_projects_app_bot {
        use super::*;

        /// The status comment the project's GitHub App bot posted is the project's own: the
        /// next status edits it in place. With no App held for the owner it is another login's,
        /// and a new comment is posted.
        #[test]
        fn is_edited_in_place_when_the_project_has_the_bot() {
            let old = format!("old\n\n{STATUS_MARKER}");
            let mut rig = Rig::new();
            rig.project.bot = Some(APP_BOT.into());
            let id = rig.sim.comment_as(APP_BOT, &old);
            rig.ctx().upsert_status(ISSUE, "new").unwrap();
            assert_eq!(rig.sim.comments().len(), 1);
            assert!(rig.sim.comments()[0].starts_with("new"));
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("PATCH repos/{REPO}/issues/comments/{id}")),
                "{writes:?}"
            );

            let rig = Rig::new();
            rig.sim.comment_as(APP_BOT, &old);
            rig.ctx().upsert_status(ISSUE, "new").unwrap();
            assert_eq!(rig.sim.comments().len(), 2);
            assert_eq!(rig.sim.comments()[0], old);
            let writes = rig.sim.writes();
            assert!(
                writes.len() == 1 && writes[0].starts_with(&format!("issue comment {ISSUE}")),
                "{writes:?}"
            );
        }
    }

    mod the_newest_own_comment_of_a_projects_app_bot {
        use super::*;

        /// A comment the project's GitHub App bot posted with the factory's marker is the
        /// project's own, as its login's is. Another App's is not, and with no App held for the
        /// owner neither is the bot's.
        #[test]
        fn is_found_when_the_project_has_the_bot() {
            let marked = format!("said\n\n{MARKER}");
            let mut rig = Rig::new();
            rig.project.bot = Some(APP_BOT.into());
            let id = rig.sim.comment_as(APP_BOT, &marked);
            let found = newest_own(&rig.ctx(), ISSUE).unwrap();
            assert_eq!(found.map(|own| own.id), Some(id));

            rig.sim.comment_as("other-app[bot]", &marked);
            let found = newest_own(&rig.ctx(), ISSUE).unwrap();
            assert_eq!(
                found.map(|own| own.id),
                Some(id),
                "another App's is no one's"
            );

            let rig = Rig::new();
            rig.sim.comment_as(APP_BOT, &marked);
            assert!(newest_own(&rig.ctx(), ISSUE).unwrap().is_none());
        }
    }

    mod factory_identity_after_a_fallback {
        use super::*;

        fn fallen_back() -> Rig {
            let mut rig = Rig::new();
            rig.project.fleet_login = "second".into();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            rig
        }

        #[test]
        fn the_newest_own_comment_may_be_an_earlier_logins() {
            let marked = format!("said\n\n{MARKER}");
            let rig = fallen_back();
            let id = rig.sim.comment_as(LOGIN, &marked);
            rig.sim.comment_as("mallory", &marked);
            let found = newest_own(&rig.ctx(), ISSUE).unwrap();
            assert_eq!(found.map(|own| own.id), Some(id));
        }

        #[test]
        fn a_strangers_marked_comment_is_still_no_ones() {
            let marked = format!("said\n\n{MARKER}");
            let rig = fallen_back();
            rig.sim.comment_as("mallory", &marked);
            assert!(newest_own(&rig.ctx(), ISSUE).unwrap().is_none());
        }

        #[test]
        fn an_earlier_logins_status_comment_is_edited_in_place() {
            let old = format!("old\n\n{STATUS_MARKER}");
            let rig = fallen_back();
            let id = rig.sim.comment_as(LOGIN, &old);
            rig.ctx().upsert_status(ISSUE, "new").unwrap();
            assert_eq!(rig.sim.comments().len(), 1);
            assert!(rig.sim.comments()[0].starts_with("new"));
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("PATCH repos/{REPO}/issues/comments/{id}")),
                "{writes:?}"
            );
        }

        #[test]
        fn a_strangers_status_comment_is_left_and_a_new_one_posted() {
            let old = format!("old\n\n{STATUS_MARKER}");
            let rig = fallen_back();
            rig.sim.comment_as("mallory", &old);
            rig.ctx().upsert_status(ISSUE, "new").unwrap();
            assert_eq!(rig.sim.comments().len(), 2);
            assert_eq!(rig.sim.comments()[0], old);
        }
    }

    mod each_run_as_its_own_hosts_login {
        use foundry_proto::factory::HostKind;

        use super::*;

        const HOST_LOGIN: &str = "vims-login";

        fn two_logins() -> Rig {
            let mut rig = Rig::new();
            rig.project.host = Some(HostKind::Vims);
            rig.project.host_login = Some(HOST_LOGIN.into());
            rig
        }

        #[test]
        fn the_identity_covers_the_fleets_and_the_hosts_logins() {
            let rig = two_logins();
            let identity = rig.project.identity();
            assert!(identity.is_own_login(LOGIN), "{identity:?}");
            assert!(identity.is_own_login("VIMS-LOGIN"), "{identity:?}");
            assert!(!identity.is_own_login("mallory"), "{identity:?}");
        }

        #[test]
        fn a_login_both_keys_name_is_listed_once() {
            let mut rig = two_logins();
            rig.project.host_login = Some(LOGIN.to_ascii_uppercase());
            assert_eq!(rig.project.identity().logins, vec![LOGIN.to_owned()]);
        }

        #[test]
        fn a_run_on_the_host_acts_as_the_hosts_login_and_a_fleet_run_as_the_fleets() {
            let rig = two_logins();
            assert_eq!(rig.project.login_on(Some(HostKind::Vims)), HOST_LOGIN);
            assert_eq!(rig.project.login_on(None), LOGIN);
        }

        #[test]
        fn a_host_run_with_no_host_login_read_acts_as_the_fleets() {
            let mut rig = two_logins();
            rig.project.host_login = None;
            assert_eq!(rig.project.login_on(Some(HostKind::Vims)), LOGIN);
        }

        #[test]
        fn a_comment_by_the_hosts_login_is_the_factorys_own() {
            let marked = format!("said\n\n{MARKER}");
            let rig = two_logins();
            let id = rig.sim.comment_as(HOST_LOGIN, &marked);
            rig.sim.comment_as("mallory", &marked);
            let found = newest_own(&rig.ctx(), ISSUE).unwrap();
            assert_eq!(found.map(|own| own.id), Some(id));
        }

        #[test]
        fn a_third_logins_comment_is_not() {
            let marked = format!("said\n\n{MARKER}");
            let rig = two_logins();
            rig.sim.comment_as("mallory", &marked);
            assert!(newest_own(&rig.ctx(), ISSUE).unwrap().is_none());
        }

        fn assigned_to_machine(rig: &Rig, claim: Target) -> Vec<String> {
            let run = run_id(1);
            let seen = Seen {
                machine: Some(claim.to_string()),
                ..Seen::default()
            };
            let mut at = progress_from(&run, CauseStep::Start, &seen, State::Triage);
            rig.sim.set_assignees(&[]);
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[Action::AssignToMachine],
                &Cause::new(CauseStep::Start, "test"),
                &ActionPayload::default(),
            )
            .unwrap();
            rig.sim.assignees()
        }

        #[test]
        fn a_run_claimed_on_the_host_is_assigned_to_machine_as_the_hosts_login() {
            let rig = two_logins();
            assert_eq!(
                assigned_to_machine(&rig, Target::Host(HostKind::Vims)),
                vec![HOST_LOGIN.to_owned()]
            );
        }

        #[test]
        fn a_run_claimed_on_the_host_is_assigned_to_machine_as_the_hosts_login_with_the_host_off() {
            let mut rig = two_logins();
            rig.project.host = None;
            rig.project.finishing.insert(run_id(1), HostKind::Vims);
            rig.project.fleet_login = "edited".into();
            assert_eq!(
                assigned_to_machine(&rig, Target::Host(HostKind::Vims)),
                vec![HOST_LOGIN.to_owned()]
            );
        }

        #[test]
        fn a_fleet_run_is_assigned_to_machine_as_the_fleets_login() {
            let rig = two_logins();
            assert_eq!(
                assigned_to_machine(&rig, Target::Machine(machine())),
                vec![LOGIN.to_owned()]
            );
        }

        #[test]
        fn a_claim_on_the_host_acts_as_the_hosts_login_and_one_on_a_machine_as_the_fleets() {
            let rig = two_logins();
            let ctx = rig.ctx();
            assert_eq!(
                ctx.claiming_login(&Target::Host(HostKind::Vims)),
                HOST_LOGIN
            );
            assert_eq!(ctx.claiming_login(&Target::Machine(machine())), LOGIN);
        }

        fn fleet_with_host_off() -> Rig {
            let mut rig = two_logins();
            rig.project.host = None;
            rig.project.finishing.clear();
            rig
        }

        #[test]
        fn a_project_with_the_host_off_and_no_run_there_leaves_the_hosts_login_out() {
            let identity = fleet_with_host_off().project.identity();
            assert!(identity.is_own_login(LOGIN), "{identity:?}");
            assert!(!identity.is_own_login(HOST_LOGIN), "{identity:?}");
        }

        #[test]
        fn a_project_with_the_host_off_and_a_run_finishing_there_covers_the_hosts_login() {
            let mut rig = fleet_with_host_off();
            rig.project.finishing.insert(run_id(1), HostKind::Vims);
            let identity = rig.project.identity();
            assert!(identity.is_own_login(LOGIN), "{identity:?}");
            assert!(identity.is_own_login(HOST_LOGIN), "{identity:?}");
        }

        #[test]
        fn a_comment_by_an_off_hosts_login_is_not_the_factorys_own_with_no_run_there() {
            let marked = format!("said\n\n{MARKER}");
            let rig = fleet_with_host_off();
            rig.sim.comment_as(HOST_LOGIN, &marked);
            assert!(newest_own(&rig.ctx(), ISSUE).unwrap().is_none());
        }
    }

    mod overflow {
        use foundry_proto::factory::HostKind;

        use super::*;

        fn overflowing() -> Rig {
            let mut rig = Rig::new();
            rig.project.overflow = Some(HostKind::Vims);
            rig.project.host_login = Some("vims-login".into());
            rig
        }

        #[test]
        fn a_project_that_overflows_owns_its_vims_claims() {
            let rig = overflowing();
            let run = RunId::new(REPO, ISSUE, 1).unwrap();
            assert!(rig.project.owns_host_claim(HostKind::Vims, &run));
            let mut fleet = rig.project.clone();
            fleet.overflow = None;
            assert!(!fleet.owns_host_claim(HostKind::Vims, &run));
        }

        #[test]
        fn the_identity_of_a_project_that_overflows_covers_its_vims_login() {
            let rig = overflowing();
            assert!(rig.project.identity().is_own_login("vims-login"));
            let mut fleet = rig.project.clone();
            fleet.overflow = None;
            assert!(!fleet.identity().is_own_login("vims-login"));
        }
    }

    mod read_only_workspace {
        use foundry_proto::messages::CREATE_LOGIN_SINCE;

        use super::*;
        use crate::factory::worker::CreateWorkspace;
        use crate::workspaces::{Checkout, FactoryTag, Setup};

        const NAME: &str = "a-session-name";
        const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
        const RUN_TEXT: &str = "a-run-text";

        fn requested(view: &StoreView) -> CreateWorkspace {
            Rig::new().project.read_only_workspace(
                view,
                Target::Machine(machine()),
                NAME.into(),
                SHA,
                RUN_TEXT.into(),
            )
        }

        fn request_with(login: Option<&str>) -> CreateWorkspace {
            CreateWorkspace {
                project: project_id(),
                name: NAME.into(),
                checkout: Checkout::Commit { sha: SHA.into() },
                setup: Setup::None,
                tag: FactoryTag {
                    project: project_id(),
                    run: RUN_TEXT.into(),
                },
                turn_mode: TurnMode::default(),
                login: login.map(str::to_owned),
            }
        }

        #[test]
        fn a_machine_that_speaks_the_create_login_is_sent_the_projects_login() {
            let view = StoreView::builder()
                .speaks(machine(), CREATE_LOGIN_SINCE)
                .build();
            assert_eq!(requested(&view), request_with(Some(LOGIN)));
        }

        #[test]
        fn a_machine_below_the_create_login_is_sent_the_same_request_with_no_login() {
            let view = StoreView::builder()
                .speaks(machine(), CREATE_LOGIN_SINCE - 1)
                .build();
            assert_eq!(requested(&view), request_with(None));
        }

        #[test]
        fn a_machine_whose_protocol_is_not_known_is_sent_the_same_request_with_no_login() {
            let view = StoreView::builder().protocol_unknown(machine()).build();
            assert_eq!(requested(&view), request_with(None));
        }
    }

    mod an_orphaned_wind_up {
        use foundry_proto::state::SessionState;

        use super::*;

        fn ws() -> WorkspaceId {
            workspace_id(WORKSPACE).unwrap()
        }

        fn orphaned_in_triage() -> (Rig, RunId) {
            claimed_at(&machine().to_string())
        }

        fn claimed_at(claim: &str) -> (Rig, RunId) {
            let mut rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(
                &run,
                Event::Claimed {
                    machine: claim.into(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "launch-sending");
            rig.sim.set_assignees(&[LOGIN]);
            rig.view = StoreView::builder()
                .online(machine())
                .workspace(workspace_record(machine(), ws(), "fac/8-1"))
                .session(session_record(
                    machine(),
                    session_id(SESSION).unwrap(),
                    ws(),
                    SessionState::Idle,
                ))
                .build();
            rig.sim.set_labels(&[]);
            (rig, run)
        }

        fn wind_up(rig: &Rig, run: &RunId) -> Result<(), RunError> {
            let seen = rig.ctx().seen(run).unwrap();
            let detail = rig
                .ctx()
                .tracker()
                .unwrap()
                .issue(rig.ctx().repo(), ISSUE)
                .unwrap();
            wind_up_orphaned(
                &rig.ctx(),
                run,
                &seen,
                CauseStep::Pass,
                &StuckCode::LabelRemoved,
                &detail,
            )
        }

        fn ended() -> Call {
            Call::EndSessions { workspace: ws() }
        }

        fn session_launched() -> Event {
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(WORKSPACE.into()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None::<ResumedFrom>,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            }
        }

        fn archived() -> Call {
            Call::Archive { workspace: ws() }
        }

        #[test]
        fn records_the_steps_the_stop_records() {
            let (rig, run) = orphaned_in_triage();
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), archived()]);
            let steps = rig.steps(&run);
            for step in [
                "reconcile-session-ended".to_string(),
                format!("reconcile-archiving {WORKSPACE}"),
                format!("reconcile-archived {WORKSPACE}"),
            ] {
                assert!(steps.contains(&step), "{step}: {steps:?}");
            }
            assert!(rig.finished(&run));
        }

        #[test]
        fn cut_short_after_ending_the_session_does_not_end_it_again_on_the_next_pass() {
            let (rig, run) = orphaned_in_triage();
            rig.worker
                .on_archive(Err(WorkerError::Failed("the disk is full".into())));
            assert!(wind_up(&rig, &run).is_err());
            assert!(!rig.finished(&run));
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), archived(), archived()]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn cut_short_after_archiving_asks_nothing_again_on_the_next_pass() {
            let (rig, run) = orphaned_in_triage();
            rig.sim.fail("--remove-assignee", 1);
            assert!(wind_up(&rig, &run).is_err());
            assert!(!rig.finished(&run));
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), archived()]);
            assert!(rig.sim.assignees().is_empty());
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_machine_that_does_not_answer_is_asked_again_next_pass_with_nothing_finished() {
            let (rig, run) = orphaned_in_triage();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
            assert!(matches!(
                wind_up(&rig, &run),
                Err(RunError::Worker(WorkerError::Unreachable(_)))
            ));
            assert!(!rig.finished(&run));
            assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), ended(), archived()]);
            assert!(rig.finished(&run));
        }

        fn unlisted(rig: &mut Rig) {
            rig.view = StoreView::builder()
                .online(machine())
                .session(session_record(
                    machine(),
                    session_id(SESSION).unwrap(),
                    ws(),
                    SessionState::Idle,
                ))
                .build();
        }

        fn left_with_no_call(rig: &Rig, run: &RunId) {
            assert_eq!(rig.worker.calls(), vec![]);
            assert!(
                rig.steps(run)
                    .contains(&"reconcile-session-ended".to_string())
            );
            assert!(rig.finished(run));
        }

        fn unlisted_with_no_record() -> (Rig, RunId, std::sync::Arc<std::sync::atomic::AtomicU64>) {
            let (mut rig, run) = orphaned_in_triage();
            rig.view = StoreView::builder().online(machine()).build();
            let latest = rig
                .ledger
                .read(&run)
                .unwrap()
                .iter()
                .map(|e| e.ms)
                .max()
                .unwrap();
            let now = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(latest));
            let read = now.clone();
            rig.ledger = rig.ledger.clone().with_wall(std::sync::Arc::new(move || {
                read.load(std::sync::atomic::Ordering::SeqCst)
            }));
            (rig, run, now)
        }

        fn at(now: &std::sync::atomic::AtomicU64, ms: u64) {
            now.store(ms, std::sync::atomic::Ordering::SeqCst);
        }

        #[test]
        fn an_unlisted_workspace_with_no_record_is_asked_until_refused_for_unreachable_for_then_counted_ended()
         {
            let (rig, run, now) = unlisted_with_no_record();
            refuse_the_end(&rig);
            assert!(wind_up(&rig, &run).is_err());
            let first = refusals(&rig, &run)[0];
            at(&now, first + refused_for() - 1);
            refuse_the_end(&rig);
            assert!(wind_up(&rig, &run).is_err());
            assert!(!rig.finished(&run));
            at(&now, first + refused_for());
            refuse_the_end(&rig);
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), ended(), ended()]);
            assert_eq!(refusals(&rig, &run), vec![first]);
            assert!(
                rig.steps(&run)
                    .contains(&"reconcile-session-ended".to_string())
            );
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_launch_after_a_refusal_starts_the_wait_again() {
            for launched in ["launch-sending", "session launched"] {
                let (rig, run, now) = unlisted_with_no_record();
                refuse_the_end(&rig);
                assert!(wind_up(&rig, &run).is_err());
                let first = refusals(&rig, &run)[0];
                if launched == "session launched" {
                    rig.write(&run, session_launched());
                } else {
                    rig.step(&run, launched);
                }
                at(&now, first + refused_for());
                refuse_the_end(&rig);
                assert!(wind_up(&rig, &run).is_err(), "{launched}");
                assert_eq!(refusals(&rig, &run).len(), 2, "{launched}");
                assert!(!rig.finished(&run), "{launched}");
            }
        }

        #[test]
        fn an_unlisted_workspace_with_no_record_whose_machine_does_not_answer_waits_with_nothing_recorded()
         {
            let (mut rig, run) = orphaned_in_triage();
            rig.view = StoreView::builder().online(machine()).build();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
            assert!(matches!(
                wind_up(&rig, &run),
                Err(RunError::Worker(WorkerError::Unreachable(_)))
            ));
            assert_eq!(rig.worker.calls(), vec![ended()]);
            assert!(refusals(&rig, &run).is_empty());
            assert!(
                !rig.steps(&run)
                    .contains(&"reconcile-session-ended".to_string())
            );
            assert!(!rig.finished(&run));
        }

        #[test]
        fn an_unlisted_workspace_whose_live_session_is_on_a_machine_gone_long_is_left_with_no_call()
        {
            let (mut rig, run) = orphaned_in_triage();
            rig.view = StoreView::builder()
                .unreachable(machine(), super::progress::UNREACHABLE_FOR)
                .session(session_record(
                    machine(),
                    session_id(SESSION).unwrap(),
                    ws(),
                    SessionState::Idle,
                ))
                .build();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
            wind_up(&rig, &run).unwrap();
            left_with_no_call(&rig, &run);
        }

        #[test]
        fn an_unlisted_workspace_with_no_record_on_a_machine_gone_long_is_left_with_no_call() {
            let (mut rig, run) = orphaned_in_triage();
            rig.view = StoreView::builder()
                .unreachable(machine(), super::progress::UNREACHABLE_FOR)
                .build();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
            wind_up(&rig, &run).unwrap();
            left_with_no_call(&rig, &run);
        }

        #[test]
        fn a_session_launched_after_a_cut_short_wind_up_is_ended_by_the_next_one() {
            for launched in [
                "launch-sending",
                "launch-sending resumed-from fac/8-1",
                "session launched",
            ] {
                let (rig, run) = orphaned_in_triage();
                rig.worker
                    .on_archive(Err(WorkerError::Failed("the disk is full".into())));
                assert!(wind_up(&rig, &run).is_err());
                if launched == "session launched" {
                    rig.write(&run, session_launched());
                } else {
                    rig.step(&run, launched);
                }
                wind_up(&rig, &run).unwrap();
                assert_eq!(
                    rig.worker.calls(),
                    vec![ended(), archived(), ended(), archived()],
                    "{launched}"
                );
                assert!(rig.finished(&run));
            }
        }

        #[test]
        fn an_unlisted_workspace_of_a_run_claimed_at_a_host_that_let_it_go_is_left_with_no_call() {
            let (mut rig, run) = claimed_at("vims");
            rig.view = StoreView::builder().online(machine()).build();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
            wind_up(&rig, &run).unwrap();
            left_with_no_call(&rig, &run);
        }

        #[test]
        fn an_unlisted_workspace_whose_session_has_ended_is_left_with_no_call() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let (mut rig, run) = claimed_at("vims");
                rig.view = StoreView::builder()
                    .online(machine())
                    .session(session_record(
                        machine(),
                        session_id(SESSION).unwrap(),
                        ws(),
                        state,
                    ))
                    .build();
                rig.worker
                    .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
                wind_up(&rig, &run).unwrap();
                left_with_no_call(&rig, &run);
            }
        }

        #[test]
        fn a_workspace_the_fleet_shows_archived_is_not_asked_to_end_its_sessions() {
            let (mut rig, run) = orphaned_in_triage();
            let mut gone = workspace_record(machine(), ws(), "fac/8-1");
            gone.deleted = true;
            rig.view = StoreView::builder()
                .online(machine())
                .workspace(gone)
                .build();
            wind_up(&rig, &run).unwrap();
            left_with_no_call(&rig, &run);
        }

        #[test]
        fn a_session_whose_workspace_the_fleet_does_not_list_yet_is_ended_by_the_recorded_workspace()
         {
            let (mut rig, run) = orphaned_in_triage();
            unlisted(&mut rig);
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended()]);
            assert!(
                rig.steps(&run)
                    .contains(&"reconcile-session-ended".to_string())
            );
            assert!(rig.finished(&run));
        }

        #[test]
        fn an_unlisted_workspace_whose_machine_does_not_answer_is_asked_again_with_nothing_finished()
         {
            let (mut rig, run) = orphaned_in_triage();
            unlisted(&mut rig);
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
            assert!(matches!(
                wind_up(&rig, &run),
                Err(RunError::Worker(WorkerError::Unreachable(_)))
            ));
            assert!(!rig.finished(&run));
            assert!(
                !rig.steps(&run)
                    .contains(&"reconcile-session-ended".to_string())
            );
            wind_up(&rig, &run).unwrap();
            assert_eq!(rig.worker.calls(), vec![ended(), ended()]);
            assert!(rig.finished(&run));
        }
    }
}
