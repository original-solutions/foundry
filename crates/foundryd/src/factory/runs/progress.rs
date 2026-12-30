//! A run's progress through its steps: what its ledger already records, for a step that must
//! not do twice what is done.
//!
//! Ported from the runner's `src/runner/progress.ts`. [`read_progress`] reads a run's events,
//! in the order the ledger gives them (lease generation, then the writer's factory version),
//! into a [`Seen`]. Nothing here orders anything by `ts` or `ms`; those only measure time.
//!
//! It also holds the readers the run steps share, once: a step's text ([`step_text`],
//! [`highest`]), the names of a run's workspaces, the ones the fleet shows
//! ([`live_workspaces`]), whether the issue text still stands ([`text_stop`]) and the machine
//! a run's comments name ([`run_machine`]).
//!
//! Where it differs from the runner:
//!
//! - `worked_ms` counts the time in `triage` and `building`, less the time a gate ran (from its
//!   `gate_checkout`), the time the run waited in the gate queue (from its `gate-queued` step) and
//!   the time the required checks were waited for (from the `gate-passed` step, or an attempt
//!   gated in CI's `ci-waiting` step), through [`elapsed_ms`](crate::factory::text::elapsed_ms),
//!   so a clock that stepped back adds nothing. The runner stops counting once a pull request is
//!   reported; Foundry does not, so a session that hangs on a gate failure sent back still counts.
//! - A model is read as the launch line records it, `model_instance`, `model` and
//!   `model_options`, with no T3 thread behind it.
//! - [`run_names`] does not read a branch back from a worktree path: a Foundry launch line
//!   names its branch.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use foundry_proto::factory::{Provider, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use serde_json::Value;

use super::start::known_apps;
use super::{RunContext, RunError, StuckCode, TextAnswer};
use crate::factory::gate;
use crate::factory::github::read::{CheckState, CheckStatus};
use crate::factory::ledger::events::{CheckRead, Event, ModelOption, names};
use crate::factory::ledger::read::field;
pub use crate::factory::ledger::steps::SendTries;
use crate::factory::ledger::steps::{Reported, RoundKind, Step};
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::messages::{CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD};
use crate::factory::text::elapsed_ms;
use crate::factory::worker::{FleetView, Target};

/// The cause reason of a re-gate's `gate-passed` step with nothing cut short before it to repair.
pub const GATE_PASSED_CLEAN: &str = "gate-passed-clean";
pub const SESSION_AT_WORK: &str = "session-at-work";
pub const SESSION_ENDED: &str = "session-ended";
pub const GATE_QUEUE_LEFT: &str = "gate-queue-left";
/// The cause reason of the `checks_read` line written when the wait for the checks ran out.
pub const CHECKS_TIMED_OUT: &str = "checks-timed-out";

/// A passing attempt as the ledger records it: the commands that ran, and the commit they were gated on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassRecord {
    pub attempt: u32,
    /// The commit the commands ran on, in lower case.
    pub sha: String,
    /// The tip of the base branch the attempt ran against, from its `gate_checkout` line; empty when the ledger has none.
    pub base_sha: String,
    /// When the `gate-passed` step was written, in Unix epoch milliseconds.
    pub at_ms: u64,
    /// Command, exit code and duration of each line of the attempt, in order.
    pub lines: Vec<CommandLine>,
    /// How many of the last `lines` the marker says the passing run wrote.
    pub count: u32,
}

/// One `gate_command` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub attempt: u32,
    pub command: String,
    pub exit_code: i64,
    pub duration_ms: u64,
}

/// A pull request a line names: its number and the URL as the session wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub pr: u64,
    pub url: String,
}

/// The model a session runs on, as a launch line records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// The configured provider instance, e.g. `claudeAgent`.
    pub instance_id: String,
    /// The model id.
    pub model: String,
    /// The provider options the selection carries (a reasoning effort, say), when it has any.
    pub options: Option<Vec<ModelOption>>,
}

/// A `session_interrupted` or `session_rate_limited` line as [`read_progress`] keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interruption {
    /// How many interruptions the run has been through, this one included.
    pub resumes: u32,
    /// The session could not be resumed: the next attempt is started instead.
    pub relaunch: bool,
    /// The ordinal of the run that ended, for a resume.
    pub run_ordinal: Option<u32>,
    /// The line's branch: the session's for a resume, where the next attempt resumes from for a relaunch; `None` when it names none.
    pub branch: Option<String>,
    /// The `interruption-sent <resumes>` (or `rate-limited-sent <run ordinal>`) step for this resume is in the ledger.
    pub sent: bool,
    /// A `session_rate_limited` line: its resume is sent after the cooldown and counts as none.
    pub rate_limited: bool,
    /// The model the resume moves the session to, by id on the same instance; `None` to keep its own.
    pub model: Option<String>,
}

/// What started a re-gate, for the run's line. A moved head (with or without the base) is `Head`
/// or `Both`; a head that did not move leaves only `Conflict`: GitHub says the pull request
/// conflicts with the base branch, whatever the base did. A moved base alone starts no gate.
/// `Earlier` is a re-gate an older factory began with the head unchanged, whose line does not
/// say why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    Head,
    Both,
    Conflict,
    Earlier,
}

/// What a relaunch fixes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixes {
    /// A failed re-gate of a ready pull request: the gate attempt.
    Regate { attempt: u32 },
    /// Instructor feedback: the number of the feedback relaunch.
    Feedback { n: u32 },
}

/// The decision of a `regate_relaunching` or `feedback_relaunching` line: what a new session
/// needs to fix a failed re-gate of a ready pull request (or to act on instructor feedback),
/// kept so that a call that finds it with no `session_launched` after it can send the launch
/// again without running the gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relaunch {
    pub fixes: Fixes,
    /// The pull request's branch, which the session starts from and pushes to.
    pub branch: String,
    /// The failure text (or the feedback block) the session is sent after the launch's own words.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedbackUndelivered {
    pub items: Vec<String>,
    pub since_ms: u64,
}

/// The `gate-sending <attempt> <ordinal>` step: the attempt, and the ordinal of the session run it was gated on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sending {
    pub attempt: u32,
    pub run_ordinal: u32,
}

/// A `session_paused` line: a person stopped the session's run, and this is its ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paused {
    pub run_ordinal: Option<u32>,
}

/// The newest read of the checks that had a failed check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksFailed {
    /// The lower-case sha of the read.
    pub sha: String,
    /// The attempt the read's cause names: the one the failure was decided for.
    pub attempt: Option<u32>,
    /// The checks that failed, with no result or link.
    pub failed: Vec<CheckStatus>,
}

/// The read the wait for the checks running out wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksTimedOut {
    pub sha: String,
    /// The attempt the read's cause names: the one whose wait ran out.
    pub attempt: Option<u32>,
    /// A check never appeared.
    pub missing: bool,
}

/// A workspace a resume or feedback round was answered with, and the machine that round named
/// for it when the answer came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundWorkspace {
    /// The id in the step, as written.
    pub workspace: String,
    /// The newest `resume-machine <k> <id>` or `feedback-machine <n> <id>` of that round before
    /// the step, unless a `-machine-given-up` step dropped it; `None` for none.
    pub machine: Option<String>,
    round: (RoundKind, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchedOn {
    pub provider: Provider,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launched {
    pub worktree: Option<String>,
    pub resumed_from_run: Option<String>,
}

/// A run's progress, read from its events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub claimed: bool,
    /// When the first `claimed` line was written, in Unix epoch milliseconds; `None` before the claim.
    pub claimed_ms: Option<u64>,
    pub pr_opened_ms: Option<u64>,
    pub pr_adopted_ms: Option<u64>,
    pub gate_checkout_ms: Option<u64>,
    pub stuck_ms: Option<u64>,
    pub questions_ms: Option<u64>,
    /// The `github_user` of the first `claimed` line; `None` when there is none or it is not text.
    pub github_user: Option<String>,
    /// The `machine` of the first `claimed` line: the machine the build workspace is asked of.
    pub machine: Option<String>,
    /// The machine the claim moved to: the newest `claim-moved <id>` step since the last
    /// `workspace-requested` step, unless a `claim-moved-given-up` step of the same machine
    /// followed it; `None` for none. Read by `resume::moved_to`, the one rule.
    pub claim_moved: Option<String>,
    /// The name in the newest `workspace-requested` step: the build workspace was asked for.
    pub workspace_requested: Option<String>,
    /// The id in the newest `workspace-created` step: the worker answered the create.
    pub workspace: Option<String>,
    /// The workspaces the resume and feedback rounds were answered with, at most one per round:
    /// the round's newest `resume-workspace <k> <id>` or `feedback-workspace <n> <id>` step since
    /// its newest machine or machine-given-up step, ordered by those steps in the ledger. Unlike
    /// [`Seen::workspace`], which stays the build workspace, these are the ones a run moved to.
    pub round_workspaces: Vec<RoundWorkspace>,
    /// The moment in the first `approved <time>` step: when an instructor applied the label the run was approved on.
    pub approved_at: Option<String>,
    /// The instructor on that step's cause (`actor`), who applied the label; `None` when the line names none.
    pub approved_by: Option<String>,
    pub director_accepted: Option<RunId>,
    /// From the last `state_changed`; `None` before any.
    pub state: Option<State>,
    /// The `session_launched` line's thread.
    pub thread_id: Option<String>,
    /// The base branch the newest `session_launched` line that names one records: the run's base,
    /// read from the ledger on every later pass and never from the issue again.
    pub base: Option<String>,
    /// The model the session runs on: the newest `session_launched` line's, moved by any
    /// rate-limited resume since. `None` for a launch that recorded none.
    pub model: Option<Model>,
    /// The `launch-sending` step: a launch call was about to be sent, so a session may exist.
    pub launch_sent: bool,
    /// The branch in a `launch-sending resumed-from <branch>` step: the decision to resume, made
    /// before the first launch call. `None` for a plain `launch-sending` or none.
    pub launch_resumed_from: Option<String>,
    /// The pull request of a `launch-pull-request <branch> <url>` step written just before that
    /// `launch-sending resumed-from <branch>` step: the decision to continue an earlier attempt's
    /// open pull request on that branch. `None` for a resume from a branch alone, or none.
    pub launch_resumed_pr: Option<String>,
    /// The branch in a `launch-base <branch>` step: the base the first launch call was decided on,
    /// when it is not the repo's.
    pub launch_base: Option<String>,
    /// The model id in a `launch-model <model>` step: the model the first launch call was decided
    /// on, when it is not the project's.
    pub launch_model: Option<String>,
    pub launch_provider: Option<LaunchedOn>,
    /// The `approval-rechecked` step: the issue text was checked again before the launch was sent.
    pub rechecked: bool,
    /// The `approval-withdrawn` step: the approval was taken back before the session started and
    /// the run is being ended, which a later pass carries on.
    pub withdrawn: bool,
    /// The `session_launched` line's worktree path.
    pub worktree: Option<String>,
    /// A `worktree_removed` or `worktree_remove_failed` line follows the last `session_launched`.
    pub worktree_done: bool,
    /// The reason on the `stuck` line: the comment is on the issue.
    pub stuck: Option<String>,
    /// A `stop_requested` line: an operator asked for this run to be stopped by hand.
    pub stop_requested: bool,
    pub finished: bool,
    /// Every pull request a `pr_opened` line names, once each, in the order first named.
    pub opened: Vec<u64>,
    /// The newest `pr_opened`.
    pub last_pr: Option<PullRequest>,
    /// Every `pr_left` line, in order: a pull request the session left open on its branch when the
    /// run ended short of the gate, for the next attempt to continue. The session did not report
    /// it, so it is in none of `opened`, `last_pr` and `pr_reported`.
    pub left: Vec<PullRequest>,
    /// A `questions_posted` since the run last entered `building`: this stop's questions are on the issue.
    pub questions_posted: bool,
    /// The `questions-commenting` step since the questions were last posted or the run last
    /// entered `building`: the comment may be on the issue with no line yet.
    /// The id of the newest marked comment of the factory when the step was written (0 if none).
    pub questions_commenting: Option<u64>,
    /// A `questions-commenting` step follows the newest `session_launched` line (or there is
    /// none): the questions comment was begun by the session on record. Unlike
    /// `questions_commenting`, posting the questions or entering `building` does not clear it.
    pub questions_intent_since_launch: bool,
    /// The newest turn read since the session was launched: the highest `turn-read <n>` step
    /// after the newest `session_launched` line, `n` written as [`canonical`](crate::factory::ledger::steps::canonical) reads it.
    pub turn_read: Option<u64>,
    /// The `stuck-commenting` step: the stuck comment may be on the issue with no `stuck` line.
    /// The id of the newest marked comment of the factory when the step was written (0 if none).
    pub stuck_commenting: Option<u64>,
    pub resume_by_comment: bool,
    /// The text after the `stuck-stop` step: the recorded decision to go stuck, with no `stuck`
    /// line yet when `stuck` is `None`.
    pub stuck_stop: Option<String>,
    /// The text after the newest `stuck-detail` step: the detail of the decision to go stuck.
    pub stuck_detail: Option<String>,
    /// The `gate-results-commenting` step since the results were last posted: the comment may be
    /// on the pull request with no `gate-results-posted` step.
    /// The id of the newest marked comment on the pull request when the step was written.
    pub gate_commenting: Option<u64>,
    /// Each send to the session by its key, as its `send-intent`, `send-refused` and
    /// `send-typed` steps say. A new session has none.
    pub sends: BTreeMap<String, SendTries>,
    /// A `pr_opened` since the run last entered `building` or had a gate sent back: the session's pull request waits for the gate. A forward's `send-intent` takes it back, and that send refused at every try, or a `turn-read` right after the forward, gives it back.
    pub pr_reported: bool,
    pub pr_reported_ms: Option<u64>,
    pub gate_asked: bool,
    pub comments_unread_from: Option<u64>,
    /// The ordinal in the newest `result-line-reminding` step: a reminder send was started.
    pub reminding: Option<u32>,
    /// A `result-line-reminded` step: the session has had its one reminder.
    pub reminded: bool,
    /// The session is working until a run newer than this ordinal has ended: the reminder's, a
    /// forward's or a gate send-back's wait marker. Never goes down. A send-back's marker is
    /// dropped by the next `gate_command`, which shows the gate ran; a forward's only by a newer
    /// ended run, or by `forward-wait-cancelled` when nothing it covered went in.
    pub waiting_after: Option<u32>,
    /// The ordinal in the newest wait marker of either kind, kept after the marker is dropped:
    /// `forward` writes no second marker for the same ordinal.
    pub last_wait: Option<u32>,
    /// The id of every comment a `comment_forwarded` line names: it is in the session.
    pub forwarded: BTreeSet<String>,
    /// The time of every `body-edit-forwarded` or `body-edit-dropped` step: that edit is in the session, or the issue was told it was not sent.
    pub body_edits: BTreeSet<String>,
    /// The ordinal in the newest `forward-wait` step that no `comment_forwarded` line or
    /// `body-edit-forwarded` step follows and that was not cancelled: nothing sent under it is
    /// known to have gone in.
    pub idle_forward_wait: Option<u32>,
    /// `idle_forward_wait` when the ledger proves every send under it was refused: each send has
    /// its own `forward-wait <k>` line naming its command id, and a `comment-refused` or
    /// `body-edit-refused` step names the same id. One result is kept per command id, so a
    /// resend's refusal answers for a send whose own was lost. No run started, so `forward`
    /// cancels it.
    pub refused_forward_wait: Option<u32>,
    /// The id of every comment a `comment-dropped <id>` step names: the issue was told it was not forwarded.
    pub dropped: BTreeSet<String>,
    /// The newest `session_paused` line.
    pub paused: Option<Paused>,
    /// The newest `session_interrupted` or `session_rate_limited` line, until a new session is launched: the decision to resume or to relaunch.
    pub interruption: Option<Interruption>,
    /// The newest branch a `session_launched`, `session_interrupted` or `session_rate_limited` line names: where the run's work is.
    pub last_branch: Option<String>,
    /// Every branch a `branch_bound` line names: a branch the session made, whose pull request `advance` bound.
    pub bound_branches: Vec<String>,
    /// Milliseconds spent in `triage` and `building` in stints that have ended, less the time a
    /// gate ran, the time spent in the gate queue and the time the required checks were waited for.
    pub worked_ms: u64,
    /// The periods `worked_ms` is made of since the last time a pull request came back to
    /// building, as (start, end) in milliseconds.
    pub worked_periods: Vec<(u64, u64)>,
    /// When the stint that is running began; `None` when the run is not working, or a gate, a
    /// wait in the gate queue or a wait for checks is running.
    pub working_since: Option<u64>,
    pub gate_queue_holds: bool,
    /// The attempts that have a `gate_command` line.
    pub command_attempts: BTreeSet<u32>,
    /// The attempts that were sent back into the session.
    pub sent_back_attempts: BTreeSet<u32>,
    /// The attempts whose `gate-passed` step is in the ledger and that were not sent back or checked out again after it.
    pub passed_attempts: BTreeSet<u32>,
    /// The `gate-passed <sha> <n>` step: the decision that the gate passed, made before the pull request was marked ready.
    pub pass: Option<PassRecord>,
    /// The newest `gate-sending` step.
    pub sending: Option<Sending>,
    /// A `gate-results-posted` step: the passing gate's results are on the pull request.
    pub results_posted: bool,
    /// The directories a `gate_cleanup_failed` line already names.
    pub cleanup_failed: BTreeSet<String>,
    /// A `pr_ready_outside` line: someone else marked the pull request ready while a gate ran, and it is noted.
    pub ready_outside: bool,
    /// The lower-case sha of the newest `checks_read` line whose checks are non-empty and all
    /// `passed`; `None` when the newest read decided otherwise, there is none, or a pass was
    /// recorded after it.
    pub checks_passed: Option<String>,
    /// The newest `checks_read` line with a failed check, since the last recorded pass: the
    /// decision that the pass's checks failed, which a later read does not undo.
    pub checks_failed: Option<ChecksFailed>,
    /// The checks of the read `checks_passed` names, as it recorded them: a read of an attempt
    /// gated in CI keeps each check's result and link. Empty when `checks_passed` is `None`.
    pub checks_passed_read: Vec<CheckStatus>,
    /// A `gate_regate` line since the run last changed state or posted the results of a pass: a re-gate is under way.
    pub regating: bool,
    /// What started the re-gate the newest `gate_regate` line begins, judged against the pass on record when it was written.
    pub regate_moved: Option<Moved>,
    /// That re-gate recorded its pass (`gate-passed`), and the results are not posted yet.
    pub regate_passed: bool,
    /// The newest `checks_read` line of the pass on record that the wait running out wrote (its
    /// cause says `checks-timed-out`): the decision to go `stuck`, which stands as a recorded
    /// failure does.
    pub checks_timed_out: Option<ChecksTimedOut>,
    /// Finishing the pass on record sets the ready state again, since a stuck path an earlier
    /// call did not finish may have drafted the pull request or relabelled the issue. False only
    /// for a pass whose cause is `gate-passed-clean`, written when a re-gate began itself.
    pub regate_pass_reassert: bool,
    /// That re-gate's failure was recorded as sent back, and the state has not changed yet.
    pub regate_sent_back: bool,
    /// The newest `regate_relaunching` or `feedback_relaunching` line, until the state changes.
    pub relaunch: Option<Relaunch>,
    pub relaunch_launched: bool,
    /// The branch the newest `session_launched` line says its worktree was made from (a relaunch
    /// for a failed re-gate or feedback, or an attempt resumed onto an earlier one's work);
    /// `None` for a first launch.
    pub resumed_from: Option<String>,
    /// The ids named by any `feedback_relaunching` or `feedback_forwarding` line: each is acted on at most once.
    pub feedback_sent: BTreeSet<String>,
    pub feedback_left: Vec<String>,
    pub feedback_left_since: Option<u64>,
    pub feedback_undelivered: Option<FeedbackUndelivered>,
    /// The number on the newest `feedback_relaunching` line, 0 before any: how many feedback relaunches the run has had.
    pub feedback_relaunches: u32,
    /// How many items the newest `feedback_relaunching` line names.
    pub feedback_last_items: usize,
    /// Epoch ms of the first `pr-open` since the last feedback relaunch: the earlier of the newest
    /// PR report, its `comments-unread-from` and the gate pass (or the line's time).
    /// A feedback relaunch resets it; a trip to `building` or a re-gate does not move it.
    pub pr_open_since: Option<u64>,
    pub pr_open_reached_ms: Option<u64>,
    /// The run on that `resumed_from`: this run's own id for a session that pushes to a pull
    /// request's branch (a re-gate's or feedback's, or one resumed onto an earlier attempt's open
    /// pull request), the earlier attempt's for a resume from its branch.
    pub resumed_from_run: Option<String>,
    pub first_launch: Option<Launched>,
    pub current: Option<Current>,
    pub questions_cause: Option<String>,
    pub questions: Option<String>,
    pub sent_back_kind: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub workspace: String,
    pub session: Option<String>,
    pub launch_sent: bool,
}

impl Seen {
    pub fn clock_runs(&self) -> bool {
        self.working_since.is_some() && working(self.state)
    }

    pub fn nothing_live(&self) -> Seen {
        Seen {
            current: None,
            ..self.clone()
        }
    }

    pub fn launched(&self) -> Option<Current> {
        let workspace = self.worktree.clone().or_else(|| self.workspace.clone())?;
        Some(Current {
            workspace,
            session: self.thread_id.clone(),
            launch_sent: self.launch_sent,
        })
    }

    pub fn owed_send(&self) -> Option<Sending> {
        self.sending
            .filter(|owed| !self.sent_back_attempts.contains(&owed.attempt))
    }
}

fn current_of(events: &[RunEvent], seen: &Seen) -> Option<Current> {
    if super::feedback::round_pending(events) {
        let workspace = super::feedback::Round::read(events)?.workspace?;
        return Some(Current {
            workspace: workspace.to_string(),
            session: seen.thread_id.clone(),
            launch_sent: seen.launch_sent,
        });
    }
    let resuming = seen.interruption.as_ref().filter(|interruption| {
        !interruption.relaunch && !interruption.rate_limited && !interruption.sent
    });
    if let Some(interruption) = resuming
        && let Some(round) =
            super::resume::read_round(events).filter(|round| round.k == interruption.resumes)
        && let Some(workspace) = round.workspace
    {
        return Some(Current {
            workspace: workspace.to_string(),
            session: None,
            launch_sent: round.sending || round.ending_sessions,
        });
    }
    seen.launched()
}

/// The branches and pull requests a run's ledger names as its work ([`run_names`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunNames {
    pub branches: BTreeSet<String>,
    pub prs: BTreeSet<u64>,
}

fn sending_of(step: &Step) -> Option<Sending> {
    match step {
        Step::GateSending { attempt, ordinal } => Some(Sending {
            attempt: *attempt,
            run_ordinal: *ordinal,
        }),
        _ => None,
    }
}

fn passed_of(step: &Step) -> Option<(String, u32)> {
    match step {
        Step::GatePassed { sha, n } => Some((sha.to_lowercase(), *n)),
        _ => None,
    }
}

/// A `ci-waiting` step: the attempt gated in CI, the commit it waits on and where the wait began.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiWaiting {
    pub attempt: u32,
    /// The head commit the attempt waits on, in lower case.
    pub sha: String,
    /// The lease generation and sleep-counting clock reading (ms) the wait began at.
    pub since: (u64, u64),
    /// The pull request's base branch when the attempt was chosen.
    pub base: String,
}

pub fn ci_waiting_of(step: &Step) -> Option<CiWaiting> {
    match step {
        Step::CiWaiting {
            attempt,
            head,
            generation,
            ms,
            base,
        } => Some(CiWaiting {
            attempt: *attempt,
            sha: head.to_lowercase(),
            since: (*generation, *ms),
            base: base.clone(),
        }),
        _ => None,
    }
}

fn cause_number(cause: &Value, key: &str) -> Option<u32> {
    field(cause, key)?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
}

/// The text at `key` of a cause; `None` when there is no cause or it is not text.
fn cause_text<'a>(cause: &'a Option<Value>, key: &str) -> Option<&'a str> {
    cause.as_ref()?.get(key)?.as_str()
}

fn sent_interruption(interruption: Interruption) -> Interruption {
    Interruption {
        sent: true,
        ..interruption
    }
}

/// Whether the head moved since the pass (`passed_head` on `passed_against`): `Head`, or `Both`
/// when the tip differs from `passed_against` too. `None` when no pass head is on record or the
/// head did not move, whatever the base did.
pub fn moved_since(
    passed_head: &str,
    passed_against: &str,
    head: &str,
    tip: &str,
) -> Option<Moved> {
    if passed_head.is_empty() || head.eq_ignore_ascii_case(passed_head) {
        return None;
    }
    let base_moved = !passed_against.is_empty() && !tip.eq_ignore_ascii_case(passed_against);
    Some(if base_moved { Moved::Both } else { Moved::Head })
}

/// `seen` as the `gate-passed` step of a new pass leaves it: no read of the checks, since one in
/// the ledger was about the pass before. For a pass recorded in this call, which `seen` predates.
pub fn without_check_reads(seen: Seen) -> Seen {
    Seen {
        checks_passed: None,
        checks_failed: None,
        checks_timed_out: None,
        checks_passed_read: Vec::new(),
        ..seen
    }
}

/// The gate attempt a re-gate relaunch fixes; `None` for a feedback relaunch, which is no attempt.
pub fn regate_attempt(relaunch: &Relaunch) -> Option<u32> {
    match relaunch.fixes {
        Fixes::Regate { attempt } => Some(attempt),
        Fixes::Feedback { .. } => None,
    }
}

/// The command id of the launch: the same on every call, so a repeat is answered with the
/// session it made. Spelled as the runner spells it.
pub fn relaunch_command_id(relaunch: &Relaunch, run: &RunId) -> String {
    match relaunch.fixes {
        Fixes::Regate { attempt } => format!("softfac:{run}:regate:{attempt}"),
        Fixes::Feedback { n } => format!("softfac:{run}:feedback:{n}"),
    }
}

/// The pull request's branch when the run's session was launched to push there: to fix a failed
/// re-gate of this run, for feedback, or to continue an earlier attempt's open pull request.
/// `None` for a first launch, and for a session resumed from an earlier attempt's branch.
pub fn regate_branch<'a>(seen: &'a Seen, run: &RunId) -> Option<&'a str> {
    if seen.resumed_from_run.as_deref() == Some(run.to_string().as_str()) {
        seen.resumed_from.as_deref()
    } else {
        None
    }
}

pub(crate) fn read_is_green(checks: &[CheckRead]) -> bool {
    !checks.is_empty() && checks.iter().all(|check| check.state == "passed")
}

/// Whether a resume is owed: an interruption whose resume (or relaunch) is not yet `sent`. The
/// resume step sends it; the Factory view's slots read a run that owes one as waiting for a newer
/// session, not as dead. `stop.rs`'s `building` skips on a wider rule (`relaunch || !sent`) of
/// its own, which this is not.
pub(crate) fn resume_owed(seen: &Seen) -> bool {
    seen.interruption
        .as_ref()
        .is_some_and(|interruption| !interruption.sent)
}

/// How long a run has worked at `now_ms`, in milliseconds: its finished stretches
/// ([`Seen::worked_ms`]) and the one under way since [`Seen::working_since`], less the part of
/// them in `excused` ([`excused_in`]). A `now_ms` before that start adds nothing
/// ([`elapsed_ms`]), and the sum saturates. What `limits.minutes` is held to, and what the
/// Factory view shows as `minutes_used`.
pub(crate) fn worked_ms_at(seen: &Seen, now_ms: u64, excused: &[(u64, u64)]) -> u64 {
    let under_way = seen
        .working_since
        .map_or(0, |since| elapsed_ms(since, now_ms));
    seen.worked_ms
        .saturating_add(under_way)
        .saturating_sub(excused_in(seen, excused, now_ms))
}

/// How much of the time a run counts as worked, the periods it has closed and the stint that is
/// running up to `now_ms`, falls in `spans`, each part once. A wait before the run's last return
/// to building, or in `pr-open`, excuses nothing.
pub(crate) fn excused_in(seen: &Seen, spans: &[(u64, u64)], now_ms: u64) -> u64 {
    let closed: u64 = seen
        .worked_periods
        .iter()
        .map(|(from, to)| overlap_ms(spans, *from, *to))
        .sum();
    closed
        + seen
            .working_since
            .map_or(0, |since| overlap_ms(spans, since, now_ms))
}

/// How much of `spans` falls in `from..to`, each part counted once however the spans overlap.
fn overlap_ms(spans: &[(u64, u64)], from: u64, to: u64) -> u64 {
    let mut clipped: Vec<(u64, u64)> = spans
        .iter()
        .map(|(start, end)| ((*start).max(from), (*end).min(to)))
        .filter(|(start, end)| start < end)
        .collect();
    clipped.sort_unstable();
    let mut total = 0;
    let mut reached = from;
    for (start, end) in clipped {
        let start = start.max(reached);
        if end > start {
            total += end - start;
            reached = end;
        }
    }
    total
}

/// A relaunch that was decided and whose session the ledger does not name: the launch may have
/// reached the worker.
pub fn pending_relaunch(seen: &Seen) -> Option<&Relaunch> {
    if seen.relaunch_launched {
        None
    } else {
        seen.relaunch.as_ref()
    }
}

/// A feedback relaunch whose session the ledger records and whose state change it does not: what
/// is left of it is the transition.
pub fn committing_feedback(seen: &Seen) -> Option<&Relaunch> {
    let relaunch = seen.relaunch.as_ref()?;
    let feedback = matches!(relaunch.fixes, Fixes::Feedback { .. });
    (feedback && seen.relaunch_launched && seen.state == Some(State::PrOpen)).then_some(relaunch)
}

/// The wait markers of a run: the session is working until a run newer than `after` has ended.
#[derive(Default)]
struct Waits {
    after: Option<u32>,
    is_forward: bool,
    last: Option<u32>,
}

impl Waits {
    /// A wait marker names run `k`: the awaited ordinal never goes down.
    fn await_run(&mut self, k: u32, forward: bool) {
        if self.after.is_none_or(|after| k >= after) {
            self.after = Some(k);
            self.is_forward = forward;
        }
        self.last = Some(self.last.map_or(k, |last| last.max(k)));
    }
}

/// The time a run has worked, counted in stints. A gate, a wait in the gate queue or a wait for the
/// checks `hold`s the clock: the stint so far is added and nothing counts until the hold ends.
/// Every span goes through [`elapsed_ms`], so a clock that stepped back adds nothing.
#[derive(Default)]
struct Worked {
    ms: u64,
    since: Option<u64>,
    /// The periods `ms` was added from since the last reset, as (start, end).
    periods: Vec<(u64, u64)>,
    woken: bool,
    queued: bool,
    queue_stopped_it: bool,
}

impl Worked {
    /// Adds the stint that is running up to `at`, and stops counting.
    fn stop(&mut self, at: u64) {
        self.woken = false;
        self.queued = false;
        self.queue_stopped_it = false;
        if let Some(since) = self.since.take() {
            let spent = elapsed_ms(since, at);
            if spent > 0 {
                self.periods.push((since, since + spent));
            }
            self.ms += spent;
        }
    }

    /// A gate began or the wait for checks began.
    fn hold(&mut self, at: u64) {
        self.stop(at);
    }

    fn queue(&mut self, at: u64) {
        let stopped_it = if self.queued {
            self.queue_stopped_it
        } else {
            self.since.is_some()
        };
        self.hold(at);
        self.queued = true;
        self.queue_stopped_it = stopped_it;
    }

    fn leave_queue(&mut self, at: u64) {
        if !self.queued {
            return;
        }
        if self.queue_stopped_it {
            self.since.get_or_insert(at);
            self.woken = false;
            self.queued = false;
            self.queue_stopped_it = false;
        } else {
            self.stop(at);
        }
    }

    fn queue_holds(&self) -> bool {
        self.queued && self.since.is_none()
    }

    fn resume(&mut self, at: u64) {
        if self.since.is_none() {
            self.since = Some(at);
            self.woken = true;
        }
    }

    fn turn_read(&mut self, at: u64) {
        if self.woken {
            let (queued, stopped_it) = (self.queued, self.queue_stopped_it);
            self.stop(at);
            self.queued = queued;
            self.queue_stopped_it = stopped_it;
        }
    }
}

/// Whether time in `state` counts as worked.
fn working(state: Option<State>) -> bool {
    matches!(state, Some(State::Triage | State::Building))
}

/// What a run's events say of its progress. `events` are in the ledger's order: by lease
/// generation, then by the writer's factory version, as [`Ledger::read`] gives them.
///
/// [`Ledger::read`]: crate::factory::ledger::Ledger::read
pub fn read_progress(events: &[RunEvent]) -> Seen {
    let mut seen = Seen::default();
    let mut reported = Reported::default();
    let mut round_machines: BTreeMap<(RoundKind, u32), String> = BTreeMap::new();
    let mut launch_pull_request: Option<(String, String)> = None;
    let mut waits = Waits::default();
    // The command ids sent under the idle marker with no outcome yet; `None` once a marker names none.
    let mut idle_open: Option<BTreeSet<String>> = None;
    let mut last_wait_before: Option<u32> = None;
    let mut worked = Worked {
        since: events.first().map(|event| event.ms),
        ..Worked::default()
    };
    // The `gate_command` lines since the newest `gate_checkout`, newest last.
    let mut command_run: Vec<CommandLine> = Vec::new();
    let mut last_checkout: Option<(u32, String)> = None;
    let mut gate_sessions: BTreeSet<u32> = BTreeSet::new();
    let mut passes: BTreeMap<u32, PassRecord> = BTreeMap::new();
    let mut ci_attempts: BTreeSet<u32> = BTreeSet::new();
    let mut reads: BTreeMap<u32, (Option<String>, Vec<CheckStatus>)> = BTreeMap::new();
    let mut opened_by: BTreeMap<u32, u32> = BTreeMap::new();
    let mut open_rulings: BTreeSet<u32> = BTreeSet::new();
    let mut failing: BTreeMap<u32, String> = BTreeMap::new();

    for event in events {
        let decoded = || Event::from_parts(&event.event, &event.data);
        let ms = event.ms;
        match event.event.as_str() {
            names::CLAIMED => {
                if !seen.claimed {
                    let (github_user, machine) = match decoded() {
                        Some(Event::Claimed {
                            machine,
                            github_user,
                        }) => (Some(github_user), Some(machine)),
                        _ => (None, None),
                    };
                    seen.github_user = github_user;
                    seen.machine = machine;
                    seen.claimed_ms = Some(ms);
                }
                seen.claimed = true;
            }
            names::STEP_CHANGED => {
                let Some(Event::StepChanged { step }) = decoded() else {
                    continue;
                };
                let typed = Step::parse(&step);
                reported.step(&typed);
                if typed.asks_for_the_gate() {
                    seen.gate_asked = true;
                }
                match &typed {
                    Step::Approved { at } if seen.approved_at.is_none() => {
                        seen.approved_at = Some(at.clone());
                        seen.approved_by = cause_text(&event.cause, "actor")
                            .filter(|actor| !actor.is_empty())
                            .map(str::to_owned);
                    }
                    Step::DirectorAccepted { run } if seen.director_accepted.is_none() => {
                        seen.director_accepted = Some(run.clone());
                    }
                    Step::GateFailing { attempt, kind } => {
                        failing.insert(*attempt, kind.clone());
                    }
                    Step::ApprovalRechecked => seen.rechecked = true,
                    Step::ApprovalWithdrawn => seen.withdrawn = true,
                    Step::ResumeByComment => seen.resume_by_comment = true,
                    Step::StuckCommenting { above } => {
                        seen.stuck_commenting = Some(above.unwrap_or(0));
                    }
                    Step::StuckStop { decision } => seen.stuck_stop = Some(decision.clone()),
                    Step::StuckDetail { detail } => seen.stuck_detail = Some(detail.clone()),
                    Step::QuestionsCommenting { above } => {
                        let id = match above {
                            None => Some(0),
                            Some(above) => above.parse().ok(),
                        };
                        if id.is_some() {
                            seen.questions_commenting = id;
                        }
                        seen.questions_intent_since_launch = true;
                    }
                    Step::WorkspaceRequested { name } => {
                        seen.workspace_requested = Some(name.clone());
                        seen.workspace = None;
                    }
                    Step::WorkspaceCreated { workspace } => {
                        seen.workspace = Some(workspace.clone());
                    }
                    _ => {}
                }
                if let Step::TurnRead { n } = typed {
                    seen.turn_read = Some(seen.turn_read.map_or(n, |read| read.max(n)));
                    let reminder_sent_for_it =
                        !seen.reminded && seen.reminding.is_some_and(|k| u64::from(k) == n);
                    if !reminder_sent_for_it {
                        worked.turn_read(ms);
                    }
                }
                match placement_step(&typed) {
                    Some(PlacementStep::Round {
                        kind,
                        count,
                        target,
                    }) => {
                        seen.round_workspaces
                            .retain(|held| held.round != (kind, count));
                        round_machines.insert((kind, count), target.to_owned());
                    }
                    Some(PlacementStep::RoundGivenUp { kind, count, .. }) => {
                        seen.round_workspaces
                            .retain(|held| held.round != (kind, count));
                        round_machines.remove(&(kind, count));
                    }
                    _ => {}
                }
                if let Step::RoundWorkspace {
                    kind,
                    k,
                    workspace: Some(id),
                } = &typed
                {
                    let round = (*kind, *k);
                    seen.round_workspaces.retain(|held| held.round != round);
                    seen.round_workspaces.push(RoundWorkspace {
                        workspace: id.clone(),
                        machine: round_machines.get(&round).cloned(),
                        round,
                    });
                }
                if let Step::CommentsUnreadFrom { ms } = typed {
                    let had = seen.comments_unread_from.unwrap_or(ms);
                    seen.comments_unread_from = Some(had.min(ms));
                }
                if typed == Step::ResultLineReminded {
                    seen.reminded = true;
                }
                if let Step::GateResultsCommenting { above } = &typed {
                    seen.gate_commenting = Some(above.unwrap_or(0));
                }
                if let Step::SendIntent { key, count } = &typed {
                    seen.sends.entry(key.clone()).or_default().tried(*count);
                }
                if let Step::SendRefused { key } = &typed
                    && let Some(sent) = seen.sends.get_mut(key)
                {
                    sent.was_refused();
                }
                if let Step::SendTyped { key } = &typed
                    && let Some(sent) = seen.sends.get_mut(key)
                {
                    sent.was_typed();
                }
                if matches!(typed, Step::GateSending { .. } | Step::SendTyped { .. })
                    && working(seen.state)
                {
                    worked.resume(ms);
                }
                if typed == Step::GateResultsPosted {
                    seen.gate_commenting = None;
                    seen.results_posted = true;
                    seen.regating = false;
                    seen.regate_passed = false;
                    seen.regate_sent_back = false;
                }
                if let Step::ResultLineReminding { k } = typed
                    && let Ok(k) = u32::try_from(k)
                {
                    seen.reminding = Some(k);
                    waits.await_run(k, true);
                }
                if let Step::AgentDiedResumed { k } = typed {
                    waits.await_run(k, true);
                }
                let command = cause_text(&event.cause, "command");
                if let Step::ForwardWait { k } = typed {
                    // The same idle marker again is the next send under it.
                    if seen.idle_forward_wait != Some(k) {
                        last_wait_before = waits.last;
                        seen.idle_forward_wait = Some(k);
                        idle_open = Some(BTreeSet::new());
                    }
                    match command {
                        Some(command) => {
                            if let Some(open) = &mut idle_open {
                                open.insert(command.to_owned());
                            }
                        }
                        None => idle_open = None,
                    }
                    waits.await_run(k, true);
                }
                let refusal = matches!(
                    typed,
                    Step::CommentRefused { .. } | Step::BodyEditRefused { .. }
                );
                if let (Some(command), true, Some(open)) = (command, refusal, &mut idle_open) {
                    open.remove(command);
                }
                if let Step::ForwardWaitCancelled { k } = typed
                    && seen.idle_forward_wait == Some(k)
                {
                    if waits.is_forward && waits.after == Some(k) {
                        waits.after = None;
                        waits.is_forward = false;
                    }
                    waits.last = last_wait_before;
                    seen.idle_forward_wait = None;
                }
                if let Step::InterruptionSent { resumes: k } = typed
                    && let Some(interruption) = seen.interruption.take()
                {
                    let this = !interruption.relaunch
                        && !interruption.rate_limited
                        && interruption.resumes == k;
                    seen.interruption = Some(if this {
                        sent_interruption(interruption)
                    } else {
                        interruption
                    });
                }
                if let Step::RateLimitedSent { run_ordinal: k } = typed
                    && let Some(interruption) = seen.interruption.take()
                {
                    let this = interruption.rate_limited && interruption.run_ordinal == Some(k);
                    seen.interruption = Some(if this {
                        sent_interruption(interruption)
                    } else {
                        interruption
                    });
                }
                if let Step::BodyEditForwarded { edited_at } = &typed {
                    seen.body_edits.insert(edited_at.clone());
                    seen.idle_forward_wait = None;
                }
                if let Step::BodyEditDropped { edited_at } = &typed {
                    seen.body_edits.insert(edited_at.clone());
                }
                if let Step::CommentDropped { id } = &typed {
                    seen.dropped.insert(id.clone());
                }
                match &typed {
                    Step::LaunchSending => {
                        seen.launch_sent = true;
                        seen.launch_resumed_from = None;
                        seen.launch_resumed_pr = None;
                        launch_pull_request = None;
                    }
                    Step::LaunchResuming { branch } => {
                        seen.launch_resumed_from = Some(branch.clone());
                        seen.launch_resumed_pr = match launch_pull_request.take() {
                            Some((decided, url)) if decided == *branch => Some(url),
                            _ => None,
                        };
                    }
                    Step::LaunchSendingResumed { branch } => {
                        seen.launch_sent = true;
                        let previous_branch = seen.launch_resumed_from.take();
                        seen.launch_resumed_from = Some(branch.clone());
                        let decided_before = seen.launch_resumed_pr.take();
                        seen.launch_resumed_pr = match launch_pull_request.take() {
                            Some((decided, url)) if decided == *branch => Some(url),
                            _ if previous_branch.as_ref() == Some(branch) => decided_before,
                            _ => None,
                        };
                    }
                    Step::LaunchPullRequest { branch, url } => {
                        launch_pull_request = url.clone().map(|url| (branch.clone(), url));
                    }
                    Step::LaunchBase { branch } => seen.launch_base = Some(branch.clone()),
                    Step::LaunchProvider {
                        provider,
                        model,
                        effort,
                    } => {
                        seen.launch_provider = Some(LaunchedOn {
                            provider: *provider,
                            model: model.clone(),
                            effort: effort.clone(),
                        });
                    }
                    Step::LaunchModel { model } => {
                        seen.launch_model = Some(model.clone());
                        seen.launch_provider = None;
                        seen.launch_base = None;
                        seen.launch_resumed_from = None;
                        seen.launch_resumed_pr = None;
                        launch_pull_request = None;
                    }
                    _ => {}
                }
                if let Some(sending) = sending_of(&typed) {
                    seen.sending = Some(sending);
                }
                if matches!(typed, Step::CiWaiting { .. }) {
                    // An attempt gated in CI waits for its checks: the time is the factory's.
                    worked.hold(ms);
                }
                if matches!(typed, Step::GateQueued { .. }) && working(seen.state) {
                    worked.queue(ms);
                }
                if typed == Step::MachineWaitOver && worked.queue_holds() {
                    match cause_text(&event.cause, "reason") {
                        Some(SESSION_AT_WORK | SESSION_ENDED) => worked.resume(ms),
                        Some(GATE_QUEUE_LEFT) => worked.leave_queue(ms),
                        _ => {}
                    }
                }
                if matches!(
                    typed,
                    Step::GateRequested { .. }
                        | Step::GateSessionRequested { .. }
                        | Step::RulingGateRequested { .. }
                        | Step::ReviewRequested { .. }
                        | Step::ReviewSessionRequested { .. }
                        | Step::CouncilRequested { .. }
                        | Step::GateCreated { .. }
                ) {
                    worked.leave_queue(ms);
                }
                if let Some(waiting) = ci_waiting_of(&typed) {
                    ci_attempts.insert(waiting.attempt);
                }
                match &typed {
                    Step::RulingRequested { k, .. } => {
                        worked.hold(ms);
                        open_rulings.insert(*k);
                    }
                    Step::RulingSecretWaiting { .. } => worked.hold(ms),
                    Step::RulingSecretHeld { k }
                        if !open_rulings.contains(k)
                            && working(seen.state)
                            && worked.since.is_none() =>
                    {
                        worked.since = Some(ms);
                    }
                    Step::RulingSaved { k, .. }
                        if open_rulings.remove(k)
                            && working(seen.state)
                            && worked.since.is_none() =>
                    {
                        worked.since = Some(ms);
                    }
                    Step::RulingGateRequested { attempt, from, .. } => {
                        opened_by.insert(*attempt, *from);
                    }
                    _ => {}
                }
                match &typed {
                    Step::GateSessionRequested { k, .. } => {
                        gate_sessions.insert(*k);
                    }
                    Step::GateSessionStarted { k, .. } if gate_sessions.contains(k) => {
                        if worked.since.is_none() {
                            worked.since = Some(ms);
                        }
                    }
                    Step::GateReceiptPassed { k }
                    | Step::GateReceiptFailed { k }
                    | Step::GateArchiving { k }
                    | Step::GateLeft { k, .. }
                    | Step::GateCouldNotRun { k, .. }
                        if gate_sessions.contains(k) =>
                    {
                        worked.hold(ms)
                    }
                    _ => {}
                }
                if let Some((sha, count)) = passed_of(&typed) {
                    // The wait for the required checks begins: it is the factory's.
                    worked.hold(ms);
                    // The results of this pass are not posted yet, whatever an earlier one's were.
                    seen.results_posted = false;
                    // A read of the checks is about the pass before it: this one's are read afresh.
                    seen.checks_passed = None;
                    seen.checks_passed_read.clear();
                    seen.checks_failed = None;
                    seen.checks_timed_out = None;
                    seen.regate_passed = seen.regating;
                    seen.regate_pass_reassert =
                        cause_text(&event.cause, "reason") != Some(GATE_PASSED_CLEAN);
                    // The step's own cause names the attempt; a ledger from before it did is
                    // read by the last command.
                    let from_cause = event
                        .cause
                        .as_ref()
                        .and_then(|cause| cause_number(cause, "attempt"));
                    let attempt = from_cause.or_else(|| command_run.last().map(|c| c.attempt));
                    if let Some(attempt) = attempt {
                        seen.passed_attempts.insert(attempt);
                        let mut ancestors = Vec::new();
                        let mut cur = attempt;
                        let mut seen_attempts = BTreeSet::from([attempt]);
                        while let Some(&from) = opened_by.get(&cur)
                            && seen_attempts.insert(from)
                        {
                            ancestors.push(from);
                            cur = from;
                        }
                        let (base_sha, lines) = match ancestors
                            .iter()
                            .find_map(|from| passes.get(from))
                        {
                            Some(pass) => (pass.base_sha.clone(), pass.lines.clone()),
                            None => (
                                match &last_checkout {
                                    Some((checked, base)) if *checked == attempt => base.clone(),
                                    _ => String::new(),
                                },
                                command_run
                                    .iter()
                                    .filter(|line| line.attempt == attempt)
                                    .cloned()
                                    .collect(),
                            ),
                        };
                        if let Some((green, read)) = ancestors.iter().find_map(|from| {
                            ci_attempts
                                .contains(from)
                                .then(|| reads.get(from))
                                .flatten()
                                .and_then(|(green, read)| green.as_ref().map(|green| (green, read)))
                        }) {
                            seen.checks_passed = Some(green.clone());
                            seen.checks_passed_read = read.clone();
                        }
                        let record = PassRecord {
                            attempt,
                            sha,
                            base_sha,
                            at_ms: ms,
                            lines,
                            count,
                        };
                        passes.insert(attempt, record.clone());
                        seen.pass = Some(record);
                    }
                }
            }
            names::STATE_CHANGED => {
                let to = match decoded() {
                    Some(Event::StateChanged { to, .. }) => Some(to),
                    _ => None,
                };
                worked.stop(ms);
                // A pull request that was ready and comes back to building starts a new stint:
                // the build before it was ready came within the limit and is not charged again.
                if seen.state == Some(State::PrOpen) && to == Some(State::Building) {
                    worked.ms = 0;
                    worked.periods.clear();
                }
                if matches!(to, Some(State::Triage | State::Building)) {
                    worked.since = Some(ms);
                }
                // First since a feedback relaunch: the issue from report or pass, the PR from pass
                if to == Some(State::PrOpen) && seen.pr_open_since.is_none() {
                    let reached = seen.pass.as_ref().map_or(ms, |pass| pass.at_ms);
                    seen.pr_open_reached_ms = Some(reached);
                    let from = [reported.ms(), seen.comments_unread_from];
                    seen.pr_open_since = Some(from.into_iter().flatten().fold(reached, u64::min));
                }
                seen.state = to;
                seen.relaunch = None;
                seen.relaunch_launched = false;
                seen.regating = false;
                seen.regate_passed = false;
                seen.regate_sent_back = false;
                if to == Some(State::Building) {
                    seen.questions_posted = false;
                    seen.questions_commenting = None;
                    reported.cleared();
                    seen.gate_asked = false;
                    seen.comments_unread_from = None;
                    seen.sent_back_kind = None;
                    // A run that comes back to `building` has no pass: its gate failed again on
                    // a moved base, and the session has to finish a new run for it to be decided.
                    seen.pass = None;
                }
            }
            names::SESSION_LAUNCHED => {
                let (thread_id, worktree, branch, model, resumed_from, base) = match decoded() {
                    Some(Event::SessionLaunched {
                        thread_id,
                        worktree,
                        branch,
                        model_instance,
                        model,
                        model_options,
                        resumed_from,
                        base,
                        ..
                    }) => (
                        Some(thread_id),
                        worktree,
                        branch,
                        model_instance.zip(model).map(|(instance_id, model)| Model {
                            instance_id,
                            model,
                            options: model_options,
                        }),
                        resumed_from,
                        base,
                    ),
                    _ => Default::default(),
                };
                if let Some(id) = thread_id {
                    seen.thread_id = Some(id);
                }
                seen.sends.clear();
                reported.launched();
                seen.turn_read = None;
                seen.questions_intent_since_launch = false;
                seen.worktree = worktree;
                seen.worktree_done = false;
                seen.relaunch_launched = seen.relaunch.is_some();
                seen.feedback_undelivered = None;
                let (resumed_branch, resumed_run) =
                    resumed_from.map(|from| (from.branch, from.run)).unzip();
                seen.resumed_from = resumed_branch;
                seen.resumed_from_run = resumed_run;
                if seen.first_launch.is_none() {
                    seen.first_launch = Some(newest_launch(&seen));
                }
                if let Some(branch) = branch {
                    seen.last_branch = Some(branch);
                }
                if let Some(base) = base {
                    seen.base = Some(base);
                }
                seen.model = model;
                // A resume owed to the old thread is not owed to this one.
                seen.interruption = seen.interruption.take().map(sent_interruption);
                // A new session has run numbers of its own, one reminder, and no stop by hand yet.
                waits = Waits::default();
                seen.idle_forward_wait = None;
                last_wait_before = None;
                seen.reminding = None;
                seen.reminded = false;
                seen.paused = None;
                if working(seen.state) {
                    worked.resume(ms);
                }
            }
            names::WORKTREE_REMOVED | names::WORKTREE_REMOVE_FAILED => seen.worktree_done = true,
            names::STUCK => {
                seen.stuck_ms = Some(ms);
                seen.stuck = Some(match decoded() {
                    Some(Event::Stuck { reason, .. }) => reason,
                    _ => String::new(),
                });
            }
            names::STOP_REQUESTED => seen.stop_requested = true,
            names::COMMENT_FORWARDED => {
                if let Some(Event::CommentForwarded { comment_id }) = decoded() {
                    seen.forwarded.insert(comment_id);
                }
                seen.idle_forward_wait = None;
            }
            names::QUESTIONS_POSTED => {
                seen.questions_cause = cause_text(&event.cause, "reason").map(str::to_owned);
                seen.questions = match decoded() {
                    Some(Event::QuestionsPosted { questions }) => Some(questions),
                    _ => None,
                };
                seen.questions_ms = Some(ms);
                seen.questions_posted = true;
                seen.questions_commenting = None;
            }
            names::PR_OPENED => {
                seen.pr_opened_ms.get_or_insert(ms);
                if let Some(Event::PrOpened { pr, url }) = decoded() {
                    if !seen.opened.contains(&pr) {
                        seen.opened.push(pr);
                    }
                    seen.last_pr = Some(PullRequest { pr, url });
                    reported.opened(ms);
                    seen.gate_asked = false;
                    seen.comments_unread_from = None;
                    // The clock goes on: unlike the runner, a reported pull request does not stop
                    // it. A gate that runs, a wait in the gate queue or a wait for the checks does.
                }
            }
            names::PR_ADOPTED => seen.pr_adopted_ms = Some(ms),
            names::PR_LEFT => {
                if let Some(Event::PrLeft { pr, url }) = decoded() {
                    seen.left.push(PullRequest { pr, url });
                }
            }
            names::PR_READY_OUTSIDE => seen.ready_outside = true,
            names::BRANCH_BOUND => {
                if let Some(Event::BranchBound { branch, .. }) = decoded()
                    && !seen.bound_branches.contains(&branch)
                {
                    seen.bound_branches.push(branch);
                }
            }
            names::SESSION_INTERRUPTED => {
                if resume_interrupted(event) {
                    seen.gate_asked = false;
                }
                let Some(Event::SessionInterrupted {
                    resumes,
                    relaunch,
                    run_ordinal: ordinal,
                    branch,
                    ..
                }) = decoded()
                else {
                    continue;
                };
                if let Some(branch) = &branch {
                    seen.last_branch = Some(branch.clone());
                }
                seen.interruption = Some(Interruption {
                    resumes,
                    relaunch,
                    run_ordinal: ordinal,
                    branch,
                    sent: false,
                    rate_limited: false,
                    model: None,
                });
                // The resume starts a new run: the session is working until one newer than the
                // run that ended has ended. Like a forward's, only a newer run drops the wait.
                if let (false, Some(ordinal)) = (relaunch, ordinal) {
                    waits.await_run(ordinal, true);
                }
                if !relaunch && working(seen.state) {
                    worked.resume(ms);
                }
            }
            names::SESSION_RATE_LIMITED => {
                let Some(Event::SessionRateLimited {
                    run_ordinal: ordinal,
                    branch,
                    resumes,
                    model: moved_to,
                }) = decoded()
                else {
                    continue;
                };
                if let Some(branch) = &branch {
                    seen.last_branch = Some(branch.clone());
                }
                seen.interruption = Some(Interruption {
                    resumes,
                    relaunch: false,
                    run_ordinal: Some(ordinal),
                    branch,
                    sent: false,
                    rate_limited: true,
                    model: moved_to.clone(),
                });
                if let (Some(to), Some(model)) = (moved_to, &mut seen.model) {
                    // The same instance and options, on the model id moved to.
                    model.model = to;
                }
                waits.await_run(ordinal, true);
            }
            names::SESSION_PAUSED => {
                seen.paused = Some(Paused {
                    run_ordinal: match decoded() {
                        Some(Event::SessionPaused { run_ordinal }) => run_ordinal,
                        _ => None,
                    },
                });
            }
            names::GATE_CHECKOUT => {
                seen.gate_checkout_ms = Some(ms);
                seen.gate_asked = true;
                let Some(Event::GateCheckout {
                    attempt, base_sha, ..
                }) = decoded()
                else {
                    continue;
                };
                // A gate runs: the time is the factory's, not the session's.
                worked.hold(ms);
                // A new run of commands begins at its checkout: the attempt is open again.
                seen.passed_attempts.remove(&attempt);
                command_run.clear();
                last_checkout = Some((attempt, base_sha));
            }
            names::GATE_COMMAND => {
                seen.gate_asked = true;
                let Some(Event::GateCommand {
                    attempt,
                    command,
                    exit_code,
                    duration_ms,
                }) = decoded()
                else {
                    continue;
                };
                seen.command_attempts.insert(attempt);
                if !waits.is_forward {
                    waits.after = None;
                }
                command_run.push(CommandLine {
                    attempt,
                    command,
                    exit_code: i64::from(exit_code),
                    duration_ms,
                });
            }
            names::GATE_SENT_BACK => {
                let (attempt, ordinal) = match decoded() {
                    Some(Event::GateSentBack {
                        attempt,
                        run_ordinal,
                    }) => (Some(attempt), Some(run_ordinal)),
                    _ => (None, None),
                };
                seen.sent_back_kind = attempt.and_then(|attempt| failing.get(&attempt).cloned());
                if let Some(attempt) = attempt {
                    seen.sent_back_attempts.insert(attempt);
                    seen.passed_attempts.remove(&attempt);
                }
                seen.regate_sent_back = seen.regating;
                if let Some(ordinal) = ordinal {
                    waits.await_run(ordinal, false);
                }
                // A pass that was sent back is no pass: the session runs again and the head is
                // gated afresh.
                seen.pass = None;
                // The session is at work again: the run is a building run with no pull request
                // reported until the session reports it again, so it is time-limited, watched
                // and read.
                reported.cleared();
                seen.gate_asked = false;
                // The stint the gate paused begins again; a run that is not building waits for
                // its next state change to decide. A clock already running keeps the time it
                // counted.
                if working(seen.state) {
                    worked.stop(ms);
                    worked.since = Some(ms);
                }
            }
            names::GATE_REGATE => {
                let (sha, base_sha, previous, conflict) = match decoded() {
                    Some(Event::GateRegate {
                        sha,
                        base_sha,
                        previous_base_sha,
                        conflict,
                    }) => (sha, base_sha, previous_base_sha, conflict),
                    _ => Default::default(),
                };
                // The pass this re-gate replaces is still the one on record here. With the head
                // where the pass left it, a conflict GitHub reported is the trigger the line
                // names; a line without one was written before a moved base stopped starting a
                // gate, and its trigger is unknown.
                let head_moved = moved_since(
                    seen.pass.as_ref().map_or("", |pass| pass.sha.as_str()),
                    &previous,
                    &sha,
                    &base_sha,
                );
                seen.regate_moved = head_moved.or(if seen.pass.is_none() {
                    None
                } else if conflict {
                    Some(Moved::Conflict)
                } else {
                    Some(Moved::Earlier)
                });
                seen.regating = true;
                seen.regate_passed = false;
                seen.regate_sent_back = false;
            }
            names::CHECKS_READ => {
                let Some(Event::ChecksRead { sha, checks }) = decoded() else {
                    seen.checks_passed = None;
                    seen.checks_passed_read.clear();
                    continue;
                };
                let is = |check: &CheckRead, state: &str| check.state == state;
                seen.checks_passed = read_is_green(&checks).then(|| sha.to_lowercase());
                seen.checks_passed_read = if seen.checks_passed.is_some() {
                    checks
                        .iter()
                        .map(|check| CheckStatus {
                            name: check.name.clone(),
                            state: CheckState::Passed,
                            conclusion: check.conclusion.clone().unwrap_or_default(),
                            url: check.url.clone(),
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let attempt = event
                    .cause
                    .as_ref()
                    .and_then(|cause| cause_number(cause, "attempt"));
                if let Some(attempt) = attempt {
                    reads.insert(
                        attempt,
                        (seen.checks_passed.clone(), seen.checks_passed_read.clone()),
                    );
                }
                let failed: Vec<CheckStatus> = checks
                    .iter()
                    .filter(|check| is(check, "failed"))
                    .map(|check| CheckStatus {
                        name: check.name.clone(),
                        state: CheckState::Failed,
                        // The line records no result or link.
                        conclusion: String::new(),
                        url: None,
                    })
                    .collect();
                if !failed.is_empty() {
                    seen.checks_failed = Some(ChecksFailed {
                        sha: sha.to_lowercase(),
                        attempt,
                        failed,
                    });
                } else if cause_text(&event.cause, "reason") == Some(CHECKS_TIMED_OUT) {
                    seen.checks_timed_out = Some(ChecksTimedOut {
                        sha: sha.to_lowercase(),
                        attempt,
                        missing: checks.iter().any(|check| is(check, "missing")),
                    });
                }
            }
            names::REGATE_RELAUNCHING => {
                let Some(Event::RegateRelaunching {
                    attempt,
                    branch,
                    message,
                }) = decoded()
                else {
                    continue;
                };
                // Its own `gate-sending <attempt> 0`: the new session has no run yet.
                seen.sending = Some(Sending {
                    attempt,
                    run_ordinal: 0,
                });
                seen.relaunch_launched = false;
                seen.relaunch = Some(Relaunch {
                    fixes: Fixes::Regate { attempt },
                    branch,
                    message,
                });
            }
            // No `gate-sending`: it is no gate attempt, and no re-gate. Read only so that a
            // feedback relaunch that is decided and not committed is never gated meanwhile.
            names::FEEDBACK_RELAUNCHING => {
                let Some(Event::FeedbackRelaunching {
                    n,
                    branch,
                    items,
                    left,
                    message,
                }) = decoded()
                else {
                    continue;
                };
                seen.relaunch_launched = false;
                seen.relaunch = Some(Relaunch {
                    fixes: Fixes::Feedback { n },
                    branch,
                    message,
                });
                let undelivered_since = seen.feedback_undelivered.take().map(|u| u.since_ms);
                let read_from = [
                    seen.feedback_left_since,
                    seen.pr_open_since,
                    undelivered_since,
                ]
                .into_iter()
                .flatten()
                .min();
                seen.feedback_left_since = read_from.filter(|_| !left.is_empty());
                seen.feedback_undelivered = read_from.map(|since_ms| FeedbackUndelivered {
                    items: items.clone(),
                    since_ms,
                });
                seen.feedback_left = left;
                seen.pr_open_since = None;
                seen.pr_open_reached_ms = None;
                seen.feedback_last_items = items.len();
                seen.feedback_sent.extend(items);
                seen.feedback_relaunches = seen.feedback_relaunches.max(n);
            }
            names::FEEDBACK_LEFT => {
                if let Some(Event::FeedbackLeft { items, since_ms }) = decoded() {
                    seen.feedback_left = items;
                    seen.feedback_left_since = Some(since_ms);
                }
            }
            names::FEEDBACK_FORWARDING => {
                if let Some(Event::FeedbackForwarding { items, .. }) = decoded() {
                    seen.feedback_sent.extend(items);
                }
            }
            names::GATE_CLEANUP_FAILED => {
                if let Some(Event::GateCleanupFailed { dir, .. }) = decoded() {
                    seen.cleanup_failed.insert(dir);
                }
            }
            names::FINISHED => {
                seen.finished = true;
                worked.since = None;
            }
            _ => {}
        }
    }
    seen.pr_reported = reported.ms().is_some();
    seen.pr_reported_ms = reported.ms();
    seen.waiting_after = waits.after;
    seen.last_wait = waits.last;
    seen.refused_forward_wait = match (seen.idle_forward_wait, &idle_open) {
        (Some(k), Some(open)) if open.is_empty() => Some(k),
        _ => None,
    };
    seen.gate_queue_holds = worked.queue_holds();
    seen.worked_ms = worked.ms;
    seen.worked_periods = worked.periods;
    seen.working_since = worked.since;
    seen.claim_moved = super::resume::moved_to(events)
        .0
        .map(|machine| machine.to_string());
    seen.current = current_of(events, &seen);
    seen
}

/// The number of the gate attempt to make now: one more than the attempts so far, except that an
/// attempt with commands in the ledger that was never sent back and never passed died half way,
/// and is made again under the same number. A passed attempt is closed.
pub fn next_gate_attempt(seen: &Seen) -> u32 {
    let all: BTreeSet<u32> = seen
        .command_attempts
        .union(&seen.sent_back_attempts)
        .copied()
        .collect();
    if let Some(&last) = all.last()
        && seen.command_attempts.contains(&last)
        && !seen.sent_back_attempts.contains(&last)
        && !seen.passed_attempts.contains(&last)
    {
        return last;
    }
    u32::try_from(all.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
}

/// How many attempts, `attempt` included, there have been since the last pass before it: the
/// attempts the retry budget counts.
pub fn attempts_since_pass(seen: &Seen, attempt: u32) -> u32 {
    let last_pass = seen
        .passed_attempts
        .iter()
        .copied()
        .filter(|passed| *passed < attempt)
        .max()
        .unwrap_or(0);
    attempt - last_pass
}

/// Every branch and pull request any line of a run's ledger names as its work, not only the
/// newest: a launch (its branch and resumed-from branch), a planned resume, a stuck line, an
/// interruption, a relaunch, a bound branch, and a pull request opened, left or adopted.
pub fn run_names(events: &[RunEvent], seen: &Seen) -> RunNames {
    let mut names = RunNames::default();
    // A planned resume is a step, not a line of its own.
    names.branches.extend(seen.launch_resumed_from.clone());
    for event in events {
        let Some(decoded) = Event::from_parts(&event.event, &event.data) else {
            continue;
        };
        let branch = match decoded {
            Event::SessionLaunched {
                branch,
                resumed_from,
                ..
            } => {
                names.branches.extend(resumed_from.map(|from| from.branch));
                branch
            }
            Event::Stuck { branch, .. }
            | Event::SessionInterrupted { branch, .. }
            | Event::SessionRateLimited { branch, .. } => branch,
            Event::BranchBound { pr, branch } | Event::PrAdopted { pr, branch, .. } => {
                names.prs.insert(pr);
                Some(branch)
            }
            Event::RegateRelaunching { branch, .. } | Event::FeedbackRelaunching { branch, .. } => {
                Some(branch)
            }
            Event::PrOpened { pr, .. } | Event::PrLeft { pr, .. } => {
                names.prs.insert(pr);
                None
            }
            _ => None,
        };
        names.branches.extend(branch);
    }
    names
}

// ----- the readers the run steps share -----

/// The text of a `step_changed` event.
pub(in crate::factory) fn step_text(event: &RunEvent) -> Option<String> {
    if event.event != names::STEP_CHANGED {
        return None;
    }
    match Event::from_parts(&event.event, &event.data)? {
        Event::StepChanged { step } => Some(step),
        _ => None,
    }
}

pub(super) fn resume_interrupted(event: &RunEvent) -> bool {
    event.event == names::SESSION_INTERRUPTED
        && !matches!(
            Event::from_parts(&event.event, &event.data),
            Some(Event::SessionInterrupted { relaunch: true, .. })
        )
}

/// One placement step of a run: a step that puts the run on a machine or gives that machine up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlacementStep<'a> {
    /// `claim-moved <machine>`: the claim moved to the machine.
    ClaimMoved(&'a str),
    /// `claim-moved-given-up <machine>`: the machine the claim moved to was given up.
    ClaimGivenUp(&'a str),
    /// `resume-machine <k> <target>` or `feedback-machine <n> <target>`: a round picked a machine.
    Round {
        kind: RoundKind,
        /// The round's count.
        count: u32,
        /// What follows the count: the machine's id, as written.
        target: &'a str,
    },
    /// `resume-machine-given-up <k> <target>` or `feedback-machine-given-up <n> <target>`: a
    /// round gave up the machine it picked.
    RoundGivenUp {
        kind: RoundKind,
        /// The round's count.
        count: u32,
        /// What follows the count: the machine's id, as written.
        target: &'a str,
    },
}

/// The placement step `step` is, or `None` for any other step.
pub(super) fn placement_step(step: &Step) -> Option<PlacementStep<'_>> {
    match step {
        Step::ClaimMoved { machine } => Some(PlacementStep::ClaimMoved(machine)),
        Step::ClaimMovedGivenUp { machine } => Some(PlacementStep::ClaimGivenUp(machine)),
        Step::RoundMachine { kind, k, machine } => Some(PlacementStep::Round {
            kind: *kind,
            count: *k,
            target: machine.as_deref().unwrap_or_default(),
        }),
        Step::RoundMachineGivenUp { kind, k, machine } => Some(PlacementStep::RoundGivenUp {
            kind: *kind,
            count: *k,
            target: machine.as_deref().unwrap_or_default(),
        }),
        _ => None,
    }
}

/// What a run's events record of its placements, in the order they were read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// How many placements: the claim, each machine the claim moved to, and each machine a
    /// resume or a feedback round picked.
    pub(crate) count: usize,
    /// Whether the newest placement was given up before its session started.
    pub(crate) given_up: bool,
    /// The newest placement's machine while it waits for its session (neither given up nor
    /// followed by a launch), with whether it is the claim's; `None` for none.
    pub(crate) waiting: Option<(MachineId, bool)>,
}

/// The [`Placement`] of `events`: the newest placement step decides, a give-up means no machine,
/// and a launched session means none is waiting. A placement whose target is not a machine id
/// still counts, but names no machine.
pub(crate) fn read_placement(events: &[RunEvent]) -> Placement {
    let mut placement = Placement::default();
    for event in events {
        let (waiting, claim) = match event.event.as_str() {
            names::SESSION_LAUNCHED => {
                placement.given_up = false;
                placement.waiting = None;
                continue;
            }
            names::CLAIMED => {
                let machine = match Event::from_parts(&event.event, &event.data) {
                    Some(Event::Claimed { machine, .. }) => parse_machine(&machine),
                    _ => None,
                };
                (machine, true)
            }
            _ => match step_text(event)
                .as_deref()
                .map(Step::parse)
                .as_ref()
                .and_then(placement_step)
            {
                Some(PlacementStep::ClaimMoved(target)) => (parse_machine(target), true),
                Some(PlacementStep::Round { target, .. }) => (parse_machine(target), false),
                Some(PlacementStep::ClaimGivenUp(_) | PlacementStep::RoundGivenUp { .. }) => {
                    placement.given_up = true;
                    placement.waiting = None;
                    continue;
                }
                None => continue,
            },
        };
        placement.count += 1;
        placement.given_up = false;
        placement.waiting = waiting.map(|id| (id, claim));
    }
    placement
}

/// A machine id as the ledger writes one.
pub(in crate::factory) fn parse_machine(text: &str) -> Option<MachineId> {
    uuid::Uuid::parse_str(text).ok().map(MachineId)
}

/// The session a run's progress says it launched last.
pub(crate) fn session_of(seen: &Seen) -> Option<SessionId> {
    seen.thread_id
        .as_deref()
        .and_then(|s| s.parse().ok().map(SessionId))
}

/// The workspaces a run's progress names, oldest first: the build workspace, then each resume and
/// feedback round's, none twice.
pub(crate) fn workspaces_of(run: &RunId, seen: &Seen) -> Vec<WorkspaceId> {
    let build = built_workspace(seen).or_else(|| {
        let first = seen.first_launch.as_ref()?;
        kept_at(run, seen, first)
    });
    with_rounds(build, seen)
}

fn built_workspace(seen: &Seen) -> Option<WorkspaceId> {
    seen.workspace.as_deref()?.parse().ok().map(WorkspaceId)
}

fn with_rounds(build: Option<WorkspaceId>, seen: &Seen) -> Vec<WorkspaceId> {
    let mut listed: Vec<WorkspaceId> = build.into_iter().collect();
    for round in &seen.round_workspaces {
        if let Some(id) = round.workspace.parse().ok().map(WorkspaceId)
            && !listed.contains(&id)
        {
            listed.push(id);
        }
    }
    listed
}

/// The machine its newest round named, when that round's workspace is the newest listed.
pub(crate) fn newest_round_machine(seen: &Seen) -> Option<MachineId> {
    let build = built_workspace(seen);
    let newest = with_rounds(build, seen).pop();
    seen.round_workspaces
        .iter()
        .rev()
        .find(|round| round.workspace.parse().ok().map(WorkspaceId) == newest)
        .filter(|_| build != newest)
        .and_then(|round| round.machine.as_deref().and_then(parse_machine))
}

/// The machine of a run's newest placed session or workspace, as the ledger writes it (a
/// machine id, or the kind of a host): the machine its newest round named, when that round's
/// workspace is the newest listed; else the machine its claim moved to; else the claim's. A
/// resume or a moved claim whose setup has not started a session yet is named by the machine it
/// was placed on, the one whose setup is to look at.
pub(crate) fn run_machine(seen: &Seen) -> Option<String> {
    Some(match ledger_machine(seen)? {
        LedgerMachine::Round(machine) => machine.to_string(),
        LedgerMachine::Written(text) => text.to_owned(),
    })
}

pub(super) fn workspace_machine(seen: &Seen, workspace: WorkspaceId) -> Option<MachineId> {
    seen.round_workspaces
        .iter()
        .rev()
        .find(|round| round.workspace.parse().ok().map(WorkspaceId) == Some(workspace))
        .and_then(|round| round.machine.as_deref().and_then(parse_machine))
        .or_else(|| {
            seen.claim_moved
                .as_deref()
                .or(seen.machine.as_deref())
                .and_then(parse_machine)
        })
}

enum LedgerMachine<'a> {
    Round(MachineId),
    Written(&'a str),
}

fn ledger_machine(seen: &Seen) -> Option<LedgerMachine<'_>> {
    newest_round_machine(seen)
        .map(LedgerMachine::Round)
        .or_else(|| {
            seen.claim_moved
                .as_deref()
                .or(seen.machine.as_deref())
                .map(LedgerMachine::Written)
        })
}

/// The machine a stuck run's comment and attention item name: [`run_machine`], for a run that
/// placed a session; `None` for one that placed none.
pub(crate) fn stuck_machine(seen: &Seen) -> Option<Target> {
    session_of(seen)?;
    match ledger_machine(seen)? {
        LedgerMachine::Round(machine) => Some(Target::Machine(machine)),
        LedgerMachine::Written(text) => text.parse().ok(),
    }
}

pub(super) fn highest_resumes(events: &[RunEvent]) -> u32 {
    highest(events, names::SESSION_INTERRUPTED, |event| match event {
        Event::SessionInterrupted { resumes, .. } => Some(resumes),
        _ => None,
    })
}

pub(super) fn highest_feedback_round(events: &[RunEvent]) -> u32 {
    highest(events, names::FEEDBACK_RELAUNCHING, |event| match event {
        Event::FeedbackRelaunching { n, .. } => Some(n),
        _ => None,
    })
}

/// The highest number `count` reads from the `name` lines of `events` that decode, 0 for none.
fn highest(events: &[RunEvent], name: &str, count: impl Fn(Event) -> Option<u32>) -> u32 {
    events
        .iter()
        .filter(|line| line.event == name)
        .filter_map(|line| count(Event::from_parts(&line.event, &line.data)?))
        .max()
        .unwrap_or(0)
}

const FACTORY_WORKSPACE: &str = "fac/";

pub(crate) fn release_manager_name() -> String {
    format!("{FACTORY_WORKSPACE}release-manager")
}

pub(crate) fn is_a_persons(workspace: &Workspace) -> bool {
    workspace.name == release_manager_name() && !workspace.branch.is_empty()
}

pub(crate) fn shown_name(workspace: &Workspace) -> &str {
    if workspace.name == release_manager_name() && !is_a_persons(workspace) {
        "Release Manager"
    } else {
        &workspace.name
    }
}

/// The build workspace's name: `fac/<N>-<attempt>`.
pub(crate) fn build_name(run: &RunId) -> String {
    format!("{FACTORY_WORKSPACE}{}-{}", run.issue(), run.attempt())
}

pub(crate) fn names_a_factory_workspace(name: &str) -> bool {
    name.starts_with(FACTORY_WORKSPACE)
}

pub(crate) fn run_of_build_name(repo: &str, name: &str) -> Option<RunId> {
    let (issue, attempt) = name.strip_prefix(FACTORY_WORKSPACE)?.rsplit_once('-')?;
    let run = RunId::new(repo, issue.parse().ok()?, attempt.parse().ok()?).ok()?;
    (build_name(&run) == name).then_some(run)
}

pub(crate) fn resumed_in_place(run: &RunId, seen: &Seen) -> Option<RunId> {
    in_place_at(run, seen, &newest_launch(seen))
}

fn newest_launch(seen: &Seen) -> Launched {
    Launched {
        worktree: seen.worktree.clone(),
        resumed_from_run: seen.resumed_from_run.clone(),
    }
}

fn in_place_at(run: &RunId, seen: &Seen, launch: &Launched) -> Option<RunId> {
    if launch.worktree.is_none() || seen.workspace.is_some() || seen.workspace_requested.is_some() {
        return None;
    }
    let from = launch.resumed_from_run.as_deref()?.parse::<RunId>().ok()?;
    (from.repo() == run.repo() && from.issue() == run.issue() && from.attempt() < run.attempt())
        .then_some(from)
}

pub(super) fn kept_workspace(run: &RunId, seen: &Seen) -> Option<WorkspaceId> {
    kept_at(run, seen, &newest_launch(seen))
}

fn kept_at(run: &RunId, seen: &Seen, launch: &Launched) -> Option<WorkspaceId> {
    in_place_at(run, seen, launch)?;
    launch.worktree.as_deref()?.parse().ok().map(WorkspaceId)
}

pub(super) fn launched_workspace(seen: &Seen) -> Option<WorkspaceId> {
    seen.worktree.as_deref()?.parse().ok().map(WorkspaceId)
}

pub(super) fn build_workspaces<'a>(
    view: &'a dyn FleetView,
    project: ProjectId,
    run: &RunId,
    seen: &Seen,
) -> Vec<&'a Record<Workspace>> {
    match kept_workspace(run, seen) {
        Some(kept) => view.workspace(kept).into_iter().collect(),
        None => view.workspaces_named(project, &build_name(run)),
    }
}

/// The k-th resume workspace's name: `fac/<N>-<attempt>-r<k>`.
pub(crate) fn resume_name(run: &RunId, k: u32) -> String {
    format!("{}-r{k}", build_name(run))
}

/// The name of feedback round `n`'s workspace: `fac/<N>-<attempt>-f<n>`.
pub(crate) fn feedback_name(run: &RunId, n: u32) -> String {
    format!("{}-f{n}", build_name(run))
}

/// How long a machine is unreachable before what it holds is given up on: 15 minutes, on the
/// sleep-counting clock that [`FleetView::unreachable_for`] reads.
///
/// [`FleetView::unreachable_for`]: crate::factory::worker::FleetView::unreachable_for
pub const UNREACHABLE_FOR: Duration = Duration::from_secs(15 * 60);

pub(super) fn is_lost(unreachable_for: Duration) -> bool {
    unreachable_for >= UNREACHABLE_FOR
}

/// A workspace of a run that the fleet shows.
#[derive(Clone, Debug)]
pub(super) struct Live {
    pub id: WorkspaceId,
    pub machine: MachineId,
    /// A gate's workspace: its machine is given up on sooner.
    pub gate: bool,
}

impl Live {
    /// Whether its machine has been unreachable for as long as the factory waits for it.
    pub fn gone(&self, ctx: &RunContext<'_>) -> bool {
        let away = ctx.view.unreachable_for(Target::Machine(self.machine));
        if self.gate {
            gate::is_gone(away)
        } else {
            is_lost(away)
        }
    }
}

pub(super) fn live_workspaces(ctx: &RunContext<'_>, run: &RunId, events: &[RunEvent]) -> Vec<Live> {
    let gates = events
        .iter()
        .filter_map(step_text)
        .filter_map(|step| match Step::parse(&step) {
            Step::GateRequested { k, .. }
            | Step::GateSessionRequested { k, .. }
            | Step::ReviewRequested { k, .. }
            | Step::RulingGateRequested { k, .. } => Some(k),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let rulings = events
        .iter()
        .filter_map(step_text)
        .filter_map(|step| match Step::parse(&step) {
            Step::RulingRequested { k, .. } => Some(k),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let mut named: Vec<(String, bool)> = (1..=highest_resumes(events).saturating_add(1))
        .map(|k| (resume_name(run, k), false))
        .collect();
    named.extend(
        (1..=highest_feedback_round(events).saturating_add(1))
            .map(|k| (feedback_name(run, k), false)),
    );
    named.extend((1..=gates.saturating_add(1)).map(|k| (gate::name(run, k), true)));
    named.extend((1..=gates.saturating_add(1)).map(|k| (gate::review_name(run, k), true)));
    named.extend((1..=rulings).map(|k| (gate::arbiter_name(run, k), true)));
    let build = build_workspaces(ctx.view, ctx.project.id, run, &read_progress(events));
    let others = named.iter().flat_map(|(name, is_gate)| {
        ctx.view
            .workspaces_named(ctx.project.id, name)
            .into_iter()
            .map(|record| (record, *is_gate))
    });
    let mut found: Vec<Live> = Vec::new();
    for (record, gate) in build
        .into_iter()
        .map(|record| (record, false))
        .chain(others)
    {
        if found.iter().all(|live| live.id != record.body.id) {
            found.push(Live {
                id: record.body.id,
                machine: record.owner,
                gate,
            });
        }
    }
    found
}

/// Why the issue text no longer stands for a building run, as the code and the public reason, or
/// `None`. A run with no `approved` step fails closed without a read; otherwise every rename and
/// body edit since the approval must be an instructor's. A history that cannot be judged counts
/// as changed; a failed read is an error, never an answer.
pub(super) fn text_stop(
    ctx: &RunContext<'_>,
    issue: u64,
    seen: &Seen,
) -> Result<TextAnswer, RunError> {
    let Some(approved_at) = &seen.approved_at else {
        return Ok(Some((StuckCode::ApprovalUnconfirmed, CANNOT_CONFIRM)));
    };
    let check = ctx.tracker()?.text_check(
        ctx.repo(),
        issue,
        approved_at,
        &ctx.config.instructors,
        &known_apps(ctx, seen)?,
    )?;
    Ok(match check {
        TextCheck::Unchanged => None,
        TextCheck::Changed => Some((StuckCode::TextChangedDuringBuild, CHANGED_DURING_BUILD)),
        TextCheck::Unjudged => Some((StuckCode::EditsUnverifiable, CANNOT_VERIFY_DURING_BUILD)),
    })
}

/// [`text_stop`] for a building run's watch, read again only when the issue's `updatedAt` in
/// the pass's snapshot has moved since the last read, or when [`RUN_READS_BACKSTOP`](super::RUN_READS_BACKSTOP) has passed; otherwise the
/// last answer. An issue the snapshot does not hold, and a context with no snapshot, are read
/// every time, as is a run with no approval (which needs no read).
pub(super) fn watched_text_stop(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<TextAnswer, RunError> {
    let issue = run.issue();
    // A run's approval is its first, so it never changes under a kept answer.
    let (Some(_), Some(snapped)) = (&seen.approved_at, ctx.snapped(issue)) else {
        return text_stop(ctx, issue, seen);
    };
    let updated_at = snapped.updated_at.clone();
    let now = ctx.clock.now();
    if let Some(kept) = ctx.reads().text_stop(run, &updated_at, now) {
        return Ok(kept);
    }
    let answer = text_stop(ctx, issue, seen)?;
    ctx.reads()
        .keep_text_stop(run, &updated_at, now, answer.clone());
    Ok(answer)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::ids::MachineId;
    use serde_json::{Value, json};

    use super::*;
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::read::events;
    use crate::factory::ledger::testing::{
        T0, ledger, open_store, put, run as run_of, scripted, test_cause,
    };

    const MINUTE: u64 = 60_000;

    #[test]
    fn a_launched_run_whose_ledger_machine_is_no_target_names_no_stuck_machine() {
        let seen = Seen {
            thread_id: Some(SessionId::random().to_string()),
            machine: Some("kubernetes".into()),
            ..Seen::default()
        };
        assert!(session_of(&seen).is_some());
        assert_eq!(stuck_machine(&seen), None);
    }

    /// One event of a run as a test writes it: what the runner's tests call an `Entry`.
    #[derive(Clone)]
    struct Line {
        ms: u64,
        event: String,
        data: Value,
        cause: Option<Value>,
    }

    fn line(ms: u64, event: &str, data: Value) -> Line {
        Line {
            ms,
            event: event.into(),
            data,
            cause: None,
        }
    }

    fn with_cause(mut line: Line, cause: Value) -> Line {
        line.cause = Some(cause);
        line
    }

    fn step(ms: u64, text: &str) -> Line {
        line(ms, "step_changed", json!({ "step": text }))
    }

    fn moved(ms: u64, from: &str, to: &str) -> Line {
        line(ms, "state_changed", json!({ "from": from, "to": to }))
    }

    fn launched(ms: u64) -> Line {
        line(
            ms,
            "session_launched",
            json!({
                "thread_id": "thread-1",
                "worktree": "/t3/wt",
                "branch": "t3code/abc",
                "model_instance": null,
                "model": null,
                "resumed_from": null,
            }),
        )
    }

    /// The lines as the ledger holds them: each stored under the next version of one writer, so
    /// they are read back in the order given, whatever their `ms`.
    fn read_lines(lines: &[Line]) -> Vec<RunEvent> {
        let (_dir, store) = open_store();
        let owner = MachineId::random();
        let id = run_of(8);
        for (version, line) in (1..).zip(lines) {
            put(
                &store,
                owner,
                version,
                &id,
                1,
                line.ms,
                &line.event,
                line.data.clone(),
                line.cause.clone(),
            );
        }
        events(&store.lock().unwrap(), &id).unwrap()
    }

    /// The runner's `readProgress` of the lines.
    fn seen_of(lines: &[Line]) -> Seen {
        read_progress(&read_lines(lines))
    }

    fn plus(base: &[Line], more: Vec<Line>) -> Vec<Line> {
        [base, &more].concat()
    }

    mod a_build_name_read_back {
        use super::*;

        const REPO: &str = "rawphp/softfac";

        #[test]
        fn is_the_run_it_was_made_from() {
            let run = RunId::new(REPO, 1304, 3).unwrap();
            assert_eq!(run_of_build_name(REPO, &build_name(&run)), Some(run));
        }

        #[test]
        fn is_no_run_when_the_name_is_not_a_builds() {
            for name in [
                "8-1",
                "fac/8",
                "fac/8-",
                "fac/-1",
                "fac/8-1-s2",
                "fac/08-1",
                "my-8-1",
                "",
            ] {
                assert_eq!(run_of_build_name(REPO, name), None, "{name}");
            }
        }

        #[test]
        fn a_factory_workspace_is_any_name_a_run_gives_one() {
            let run = RunId::new(REPO, 8, 1).unwrap();
            for name in [
                build_name(&run),
                resume_name(&run, 1),
                feedback_name(&run, 2),
            ] {
                assert!(names_a_factory_workspace(&name), "{name}");
            }
            assert!(!names_a_factory_workspace("my-branch"));
        }
    }

    mod the_pull_request {
        use super::*;

        const URL: &str = "https://github.com/rawphp/softfac/pull/12";

        #[test]
        fn keeps_every_pull_request_the_run_reported_and_the_newest_one_with_its_url() {
            let seen = seen_of(&[
                line(
                    1,
                    "pr_opened",
                    json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                ),
                line(
                    2,
                    "pr_opened",
                    json!({"pr": 14, "url": "https://github.com/rawphp/softfac/pull/14"}),
                ),
            ]);
            assert_eq!(seen.opened, [12, 14]);
            assert_eq!(
                seen.last_pr,
                Some(PullRequest {
                    pr: 14,
                    url: "https://github.com/rawphp/softfac/pull/14".into()
                })
            );
        }

        #[test]
        fn has_none_before_the_first() {
            let seen = seen_of(&[]);
            assert_eq!(seen.opened, Vec::<u64>::new());
            assert_eq!(seen.last_pr, None);
            assert!(!seen.pr_reported);
        }

        #[test]
        fn keeps_a_pull_request_a_stopping_session_left_apart_from_the_ones_the_run_reported() {
            // A `pr_left` line is written by a stuck exit, for the next attempt to continue: the
            // session did not report it for the gate, so the run still holds its slot and its
            // time limit.
            let seen = seen_of(&[line(1, "pr_left", json!({"pr": 12, "url": URL}))]);
            assert_eq!(
                seen.left,
                [PullRequest {
                    pr: 12,
                    url: URL.into()
                }]
            );
            assert_eq!(seen.opened, Vec::<u64>::new());
            assert_eq!(seen.last_pr, None);
            assert!(!seen.pr_reported);
        }

        #[test]
        fn reports_a_pull_request_the_session_reports_after_a_stuck_exit_recorded_it_as_left() {
            let seen = seen_of(&[
                line(1, "pr_left", json!({"pr": 12, "url": URL})),
                line(2, "pr_opened", json!({"pr": 12, "url": URL})),
            ]);
            assert_eq!(seen.opened, [12]);
            assert_eq!(
                seen.last_pr,
                Some(PullRequest {
                    pr: 12,
                    url: URL.into()
                })
            );
            assert!(seen.pr_reported);
        }

        #[test]
        fn keeps_a_pull_request_reported_again_after_a_send_back_once_and_reported() {
            let seen = seen_of(&[
                line(1, "pr_opened", json!({"pr": 12, "url": URL})),
                line(2, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
                line(3, "pr_opened", json!({"pr": 12, "url": URL})),
            ]);
            assert_eq!(seen.opened, [12]);
            assert!(seen.pr_reported);
        }

        fn reported_at(ms: u64) -> Line {
            line(ms, "pr_opened", json!({"pr": 12, "url": URL}))
        }

        #[test]
        fn is_not_reported_from_the_intent_of_a_forward_until_the_session_reports_again() {
            let intent = "send-intent forward-comment 101 1";
            let typed = "send-typed forward-comment 101";
            let mut lines = vec![reported_at(1), step(2, intent)];
            assert!(!seen_of(&lines).pr_reported);
            assert_eq!(seen_of(&lines).pr_reported_ms, None);
            lines.push(step(3, typed));
            assert!(!seen_of(&lines).pr_reported);
            lines.push(reported_at(4));
            assert!(seen_of(&lines).pr_reported);
            assert_eq!(seen_of(&lines).pr_reported_ms, Some(4));
        }

        #[test]
        fn is_reported_again_as_it_was_when_every_try_of_the_forward_was_refused() {
            let intent = "send-intent forward-comment 101 1";
            let refused = "send-refused forward-comment 101";
            let seen = seen_of(&[
                reported_at(1),
                step(2, intent),
                step(3, intent),
                step(4, refused),
                step(5, refused),
            ]);
            assert!(seen.pr_reported);
            assert_eq!(seen.pr_reported_ms, Some(1));
            assert!(
                !seen_of(&[
                    reported_at(1),
                    step(2, intent),
                    step(3, intent),
                    step(4, refused)
                ])
                .pr_reported
            );
        }

        #[test]
        fn is_reported_again_by_a_turn_read_with_nothing_recorded_since_the_forward() {
            let forwarded = vec![
                reported_at(1),
                step(2, "send-intent forward-comment 101 1"),
                step(3, "send-typed forward-comment 101"),
                line(4, "comment_forwarded", json!({"comment_id": "101"})),
            ];
            let read = seen_of(&plus(&forwarded, vec![step(5, "turn-read 2")]));
            assert!(read.pr_reported);
            assert_eq!(read.pr_reported_ms, Some(1));
        }

        #[test]
        fn is_reported_again_by_a_turn_read_right_after_a_forwarded_body_edit() {
            let edit = "body-edit-forwarded 2026-07-29T10:00:00Z";
            let read = seen_of(&[
                reported_at(1),
                step(2, &format!("send-intent forward-{edit} 1")),
                step(3, &format!("send-typed forward-{edit}")),
                step(4, edit),
                step(5, "turn-read 2"),
            ]);
            assert!(read.pr_reported);
            assert_eq!(read.pr_reported_ms, Some(1));
        }

        #[test]
        fn is_not_reported_by_a_refusal_of_a_send_to_the_session_before_the_newest() {
            let taken_back = vec![
                reported_at(1),
                step(2, "send-intent forward-comment 101 1"),
                launched(3),
            ];
            let refused = step(4, "send-refused forward-comment 101");
            let seen = seen_of(&plus(&taken_back, vec![refused]));
            assert!(!seen.pr_reported);
            assert!(seen.sends.is_empty());
        }

        #[test]
        fn is_not_reported_by_a_refusal_after_one_a_try_already_had() {
            let seen = seen_of(&[
                reported_at(1),
                step(2, "send-intent forward-comment 101 1"),
                step(3, "send-intent forward-comment 101 1"),
                step(4, "send-refused forward-comment 101"),
            ]);
            assert!(!seen.pr_reported);
            assert!(seen.sends["forward-comment 101"].may_have_typed());
        }

        #[test]
        fn is_not_reported_by_a_turn_read_whose_answer_the_session_was_asked_for_again() {
            for asked in [
                "result-line-reminding 2",
                "server-error-retry 1 3 2",
                "send-intent forward-comment 102 2",
            ] {
                let seen = seen_of(&[
                    reported_at(1),
                    step(2, "send-intent forward-comment 101 1"),
                    step(3, "send-typed forward-comment 101"),
                    step(4, asked),
                    step(5, "turn-read 2"),
                ]);
                assert!(!seen.pr_reported, "{asked}");
            }
        }

        #[test]
        fn stays_reported_over_a_send_that_forwards_nothing() {
            let seen = seen_of(&[reported_at(1), step(2, "send-intent nudge-1 1")]);
            assert!(seen.pr_reported);
        }

        #[test]
        fn has_its_gate_asked_for_from_the_first_wait_until_the_session_works_again() {
            assert!(!seen_of(&[reported_at(1)]).gate_asked);
            for asked in [
                "gate-queued 1 gate 1000",
                "gate-waiting 1",
                "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
                "checks-waiting 1 1000",
                "gate-could-not-run 1 1 5 - disk full",
                "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
                "gate-session-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
                "review-session-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b02",
            ] {
                assert!(
                    seen_of(&[reported_at(1), step(2, asked)]).gate_asked,
                    "{asked}"
                );
            }
            let queued = vec![reported_at(1), step(2, "gate-queued 1 gate 1000")];
            for again in [
                line(3, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
                reported_at(3),
                moved(3, "pr-open", "building"),
                line(
                    3,
                    "session_interrupted",
                    json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": false, "ended_in_pass": 0}),
                ),
            ] {
                assert!(
                    !seen_of(&plus(&queued, vec![again.clone()])).gate_asked,
                    "{}",
                    again.event
                );
            }
        }

        #[test]
        fn is_reported_from_pr_opened_until_the_run_is_building_again() {
            let opened = line(1, "pr_opened", json!({"pr": 12, "url": URL}));
            assert!(seen_of(std::slice::from_ref(&opened)).pr_reported);
            assert!(seen_of(&[opened.clone(), moved(2, "building", "pr-open")]).pr_reported);
            assert!(
                !seen_of(&[
                    opened,
                    moved(2, "building", "pr-open"),
                    moved(3, "pr-open", "building")
                ])
                .pr_reported
            );
        }
    }

    mod the_questions {
        use super::*;

        #[test]
        fn are_posted_from_questions_posted_until_the_run_is_building_again() {
            let posted = line(1, "questions_posted", json!({"questions": "q"}));
            assert!(seen_of(std::slice::from_ref(&posted)).questions_posted);
            assert!(
                !seen_of(&[posted.clone(), moved(2, "needs-info", "building")]).questions_posted
            );
            assert!(seen_of(&[posted, moved(2, "building", "needs-info")]).questions_posted);
        }
    }

    mod the_director_stop {
        use super::*;

        fn posted(ms: u64, reason: Option<&str>) -> Line {
            let line = line(ms, "questions_posted", json!({"questions": "q"}));
            match reason {
                Some(reason) => with_cause(line, json!({"step": "gate", "reason": reason})),
                None => line,
            }
        }

        fn sent_back(ms: u64, attempt: u32) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": attempt, "run_ordinal": attempt}),
            )
        }

        #[test]
        fn the_questions_cause_is_the_reason_on_the_newest_questions_posted_line() {
            assert_eq!(seen_of(&[]).questions_cause, None);
            assert_eq!(seen_of(&[posted(1, None)]).questions_cause, None);
            assert_eq!(
                seen_of(&[posted(1, Some("no-acceptance-criteria"))])
                    .questions_cause
                    .as_deref(),
                Some("no-acceptance-criteria")
            );
            assert_eq!(
                seen_of(&[
                    posted(1, Some("no-acceptance-criteria")),
                    posted(2, Some("session-stopped"))
                ])
                .questions_cause
                .as_deref(),
                Some("session-stopped")
            );
            assert_eq!(
                seen_of(&[posted(1, Some("no-acceptance-criteria")), posted(2, None)])
                    .questions_cause,
                None
            );
        }

        #[test]
        fn the_questions_are_the_whole_text_of_the_newest_questions_posted_line() {
            assert_eq!(seen_of(&[]).questions, None);
            let long = "q".repeat(400);
            assert_eq!(
                seen_of(&[
                    posted(1, None),
                    line(2, "questions_posted", json!({"questions": long}))
                ])
                .questions,
                Some(long)
            );
        }

        #[test]
        fn the_last_send_back_names_the_failing_kind_of_its_attempt() {
            assert_eq!(seen_of(&[]).sent_back_kind, None);
            let review = [step(1, "gate-failing 1 review"), sent_back(2, 1)];
            assert_eq!(seen_of(&review).sent_back_kind.as_deref(), Some("review"));
            let then_command = plus(
                &review,
                vec![step(3, "gate-failing 2 command"), sent_back(4, 2)],
            );
            assert_eq!(
                seen_of(&then_command).sent_back_kind.as_deref(),
                Some("command")
            );
            let then_review = plus(
                &[step(1, "gate-failing 1 command"), sent_back(2, 1)],
                vec![step(3, "gate-failing 2 review"), sent_back(4, 2)],
            );
            assert_eq!(
                seen_of(&then_review).sent_back_kind.as_deref(),
                Some("review")
            );
        }

        #[test]
        fn a_send_back_with_no_failing_step_for_its_attempt_names_no_kind() {
            let lines = [
                step(1, "gate-failing 1 review"),
                sent_back(2, 1),
                sent_back(3, 2),
            ];
            assert_eq!(seen_of(&lines).sent_back_kind, None);
            assert_eq!(seen_of(&[sent_back(1, 1)]).sent_back_kind, None);
        }

        #[test]
        fn a_failing_step_with_no_send_back_names_no_kind() {
            assert_eq!(
                seen_of(&[step(1, "gate-failing 1 review")]).sent_back_kind,
                None
            );
        }
    }

    mod the_comment_intents {
        use super::*;

        #[test]
        fn hold_the_id_each_intent_names_and_a_bare_intent_is_zero() {
            let seen = seen_of(&[
                step(1, "questions-commenting 7"),
                step(2, "stuck-commenting 8"),
                step(3, "gate-results-commenting 9"),
            ]);
            assert_eq!(seen.questions_commenting, Some(7));
            assert_eq!(seen.stuck_commenting, Some(8));
            assert_eq!(seen.gate_commenting, Some(9));
            assert_eq!(
                seen_of(&[step(1, "questions-commenting")]).questions_commenting,
                Some(0)
            );
            assert_eq!(
                seen_of(&[step(1, "gate-results-commenting")]).gate_commenting,
                Some(0)
            );
        }

        #[test]
        fn a_gate_results_intent_ends_when_the_results_are_posted_and_a_new_one_starts_again() {
            let posted = [
                step(1, "gate-results-commenting 9"),
                step(2, "gate-results-posted"),
            ];
            let seen = seen_of(&posted);
            assert_eq!(seen.gate_commenting, None);
            assert!(seen.results_posted);
            let again = seen_of(&plus(&posted, vec![step(3, "gate-results-commenting 12")]));
            assert_eq!(again.gate_commenting, Some(12));
        }

        #[test]
        fn a_questions_intent_ends_when_they_are_posted_or_the_run_is_building_again() {
            let intended = step(1, "questions-commenting 7");
            let posted = line(2, "questions_posted", json!({"questions": "q"}));
            assert_eq!(
                seen_of(&[intended.clone(), posted]).questions_commenting,
                None
            );
            assert_eq!(
                seen_of(&[intended, moved(2, "needs-info", "building")]).questions_commenting,
                None
            );
        }
    }

    mod the_turn_read {
        use super::*;

        fn read(steps: &[&str]) -> Option<u64> {
            let lines: Vec<Line> = steps
                .iter()
                .zip(1..)
                .map(|(text, ms)| step(ms, text))
                .collect();
            seen_of(&lines).turn_read
        }

        #[test]
        fn is_the_step_text_the_building_pass_writes() {
            assert_eq!(Step::TurnRead { n: 7 }.to_string(), "turn-read 7");
        }

        #[test]
        fn is_none_before_any_turn_is_read() {
            assert_eq!(seen_of(&[]).turn_read, None);
        }

        #[test]
        fn is_the_highest_turn_whatever_the_order() {
            assert_eq!(read(&["turn-read 2", "turn-read 3"]), Some(3));
            assert_eq!(read(&["turn-read 3", "turn-read 2"]), Some(3));
            assert_eq!(read(&["turn-read 0"]), Some(0));
        }

        #[test]
        fn starts_again_at_a_launch() {
            let seen = seen_of(&[step(1, "turn-read 4"), launched(2)]);
            assert_eq!(seen.turn_read, None);
            let again = seen_of(&[step(1, "turn-read 4"), launched(2), step(3, "turn-read 1")]);
            assert_eq!(again.turn_read, Some(1));
        }

        #[test]
        fn starts_again_at_a_launch_that_names_no_thread() {
            let bare = line(2, "session_launched", json!({}));
            assert_eq!(seen_of(&[step(1, "turn-read 4"), bare]).turn_read, None);
        }

        #[test]
        fn ignores_a_number_not_written_the_way_the_step_writes_it() {
            for text in [
                "turn-read 01",
                "turn-read +1",
                "turn-read x",
                "turn-read ",
                "turn-read",
                "turn-read 1 ",
                "turn-read -1",
            ] {
                assert_eq!(read(&[text]), None, "{text:?}");
            }
            assert_eq!(read(&["turn-read 2", "turn-read 01"]), Some(2));
        }
    }

    mod the_questions_intent_and_the_launch {
        use super::*;

        fn since_launch(lines: &[Line]) -> bool {
            seen_of(lines).questions_intent_since_launch
        }

        #[test]
        fn is_false_with_no_intent() {
            assert!(!since_launch(&[]));
            assert!(!since_launch(&[launched(1)]));
        }

        #[test]
        fn holds_for_an_intent_with_no_launch() {
            assert!(since_launch(&[step(1, "questions-commenting 7")]));
        }

        #[test]
        fn holds_for_an_intent_after_the_launch() {
            assert!(since_launch(&[
                launched(1),
                step(2, "questions-commenting 7")
            ]));
        }

        #[test]
        fn ends_at_a_launch_after_the_intent() {
            assert!(!since_launch(&[
                step(1, "questions-commenting 7"),
                launched(2)
            ]));
            assert!(since_launch(&[
                step(1, "questions-commenting 7"),
                launched(2),
                step(3, "questions-commenting 8"),
            ]));
        }

        #[test]
        fn counts_a_bare_intent_and_one_with_an_id_that_is_not_a_number() {
            assert!(since_launch(&[step(1, "questions-commenting")]));
            assert!(since_launch(&[step(1, "questions-commenting x")]));
            assert!(!since_launch(&[step(1, "questions-commentingx")]));
        }

        #[test]
        fn is_not_cleared_by_posting_the_questions_or_entering_building() {
            let intended = step(1, "questions-commenting 7");
            let posted = line(2, "questions_posted", json!({"questions": "q"}));
            let seen = seen_of(&[intended.clone(), posted]);
            assert_eq!(seen.questions_commenting, None);
            assert!(seen.questions_intent_since_launch);
            let seen = seen_of(&[intended, moved(2, "needs-info", "building")]);
            assert_eq!(seen.questions_commenting, None);
            assert!(seen.questions_intent_since_launch);
        }
    }

    mod the_stuck_detail {
        use super::*;

        #[test]
        fn is_the_newest_stuck_detail_step_whole() {
            assert_eq!(seen_of(&[]).stuck_detail, None);
            let seen = seen_of(&[
                step(1, "stuck-detail first"),
                step(2, "stuck-detail refused: a b\nc"),
            ]);
            assert_eq!(seen.stuck_detail.as_deref(), Some("refused: a b\nc"));
        }
    }

    mod a_launch_decision {
        use super::*;

        /// Each decision starts with its `launch-model` step: what a decision cut short before
        /// its workspace was asked for said of the base and the resume is not the next one's.
        #[test]
        fn taken_again_forgets_the_base_and_the_resume_of_one_cut_short() {
            let cut_short = [
                step(1, "launch-model m"),
                step(2, "launch-base release/2"),
                step(
                    3,
                    "launch-pull-request fac/8-1 https://github.com/o/r/pull/3",
                ),
                step(4, "launch-resuming fac/8-1"),
            ];
            let seen = seen_of(&cut_short);
            assert_eq!(seen.launch_base.as_deref(), Some("release/2"));
            assert_eq!(seen.launch_resumed_from.as_deref(), Some("fac/8-1"));
            let again = seen_of(&plus(&cut_short, vec![step(5, "launch-model m")]));
            assert_eq!(again.launch_base, None);
            assert_eq!(again.launch_resumed_from, None);
            assert_eq!(again.launch_resumed_pr, None);
            let resumed_again = seen_of(&plus(
                &cut_short,
                vec![
                    step(5, "launch-model m"),
                    step(6, "launch-resuming fac/8-1"),
                ],
            ));
            assert_eq!(resumed_again.launch_resumed_pr, None);
        }
    }

    mod the_provider_a_run_started_on {
        use super::*;

        fn codex(model: &str, effort: &str) -> Option<LaunchedOn> {
            Some(LaunchedOn {
                provider: Provider::Codex,
                model: model.into(),
                effort: effort.into(),
            })
        }

        #[test]
        fn a_ledger_with_no_provider_step_has_none() {
            assert_eq!(seen_of(&[step(1, "launch-model m")]).launch_provider, None);
        }

        #[test]
        fn the_newest_provider_step_is_kept() {
            let first = [
                step(1, "launch-model m"),
                step(2, "launch-provider codex gpt-5.5-codex high"),
            ];
            assert_eq!(
                seen_of(&first).launch_provider,
                codex("gpt-5.5-codex", "high")
            );
            let newer = plus(&first, vec![step(3, "launch-provider codex gpt-5.6 low")]);
            assert_eq!(seen_of(&newer).launch_provider, codex("gpt-5.6", "low"));
        }

        #[test]
        fn a_resumed_attempt_with_a_provider_step_alone_keeps_it() {
            let seen = seen_of(&[step(1, "launch-provider codex gpt-5.5-codex high")]);
            assert_eq!(seen.launch_provider, codex("gpt-5.5-codex", "high"));
            assert_eq!(seen.launch_model, None);
        }

        #[test]
        fn a_new_launch_model_drops_it_so_a_run_started_again_on_claude_is_not_codex() {
            let seen = seen_of(&[
                step(1, "launch-model m"),
                step(2, "launch-provider codex gpt-5.5-codex high"),
                step(3, "launch-model m"),
            ]);
            assert_eq!(seen.launch_provider, None);
            assert_eq!(seen.launch_model.as_deref(), Some("m"));
        }
    }

    mod the_current_workspace {
        use super::*;

        const BUILD: &str = "0b0b0b0b-0000-4000-8000-000000000001";
        const ROUND: &str = "0f0f0f0f-0000-4000-8000-000000000002";
        const RESUME: &str = "0e0e0e0e-0000-4000-8000-000000000003";
        const MACHINE: &str = "0a0a0a0a-0000-4000-8000-000000000004";

        fn sent_with_no_session() -> Vec<Line> {
            vec![
                step(1, "workspace-requested fac/8-1"),
                step(2, &format!("workspace-created {BUILD}")),
                step(3, "launch-sending"),
            ]
        }

        fn build() -> Vec<Line> {
            plus(
                &sent_with_no_session(),
                vec![line(
                    4,
                    "session_launched",
                    json!({"thread_id": "thread-1", "worktree": BUILD, "branch": "fac/8-1"}),
                )],
            )
        }

        fn round_decided() -> Vec<Line> {
            plus(
                &build(),
                vec![line(
                    5,
                    "feedback_relaunching",
                    json!({"n": 1, "branch": "fac/8-1", "items": ["review:1"], "message": "fix it"}),
                )],
            )
        }

        fn round_with_workspace() -> Vec<Line> {
            plus(
                &round_decided(),
                vec![
                    step(6, &format!("feedback-machine 1 {MACHINE}")),
                    step(7, &format!("feedback-workspace 1 {ROUND}")),
                ],
            )
        }

        fn interrupted(ms: u64, relaunch: bool) -> Line {
            line(
                ms,
                "session_interrupted",
                json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": relaunch, "ended_in_pass": 0}),
            )
        }

        fn resume_workspace(ms: u64) -> Vec<Line> {
            vec![
                step(ms, &format!("resume-machine 1 {MACHINE}")),
                step(ms + 1, &format!("resume-workspace 1 {RESUME}")),
            ]
        }

        fn resume_with_workspace() -> Vec<Line> {
            [build(), vec![interrupted(5, false)], resume_workspace(6)].concat()
        }

        fn current(workspace: &str, session: Option<&str>, launch_sent: bool) -> Option<Current> {
            Some(Current {
                workspace: workspace.to_owned(),
                session: session.map(str::to_owned),
                launch_sent,
            })
        }

        fn cases() -> Vec<(&'static str, Vec<Line>, Option<Current>)> {
            let build_live = current(BUILD, Some("thread-1"), true);
            vec![
                ("build only", build(), build_live.clone()),
                (
                    "launch sent with no session",
                    sent_with_no_session(),
                    current(BUILD, None, true),
                ),
                ("feedback round with no workspace", round_decided(), None),
                (
                    "feedback round with a workspace",
                    round_with_workspace(),
                    current(ROUND, Some("thread-1"), true),
                ),
                (
                    "feedback round sending",
                    plus(&round_with_workspace(), vec![step(8, "feedback-sending 1")]),
                    current(ROUND, Some("thread-1"), true),
                ),
                (
                    "feedback round given up on its machine",
                    plus(
                        &round_with_workspace(),
                        vec![step(8, &format!("feedback-machine-given-up 1 {MACHINE}"))],
                    ),
                    None,
                ),
                (
                    "resume with its workspace",
                    resume_with_workspace(),
                    current(RESUME, None, false),
                ),
                (
                    "resume sending",
                    plus(&resume_with_workspace(), vec![step(8, "resume-sending 1")]),
                    current(RESUME, None, true),
                ),
                (
                    "resume ending sessions",
                    plus(
                        &resume_with_workspace(),
                        vec![step(8, "resume-ending-sessions 1")],
                    ),
                    current(RESUME, None, true),
                ),
                (
                    "resume given up on its machine",
                    plus(
                        &resume_with_workspace(),
                        vec![step(8, &format!("resume-machine-given-up 1 {MACHINE}"))],
                    ),
                    build_live.clone(),
                ),
                (
                    "resume sent and launched",
                    [
                        resume_with_workspace(),
                        vec![
                            step(8, "resume-sending 1"),
                            line(
                                9,
                                "session_launched",
                                json!({"thread_id": "thread-2", "worktree": RESUME, "branch": "fac/8-1"}),
                            ),
                        ],
                    ]
                    .concat(),
                    current(RESUME, Some("thread-2"), true),
                ),
                (
                    "a second interruption before its resume has a workspace",
                    [
                        resume_with_workspace(),
                        vec![line(
                            8,
                            "session_interrupted",
                            json!({"resumes": 2, "run_ordinal": 2, "branch": "fac/8-1", "relaunch": false, "ended_in_pass": 0}),
                        )],
                    ]
                    .concat(),
                    build_live.clone(),
                ),
                (
                    "relaunch",
                    [
                        build(),
                        vec![interrupted(5, false), interrupted(6, true)],
                        resume_workspace(7),
                    ]
                    .concat(),
                    build_live.clone(),
                ),
                (
                    "rate-limited resume",
                    [
                        build(),
                        vec![
                            interrupted(5, false),
                            line(
                                6,
                                "session_rate_limited",
                                json!({"resumes": 1, "run_ordinal": 2, "branch": "fac/8-1"}),
                            ),
                        ],
                        resume_workspace(7),
                    ]
                    .concat(),
                    build_live,
                ),
            ]
        }

        #[test]
        fn is_where_each_kind_of_round_left_the_run() {
            for (label, lines, expected) in cases() {
                assert_eq!(seen_of(&lines).current, expected, "{label}");
            }
        }
    }

    mod the_sends_to_the_session {
        use super::*;

        fn tries(lines: &[Line]) -> Option<SendTries> {
            seen_of(lines).sends.get("forward-comment c1").cloned()
        }

        fn intent(ms: u64, count: u64) -> Line {
            step(ms, &format!("send-intent forward-comment c1 {count}"))
        }

        fn refused(ms: u64) -> Line {
            step(ms, "send-refused forward-comment c1")
        }

        #[test]
        fn a_try_with_no_refusal_after_it_may_have_typed() {
            let sent = tries(&[intent(1, 3)]).unwrap();
            assert_eq!(sent.count, 3);
            assert!(sent.may_have_typed());
        }

        #[test]
        fn a_refused_try_typed_nothing() {
            assert!(!tries(&[intent(1, 3), refused(2)]).unwrap().may_have_typed());
        }

        /// A refusal is of the try just before it: an earlier try under the same count whose
        /// answer was lost may still have typed.
        #[test]
        fn a_refused_repeat_leaves_an_earlier_try_that_may_have_typed() {
            let sent = tries(&[intent(1, 3), intent(2, 3), refused(3)]).unwrap();
            assert_eq!((sent.count, sent.tries, sent.refused), (3, 2, 1));
            assert!(sent.may_have_typed());
        }

        /// A new count is written only when no try may have typed, so it starts the tries
        /// again.
        #[test]
        fn a_new_count_starts_the_tries_again() {
            let sent = tries(&[intent(1, 3), refused(2), intent(3, 4)]).unwrap();
            assert_eq!((sent.count, sent.tries, sent.refused), (4, 1, 0));
            let refused_at_the_new_count =
                tries(&[intent(1, 3), refused(2), intent(3, 4), refused(4)]).unwrap();
            assert!(!refused_at_the_new_count.may_have_typed());
        }

        #[test]
        fn a_refusal_with_no_try_before_it_counts_for_nothing() {
            assert_eq!(tries(&[refused(1)]), None);
            let sent = tries(&[intent(1, 3), refused(2), refused(3), intent(4, 3)]).unwrap();
            assert!(sent.may_have_typed());
        }

        #[test]
        fn a_send_typed_step_resolves_the_key() {
            let typed = tries(&[intent(1, 3), step(2, "send-typed forward-comment c1")]).unwrap();
            assert!(typed.typed);
            assert!(!typed.pending());
            let unknown = tries(&[intent(1, 3)]).unwrap();
            assert!(!unknown.typed);
            assert!(unknown.pending());
            assert!(!tries(&[intent(1, 3), refused(2)]).unwrap().pending());
        }

        /// The sends belong to the session they went to: a new session has none.
        #[test]
        fn a_new_session_has_no_sends() {
            assert!(seen_of(&[intent(1, 3), launched(2)]).sends.is_empty());
            assert!(!seen_of(&[launched(1), intent(2, 3)]).sends.is_empty());
        }

        #[test]
        fn keeps_each_key_apart_and_ignores_an_intent_with_no_count() {
            let seen = seen_of(&[
                intent(1, 3),
                step(2, "send-intent gate-failure 1 1 5"),
                step(3, "send-refused gate-failure 1 1"),
                step(4, "send-intent forward-comment c2 x"),
            ]);
            assert!(seen.sends["forward-comment c1"].may_have_typed());
            assert!(!seen.sends["gate-failure 1 1"].may_have_typed());
            assert_eq!(seen.sends["gate-failure 1 1"].count, 5);
            assert!(!seen.sends.contains_key("forward-comment c2"));
        }
    }

    mod the_reminder_and_the_wait_for_a_newer_run {
        use super::*;

        #[test]
        fn reads_the_ordinal_of_a_reminder_that_was_started_and_that_it_was_sent() {
            let started = seen_of(&[step(1, "result-line-reminding 3")]);
            assert_eq!(started.reminding, Some(3));
            assert!(!started.reminded);
            let sent = seen_of(&[
                step(1, "result-line-reminding 3"),
                step(2, "result-line-reminded"),
            ]);
            assert_eq!(sent.reminding, Some(3));
            assert!(sent.reminded);
        }

        #[test]
        fn waits_for_a_run_newer_than_the_reminders_or_a_forwards() {
            assert_eq!(
                seen_of(&[step(1, "result-line-reminding 3")]).waiting_after,
                Some(3)
            );
            assert_eq!(seen_of(&[step(1, "forward-wait 2")]).waiting_after, Some(2));
            assert_eq!(seen_of(&[]).waiting_after, None);
        }

        #[test]
        fn never_waits_for_an_older_run_than_before() {
            assert_eq!(
                seen_of(&[
                    step(1, "forward-wait 4"),
                    step(2, "result-line-reminding 2")
                ])
                .waiting_after,
                Some(4)
            );
            assert_eq!(
                seen_of(&[
                    step(1, "forward-wait 2"),
                    step(2, "result-line-reminding 2")
                ])
                .waiting_after,
                Some(2)
            );
        }

        #[test]
        fn does_not_read_a_forwards_wait_as_a_reminder() {
            let seen = seen_of(&[step(1, "forward-wait 1")]);
            assert_eq!(seen.reminding, None);
            assert!(!seen.reminded);
        }

        #[test]
        fn ignores_steps_whose_number_is_not_one() {
            let seen = seen_of(&[
                step(1, "result-line-reminding"),
                step(2, "result-line-reminding x"),
                step(3, "result-line-reminding 01"),
                step(4, "result-line-reminding 1 2"),
            ]);
            assert_eq!(seen.reminding, None);
            assert_eq!(seen.waiting_after, None);
        }

        #[test]
        fn starts_again_for_a_new_session_each_thread_has_one_reminder_and_its_own_run_numbers() {
            let seen = seen_of(&[
                step(1, "result-line-reminding 3"),
                step(2, "result-line-reminded"),
                line(3, "session_paused", json!({"run_ordinal": 3})),
                launched(4),
            ]);
            assert_eq!(seen.reminding, None);
            assert!(!seen.reminded);
            assert_eq!(seen.waiting_after, None);
            assert_eq!(seen.paused, None);
        }
    }

    mod a_stop_by_hand {
        use super::*;

        #[test]
        fn keeps_the_newest_pause_with_the_run_it_stopped() {
            assert_eq!(seen_of(&[]).paused, None);
            assert_eq!(
                seen_of(&[line(1, "session_paused", json!({"run_ordinal": 2}))]).paused,
                Some(Paused {
                    run_ordinal: Some(2)
                })
            );
            assert_eq!(
                seen_of(&[
                    line(1, "session_paused", json!({"run_ordinal": 2})),
                    line(2, "session_paused", json!({"run_ordinal": null})),
                ])
                .paused,
                Some(Paused { run_ordinal: None })
            );
        }

        #[test]
        fn is_requested_from_the_stop_requested_line_on_whatever_follows() {
            assert!(!seen_of(&[]).stop_requested);
            let requested = line(1, "stop_requested", json!({"by": "operator"}));
            assert!(seen_of(std::slice::from_ref(&requested)).stop_requested);
            assert!(
                seen_of(&[
                    requested,
                    step(2, "launch-sending"),
                    moved(3, "triage", "building")
                ])
                .stop_requested
            );
        }
    }

    mod gate_queue_hold {
        use super::*;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

        fn queued(kind: &str) -> Line {
            step(12 * MINUTE, &format!("gate-queued 1 {kind} 1000"))
        }

        fn over(ms: u64, reason: &str) -> Line {
            with_cause(
                step(ms, "machine-wait-over"),
                json!({"step": "advance", "reason": reason}),
            )
        }

        fn at_work(ms: u64) -> Line {
            over(ms, "session-at-work")
        }

        fn queued_then(then: Vec<Line>) -> Seen {
            let to_queue = vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
                line(
                    10 * MINUTE,
                    "pr_opened",
                    json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                ),
                queued("gate"),
            ];
            seen_of(&plus(&to_queue, then))
        }

        #[test]
        fn time_in_the_gate_queue_is_not_worked_and_the_time_before_it_is() {
            for kind in ["gate", "review", "council"] {
                let seen = seen_of(&[
                    line(0, "claimed", json!({})),
                    moved(0, "ready", "triage"),
                    moved(0, "triage", "building"),
                    queued(kind),
                ]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{kind}");
                assert_eq!(seen.working_since, None, "{kind}");
                assert_eq!(
                    worked_ms_at(&seen, 5000 * MINUTE, &[]),
                    12 * MINUTE,
                    "{kind}"
                );
            }
        }

        #[test]
        fn work_that_starts_again_after_the_queue_counts() {
            for then in [
                line(
                    50 * MINUTE,
                    "gate_sent_back",
                    json!({"attempt": 1, "run_ordinal": 1}),
                ),
                step(50 * MINUTE, "gate-sending 1 1"),
                step(50 * MINUTE, "send-typed forward-comment c1"),
                launched(50 * MINUTE),
            ] {
                let seen = queued_then(vec![then]);
                assert_eq!(seen.worked_ms, 12 * MINUTE);
                assert_eq!(seen.working_since, Some(50 * MINUTE));
                assert_eq!(worked_ms_at(&seen, 57 * MINUTE, &[]), 19 * MINUTE);
            }
        }

        fn exits() -> [String; 7] {
            let id = "00000000-0000-0000-0000-0000000006a7";
            [
                format!("gate-requested 1 1 {HEAD} {HEAD} target"),
                format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
                format!("ruling-gate-requested 2 1 {HEAD} target 1"),
                format!("review-requested 1 1 {HEAD} target"),
                format!("review-session-requested 1 1 {HEAD} target {id}"),
                format!("council-requested 1 1 {HEAD} target {id} 1"),
                format!("gate-created 1 {id}"),
            ]
        }

        #[test]
        fn a_slot_that_frees_ends_the_wait_and_the_time_after_it_counts() {
            for exit in exits() {
                for (before, worked) in [
                    (vec![], 12),
                    (
                        vec![at_work(30 * MINUTE), step(35 * MINUTE, "turn-read 2")],
                        17,
                    ),
                ] {
                    let mut then = before;
                    then.push(step(50 * MINUTE, &exit));
                    then.push(step(51 * MINUTE, "turn-read 3"));
                    let seen = queued_then(then);
                    assert_eq!(seen.worked_ms, worked * MINUTE, "{exit}");
                    assert_eq!(seen.working_since, Some(50 * MINUTE), "{exit}");
                    assert!(!seen.gate_queue_holds, "{exit}");
                }
            }
        }

        #[test]
        fn a_slot_given_after_the_place_in_the_queue_is_written_again_still_counts() {
            for exit in exits() {
                let seen = queued_then(vec![
                    step(20 * MINUTE, "gate-queued 1 gate 2000"),
                    step(50 * MINUTE, &exit),
                ]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{exit}");
                assert_eq!(seen.working_since, Some(50 * MINUTE), "{exit}");
            }
        }

        #[test]
        fn a_slot_given_while_the_session_is_at_work_leaves_its_clock_running() {
            for exit in exits() {
                let seen = queued_then(vec![
                    at_work(30 * MINUTE),
                    step(50 * MINUTE, &exit),
                    step(51 * MINUTE, "turn-read 2"),
                ]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{exit}");
                assert_eq!(seen.working_since, Some(30 * MINUTE), "{exit}");
            }
        }

        #[test]
        fn a_gate_that_moves_on_after_its_slot_is_given_keeps_the_clock_running() {
            for (first, next) in exits().iter().flat_map(|a| exits().map(|b| (a.clone(), b))) {
                let seen = queued_then(vec![step(50 * MINUTE, &first), step(55 * MINUTE, &next)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{first}, {next}");
                assert_eq!(seen.working_since, Some(50 * MINUTE), "{first}, {next}");
            }
        }

        #[test]
        fn a_gate_that_never_queued_leaves_the_clock_running() {
            for exit in exits() {
                let seen = seen_of(&[
                    line(0, "claimed", json!({})),
                    moved(0, "ready", "triage"),
                    moved(0, "triage", "building"),
                    step(12 * MINUTE, &exit),
                ]);
                assert_eq!(seen.worked_ms, 0, "{exit}");
                assert_eq!(seen.working_since, Some(0), "{exit}");
            }
        }

        #[test]
        fn a_slot_that_frees_leaves_a_clock_held_before_the_queue_held() {
            for exit in exits() {
                for (before, worked) in [(vec![], 10), (vec![at_work(30 * MINUTE)], 30)] {
                    let mut lines = vec![
                        line(0, "claimed", json!({})),
                        moved(0, "ready", "triage"),
                        moved(0, "triage", "building"),
                        step(10 * MINUTE, &format!("gate-passed {HEAD} 1")),
                        queued("review"),
                    ];
                    lines.extend(before);
                    lines.push(step(50 * MINUTE, &exit));
                    let seen = seen_of(&lines);
                    assert_eq!(seen.worked_ms, worked * MINUTE, "{exit}");
                    assert_eq!(seen.working_since, None, "{exit}");
                    assert!(!seen.gate_queue_holds, "{exit}");
                }
            }
        }

        #[test]
        fn a_session_seen_at_work_in_the_queue_counts_until_its_turn_is_read() {
            for reason in ["session-at-work", "session-ended"] {
                let back = queued_then(vec![over(50 * MINUTE, reason)]);
                assert_eq!(back.working_since, Some(50 * MINUTE), "{reason}");
            }

            let read = queued_then(vec![at_work(50 * MINUTE), step(55 * MINUTE, "turn-read 2")]);
            assert_eq!(read.worked_ms, 17 * MINUTE);
            assert_eq!(read.working_since, None);

            let again = queued_then(vec![
                at_work(50 * MINUTE),
                step(55 * MINUTE, "turn-read 2"),
                at_work(80 * MINUTE),
            ]);
            assert_eq!(again.worked_ms, 17 * MINUTE);
            assert_eq!(again.working_since, Some(80 * MINUTE));
        }

        #[test]
        fn a_wait_for_a_machine_that_ends_in_the_queue_leaves_the_clock_held() {
            for reason in ["machine-wait-over", "hears-again"] {
                let seen = queued_then(vec![over(50 * MINUTE, reason)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{reason}");
                assert_eq!(seen.working_since, None, "{reason}");
            }
        }

        #[test]
        fn a_session_at_work_starts_only_the_clock_the_queue_holds() {
            for hold in [
                step(20 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                line(
                    20 * MINUTE,
                    "gate_checkout",
                    json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
                ),
                step(20 * MINUTE, &format!("gate-passed {HEAD} 1")),
                moved(20 * MINUTE, "building", "pr-open"),
            ] {
                let seen = queued_then(vec![hold, at_work(50 * MINUTE)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE);
                assert_eq!(seen.working_since, None);
            }
        }

        #[test]
        fn a_gate_that_left_the_queue_for_its_host_counts_until_it_is_queued_again() {
            let left = || {
                vec![
                    step(
                        20 * MINUTE,
                        &format!("gate-requested 1 1 {HEAD} {HEAD} vims"),
                    ),
                    step(30 * MINUTE, "gate-queued 1 gate 1000"),
                    over(50 * MINUTE, "gate-queue-left"),
                    step(55 * MINUTE, "turn-read 2"),
                ]
            };
            let seen = queued_then(left());
            assert_eq!(seen.worked_ms, 22 * MINUTE);
            assert_eq!(worked_ms_at(&seen, 60 * MINUTE, &[]), 32 * MINUTE);
            assert!(seen.clock_runs() && !seen.gate_queue_holds);

            let seen = queued_then(plus(
                &left(),
                vec![step(70 * MINUTE, "gate-queued 1 gate 1000")],
            ));
            assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), 42 * MINUTE);
            assert!(!seen.clock_runs() && seen.gate_queue_holds);
        }

        #[test]
        fn a_gate_queued_again_after_the_session_came_back_holds_the_clock_again() {
            let again = || {
                vec![
                    at_work(50 * MINUTE),
                    step(60 * MINUTE, "gate-queued 1 gate 1000"),
                ]
            };
            let seen = queued_then(again());
            assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), 22 * MINUTE);
            assert!(!seen.clock_runs() && seen.gate_queue_holds);

            let seen = queued_then(plus(&again(), vec![over(70 * MINUTE, "gate-queue-left")]));
            assert_eq!(worked_ms_at(&seen, 75 * MINUTE, &[]), 27 * MINUTE);
        }

        #[test]
        fn a_clock_held_before_the_queue_stays_held_when_the_gate_leaves_it() {
            for between in [
                vec![],
                vec![
                    at_work(50 * MINUTE),
                    step(60 * MINUTE, "gate-queued 1 gate 1000"),
                ],
            ] {
                let worked = 10 + 10 * u64::from(!between.is_empty());
                let mut events = vec![
                    line(0, "claimed", json!({})),
                    moved(0, "ready", "triage"),
                    moved(0, "triage", "building"),
                    step(10 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                    queued("gate"),
                ];
                events.extend(between);
                events.push(over(70 * MINUTE, "gate-queue-left"));
                let seen = seen_of(&events);
                assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), worked * MINUTE);
                assert!(!seen.clock_runs() && !seen.gate_queue_holds);
            }
        }

        #[test]
        fn the_clock_does_not_run_for_the_queue_once_the_run_is_not_building() {
            let seen = queued_then(vec![
                moved(15 * MINUTE, "building", "pr-open"),
                step(
                    18 * MINUTE,
                    &format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
                ),
                step(20 * MINUTE, "gate-session-started 1 session"),
            ]);
            assert!(seen.working_since.is_some());
            assert!(!seen.clock_runs());
        }

        #[test]
        fn a_gate_queued_while_the_run_is_not_building_holds_no_clock() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
                moved(10 * MINUTE, "building", "pr-open"),
                queued("gate"),
                at_work(50 * MINUTE),
            ]);
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, None);
            assert!(!seen.gate_queue_holds);
        }
    }

    mod clock_resume_and_daemon_visibility {
        use super::*;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

        fn building_to_pr() -> Vec<Line> {
            vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
                line(
                    10 * MINUTE,
                    "pr_opened",
                    json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                ),
            ]
        }

        fn ci_waiting() -> Line {
            step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main"))
        }

        fn checkout() -> Line {
            line(
                12 * MINUTE,
                "gate_checkout",
                json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
            )
        }

        fn gate_passed() -> Line {
            step(12 * MINUTE, &format!("gate-passed {HEAD} 1"))
        }

        fn interrupted(ms: u64, relaunch: bool) -> Line {
            line(
                ms,
                "session_interrupted",
                json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": relaunch, "ended_in_pass": 0}),
            )
        }

        fn held_then(hold: Line, then: Vec<Line>) -> Seen {
            seen_of(&plus(&plus(&building_to_pr(), vec![hold]), then))
        }

        #[test]
        fn a_resume_after_the_clock_was_held_starts_it_again() {
            for hold in [ci_waiting(), checkout(), gate_passed()] {
                let seen = held_then(hold, vec![interrupted(30 * MINUTE, false)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE);
                assert_eq!(seen.working_since, Some(30 * MINUTE));
            }
        }

        #[test]
        fn a_relaunch_interruption_leaves_the_clock_to_the_launch_that_follows() {
            let interrupted_only = held_then(ci_waiting(), vec![interrupted(30 * MINUTE, true)]);
            assert_eq!(interrupted_only.working_since, None);
            let relaunched = held_then(
                ci_waiting(),
                vec![interrupted(30 * MINUTE, true), launched(31 * MINUTE)],
            );
            assert_eq!(relaunched.worked_ms, 12 * MINUTE);
            assert_eq!(relaunched.working_since, Some(31 * MINUTE));
        }

        #[test]
        fn a_session_launched_after_the_clock_was_held_starts_it_again() {
            for hold in [ci_waiting(), checkout(), gate_passed()] {
                let seen = held_then(hold, vec![launched(40 * MINUTE)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE);
                assert_eq!(seen.working_since, Some(40 * MINUTE));
            }
        }

        #[test]
        fn a_send_that_wakes_the_session_after_the_clock_was_held_starts_it_again() {
            for send in ["gate-sending 1 1", "send-typed forward-comment c1"] {
                for hold in [ci_waiting(), checkout(), gate_passed()] {
                    let seen = held_then(hold, vec![step(50 * MINUTE, send)]);
                    assert_eq!(seen.worked_ms, 12 * MINUTE, "{send}");
                    assert_eq!(seen.working_since, Some(50 * MINUTE), "{send}");
                }
            }
        }

        #[test]
        fn a_clock_already_running_keeps_its_start() {
            for then in [
                interrupted(5 * MINUTE, false),
                launched(5 * MINUTE),
                step(5 * MINUTE, "gate-sending 1 1"),
                step(5 * MINUTE, "send-typed forward-comment c1"),
            ] {
                let seen = seen_of(&plus(&building_to_pr(), vec![then]));
                assert_eq!(seen.worked_ms, 0);
                assert_eq!(seen.working_since, Some(0));
            }
        }

        #[test]
        fn a_run_that_is_not_working_is_not_started() {
            for then in [
                interrupted(40 * MINUTE, false),
                launched(40 * MINUTE),
                step(40 * MINUTE, "gate-sending 1 1"),
                step(40 * MINUTE, "send-typed forward-comment c1"),
            ] {
                let seen = held_then(
                    ci_waiting(),
                    vec![moved(20 * MINUTE, "building", "pr-open"), then],
                );
                assert_eq!(seen.working_since, None);
            }
        }

        fn wakes(ms: u64) -> [Line; 4] {
            [
                interrupted(ms, false),
                launched(ms),
                step(ms, "gate-sending 1 1"),
                step(ms, "send-typed forward-comment c1"),
            ]
        }

        #[test]
        fn a_woken_turn_read_while_the_hold_is_open_holds_the_clock_again() {
            for hold in [ci_waiting(), checkout(), gate_passed()] {
                for (k, wake) in wakes(30 * MINUTE).into_iter().enumerate() {
                    let seen = held_then(
                        hold.clone(),
                        vec![
                            wake,
                            step(32 * MINUTE, "turn-read 5"),
                            step(90 * MINUTE, &format!("gate-passed {HEAD} 2")),
                        ],
                    );
                    assert_eq!(seen.worked_ms, 14 * MINUTE, "wake {k}");
                    assert_eq!(seen.working_since, None, "wake {k}");
                }
            }
        }

        #[test]
        fn a_turn_read_once_the_hold_ended_leaves_the_clock_running() {
            let sent_back = line(
                31 * MINUTE,
                "gate_sent_back",
                json!({"attempt": 1, "run_ordinal": 1}),
            );
            let seen = held_then(
                ci_waiting(),
                vec![
                    step(30 * MINUTE, "send-typed forward-comment c1"),
                    sent_back,
                    step(32 * MINUTE, "turn-read 5"),
                ],
            );
            assert_eq!(seen.worked_ms, 13 * MINUTE);
            assert_eq!(seen.working_since, Some(31 * MINUTE));
        }

        #[test]
        fn a_turn_read_with_no_wake_leaves_the_clock_as_it_was() {
            let running = seen_of(&plus(
                &building_to_pr(),
                vec![step(11 * MINUTE, "turn-read 5")],
            ));
            assert_eq!(running.working_since, Some(0));
            let held = held_then(ci_waiting(), vec![step(20 * MINUTE, "turn-read 5")]);
            assert_eq!(held.worked_ms, 12 * MINUTE);
            assert_eq!(held.working_since, None);
        }

        fn reminded(ms: u64, n: u64) -> Vec<Line> {
            vec![
                step(ms, &format!("result-line-reminding {n}")),
                step(ms, &format!("send-typed result-line-reminder {n}")),
                step(ms, &format!("turn-read {n}")),
                step(ms, "result-line-reminded"),
            ]
        }

        #[test]
        fn the_turn_read_of_a_reminded_turn_leaves_a_woken_clock_running_for_the_answer() {
            for hold in [ci_waiting(), checkout(), gate_passed()] {
                for (k, wake) in wakes(30 * MINUTE).into_iter().enumerate() {
                    let reminded_only = held_then(
                        hold.clone(),
                        plus(std::slice::from_ref(&wake), reminded(33 * MINUTE, 5)),
                    );
                    assert_eq!(reminded_only.worked_ms, 12 * MINUTE, "wake {k}");
                    assert_eq!(reminded_only.working_since, Some(30 * MINUTE), "wake {k}");
                    let answered = held_then(
                        hold.clone(),
                        plus(
                            &plus(&[wake], reminded(33 * MINUTE, 5)),
                            vec![step(40 * MINUTE, "turn-read 6")],
                        ),
                    );
                    assert_eq!(answered.worked_ms, 22 * MINUTE, "wake {k}");
                    assert_eq!(answered.working_since, None, "wake {k}");
                }
            }
        }

        #[test]
        fn a_reminder_that_wakes_a_held_clock_keeps_it_running_for_the_answer() {
            let seen = held_then(ci_waiting(), reminded(30 * MINUTE, 5));
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(30 * MINUTE));
        }
    }

    mod the_time_worked {
        use super::*;

        const URL: &str = "https://github.com/rawphp/softfac/pull/12";

        fn opened(ms: u64) -> Line {
            line(ms, "pr_opened", json!({"pr": 12, "url": URL}))
        }

        fn sent_back(ms: u64) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": 1, "run_ordinal": 1}),
            )
        }

        #[test]
        fn keeps_the_periods_it_counted_since_the_pull_request_last_came_back_to_building() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(MINUTE, "triage", "building"),
                opened(5 * MINUTE),
                moved(6 * MINUTE, "building", "pr-open"),
            ]);
            assert_eq!(seen.worked_periods, [(0, MINUTE), (MINUTE, 6 * MINUTE)]);
            let back = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(MINUTE, "triage", "building"),
                moved(6 * MINUTE, "building", "pr-open"),
                moved(9 * MINUTE, "pr-open", "building"),
            ]);
            assert!(back.worked_periods.is_empty(), "{:?}", back.worked_periods);
        }

        #[test]
        fn counts_from_the_first_line_while_the_run_is_in_triage_or_building() {
            let seen = seen_of(&[
                line(1000, "claimed", json!({})),
                moved(1000, "ready", "triage"),
            ]);
            assert_eq!(seen.worked_ms, 0);
            assert_eq!(seen.working_since, Some(1000));
        }

        #[test]
        fn is_zero_and_not_counting_for_a_ledger_with_no_lines() {
            let seen = seen_of(&[]);
            assert_eq!(seen.worked_ms, 0);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn adds_each_stint_when_the_state_changes_and_starts_the_next_in_triage_or_building() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(MINUTE, "triage", "building"),
                moved(10 * MINUTE, "building", "needs-info"),
            ]);
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn stops_counting_when_the_run_is_finished() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                line(5 * MINUTE, "finished", json!({})),
            ]);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn does_not_charge_the_build_again_when_a_pull_request_that_was_open_comes_back_to_building()
         {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(MINUTE, "triage", "building"),
                moved(30 * MINUTE, "building", "pr-open"),
                moved(500 * MINUTE, "pr-open", "building"),
            ]);
            assert_eq!(seen.worked_ms, 0);
            assert_eq!(seen.working_since, Some(500 * MINUTE));
        }

        /// The runner's case; Foundry keeps counting after a pull request is reported (spec,
        /// `limits.minutes`): with no gate event between, the time to the send-back counts.
        #[test]
        fn does_not_charge_the_factorys_gate_from_the_reported_pull_request_until_it_is_sent_back()
        {
            let to_pr = vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(MINUTE, "triage", "building"),
                opened(20 * MINUTE),
            ];
            let held = seen_of(&to_pr);
            assert_eq!(held.worked_ms, MINUTE);
            assert_eq!(held.working_since, Some(MINUTE));
            let back = seen_of(&plus(&to_pr, vec![sent_back(90 * MINUTE)]));
            assert_eq!(back.worked_ms, 90 * MINUTE);
            assert_eq!(back.working_since, Some(90 * MINUTE));
        }

        /// The runner's case; Foundry keeps counting after a pull request is reported (spec,
        /// `limits.minutes`): every stint to a send-back counts.
        #[test]
        fn charges_only_the_sessions_stints_across_two_gates() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "triage", "building"),
                opened(10 * MINUTE),
                sent_back(50 * MINUTE),
                opened(60 * MINUTE),
                sent_back(100 * MINUTE),
            ]);
            assert_eq!(seen.worked_ms, 100 * MINUTE);
            assert_eq!(seen.working_since, Some(100 * MINUTE));
        }

        #[test]
        fn keeps_counting_through_a_pr_opened_line_it_does_not_accept() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "triage", "building"),
                line(20 * MINUTE, "pr_opened", json!({"pr": "12"})),
            ]);
            assert_eq!(seen.working_since, Some(0));
        }

        #[test]
        fn restarts_a_clock_already_running_at_a_gate_sent_back_keeping_the_time_before_it() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "triage", "building"),
                sent_back(10 * MINUTE),
            ]);
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, Some(10 * MINUTE));
        }

        #[test]
        fn never_counts_a_pull_request_reported_before_the_stint_began() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(30 * MINUTE, "triage", "building"),
                opened(10 * MINUTE),
            ]);
            assert_eq!(seen.worked_ms, 30 * MINUTE);
        }

        #[test]
        fn leaves_a_gate_sent_back_while_the_pull_request_is_open_to_the_next_state_change() {
            let seen = seen_of(&[
                line(0, "claimed", json!({})),
                moved(0, "triage", "building"),
                opened(10 * MINUTE),
                moved(30 * MINUTE, "building", "pr-open"),
                sent_back(50 * MINUTE),
            ]);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn never_counts_a_backwards_clock() {
            let seen = seen_of(&[
                line(10 * MINUTE, "claimed", json!({})),
                moved(5 * MINUTE, "ready", "triage"),
            ]);
            assert_eq!(seen.worked_ms, 0);
        }

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

        fn checkout(ms: u64) -> Line {
            line(
                ms,
                "gate_checkout",
                json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
            )
        }

        fn building_to_pr() -> Vec<Line> {
            vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
                opened(10 * MINUTE),
            ]
        }

        #[test]
        fn does_not_charge_the_time_a_gate_ran_or_the_required_checks_were_waited_for() {
            // Building to 12 minutes; the gate from its checkout to its pass at 25; the checks
            // waited for to 40, when one failed and the gate was sent back; 10 more minutes of
            // the session's.
            let seen = seen_of(&plus(
                &building_to_pr(),
                vec![
                    checkout(12 * MINUTE),
                    line(
                        20 * MINUTE,
                        "gate_command",
                        json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
                    ),
                    step(25 * MINUTE, &format!("gate-passed {HEAD} 1")),
                    sent_back(40 * MINUTE),
                    moved(50 * MINUTE, "building", "needs-info"),
                ],
            ));
            assert_eq!(seen.worked_ms, 22 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn does_not_charge_the_wait_of_an_attempt_gated_in_ci() {
            let seen = seen_of(&plus(
                &building_to_pr(),
                vec![step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main"))],
            ));
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        fn in_a_gate_session(extra: Vec<Line>) -> Vec<Line> {
            let waiting = vec![
                step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                step(
                    13 * MINUTE,
                    &format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
                ),
                step(14 * MINUTE, "gate-session-started 1 session"),
            ];
            plus(&plus(&building_to_pr(), waiting), extra)
        }

        mod gate_session_turn_only {
            use super::*;

            #[test]
            fn keeps_running_through_a_retried_turn() {
                let seen = seen_of(&in_a_gate_session(vec![
                    step(
                        20 * MINUTE,
                        "gate-session-retried 1 1 1 the gate session failed",
                    ),
                    step(21 * MINUTE, "gate-session-started 1 session-2"),
                ]));
                assert_eq!(seen.worked_ms, 12 * MINUTE);
                assert_eq!(seen.working_since, Some(14 * MINUTE));
            }

            #[test]
            fn holds_from_the_stored_receipt_across_the_suite_wait() {
                let seen = seen_of(&in_a_gate_session(vec![
                    step(20 * MINUTE, "gate-receipt-passed 1"),
                    step(40 * MINUTE, "checks-waiting 1 40000"),
                ]));
                assert_eq!(seen.worked_ms, 18 * MINUTE);
                assert_eq!(seen.working_since, None);
            }
        }

        mod local_gate_session_minutes {
            use super::*;

            fn after_a_local_setup(extra: Vec<Line>) -> Vec<Line> {
                let setup = vec![
                    checkout(12 * MINUTE),
                    line(
                        20 * MINUTE,
                        "gate_command",
                        json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
                    ),
                    step(25 * MINUTE, "gate-ended 1 0"),
                    step(
                        26 * MINUTE,
                        &format!("gate-session-requested 1 2 {HEAD} {HEAD} target"),
                    ),
                    step(27 * MINUTE, "gate-session-started 2 session"),
                ];
                plus(&plus(&building_to_pr(), setup), extra)
            }

            #[test]
            fn leaves_out_the_setup_run_and_counts_the_receipt_turn() {
                let open = seen_of(&after_a_local_setup(vec![]));
                assert_eq!(open.worked_ms, 12 * MINUTE);
                assert_eq!(open.working_since, Some(27 * MINUTE));
                let decided = seen_of(&after_a_local_setup(vec![
                    step(35 * MINUTE, "gate-receipt-passed 2"),
                    step(36 * MINUTE, &format!("gate-passed {HEAD} 1")),
                ]));
                assert_eq!(decided.worked_ms, 20 * MINUTE);
                assert_eq!(decided.working_since, None);
            }
        }

        #[test]
        fn counts_the_time_a_gate_session_is_open() {
            let seen = seen_of(&in_a_gate_session(vec![]));
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(14 * MINUTE));
            let decided = seen_of(&in_a_gate_session(vec![step(
                20 * MINUTE,
                "gate-receipt-passed 1",
            )]));
            assert_eq!(decided.worked_ms, 18 * MINUTE);
            assert_eq!(decided.working_since, None);
            let failed = seen_of(&in_a_gate_session(vec![step(
                21 * MINUTE,
                "gate-receipt-failed 1",
            )]));
            assert_eq!(failed.worked_ms, 19 * MINUTE);
            assert_eq!(failed.working_since, None);
        }

        #[test]
        fn a_gate_that_is_not_a_gate_session_leaves_the_clock_running() {
            let requested = || {
                plus(
                    &building_to_pr(),
                    vec![step(
                        12 * MINUTE,
                        &format!("gate-requested 1 1 {HEAD} {HEAD} target"),
                    )],
                )
            };
            let before = seen_of(&requested());
            assert!(before.working_since.is_some());
            for gate_step in [
                "gate-could-not-run 1 1 1 1 no machine can take the gate",
                "gate-archiving 1",
                "gate-left 1 - its machine is gone",
            ] {
                assert!(matches!(
                    Step::parse(gate_step),
                    Step::GateCouldNotRun { .. }
                        | Step::GateArchiving { .. }
                        | Step::GateLeft { .. }
                ));
                let seen = seen_of(&plus(&requested(), vec![step(13 * MINUTE, gate_step)]));
                assert_eq!(seen.worked_ms, before.worked_ms, "{gate_step}");
                assert_eq!(seen.working_since, before.working_since, "{gate_step}");
            }
        }

        #[test]
        fn a_gate_session_that_could_not_run_holds_the_clock() {
            for gate_step in [
                "gate-could-not-run 1 1 1 1 the gate session failed",
                "gate-archiving 1",
                "gate-left 1 - its machine is gone",
            ] {
                let seen = seen_of(&in_a_gate_session(vec![step(20 * MINUTE, gate_step)]));
                assert_eq!(seen.worked_ms, 18 * MINUTE, "{gate_step}");
                assert_eq!(seen.working_since, None, "{gate_step}");
            }
        }

        #[test]
        fn a_ci_wait_step_that_breaks_the_rules_holds_nothing() {
            for text in [
                format!("ci-waiting 1 {HEAD} 1 0"),
                "ci-waiting 1 not-a-commit 1 0 main".to_string(),
                format!("ci-waiting x {HEAD} 1 0 main"),
                format!("ci-waiting 1 {HEAD} 1 0 main extra"),
            ] {
                let seen = seen_of(&plus(&building_to_pr(), vec![step(12 * MINUTE, &text)]));
                assert_eq!(seen.working_since, Some(0), "{text}");
            }
        }

        #[test]
        fn the_ci_wait_step_reads_as_its_attempt_commit_clock_and_base() {
            assert_eq!(
                ci_waiting_of(&Step::parse(&format!(
                    "ci-waiting 3 {} 2 600000 main",
                    HEAD.to_uppercase()
                ))),
                Some(CiWaiting {
                    attempt: 3,
                    sha: HEAD.into(),
                    since: (2, 600_000),
                    base: "main".into(),
                })
            );
            assert_eq!(
                ci_waiting_of(&Step::parse(&format!("gate-passed {HEAD} 1"))),
                None
            );
        }

        #[test]
        fn does_not_charge_a_gate_that_is_still_running() {
            let seen = seen_of(&plus(&building_to_pr(), vec![checkout(12 * MINUTE)]));
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn does_not_charge_the_wait_for_checks_that_ends_in_pr_open() {
            let seen = seen_of(&plus(
                &building_to_pr(),
                vec![
                    checkout(12 * MINUTE),
                    step(25 * MINUTE, &format!("gate-passed {HEAD} 1")),
                    step(26 * MINUTE, "gate-results-posted"),
                    moved(40 * MINUTE, "building", "pr-open"),
                ],
            ));
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn counts_a_session_that_hangs_on_a_gate_failure_sent_back() {
            // The runner stops counting at the reported pull request until the send-back and
            // then counts again, so its stints agree here; what differs is the time after the
            // pull request with no gate running, which the runner does not count.
            let seen = seen_of(&plus(&building_to_pr(), vec![sent_back(30 * MINUTE)]));
            assert_eq!(seen.worked_ms, 30 * MINUTE);
            assert_eq!(seen.working_since, Some(30 * MINUTE));
            // A session that then hangs for 10 hours is counted for all of it.
            let hung = seen_of(&plus(
                &building_to_pr(),
                vec![
                    sent_back(30 * MINUTE),
                    moved(630 * MINUTE, "building", "stuck"),
                ],
            ));
            assert_eq!(hung.worked_ms, 630 * MINUTE);
        }

        #[test]
        fn counts_the_time_after_a_reported_pull_request_while_no_gate_runs() {
            let seen = seen_of(&plus(
                &building_to_pr(),
                vec![moved(60 * MINUTE, "building", "stuck")],
            ));
            assert_eq!(seen.worked_ms, 60 * MINUTE);
        }

        #[test]
        fn a_wall_clock_that_steps_back_adds_no_worked_time() {
            // Written by the ledger, the clock reads 10, 5, 3 and 3 minutes after T0: every
            // line is stamped earlier than the one before it.
            let (_dir, store) = open_store();
            let ledger = ledger(
                &store,
                MachineId::random(),
                1,
                scripted(&[
                    T0 + 10 * MINUTE,
                    T0 + 5 * MINUTE,
                    T0 + 3 * MINUTE,
                    T0 + 3 * MINUTE,
                ]),
            );
            let id = run_of(8);
            let cause = test_cause();
            let writes = [
                Event::Claimed {
                    machine: "mac-mini".into(),
                    github_user: "rawphp".into(),
                },
                Event::StateChanged {
                    from: State::Ready,
                    to: State::Triage,
                },
                Event::StateChanged {
                    from: State::Triage,
                    to: State::Building,
                },
                Event::StateChanged {
                    from: State::Building,
                    to: State::NeedsInfo,
                },
            ];
            for event in &writes {
                ledger.write(&id, event, &cause).unwrap();
            }
            let read = ledger.read(&id).unwrap();
            // No event order changes: they read back as written, though their times go down.
            let order: Vec<(&str, u64)> = read.iter().map(|e| (e.event.as_str(), e.ms)).collect();
            assert_eq!(
                order,
                [
                    ("claimed", T0 + 10 * MINUTE),
                    ("state_changed", T0 + 5 * MINUTE),
                    ("state_changed", T0 + 3 * MINUTE),
                    ("state_changed", T0 + 3 * MINUTE),
                ]
            );
            let seen = read_progress(&read);
            assert_eq!(seen.worked_ms, 0);
            assert_eq!(seen.working_since, None);
            assert_eq!(seen.state, Some(State::NeedsInfo));
        }

        #[test]
        fn a_wall_clock_that_steps_back_changes_no_event_order() {
            // The newest line by version carries the oldest time: it is still the newest.
            let seen = seen_of(&[
                moved(20 * MINUTE, "ready", "triage"),
                moved(15 * MINUTE, "triage", "building"),
                moved(10 * MINUTE, "building", "needs-info"),
            ]);
            assert_eq!(seen.state, Some(State::NeedsInfo));
            let order = seen_of(&[
                line(9 * MINUTE, "pr_opened", json!({"pr": 14, "url": "u"})),
                line(MINUTE, "pr_opened", json!({"pr": 12, "url": "v"})),
            ]);
            assert_eq!(order.opened, [14, 12]);
            assert_eq!(
                order.last_pr,
                Some(PullRequest {
                    pr: 12,
                    url: "v".into()
                })
            );
        }
    }

    mod forwarded_comments_and_body_edits {
        use super::*;

        #[test]
        fn keeps_the_id_of_every_comment_forwarded_line() {
            assert!(seen_of(&[]).forwarded.is_empty());
            let seen = seen_of(&[
                line(1, "comment_forwarded", json!({"comment_id": "102"})),
                line(2, "comment_forwarded", json!({"comment_id": "101"})),
                line(3, "comment_forwarded", json!({"comment_id": "102"})),
            ]);
            assert_eq!(
                seen.forwarded.into_iter().collect::<Vec<_>>(),
                ["101", "102"]
            );
        }

        #[test]
        fn keeps_the_time_of_every_body_edit_forwarded_step_whatever_follows_the_space() {
            let seen = seen_of(&[
                step(1, "body-edit-forwarded 2026-10-04T10:15:00Z"),
                step(2, "body-edit-forwarded x"),
            ]);
            assert_eq!(
                seen.body_edits.into_iter().collect::<Vec<_>>(),
                ["2026-10-04T10:15:00Z", "x"]
            );
        }

        #[test]
        fn keeps_the_time_of_every_body_edit_dropped_step_with_the_forwarded_ones() {
            let seen = seen_of(&[
                step(1, "body-edit-forwarded A"),
                step(2, "body-edit-dropped B"),
                step(3, "body-edit-droppedC"),
            ]);
            assert_eq!(seen.body_edits.into_iter().collect::<Vec<_>>(), ["A", "B"]);
        }

        #[test]
        fn does_not_count_a_step_that_only_looks_like_a_forwarded_edit() {
            let seen = seen_of(&[
                step(1, "body-edit-forwarded2026-10-04T10:15:00Z"),
                step(2, "body-edit-forward 2026-10-04T10:15:00Z"),
                step(3, "Body-edit-forwarded 2026-10-04T10:15:00Z"),
                step(4, "xbody-edit-forwarded 2026-10-04T10:15:00Z"),
            ]);
            assert!(seen.body_edits.is_empty());
        }

        #[test]
        fn keeps_the_id_of_every_comment_dropped_step() {
            assert!(seen_of(&[]).dropped.is_empty());
            let seen = seen_of(&[
                step(1, "comment-dropped 8"),
                step(2, "comment-dropped IC_kwDO1"),
                step(3, "comment-dropped 8"),
            ]);
            assert_eq!(
                seen.dropped.into_iter().collect::<Vec<_>>(),
                ["8", "IC_kwDO1"]
            );
        }

        #[test]
        fn a_comment_dropped_id_is_one_plain_token() {
            let texts = [
                "comment-dropped ",
                "comment-dropped a b",
                "comment-dropped a\tb",
                "comment-dropped a\u{7}b",
                "comment-dropped a\n",
                "comment-dropped7",
            ];
            let lines: Vec<Line> = (1..).zip(texts).map(|(i, t)| step(i, t)).collect();
            assert!(seen_of(&lines).dropped.is_empty());
        }
    }

    mod the_last_wait_marker {
        use super::*;

        fn sent_back(ms: u64, ordinal: u32) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": 1, "run_ordinal": ordinal}),
            )
        }

        fn command(ms: u64) -> Line {
            line(
                ms,
                "gate_command",
                json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
            )
        }

        #[test]
        fn is_none_before_any_marker() {
            assert_eq!(seen_of(&[launched(1)]).last_wait, None);
        }

        #[test]
        fn is_the_ordinal_of_a_forward_wait_a_reminder_or_a_send_back_whichever_is_the_newest() {
            assert_eq!(seen_of(&[step(1, "forward-wait 3")]).last_wait, Some(3));
            assert_eq!(
                seen_of(&[step(1, "result-line-reminding 2")]).last_wait,
                Some(2)
            );
            assert_eq!(seen_of(&[sent_back(1, 4)]).last_wait, Some(4));
            assert_eq!(
                seen_of(&[step(1, "forward-wait 1"), sent_back(2, 2)]).last_wait,
                Some(2)
            );
        }

        #[test]
        fn never_goes_down_when_a_marker_for_an_older_run_is_written_later() {
            let seen = seen_of(&[step(1, "forward-wait 3"), sent_back(2, 2)]);
            assert_eq!(seen.last_wait, Some(3));
            assert_eq!(seen.waiting_after, Some(3));
        }

        #[test]
        fn is_kept_after_a_gate_command_drops_a_send_backs_marker() {
            let seen = seen_of(&[sent_back(1, 2), command(2)]);
            assert_eq!(seen.waiting_after, None);
            assert_eq!(seen.last_wait, Some(2));
        }

        #[test]
        fn starts_again_with_a_new_session() {
            let seen = seen_of(&[step(1, "forward-wait 5"), launched(2)]);
            assert_eq!(seen.last_wait, None);
            assert_eq!(seen.waiting_after, None);
        }

        #[test]
        fn ignores_a_step_that_only_looks_like_a_wait_marker() {
            for bad in [
                "forward-wait 007",
                "forward-wait -1",
                "forward-wait 1 ",
                "forward-wait x",
            ] {
                let seen = seen_of(&[step(1, bad)]);
                assert_eq!(seen.last_wait, None, "{bad}");
                assert_eq!(seen.waiting_after, None, "{bad}");
            }
        }
    }

    mod an_interruption {
        use super::*;

        fn interrupted_with(ms: u64, over: Value) -> Line {
            let mut data = json!({
                "resumes": 1,
                "relaunch": false,
                "run_ordinal": 2,
                "branch": "t3code/abc",
                "t3_error": null,
                "ended_in_pass": 2,
            });
            for (key, value) in over.as_object().unwrap() {
                data[key] = value.clone();
            }
            line(ms, "session_interrupted", data)
        }

        fn interrupted(ms: u64) -> Line {
            interrupted_with(ms, json!({}))
        }

        #[test]
        fn is_none_before_the_first_line() {
            let seen = seen_of(&[launched(1)]);
            assert_eq!(seen.interruption, None);
            assert_eq!(seen.last_branch.as_deref(), Some("t3code/abc"));
        }

        #[test]
        fn keeps_the_newest_line_owed_its_send_until_the_matching_step() {
            let owed = seen_of(&[launched(1), interrupted(2)]);
            assert_eq!(
                owed.interruption,
                Some(Interruption {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(2),
                    branch: Some("t3code/abc".into()),
                    sent: false,
                    rate_limited: false,
                    model: None,
                })
            );
            let sent = seen_of(&[launched(1), interrupted(2), step(3, "interruption-sent 1")]);
            assert!(sent.interruption.unwrap().sent);
            // A step for another count is not this line's.
            let other = seen_of(&[launched(1), interrupted(2), step(3, "interruption-sent 2")]);
            assert!(!other.interruption.unwrap().sent);
        }

        #[test]
        fn is_a_wait_marker_for_the_run_that_ended_as_a_forwards_is() {
            let seen = seen_of(&[launched(1), interrupted(2)]);
            assert_eq!(seen.waiting_after, Some(2));
            assert_eq!(seen.last_wait, Some(2));
            // A relaunch waits for nothing: the session is gone.
            let relaunch = seen_of(&[
                launched(1),
                interrupted_with(2, json!({"relaunch": true, "run_ordinal": null})),
            ]);
            assert_eq!(relaunch.waiting_after, None);
            assert!(relaunch.interruption.unwrap().relaunch);
        }

        #[test]
        fn names_the_newest_branch_a_launch_or_an_interruption_line_carries() {
            let seen = seen_of(&[
                launched(1),
                interrupted_with(2, json!({"branch": "t3code/def"})),
                interrupted_with(3, json!({"branch": null})),
            ]);
            assert_eq!(seen.last_branch.as_deref(), Some("t3code/def"));
            // The line's own branch is kept apart: this one names none.
            assert_eq!(seen.interruption.unwrap().branch, None);
        }

        #[test]
        fn carries_a_relaunchs_branch_and_count_which_the_next_attempt_reads() {
            let seen = seen_of(&[
                launched(1),
                interrupted_with(
                    2,
                    json!({"resumes": 2, "relaunch": true, "run_ordinal": null, "branch": "t3code/def"}),
                ),
            ]);
            assert_eq!(
                seen.interruption,
                Some(Interruption {
                    resumes: 2,
                    relaunch: true,
                    run_ordinal: None,
                    branch: Some("t3code/def".into()),
                    sent: false,
                    rate_limited: false,
                    model: None,
                })
            );
            // A count that is not a number is no line at all, so the older decision stands.
            let odd = seen_of(&[
                launched(1),
                interrupted_with(2, json!({"relaunch": true, "run_ordinal": null})),
                interrupted_with(
                    3,
                    json!({"resumes": "two", "relaunch": true, "run_ordinal": null, "branch": "t3code/x"}),
                ),
            ]);
            let kept = odd.interruption.unwrap();
            assert_eq!(kept.resumes, 1);
            assert_eq!(kept.branch.as_deref(), Some("t3code/abc"));
            assert_eq!(odd.last_branch.as_deref(), Some("t3code/abc"));
        }

        #[test]
        fn owes_nothing_to_a_new_session_its_thread_has_its_own_runs() {
            let seen = seen_of(&[launched(1), interrupted(2), launched(3)]);
            assert!(seen.interruption.unwrap().sent);
            assert_eq!(seen.waiting_after, None);
        }
    }

    mod the_approval {
        use super::*;

        fn approved(ms: u64, actor: Option<&str>) -> Line {
            let mut cause = json!({"step": "start", "reason": "approved"});
            if let Some(actor) = actor {
                cause["actor"] = json!(actor);
            }
            with_cause(step(ms, "approved 2026-10-04T10:00:00Z"), cause)
        }

        #[test]
        fn names_the_moment_and_the_instructor_on_the_first_approved_step() {
            let seen = seen_of(&[approved(1, Some("tomkaczocha")), approved(2, Some("other"))]);
            assert_eq!(seen.approved_at.as_deref(), Some("2026-10-04T10:00:00Z"));
            assert_eq!(seen.approved_by.as_deref(), Some("tomkaczocha"));
        }

        #[test]
        fn names_no_instructor_when_the_cause_has_none_or_has_an_empty_one() {
            assert_eq!(seen_of(&[approved(1, None)]).approved_by, None);
            assert_eq!(seen_of(&[approved(1, Some(""))]).approved_by, None);
            assert_eq!(seen_of(&[]).approved_by, None);
        }
    }

    mod the_build_workspace {
        use foundry_proto::ids::WorkspaceId;

        use super::*;
        use crate::factory::ledger::events::ResumedFrom;
        use crate::factory::runs::testing::{Rig, run_id, workspace_record};
        use crate::factory::worker::StoreView;

        const OLD_WS: &str = "00000000-0000-0000-0000-000000000a11";
        const NEW_WS: &str = "00000000-0000-0000-0000-000000000a22";

        fn resumed_launch(worktree: &str) -> Line {
            line(
                3,
                "session_launched",
                json!({
                    "thread_id": "thread-2",
                    "worktree": worktree,
                    "branch": "fac/8-1",
                    "model_instance": null,
                    "model": null,
                    "resumed_from": {"run": "rawphp__softfac__8__1", "branch": "fac/8-1"},
                }),
            )
        }

        fn in_place() -> Vec<Line> {
            vec![line(1, "claimed", json!({})), resumed_launch(OLD_WS)]
        }

        fn branch_resume() -> Vec<Line> {
            vec![
                line(1, "claimed", json!({})),
                step(2, "workspace-requested fac/8-2"),
                step(2, &format!("workspace-created {NEW_WS}")),
                resumed_launch(NEW_WS),
            ]
        }

        fn rig_holding(names: &[(&str, u128)]) -> Rig {
            let mut rig = Rig::new();
            let mut view = StoreView::builder().online(rig.machine);
            for (name, id) in names {
                view = view.workspace(workspace_record(
                    rig.machine,
                    WorkspaceId(uuid::Uuid::from_u128(*id)),
                    name,
                ));
            }
            rig.view = view.build();
            rig
        }

        fn launch_event(worktree: &str) -> Event {
            Event::SessionLaunched {
                thread_id: "thread-2".into(),
                worktree: Some(worktree.into()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: run_id(1).to_string(),
                    branch: "fac/8-1".into(),
                }),
                base: None,
                title: None,
            }
        }

        #[test]
        fn a_run_resumed_in_place_keeps_the_workspace_its_launch_names() {
            let seen = seen_of(&in_place());
            assert_eq!(
                kept_workspace(&run_id(2), &seen),
                Some(WorkspaceId(uuid::Uuid::from_u128(0xa11)))
            );
        }

        #[test]
        fn a_plain_run_keeps_none() {
            let seen = seen_of(&[line(1, "claimed", json!({})), launched(2)]);
            assert_eq!(kept_workspace(&run_id(2), &seen), None);
        }

        #[test]
        fn a_branch_resume_keeps_none() {
            let seen = seen_of(&branch_resume());
            assert_eq!(kept_workspace(&run_id(2), &seen), None);
        }

        #[test]
        fn live_workspaces_finds_n_workspace_for_n_plus_one() {
            let rig = rig_holding(&[("fac/8-1", 0xa11)]);
            let run = run_id(2);
            rig.write(&run, launch_event(OLD_WS));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
            assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
        }

        #[test]
        fn live_workspaces_finds_the_resume_workspace_n_was_stuck_in() {
            let rig = rig_holding(&[("fac/8-1-r1", 0xa11)]);
            let run = run_id(2);
            rig.write(&run, launch_event(OLD_WS));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
            assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
        }

        #[test]
        fn live_workspaces_finds_the_first_workspace_after_a_second_resume_in_a_row() {
            let rig = rig_holding(&[("fac/8-1", 0xa11)]);
            let run = run_id(3);
            let Event::SessionLaunched {
                thread_id,
                worktree,
                branch,
                ..
            } = launch_event(OLD_WS)
            else {
                unreachable!()
            };
            rig.write(
                &run,
                Event::SessionLaunched {
                    thread_id,
                    worktree,
                    branch,
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: Some(ResumedFrom {
                        run: run_id(2).to_string(),
                        branch: "fac/8-1".into(),
                    }),
                    base: None,
                    title: None,
                },
            );
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
            assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
        }

        #[test]
        fn live_workspaces_of_a_branch_resume_hold_its_own_and_not_the_older_ones() {
            let rig = rig_holding(&[("fac/8-1", 0xa11), ("fac/8-2", 0xa22)]);
            let run = run_id(2);
            rig.step(&run, "workspace-requested fac/8-2");
            rig.step(&run, &format!("workspace-created {NEW_WS}"));
            rig.write(&run, launch_event(NEW_WS));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
            assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa22))]);
        }
    }
    mod the_branch_a_launch_resumed_from {
        use super::*;

        fn the_run() -> RunId {
            RunId::new("rawphp/softfac", 10, 2).unwrap()
        }

        fn resumed_launch(ms: u64, run: &str, branch: &str) -> Line {
            line(
                ms,
                "session_launched",
                json!({
                    "thread_id": "thread-2",
                    "worktree": "/t3/wt2",
                    "branch": "t3code/own",
                    "model_instance": null,
                    "model": null,
                    "resumed_from": {"run": run, "branch": branch},
                }),
            )
        }

        #[test]
        fn is_none_for_a_plain_launch() {
            let seen = seen_of(&[launched(1)]);
            assert_eq!(seen.resumed_from, None);
            assert_eq!(seen.resumed_from_run, None);
            assert_eq!(regate_branch(&seen, &the_run()), None);
        }

        #[test]
        fn names_the_run_and_the_branch_of_the_launch_lines_resumed_from() {
            let seen = seen_of(&[resumed_launch(1, "rawphp__softfac__10__1", "t3code/old")]);
            assert_eq!(seen.resumed_from.as_deref(), Some("t3code/old"));
            assert_eq!(
                seen.resumed_from_run.as_deref(),
                Some("rawphp__softfac__10__1")
            );
            assert_eq!(seen.last_branch.as_deref(), Some("t3code/own"));
        }

        #[test]
        fn is_the_pull_requests_branch_only_for_a_re_gate_session_which_resumed_from_the_run_itself()
         {
            // A re-gate of run 2 launched a session from its pull request's branch: that is
            // where it pushes.
            let regate = seen_of(&[resumed_launch(1, "rawphp__softfac__10__2", "feat/pr-12")]);
            assert_eq!(regate_branch(&regate, &the_run()), Some("feat/pr-12"));
            // A session resumed from attempt 1's branch works on its own branch.
            let resumed = seen_of(&[resumed_launch(1, "rawphp__softfac__10__1", "t3code/old")]);
            assert_eq!(regate_branch(&resumed, &the_run()), None);
        }

        #[test]
        fn is_the_newest_launch_lines() {
            let seen = seen_of(&[
                resumed_launch(1, "rawphp__softfac__10__2", "feat/pr-12"),
                launched(2),
            ]);
            assert_eq!(seen.resumed_from, None);
            assert_eq!(seen.resumed_from_run, None);
            assert_eq!(regate_branch(&seen, &the_run()), None);
        }
    }

    mod the_launch_sending_step_of_a_resume {
        use super::*;

        #[test]
        fn reads_the_branch_of_a_resume_from_an_earlier_runs_branch_with_no_pull_request() {
            let seen = seen_of(&[step(1, "launch-sending resumed-from t3code/abc")]);
            assert!(seen.launch_sent);
            assert_eq!(seen.launch_resumed_from.as_deref(), Some("t3code/abc"));
            assert_eq!(seen.launch_resumed_pr, None);
        }

        #[test]
        fn reads_the_pull_request_of_a_resume_onto_an_open_pull_request_from_the_step_before() {
            let seen = seen_of(&[
                step(
                    1,
                    "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
                ),
                step(2, "launch-sending resumed-from t3code/abc"),
            ]);
            assert_eq!(seen.launch_resumed_from.as_deref(), Some("t3code/abc"));
            assert_eq!(
                seen.launch_resumed_pr.as_deref(),
                Some("https://github.com/rawphp/softfac/pull/12")
            );
        }

        #[test]
        fn takes_no_pull_request_decided_for_another_branch_or_with_no_launch_sending_step_after_it()
         {
            // A decision a crash cut short before its `launch-sending` step, then another decision.
            let other = seen_of(&[
                step(
                    1,
                    "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
                ),
                step(2, "launch-sending resumed-from t3code/def"),
            ]);
            assert_eq!(other.launch_resumed_from.as_deref(), Some("t3code/def"));
            assert_eq!(other.launch_resumed_pr, None);
            let unsent = seen_of(&[step(
                1,
                "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
            )]);
            assert!(!unsent.launch_sent);
            assert_eq!(unsent.launch_resumed_pr, None);
        }

        #[test]
        fn is_none_for_a_plain_launch() {
            let seen = seen_of(&[step(1, "launch-sending")]);
            assert!(seen.launch_sent);
            assert_eq!(seen.launch_resumed_from, None);
            assert_eq!(seen.launch_resumed_pr, None);
        }
    }

    /// What Foundry's launch adds to the runner's steps: it decides, asks for the workspace, and
    /// only then sends.
    mod the_workspace_a_launch_asks_for {
        use super::*;

        /// The workspace and machine of each round workspace read from `steps`.
        fn rounds_of(steps: &[&str]) -> Vec<(String, Option<String>)> {
            let lines: Vec<Line> = steps
                .iter()
                .enumerate()
                .map(|(i, text)| step(i as u64 + 1, text))
                .collect();
            seen_of(&lines)
                .round_workspaces
                .into_iter()
                .map(|round| (round.workspace, round.machine))
                .collect()
        }

        #[test]
        fn reads_a_round_workspace_with_the_machine_the_round_named_before_it() {
            assert_eq!(
                rounds_of(&["resume-machine 1 A", "resume-workspace 1 w"]),
                vec![("w".to_owned(), Some("A".to_owned()))]
            );
        }

        #[test]
        fn keeps_the_machines_of_resume_and_feedback_rounds_apart() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "feedback-machine 1 B",
                    "resume-workspace 1 w"
                ]),
                vec![("w".to_owned(), Some("A".to_owned()))]
            );
        }

        #[test]
        fn forgets_the_workspace_and_the_machine_of_a_round_that_gave_its_machine_up() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 M2",
                    "resume-workspace 1 W2",
                    "resume-machine-given-up 1 M2",
                    "resume-machine 1 M3",
                    "resume-workspace 1 W3",
                ]),
                vec![("W3".to_owned(), Some("M3".to_owned()))]
            );
            assert_eq!(
                rounds_of(&[
                    "feedback-machine 2 M2",
                    "feedback-workspace 2 W2",
                    "resume-workspace 1 W1",
                    "feedback-machine-given-up 2 M2",
                ]),
                vec![("W1".to_owned(), None)]
            );
        }

        #[test]
        fn a_given_up_step_drops_only_the_round_of_its_own_kind_and_count() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                    "feedback-machine 1 B",
                    "feedback-workspace 1 F1",
                    "feedback-machine-given-up 1 B",
                ]),
                vec![("W1".to_owned(), Some("A".to_owned()))]
            );
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                    "resume-machine 2 B",
                    "resume-workspace 2 W2",
                    "resume-machine-given-up 2 B",
                ]),
                vec![("W1".to_owned(), Some("A".to_owned()))]
            );
        }

        #[test]
        fn a_workspace_made_after_its_machine_was_given_up_names_no_machine() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 M2",
                    "resume-machine-given-up 1 M2",
                    "resume-workspace 1 W3",
                ]),
                vec![("W3".to_owned(), None)]
            );
        }

        #[test]
        fn reads_the_round_workspaces_in_ledger_order_whatever_their_kind() {
            assert_eq!(
                rounds_of(&[
                    "feedback-machine 1 B",
                    "feedback-workspace 1 F1",
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                ]),
                vec![
                    ("F1".to_owned(), Some("B".to_owned())),
                    ("W1".to_owned(), Some("A".to_owned())),
                ]
            );
        }

        #[test]
        fn a_new_machine_step_of_a_round_drops_the_workspace_the_round_made_before_it() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                    "resume-machine 1 B",
                ]),
                vec![]
            );
            assert_eq!(
                rounds_of(&[
                    "feedback-machine 1 A",
                    "feedback-workspace 1 W1",
                    "feedback-machine 1 B",
                    "feedback-workspace 1 W2",
                ]),
                vec![("W2".to_owned(), Some("B".to_owned()))]
            );
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                    "resume-machine 2 B",
                    "resume-workspace 2 W2",
                ]),
                vec![
                    ("W1".to_owned(), Some("A".to_owned())),
                    ("W2".to_owned(), Some("B".to_owned())),
                ],
                "a machine step of another round keeps this round's workspace"
            );
        }

        #[test]
        fn a_rounds_newer_workspace_step_takes_the_place_of_its_older_one() {
            assert_eq!(
                rounds_of(&[
                    "resume-machine 1 A",
                    "resume-workspace 1 W1",
                    "feedback-machine 1 B",
                    "feedback-workspace 1 F1",
                    "resume-workspace 1 W2",
                ]),
                vec![
                    ("F1".to_owned(), Some("B".to_owned())),
                    ("W2".to_owned(), Some("A".to_owned())),
                ]
            );
        }

        #[test]
        fn does_not_read_a_round_workspace_of_a_count_that_is_not_canonical() {
            assert_eq!(rounds_of(&["resume-workspace 01 x"]), vec![]);
        }

        #[test]
        fn reads_the_machine_of_the_first_claimed_line() {
            let seen = seen_of(&[
                line(
                    1,
                    "claimed",
                    json!({"machine": "6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b", "github_user": "rawphp"}),
                ),
                line(
                    2,
                    "claimed",
                    json!({"machine": "other", "github_user": "x"}),
                ),
            ]);
            assert_eq!(
                seen.machine.as_deref(),
                Some("6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b")
            );
        }

        #[test]
        fn reads_the_request_and_the_answer_and_forgets_an_answer_to_an_older_request() {
            let asked = seen_of(&[step(1, "workspace-requested fac/8-1")]);
            assert_eq!(asked.workspace_requested.as_deref(), Some("fac/8-1"));
            assert_eq!(asked.workspace, None);
            let answered = seen_of(&[
                step(1, "workspace-requested fac/8-1"),
                step(2, "workspace-created 3a1b"),
            ]);
            assert_eq!(answered.workspace.as_deref(), Some("3a1b"));
            let asked_again = seen_of(&[
                step(1, "workspace-requested fac/8-1"),
                step(2, "workspace-created 3a1b"),
                step(3, "workspace-requested fac/8-1-r1"),
            ]);
            assert_eq!(
                asked_again.workspace_requested.as_deref(),
                Some("fac/8-1-r1")
            );
            assert_eq!(asked_again.workspace, None);
        }

        #[test]
        fn a_resume_decided_before_the_workspace_is_asked_for_is_no_launch_sent() {
            let seen = seen_of(&[
                step(
                    1,
                    "launch-pull-request fac/8-1 https://github.com/rawphp/softfac/pull/12",
                ),
                step(2, "launch-resuming fac/8-1"),
            ]);
            assert!(!seen.launch_sent);
            assert_eq!(seen.launch_resumed_from.as_deref(), Some("fac/8-1"));
            assert_eq!(
                seen.launch_resumed_pr.as_deref(),
                Some("https://github.com/rawphp/softfac/pull/12")
            );
        }

        #[test]
        fn the_launch_sending_step_of_the_same_branch_keeps_the_pull_request_decided_before() {
            let seen = seen_of(&[
                step(
                    1,
                    "launch-pull-request fac/8-1 https://github.com/rawphp/softfac/pull/12",
                ),
                step(2, "launch-resuming fac/8-1"),
                step(3, "workspace-requested fac/8-2"),
                step(4, "launch-sending resumed-from fac/8-1"),
            ]);
            assert!(seen.launch_sent);
            assert_eq!(
                seen.launch_resumed_pr.as_deref(),
                Some("https://github.com/rawphp/softfac/pull/12")
            );
        }
    }

    mod a_cancelled_forward_wait {
        use super::*;

        fn sent_back(ms: u64, ordinal: u32) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": 1, "run_ordinal": ordinal}),
            )
        }

        #[test]
        fn a_forward_wait_no_send_follows_is_idle() {
            assert_eq!(
                seen_of(&[step(1, "forward-wait 2")]).idle_forward_wait,
                Some(2)
            );
            assert_eq!(
                seen_of(&[
                    step(1, "forward-wait 2"),
                    line(2, "comment_forwarded", json!({"comment_id": "5"}))
                ])
                .idle_forward_wait,
                None
            );
            assert_eq!(
                seen_of(&[step(1, "forward-wait 2"), step(2, "body-edit-forwarded x")])
                    .idle_forward_wait,
                None
            );
            assert_eq!(
                seen_of(&[step(1, "forward-wait 2"), step(2, "comment-dropped 7")])
                    .idle_forward_wait,
                Some(2)
            );
        }

        #[test]
        fn a_cancel_for_the_idle_marker_clears_the_wait_and_restores_the_last_wait() {
            let seen = seen_of(&[
                step(1, "forward-wait 2"),
                step(2, "forward-wait-cancelled 2"),
            ]);
            assert_eq!(seen.waiting_after, None);
            assert_eq!(seen.last_wait, None);
            assert_eq!(seen.idle_forward_wait, None);

            let after = seen_of(&[
                sent_back(1, 1),
                step(2, "forward-wait 2"),
                step(3, "forward-wait-cancelled 2"),
            ]);
            assert_eq!(after.waiting_after, None);
            assert_eq!(after.last_wait, Some(1));
        }

        #[test]
        fn a_cancel_does_not_undo_a_marker_a_send_used() {
            let seen = seen_of(&[
                step(1, "forward-wait 2"),
                line(2, "comment_forwarded", json!({"comment_id": "5"})),
                step(3, "forward-wait-cancelled 2"),
            ]);
            assert_eq!(seen.waiting_after, Some(2));
            assert_eq!(seen.last_wait, Some(2));
        }

        #[test]
        fn a_cancel_for_another_ordinal_or_one_that_only_looks_like_one_changes_nothing() {
            let other = seen_of(&[
                step(1, "forward-wait 2"),
                step(2, "forward-wait-cancelled 3"),
            ]);
            assert_eq!(other.waiting_after, Some(2));
            for bad in [
                "forward-wait-cancelled 02",
                "forward-wait-cancelled x",
                "forward-wait-cancelled 2 ",
            ] {
                let seen = seen_of(&[step(1, "forward-wait 2"), step(2, bad)]);
                assert_eq!(seen.waiting_after, Some(2), "{bad}");
                assert_eq!(seen.last_wait, Some(2), "{bad}");
            }
        }

        #[test]
        fn an_idle_marker_is_proven_refused_only_when_every_send_under_it_has_a_refused_line() {
            // Each line as `forward` writes it: the step, and the command id of the send in its cause.
            fn sending(text: &str, command: Option<&str>) -> Line {
                let mut line = step(1, text);
                line.cause = command.map(
                    |command| json!({"step": "forward", "reason": "seed", "command": command}),
                );
                line
            }
            const A: &str = "softfac:rawphp/softfac#10:comment:7";
            const B: &str = "softfac:rawphp/softfac#10:body:x";
            let proven = |lines: Vec<Line>| seen_of(&lines).refused_forward_wait;
            // The one send under it has no outcome yet: it may have gone in.
            assert_eq!(proven(vec![sending("forward-wait 2", Some(A))]), None);
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A))
                ]),
                Some(2)
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(B)),
                    sending("body-edit-refused x", Some(B))
                ]),
                Some(2)
            );
            // Each further send writes the marker again before it goes out.
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A)),
                    sending("forward-wait 2", Some(B)),
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A)),
                    sending("forward-wait 2", Some(B)),
                    sending("body-edit-refused x", Some(B)),
                ]),
                Some(2)
            );
            // A send with no outcome stays open until a refusal names its command id: one
            // result is kept per command id, so refusing the resend proves the lost send never
            // went in.
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("forward-wait 2", Some(B)),
                    sending("body-edit-refused x", Some(B)),
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A)),
                ]),
                Some(2)
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(B))
                ]),
                None
            );
            // A marker that names no send (an older build's) or a refusal that names none
            // proves nothing.
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", None),
                    sending("comment-refused 7", Some(A))
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", None),
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A)),
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", None)
                ]),
                None
            );
            // A drop notice is not an outcome of a send.
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-dropped 7", Some(A))
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    line(2, "comment_forwarded", json!({"comment_id": "5"})),
                    sending("comment-refused 7", Some(A)),
                ]),
                None
            );
            assert_eq!(
                proven(vec![
                    sending("forward-wait 2", Some(A)),
                    sending("comment-refused 7", Some(A)),
                    step(3, "forward-wait-cancelled 2"),
                ]),
                None
            );
            assert_eq!(proven(vec![sending("comment-refused 7", Some(A))]), None);
        }

        #[test]
        fn a_cancel_after_markers_written_again_restores_the_wait_from_before_the_first() {
            let seen = seen_of(&[
                sent_back(1, 1),
                step(2, "forward-wait 2"),
                step(3, "comment-refused 7"),
                step(4, "forward-wait 2"),
                step(5, "body-edit-refused x"),
                step(6, "forward-wait-cancelled 2"),
            ]);
            assert_eq!(seen.waiting_after, None);
            assert_eq!(seen.last_wait, Some(1));
            assert_eq!(seen.idle_forward_wait, None);
        }

        #[test]
        fn a_new_session_forgets_an_idle_marker() {
            let seen = seen_of(&[step(1, "forward-wait 2"), launched(2)]);
            assert_eq!(seen.idle_forward_wait, None);
        }
    }

    mod the_checks_read {
        use super::*;

        const SHA: &str = "0123456789ABCDEF0123456789abcdef01234567";

        fn checks_read(ms: u64, checks: &[(&str, &str)]) -> Line {
            let checks: Vec<Value> = checks
                .iter()
                .map(|(name, state)| json!({"name": name, "state": state}))
                .collect();
            line(ms, "checks_read", json!({"sha": SHA, "checks": checks}))
        }

        fn failed_check(name: &str) -> CheckStatus {
            CheckStatus {
                name: name.into(),
                state: CheckState::Failed,
                conclusion: String::new(),
                url: None,
            }
        }

        #[test]
        fn checks_passed_is_the_newest_all_passed_checks_reads_lower_case_sha_and_null_for_any_other_read()
         {
            let mixed = checks_read(1, &[("gate", "passed"), ("lint", "failed")]);
            let all_passed = checks_read(2, &[("gate", "passed"), ("lint", "passed")]);
            let later_mixed = checks_read(3, &[("gate", "passed"), ("lint", "pending")]);
            assert_eq!(seen_of(std::slice::from_ref(&mixed)).checks_passed, None);
            assert_eq!(
                seen_of(&[mixed.clone(), all_passed.clone()]).checks_passed,
                Some(SHA.to_lowercase())
            );
            assert_eq!(
                seen_of(&[mixed, all_passed.clone(), later_mixed]).checks_passed,
                None
            );
            assert_eq!(
                seen_of(&[all_passed, checks_read(4, &[])]).checks_passed,
                None
            );
        }

        #[test]
        fn a_pass_recorded_after_a_read_clears_it_the_new_passs_checks_are_read_afresh() {
            let all_passed = checks_read(1, &[("gate", "passed")]);
            let failed = checks_read(1, &[("gate", "failed")]);
            let passed_again = step(2, &format!("gate-passed {} 2", SHA.to_lowercase()));
            assert_eq!(
                seen_of(&[all_passed, passed_again.clone()]).checks_passed,
                None
            );
            assert_eq!(seen_of(&[failed, passed_again]).checks_failed, None);
        }

        #[test]
        fn checks_failed_names_the_failed_checks_of_the_newest_failing_read_and_a_later_read_keeps_it()
         {
            let failing = checks_read(
                1,
                &[("gate", "failed"), ("lint", "pending"), ("docs", "failed")],
            );
            let want = ChecksFailed {
                sha: SHA.to_lowercase(),
                attempt: None,
                failed: vec![failed_check("gate"), failed_check("docs")],
            };
            assert_eq!(
                seen_of(std::slice::from_ref(&failing)).checks_failed,
                Some(want.clone())
            );
            let later_passed = checks_read(
                2,
                &[("gate", "passed"), ("lint", "passed"), ("docs", "passed")],
            );
            assert_eq!(seen_of(&[failing, later_passed]).checks_failed, Some(want));
            assert_eq!(
                seen_of(&[checks_read(1, &[("gate", "pending")])]).checks_failed,
                None
            );
        }

        #[test]
        fn checks_timed_out_is_the_read_the_wait_running_out_wrote_and_no_other_unfinished_read() {
            let pending = [("gate", "passed"), ("lint", "pending")];
            let timed_out = |checks: &[(&str, &str)]| {
                with_cause(
                    checks_read(1, checks),
                    json!({"step": "gate", "reason": "checks-timed-out", "attempt": 1}),
                )
            };
            assert_eq!(
                seen_of(&[timed_out(&pending)]).checks_timed_out,
                Some(ChecksTimedOut {
                    sha: SHA.to_lowercase(),
                    attempt: Some(1),
                    missing: false
                })
            );
            assert_eq!(
                seen_of(&[timed_out(&[("gate", "missing")])]).checks_timed_out,
                Some(ChecksTimedOut {
                    sha: SHA.to_lowercase(),
                    attempt: Some(1),
                    missing: true
                })
            );
            // A read with checks still running that the wait did not end decides nothing.
            assert_eq!(seen_of(&[checks_read(1, &pending)]).checks_timed_out, None);
            let recorded = with_cause(
                checks_read(1, &pending),
                json!({"step": "gate", "reason": "progress"}),
            );
            assert_eq!(seen_of(&[recorded]).checks_timed_out, None);
        }

        #[test]
        fn a_decision_is_kept_for_the_attempt_its_cause_names_and_a_passed_read_keeps_its_details()
        {
            let cause = |reason: &str, attempt: u32| json!({"step": "gate", "reason": reason, "attempt": attempt});
            let failed = with_cause(
                checks_read(1, &[("gate", "failed")]),
                cause("required-checks-failed", 2),
            );
            let timed_out = with_cause(
                checks_read(2, &[("gate", "missing")]),
                cause(CHECKS_TIMED_OUT, 3),
            );
            let pending = with_cause(checks_read(3, &[("gate", "pending")]), cause("x", 4));
            let seen = seen_of(&[failed, timed_out, pending]);
            assert_eq!(
                seen.checks_failed.map(|failed| failed.attempt),
                Some(Some(2))
            );
            assert_eq!(
                seen.checks_timed_out,
                Some(ChecksTimedOut {
                    sha: SHA.to_lowercase(),
                    attempt: Some(3),
                    missing: true
                })
            );
            let detailed = line(
                4,
                "checks_read",
                json!({"sha": SHA, "checks": [{"name": "gate", "state": "passed",
                    "conclusion": "success", "url": "https://github.com/o/r/actions/runs/1"}]}),
            );
            let seen = seen_of(std::slice::from_ref(&detailed));
            assert_eq!(
                seen.checks_passed_read,
                [CheckStatus {
                    name: "gate".into(),
                    state: CheckState::Passed,
                    conclusion: "success".into(),
                    url: Some("https://github.com/o/r/actions/runs/1".into()),
                }]
            );
            let later = seen_of(&[detailed, checks_read(5, &[("gate", "pending")])]);
            assert!(later.checks_passed_read.is_empty());
        }
    }

    mod gating_again {
        use super::*;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const PUSHED: &str = "7e6d5c4b3a291807f6e5d4c3b2a190817263a4b5";
        const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
        const MOVED: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";

        fn the_run() -> RunId {
            RunId::new("rawphp/softfac", 10, 1).unwrap()
        }

        fn checkout(ms: u64, base: &str) -> Line {
            line(
                ms,
                "gate_checkout",
                json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": base}),
            )
        }

        fn command(ms: u64) -> Line {
            line(
                ms,
                "gate_command",
                json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
            )
        }

        fn passed(ms: u64) -> Line {
            with_cause(
                step(ms, &format!("gate-passed {HEAD} 1")),
                json!({"step": "gate", "reason": "gate-passed", "attempt": 1}),
            )
        }

        /// A pass on `HEAD` against `BASE`, then `pr-open`.
        fn pass() -> Vec<Line> {
            vec![
                launched(1),
                line(
                    2,
                    "pr_opened",
                    json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                ),
                checkout(3, BASE),
                command(4),
                passed(5),
                step(6, "gate-results-posted"),
                moved(7, "building", "pr-open"),
            ]
        }

        fn regated(ms: u64, sha: &str, base: &str, previous: &str) -> Line {
            line(
                ms,
                "gate_regate",
                json!({"sha": sha, "base_sha": base, "previous_base_sha": previous, "conflict": true}),
            )
        }

        /// A line an older factory wrote: no `conflict` field, whatever started it.
        fn regated_before(ms: u64, sha: &str, base: &str, previous: &str) -> Line {
            line(
                ms,
                "gate_regate",
                json!({"sha": sha, "base_sha": base, "previous_base_sha": previous}),
            )
        }

        fn relaunching(ms: u64) -> Line {
            line(
                ms,
                "regate_relaunching",
                json!({"attempt": 2, "branch": "t3code/abc", "message": "boom"}),
            )
        }

        #[test]
        fn has_no_re_gate_under_way_before_a_gate_regate_line() {
            let seen = seen_of(&pass());
            assert!(!seen.regating);
            assert_eq!(seen.regate_moved, None);
            assert!(!seen.regate_passed);
            assert!(!seen.regate_sent_back);
            assert_eq!(seen.relaunch, None);
        }

        #[test]
        fn is_under_way_from_a_gate_regate_line_and_says_what_started_it() {
            let seen = seen_of(&plus(&pass(), vec![regated(8, HEAD, MOVED, BASE)]));
            assert!(seen.regating);
            // The head did not move: the base alone starts no gate, so only a conflict is left.
            assert_eq!(seen.regate_moved, Some(Moved::Conflict));
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated(8, PUSHED, BASE, BASE)])).regate_moved,
                Some(Moved::Head)
            );
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated(8, PUSHED, MOVED, BASE)])).regate_moved,
                Some(Moved::Both)
            );
        }

        #[test]
        fn says_a_conflict_when_a_pass_is_on_record_and_nothing_moved_and_nothing_with_no_pass() {
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated(8, HEAD, BASE, BASE)])).regate_moved,
                Some(Moved::Conflict)
            );
            assert_eq!(
                seen_of(&[launched(1), regated(2, HEAD, BASE, BASE)]).regate_moved,
                None
            );
        }

        #[test]
        fn says_an_earlier_factory_began_it_for_an_older_line_with_the_head_unchanged() {
            // A base move or a conflict under the older rule: the line does not say which.
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated_before(8, HEAD, MOVED, BASE)])).regate_moved,
                Some(Moved::Earlier)
            );
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated_before(8, HEAD, BASE, BASE)])).regate_moved,
                Some(Moved::Earlier)
            );
            // A moved head is read from the shas, marker or not.
            assert_eq!(
                seen_of(&plus(&pass(), vec![regated_before(8, PUSHED, MOVED, BASE)])).regate_moved,
                Some(Moved::Both)
            );
            assert_eq!(
                seen_of(&[launched(1), regated_before(2, HEAD, BASE, BASE)]).regate_moved,
                None
            );
        }

        #[test]
        fn keeps_the_newest_lines_answer_when_another_line_follows() {
            let seen = seen_of(&plus(
                &pass(),
                vec![
                    regated(8, HEAD, MOVED, BASE),
                    regated(9, PUSHED, BASE, BASE),
                ],
            ));
            assert_eq!(seen.regate_moved, Some(Moved::Head));
        }

        #[test]
        fn records_a_pass_of_the_re_gate_and_drops_it_with_the_posted_results() {
            let again = plus(
                &pass(),
                vec![regated(8, HEAD, MOVED, BASE), command(9), passed(10)],
            );
            assert!(seen_of(&again).regate_passed);
            assert!(seen_of(&again).regating);
            let posted = seen_of(&plus(&again, vec![step(11, "gate-results-posted")]));
            assert!(!posted.regating);
            assert!(!posted.regate_passed);
            // A pass that is not a re-gate's is not a regate pass.
            assert!(!seen_of(&[launched(1), command(2), passed(3)]).regate_passed);
        }

        #[test]
        fn a_re_gate_pass_owes_the_ready_state_again_unless_its_cause_says_it_is_clean() {
            let before = plus(&pass(), vec![regated(8, HEAD, MOVED, BASE), command(9)]);
            let clean = with_cause(
                passed(10),
                json!({"step": "gate", "reason": "gate-passed-clean", "attempt": 1}),
            );
            assert!(!seen_of(&plus(&before, vec![clean])).regate_pass_reassert);
            // `gate-passed` is what a resumed call writes, and what every pass said before the
            // clean reason existed, when every resumed pass set the ready state again.
            assert!(seen_of(&plus(&before, vec![passed(10)])).regate_pass_reassert);
            let mut no_cause = passed(10);
            no_cause.cause = None;
            assert!(seen_of(&plus(&before, vec![no_cause])).regate_pass_reassert);
        }

        #[test]
        fn records_a_failure_of_the_re_gate_as_sent_back_until_the_state_changes() {
            let sent = plus(
                &pass(),
                vec![
                    regated(8, HEAD, MOVED, BASE),
                    line(9, "gate_sent_back", json!({"attempt": 2, "run_ordinal": 0})),
                ],
            );
            assert!(seen_of(&sent).regate_sent_back);
            let back = seen_of(&plus(&sent, vec![moved(10, "pr-open", "building")]));
            assert!(!back.regate_sent_back);
            assert!(!back.regating);
            assert!(
                !seen_of(&plus(
                    &pass(),
                    vec![line(
                        8,
                        "gate_sent_back",
                        json!({"attempt": 2, "run_ordinal": 3})
                    )]
                ))
                .regate_sent_back
            );
        }

        #[test]
        fn holds_a_relaunch_from_its_decision_until_the_state_changes() {
            let seen = seen_of(&plus(
                &pass(),
                vec![regated(8, HEAD, MOVED, BASE), relaunching(9)],
            ));
            assert_eq!(
                seen.relaunch,
                Some(Relaunch {
                    fixes: Fixes::Regate { attempt: 2 },
                    branch: "t3code/abc".into(),
                    message: "boom".into(),
                })
            );
            assert_eq!(
                seen.sending,
                Some(Sending {
                    attempt: 2,
                    run_ordinal: 0
                })
            );
            assert!(!seen.relaunch_launched);
            assert_eq!(pending_relaunch(&seen), seen.relaunch.as_ref());
            assert_eq!(
                seen_of(&plus(
                    &pass(),
                    vec![relaunching(9), moved(10, "pr-open", "building")]
                ))
                .relaunch,
                None
            );
        }

        #[test]
        fn is_no_longer_pending_once_a_session_is_launched_after_the_decision() {
            let seen = seen_of(&plus(&pass(), vec![relaunching(9), launched(10)]));
            assert!(seen.relaunch_launched);
            assert_eq!(pending_relaunch(&seen), None);
            assert!(seen.relaunch.is_some());
            assert_eq!(pending_relaunch(&seen_of(&pass())), None);
        }

        #[test]
        fn forgets_a_relaunch_launch_on_a_later_relaunch_decision_but_not_gate_sending() {
            let launched_after = plus(&pass(), vec![relaunching(8), launched(9)]);
            assert!(seen_of(&launched_after).relaunch_launched);
            let after_gate_sending =
                seen_of(&plus(&launched_after, vec![step(10, "gate-sending 2 1")]));
            assert!(after_gate_sending.relaunch_launched);
            assert_eq!(pending_relaunch(&after_gate_sending), None);
            let after_relaunch = seen_of(&plus(&launched_after, vec![relaunching(10)]));
            assert!(!after_relaunch.relaunch_launched);
            assert!(pending_relaunch(&after_relaunch).is_some());
        }

        #[test]
        fn reads_a_feedback_relaunch_which_is_no_attempt_and_no_gate_sending() {
            let seen = seen_of(&plus(
                &pass(),
                vec![line(
                    8,
                    "feedback_relaunching",
                    json!({"n": 3, "branch": "t3code/abc", "items": ["review:1"], "message": "fix it"}),
                )],
            ));
            let relaunch = seen.relaunch.clone().unwrap();
            assert_eq!(
                relaunch,
                Relaunch {
                    fixes: Fixes::Feedback { n: 3 },
                    branch: "t3code/abc".into(),
                    message: "fix it".into(),
                }
            );
            assert_eq!(seen.sending, None);
            assert_eq!(regate_attempt(&relaunch), None);
            assert_eq!(
                relaunch_command_id(&relaunch, &the_run()),
                "softfac:rawphp__softfac__10__1:feedback:3"
            );
        }

        #[test]
        fn names_a_re_gate_relaunchs_attempt_and_command_id() {
            let seen = seen_of(&plus(&pass(), vec![relaunching(8)]));
            let relaunch = seen.relaunch.unwrap();
            assert_eq!(regate_attempt(&relaunch), Some(2));
            assert_eq!(
                relaunch_command_id(&relaunch, &the_run()),
                "softfac:rawphp__softfac__10__1:regate:2"
            );
        }

        mod the_report_window {
            use super::*;

            const REPORT_URL: &str = "https://github.com/rawphp/softfac/pull/12";

            fn reported(ms: u64) -> Line {
                line(ms, "pr_opened", json!({"pr": 12, "url": REPORT_URL}))
            }

            fn sent_back(ms: u64) -> Line {
                line(
                    ms,
                    "gate_sent_back",
                    json!({"attempt": 1, "run_ordinal": 1}),
                )
            }

            fn without_a_report() -> Vec<Line> {
                vec![
                    launched(1),
                    checkout(3, BASE),
                    command(4),
                    passed(5),
                    step(6, "gate-results-posted"),
                    moved(7, "building", "pr-open"),
                ]
            }

            #[test]
            fn records_the_time_of_the_newest_report_and_clears_it_with_the_report() {
                assert_eq!(seen_of(&[]).pr_reported_ms, None);
                assert_eq!(seen_of(&[launched(1), reported(2)]).pr_reported_ms, Some(2));
                assert_eq!(
                    seen_of(&[launched(1), reported(2), reported(9)]).pr_reported_ms,
                    Some(9)
                );
                let sent = seen_of(&[launched(1), reported(2), sent_back(4)]);
                assert!(!sent.pr_reported);
                assert_eq!(sent.pr_reported_ms, None);
                let building = seen_of(&plus(&pass(), vec![moved(8, "pr-open", "building")]));
                assert!(!building.pr_reported);
                assert_eq!(building.pr_reported_ms, None);
            }

            #[test]
            fn starts_at_the_report_when_it_came_before_the_gate_pass() {
                let seen = seen_of(&pass());
                assert_eq!(seen.pass.as_ref().map(|p| p.at_ms), Some(5));
                assert_eq!(seen.pr_open_since, Some(2));
            }

            fn with_a_step_after_the_report(text: &str) -> Vec<Line> {
                let mut lines = pass();
                let at = lines
                    .iter()
                    .position(|line| line.event == "pr_opened")
                    .unwrap();
                lines.insert(at + 1, step(2, text));
                lines
            }

            #[test]
            fn starts_at_the_moment_comments_are_unread_from_when_it_is_before_the_report() {
                let seen = seen_of(&with_a_step_after_the_report("comments-unread-from 1"));
                assert_eq!(seen.pr_open_since, Some(1));
                assert_eq!(seen.pr_open_reached_ms, Some(5));
            }

            #[test]
            fn starts_at_the_report_when_comments_are_unread_from_a_later_moment() {
                let seen = seen_of(&with_a_step_after_the_report("comments-unread-from 3"));
                assert_eq!(seen.pr_open_since, Some(2));
            }

            #[test]
            fn starts_at_the_earliest_moment_comments_are_unread_from() {
                let mut lines = with_a_step_after_the_report("comments-unread-from 1");
                let at = lines
                    .iter()
                    .position(|line| line.event == "pr_opened")
                    .unwrap();
                lines.insert(at + 2, step(2, "comments-unread-from 2"));
                assert_eq!(seen_of(&lines).pr_open_since, Some(1));
            }

            #[test]
            fn starts_at_the_second_report_though_comments_were_unread_at_the_first() {
                let seen = seen_of(&[
                    launched(1),
                    reported(3),
                    step(3, "comments-unread-from 2"),
                    checkout(4, BASE),
                    command(5),
                    sent_back(6),
                    reported(10),
                    checkout(11, BASE),
                    command(12),
                    passed(13),
                    step(14, "gate-results-posted"),
                    moved(15, "building", "pr-open"),
                ]);
                assert_eq!(seen.pr_open_since, Some(10));
            }

            #[test]
            fn starts_at_the_gate_pass_when_no_report_is_on_record() {
                assert_eq!(seen_of(&without_a_report()).pr_open_since, Some(5));
            }

            #[test]
            fn starts_at_the_gate_pass_when_it_is_earlier_than_the_report() {
                let seen = seen_of(&[
                    launched(1),
                    checkout(3, BASE),
                    command(4),
                    passed(5),
                    reported(6),
                    moved(7, "building", "pr-open"),
                ]);
                assert_eq!(seen.pr_open_since, Some(5));
            }

            #[test]
            fn starts_at_the_second_report_after_a_send_back() {
                let seen = seen_of(&[
                    launched(1),
                    reported(2),
                    checkout(3, BASE),
                    command(4),
                    sent_back(5),
                    reported(10),
                    checkout(11, BASE),
                    command(12),
                    passed(13),
                    step(14, "gate-results-posted"),
                    moved(15, "building", "pr-open"),
                ]);
                assert_eq!(seen.pr_reported_ms, Some(10));
                assert_eq!(seen.pr_open_since, Some(10));
            }

            #[test]
            fn starts_at_the_report_on_a_pr_open_reached_again_after_a_feedback_relaunch() {
                let relaunched = plus(
                    &pass(),
                    vec![
                        line(
                            8,
                            "feedback_relaunching",
                            json!({"n": 1, "branch": "t3code/abc", "items": ["review:11"], "message": "Feedback 1 of 1"}),
                        ),
                        launched(9),
                        moved(10, "pr-open", "building"),
                    ],
                );
                let again = plus(
                    &relaunched,
                    vec![
                        reported(20),
                        checkout(21, BASE),
                        command(22),
                        passed(25),
                        step(26, "gate-results-posted"),
                        moved(27, "building", "pr-open"),
                    ],
                );
                let seen = seen_of(&again);
                assert_eq!(seen.pr_open_since, Some(20));
                assert_eq!(seen.pr_open_reached_ms, Some(25));
                let report_after_the_pass = plus(
                    &relaunched,
                    vec![
                        checkout(21, BASE),
                        command(22),
                        passed(25),
                        reported(26),
                        step(27, "gate-results-posted"),
                        moved(28, "building", "pr-open"),
                    ],
                );
                let seen = seen_of(&report_after_the_pass);
                assert_eq!(seen.pr_open_since, Some(25));
                assert_eq!(seen.pr_open_reached_ms, Some(25));
            }
        }

        mod instructor_feedback {
            use super::*;

            fn deciding(ms: u64, n: u32, items: &[&str]) -> Line {
                line(
                    ms,
                    "feedback_relaunching",
                    json!({"n": n, "branch": "t3code/abc", "items": items, "message": "Feedback 1 of 1"}),
                )
            }

            mod that_leaves_items_out {
                use super::*;

                fn leaving(ms: u64, n: u32, left: &[&str]) -> Line {
                    line(
                        ms,
                        "feedback_relaunching",
                        json!({"n": n, "branch": "t3code/abc", "items": ["review:11"], "left": left, "message": "m"}),
                    )
                }

                fn open_again(ms: u64) -> Vec<Line> {
                    vec![
                        moved(ms, "pr-open", "building"),
                        line(
                            ms + 1,
                            "pr_opened",
                            json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                        ),
                        passed(ms + 5),
                        moved(ms + 6, "building", "pr-open"),
                    ]
                }

                #[test]
                fn keeps_their_ids_and_the_report_they_were_read_from() {
                    let before = seen_of(&pass()).pr_open_since;
                    assert!(before.is_some());
                    let seen = seen_of(&plus(
                        &pass(),
                        vec![
                            leaving(8, 1, &["review:9", "issue-comment:4"]),
                            leaving(9, 1, &["review:9", "issue-comment:4"]),
                        ],
                    ));
                    assert_eq!(seen.feedback_left, ["review:9", "issue-comment:4"]);
                    assert_eq!(seen.feedback_left_since, before);
                    assert!(!seen.feedback_sent.contains("review:9"));
                }

                #[test]
                fn keeps_the_first_report_when_the_next_round_leaves_some_too() {
                    let first = plus(&pass(), vec![leaving(8, 1, &["review:9", "review:10"])]);
                    let second = plus(
                        &plus(&first, open_again(20)),
                        vec![leaving(40, 2, &["review:10"])],
                    );
                    let seen = seen_of(&second);
                    assert_eq!(seen.feedback_left, ["review:10"]);
                    assert_eq!(seen.feedback_left_since, seen_of(&pass()).pr_open_since);
                }

                #[test]
                fn is_forgotten_once_a_round_leaves_none() {
                    let first = plus(&pass(), vec![leaving(8, 1, &["review:9"])]);
                    let second = plus(
                        &plus(&first, open_again(20)),
                        vec![deciding(40, 2, &["review:9"])],
                    );
                    let seen = seen_of(&second);
                    assert!(seen.feedback_left.is_empty());
                    assert_eq!(seen.feedback_left_since, None);
                }

                #[test]
                fn is_undelivered_from_its_decision_until_a_session_is_launched() {
                    let since_ms = seen_of(&pass()).pr_open_since.unwrap();
                    let undelivered = |items: &[&str]| {
                        Some(FeedbackUndelivered {
                            items: items.iter().map(|id| id.to_string()).collect(),
                            since_ms,
                        })
                    };
                    let decided = plus(&pass(), vec![deciding(8, 1, &["review:9"])]);
                    assert_eq!(
                        seen_of(&decided).feedback_undelivered,
                        undelivered(&["review:9"])
                    );
                    let again = plus(&decided, vec![deciding(9, 1, &["review:9", "review:10"])]);
                    assert_eq!(
                        seen_of(&again).feedback_undelivered,
                        undelivered(&["review:9", "review:10"])
                    );
                    let stuck = plus(&again, vec![moved(10, "pr-open", "stuck")]);
                    assert_eq!(
                        seen_of(&stuck).feedback_undelivered,
                        undelivered(&["review:9", "review:10"])
                    );
                    let session = plus(&again, vec![launched(10)]);
                    assert_eq!(seen_of(&session).feedback_undelivered, None);
                }

                #[test]
                fn is_undelivered_from_the_report_the_run_it_resumes_read_it_from() {
                    let carried = line(
                        1,
                        "feedback_left",
                        json!({"items": ["review:9"], "since_ms": 1}),
                    );
                    let resumed = plus(
                        &plus(&[carried], pass()),
                        vec![deciding(8, 1, &["review:9"])],
                    );
                    assert_eq!(
                        seen_of(&resumed).feedback_undelivered,
                        Some(FeedbackUndelivered {
                            items: vec!["review:9".into()],
                            since_ms: 1
                        })
                    );
                }

                #[test]
                fn is_restored_in_the_run_that_resumes_it_until_a_round_leaves_none() {
                    let carried = line(
                        1,
                        "feedback_left",
                        json!({"items": ["review:9", "issue-comment:4"], "since_ms": 1}),
                    );
                    let resumed = plus(&[carried], pass());
                    let seen = seen_of(&resumed);
                    assert_eq!(seen.feedback_left, ["review:9", "issue-comment:4"]);
                    assert_eq!(seen.feedback_left_since, Some(1));

                    let some = seen_of(&plus(&resumed, vec![leaving(8, 1, &["review:9"])]));
                    assert_eq!(some.feedback_left, ["review:9"]);
                    assert_eq!(some.feedback_left_since, Some(1));

                    let none = seen_of(&plus(&resumed, vec![deciding(8, 1, &["review:9"])]));
                    assert!(none.feedback_left.is_empty());
                    assert_eq!(none.feedback_left_since, None);
                }
            }

            #[test]
            fn is_a_relaunch_that_is_pending_until_the_session_is_recorded_then_only_the_transition_is_left()
             {
                let decided = seen_of(&plus(
                    &pass(),
                    vec![deciding(8, 1, &["review:11", "issue-comment:42"])],
                ));
                assert_eq!(
                    pending_relaunch(&decided),
                    Some(&Relaunch {
                        fixes: Fixes::Feedback { n: 1 },
                        branch: "t3code/abc".into(),
                        message: "Feedback 1 of 1".into(),
                    })
                );
                assert_eq!(committing_feedback(&decided), None);
                // The items are named for good, and the relaunch is counted.
                assert_eq!(
                    decided.feedback_sent.iter().cloned().collect::<Vec<_>>(),
                    ["issue-comment:42", "review:11"]
                );
                assert_eq!(decided.feedback_relaunches, 1);
                assert_eq!(decided.feedback_last_items, 2);

                let launched_seen = seen_of(&plus(
                    &pass(),
                    vec![
                        deciding(8, 1, &["review:11", "issue-comment:42"]),
                        launched(9),
                    ],
                ));
                assert_eq!(pending_relaunch(&launched_seen), None);
                assert_ne!(committing_feedback(&launched_seen), None);

                let committed = seen_of(&plus(
                    &pass(),
                    vec![
                        deciding(8, 1, &["review:11", "issue-comment:42"]),
                        launched(9),
                        moved(10, "pr-open", "building"),
                    ],
                ));
                assert_eq!(pending_relaunch(&committed), None);
                assert_eq!(committing_feedback(&committed), None);
                assert_eq!(committed.feedback_relaunches, 1);
                assert_eq!(committed.feedback_sent.len(), 2);
            }

            #[test]
            fn is_not_committing_for_a_re_gate_relaunch() {
                let seen = seen_of(&plus(&pass(), vec![relaunching(8), launched(9)]));
                assert_eq!(committing_feedback(&seen), None);
            }

            #[test]
            fn counts_the_highest_relaunch_and_takes_the_item_count_of_the_newest() {
                let seen = seen_of(&plus(
                    &pass(),
                    vec![
                        deciding(8, 1, &["review:1", "review:2"]),
                        deciding(9, 2, &["review:3"]),
                    ],
                ));
                assert_eq!(seen.feedback_relaunches, 2);
                assert_eq!(seen.feedback_last_items, 1);
                assert_eq!(seen.feedback_sent.len(), 3);
                assert_eq!(seen_of(&pass()).feedback_relaunches, 0);
                assert_eq!(seen_of(&pass()).feedback_last_items, 0);
            }

            #[test]
            fn names_the_items_a_forward_sent_into_a_paused_session_as_sent_too() {
                let seen = seen_of(&plus(
                    &pass(),
                    vec![line(
                        8,
                        "feedback_forwarding",
                        json!({"n": 1, "run_ordinal": 2, "items": ["issue-comment:7"], "message": "m"}),
                    )],
                ));
                assert_eq!(
                    seen.feedback_sent.into_iter().collect::<Vec<_>>(),
                    ["issue-comment:7"]
                );
                assert_eq!(seen.feedback_relaunches, 0);
            }

            #[test]
            fn is_no_gate_attempt_and_no_re_gate() {
                let before = seen_of(&pass());
                let seen = seen_of(&plus(
                    &pass(),
                    vec![
                        deciding(8, 1, &["review:11"]),
                        launched(9),
                        moved(10, "pr-open", "building"),
                    ],
                ));
                assert_eq!(seen.sending, before.sending);
                assert_eq!(seen.sent_back_attempts, before.sent_back_attempts);
                assert_eq!(seen.command_attempts, before.command_attempts);
                assert_eq!(next_gate_attempt(&seen), next_gate_attempt(&before));
                assert!(!(seen.regating || seen.regate_passed || seen.regate_sent_back));
            }

            #[test]
            fn closes_a_passed_attempt_so_the_next_gate_is_a_new_attempt() {
                let seen = seen_of(&pass());
                assert_eq!(seen.pass.as_ref().map(|p| p.attempt), Some(1));
                assert_eq!(next_gate_attempt(&seen), 2);
            }

            #[test]
            fn counts_the_retry_budget_from_the_last_pass_before_the_attempt() {
                let seen = seen_of(&pass());
                assert_eq!(attempts_since_pass(&seen, 1), 1);
                assert_eq!(attempts_since_pass(&seen, 2), 1);
                assert_eq!(attempts_since_pass(&seen, 3), 2);
            }

            #[test]
            fn reads_the_issue_from_the_report_and_the_pull_request_from_the_pass_the_run_reached_pr_open_on()
             {
                let seen = seen_of(&pass());
                assert_eq!(seen.pass.as_ref().map(|p| p.at_ms), Some(5));
                assert_eq!(seen.pr_open_since, Some(2));
                assert_eq!(seen.pr_open_reached_ms, Some(5));
                assert_eq!(seen_of(&[]).pr_open_since, None);
                assert_eq!(seen_of(&[]).pr_open_reached_ms, None);
                // A pr-open with no pass on record is the line's own time.
                assert_eq!(
                    seen_of(&[moved(40, "triage", "pr-open")]).pr_open_since,
                    Some(40)
                );
                assert_eq!(
                    seen_of(&[moved(40, "triage", "pr-open")]).pr_open_reached_ms,
                    Some(40)
                );
            }

            #[test]
            fn keeps_the_cursor_through_a_re_gate_on_a_moved_base_and_through_a_trip_via_building()
            {
                let regated = plus(
                    &pass(),
                    vec![
                        line(
                            8,
                            "gate_regate",
                            json!({"sha": HEAD, "base_sha": MOVED, "previous_base_sha": BASE}),
                        ),
                        command(9),
                        passed(10),
                        step(11, "gate-results-posted"),
                    ],
                );
                assert_eq!(seen_of(&regated).pr_open_since, Some(2));
                assert_eq!(seen_of(&regated).pr_open_reached_ms, Some(5));
                let tripped = plus(
                    &regated,
                    vec![
                        moved(12, "pr-open", "building"),
                        moved(13, "building", "pr-open"),
                    ],
                );
                assert_eq!(seen_of(&tripped).pr_open_since, Some(2));
                assert_eq!(seen_of(&tripped).pr_open_reached_ms, Some(5));
            }

            #[test]
            fn resets_the_cursor_on_a_feedback_relaunch_and_the_next_pr_open_sets_it_again() {
                let decided = plus(&pass(), vec![deciding(8, 1, &["review:11"])]);
                assert_eq!(seen_of(&decided).pr_open_since, None);
                assert_eq!(seen_of(&decided).pr_open_reached_ms, None);
                let building = plus(
                    &decided,
                    vec![launched(9), moved(10, "pr-open", "building")],
                );
                assert_eq!(seen_of(&building).pr_open_since, None);
                let back = plus(&building, vec![moved(5_000, "building", "pr-open")]);
                assert_eq!(seen_of(&back).pr_open_since, Some(5_000));
                assert_eq!(seen_of(&back).pr_open_reached_ms, Some(5_000));
                // Later trips through building and back (a failed re-gate) do not move it.
                let tripped = plus(
                    &back,
                    vec![
                        moved(9_000, "pr-open", "building"),
                        moved(12_000, "building", "pr-open"),
                    ],
                );
                assert_eq!(seen_of(&tripped).pr_open_since, Some(5_000));
            }

            #[test]
            fn launches_under_a_command_id_of_what_the_relaunch_fixes() {
                let regate = Relaunch {
                    fixes: Fixes::Regate { attempt: 2 },
                    branch: "t3code/abc".into(),
                    message: "boom".into(),
                };
                let feedback = Relaunch {
                    fixes: Fixes::Feedback { n: 3 },
                    ..regate.clone()
                };
                assert_eq!(
                    relaunch_command_id(&regate, &the_run()),
                    "softfac:rawphp__softfac__10__1:regate:2"
                );
                assert_eq!(
                    relaunch_command_id(&feedback, &the_run()),
                    "softfac:rawphp__softfac__10__1:feedback:3"
                );
            }
        }
    }

    mod moved_since_whether_the_head_moved_since_the_recorded_pass {
        use super::*;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const PUSHED: &str = "7e6d5c4b3a291807f6e5d4c3b2a190817263a4b5";
        const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
        const MOVED: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";

        #[test]
        fn is_nothing_without_a_pass_on_record_whatever_the_head_and_tip_are() {
            assert_eq!(moved_since("", "", HEAD, BASE), None);
        }

        #[test]
        fn is_nothing_when_only_the_tip_differs_with_or_without_a_head_on_record() {
            assert_eq!(moved_since("", BASE, HEAD, MOVED), None);
            assert_eq!(moved_since(HEAD, BASE, HEAD, MOVED), None);
        }

        #[test]
        fn is_the_head_when_only_the_head_differs_and_no_base_is_on_record() {
            assert_eq!(moved_since(HEAD, "", PUSHED, BASE), Some(Moved::Head));
            assert_eq!(moved_since(HEAD, BASE, PUSHED, BASE), Some(Moved::Head));
        }

        #[test]
        fn is_both_when_both_differ() {
            assert_eq!(moved_since(HEAD, BASE, PUSHED, MOVED), Some(Moved::Both));
        }

        #[test]
        fn is_nothing_for_a_pass_with_a_head_and_no_base_when_the_head_did_not_move() {
            assert_eq!(moved_since(HEAD, "", HEAD, MOVED), None);
            assert_eq!(moved_since(HEAD, "", HEAD, BASE), None);
        }

        #[test]
        fn compares_commit_ids_without_regard_to_case() {
            assert_eq!(
                moved_since(HEAD, BASE, &HEAD.to_uppercase(), &BASE.to_uppercase()),
                None
            );
        }
    }

    // The runner's tests do not cover the rest of what `Seen` reads; these do.
    mod the_rest_of_the_read {
        use super::*;

        #[test]
        fn reads_the_claim_the_launch_and_the_ledger_end() {
            let seen = seen_of(&[
                line(
                    5,
                    "claimed",
                    json!({"machine": "mac-mini", "github_user": "rawphp"}),
                ),
                line(
                    6,
                    "claimed",
                    json!({"machine": "other", "github_user": "late"}),
                ),
                line(
                    7,
                    "session_launched",
                    json!({
                        "thread_id": "t1", "worktree": "/w", "branch": "fac/10-1",
                        "model_instance": "claudeAgent", "model": "claude-sonnet-5-5",
                        "model_options": [{"id": "effort", "value": "high"}],
                        "resumed_from": null, "base": "main"
                    }),
                ),
                line(8, "worktree_removed", json!({"path": "/w"})),
                line(9, "stuck", json!({"reason": "no result"})),
                line(10, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
                line(11, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
                line(12, "finished", json!({})),
            ]);
            assert!(seen.claimed);
            assert_eq!(seen.claimed_ms, Some(5));
            assert_eq!(seen.github_user.as_deref(), Some("rawphp"));
            assert_eq!(seen.thread_id.as_deref(), Some("t1"));
            assert_eq!(seen.base.as_deref(), Some("main"));
            assert_eq!(seen.worktree.as_deref(), Some("/w"));
            assert!(seen.worktree_done);
            assert_eq!(seen.stuck.as_deref(), Some("no result"));
            assert_eq!(seen.bound_branches, ["feat/x"]);
            assert!(seen.finished);
            let model = seen.model.unwrap();
            assert_eq!(model.instance_id, "claudeAgent");
            assert_eq!(model.model, "claude-sonnet-5-5");
            assert_eq!(model.options.unwrap().len(), 1);
        }

        #[test]
        fn keeps_the_time_of_the_first_pr_opened() {
            let seen = seen_of(&[
                line(3, "pr_opened", json!({"pr": 12, "url": "u"})),
                line(4, "pr_opened", json!({"pr": 13, "url": "v"})),
            ]);
            assert_eq!(seen.pr_opened_ms, Some(3));
            assert_eq!(seen_of(&[]).pr_opened_ms, None);
        }

        #[test]
        fn keeps_the_time_of_the_newest_pr_adopted() {
            let seen = seen_of(&[
                line(
                    3,
                    "pr_adopted",
                    json!({"pr": 12, "branch": "b", "run": "r"}),
                ),
                line(
                    6,
                    "pr_adopted",
                    json!({"pr": 12, "branch": "b", "run": "r"}),
                ),
            ]);
            assert_eq!(seen.pr_adopted_ms, Some(6));
            assert_eq!(seen_of(&[]).pr_adopted_ms, None);
        }

        #[test]
        fn keeps_the_time_of_the_newest_gate_checkout() {
            let seen = seen_of(&[
                line(
                    3,
                    "gate_checkout",
                    json!({"attempt": 1, "dir": "/d", "sha": "a1", "base_sha": "b1"}),
                ),
                line(
                    8,
                    "gate_checkout",
                    json!({"attempt": 2, "dir": "/d", "sha": "a2", "base_sha": "b1"}),
                ),
            ]);
            assert_eq!(seen.gate_checkout_ms, Some(8));
            assert_eq!(seen_of(&[]).gate_checkout_ms, None);
        }

        #[test]
        fn keeps_the_time_of_the_newest_stuck() {
            let seen = seen_of(&[
                line(3, "stuck", json!({"reason": "first"})),
                line(7, "stuck", json!({"reason": "second"})),
            ]);
            assert_eq!(seen.stuck_ms, Some(7));
            assert_eq!(seen_of(&[]).stuck_ms, None);
        }

        #[test]
        fn keeps_the_time_of_the_newest_questions_posted() {
            let seen = seen_of(&[
                line(3, "questions_posted", json!({"questions": "q"})),
                line(9, "questions_posted", json!({"questions": "r"})),
            ]);
            assert_eq!(seen.questions_ms, Some(9));
            assert_eq!(seen_of(&[]).questions_ms, None);
        }

        #[test]
        fn a_rate_limited_resume_moves_the_model_on_the_same_instance() {
            let seen = seen_of(&[
                line(
                    1,
                    "session_launched",
                    json!({
                        "thread_id": "t1", "worktree": "/w", "branch": "fac/10-1",
                        "model_instance": "claudeAgent", "model": "a", "resumed_from": null
                    }),
                ),
                line(
                    2,
                    "session_rate_limited",
                    json!({"run_ordinal": 3, "branch": "fac/10-1", "resumes": 1, "model": "b"}),
                ),
            ]);
            assert_eq!(seen.model.unwrap().model, "b");
            let limited = seen.interruption.unwrap();
            assert!(limited.rate_limited);
            assert_eq!(limited.model.as_deref(), Some("b"));
            assert_eq!(seen.waiting_after, Some(3));
            let sent = seen_of(&[
                line(
                    2,
                    "session_rate_limited",
                    json!({"run_ordinal": 3, "branch": null, "resumes": 1}),
                ),
                step(3, "rate-limited-sent 3"),
            ]);
            assert!(sent.interruption.unwrap().sent);
        }

        #[test]
        fn reads_the_launch_decisions_and_the_gate_steps() {
            let seen = seen_of(&[
                step(1, "launch-model claude-x"),
                step(2, "launch-base release"),
                step(3, "approval-rechecked"),
                step(4, "gate-sending 1 2"),
                step(5, "gate-sending 1"),
                step(6, "gate-passed nothex 1"),
                step(7, &format!("gate-passed {} 0", "a".repeat(40))),
            ]);
            assert_eq!(seen.launch_base.as_deref(), Some("release"));
            assert_eq!(seen.launch_model.as_deref(), Some("claude-x"));
            assert!(seen.rechecked);
            assert_eq!(
                seen.sending,
                Some(Sending {
                    attempt: 1,
                    run_ordinal: 2
                })
            );
            assert_eq!(seen.pass, None);
        }

        #[test]
        fn a_pass_keeps_its_commands_its_base_and_its_lower_case_sha() {
            let sha = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
            let seen = seen_of(&[
                line(
                    1,
                    "gate_checkout",
                    json!({"attempt": 1, "dir": "/d", "sha": sha, "base_sha": "b1"}),
                ),
                line(
                    2,
                    "gate_command",
                    json!({"attempt": 1, "command": "make", "exit_code": 0, "duration_ms": 9}),
                ),
                with_cause(
                    step(3, &format!("gate-passed {sha} 1")),
                    json!({"step": "gate", "reason": "gate-passed", "attempt": 1}),
                ),
            ]);
            assert_eq!(
                seen.pass,
                Some(PassRecord {
                    attempt: 1,
                    sha: sha.to_lowercase(),
                    base_sha: "b1".into(),
                    at_ms: 3,
                    lines: vec![CommandLine {
                        attempt: 1,
                        command: "make".into(),
                        exit_code: 0,
                        duration_ms: 9
                    }],
                    count: 1,
                })
            );
            assert_eq!(seen.passed_attempts.into_iter().collect::<Vec<_>>(), [1]);
        }

        #[test]
        fn without_check_reads_drops_what_the_checks_said() {
            let sha = "0123456789abcdef0123456789abcdef01234567";
            let seen = seen_of(&[line(
                1,
                "checks_read",
                json!({"sha": sha, "checks": [{"name": "gate", "state": "passed"}]}),
            )]);
            assert!(seen.checks_passed.is_some());
            let cleared = without_check_reads(seen);
            assert_eq!(cleared.checks_passed, None);
            assert_eq!(cleared.checks_failed, None);
            assert_eq!(cleared.checks_timed_out, None);
        }

        #[test]
        fn a_gate_attempt_with_commands_that_was_never_sent_back_or_passed_is_made_again() {
            let command = |ms, attempt: u32| {
                line(
                    ms,
                    "gate_command",
                    json!({"attempt": attempt, "command": "c", "exit_code": 1, "duration_ms": 1}),
                )
            };
            assert_eq!(next_gate_attempt(&seen_of(&[])), 1);
            assert_eq!(next_gate_attempt(&seen_of(&[command(1, 1)])), 1);
            assert_eq!(
                next_gate_attempt(&seen_of(&[
                    command(1, 1),
                    line(2, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
                ])),
                2
            );
        }

        #[test]
        fn names_every_branch_and_pull_request_the_ledger_names() {
            let lines = [
                step(1, "launch-sending resumed-from old/branch"),
                line(
                    2,
                    "session_launched",
                    json!({
                        "thread_id": "t", "worktree": "/w", "branch": "fac/10-1",
                        "model_instance": null, "model": null,
                        "resumed_from": {"run": "r", "branch": "earlier"}
                    }),
                ),
                line(3, "stuck", json!({"reason": "x", "branch": "fac/10-1-r1"})),
                line(4, "pr_opened", json!({"pr": 12, "url": "u"})),
                line(5, "pr_left", json!({"pr": 9, "url": "u"})),
                line(6, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
            ];
            let read = read_lines(&lines);
            let names = run_names(&read, &read_progress(&read));
            assert_eq!(
                names.branches.into_iter().collect::<Vec<_>>(),
                ["earlier", "fac/10-1", "fac/10-1-r1", "feat/x", "old/branch"]
            );
            assert_eq!(names.prs.into_iter().collect::<Vec<_>>(), [9, 12]);
        }

        #[test]
        fn names_a_pull_request_only_a_bound_or_an_adopted_line_names() {
            let read = read_lines(&[
                line(1, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
                line(
                    2,
                    "pr_adopted",
                    json!({"pr": 9, "branch": "feat/y", "run": "acme/app#10/1"}),
                ),
            ]);
            let names = run_names(&read, &read_progress(&read));
            assert_eq!(names.prs.into_iter().collect::<Vec<_>>(), [9, 12]);
            assert_eq!(
                names.branches.into_iter().collect::<Vec<_>>(),
                ["feat/x", "feat/y"]
            );
        }
    }

    mod the_ledger_readers {
        use super::*;

        #[test]
        fn step_text_is_the_step_of_a_step_changed_line_only() {
            let events = read_lines(&[
                step(0, "resume-workspace 1 abc"),
                line(1, "session_launched", json!({ "step": "not a step" })),
                line(2, "step_changed", json!({ "step": 3 })),
            ]);
            let texts: Vec<Option<String>> = events.iter().map(step_text).collect();
            assert_eq!(texts, [Some("resume-workspace 1 abc".into()), None, None]);
        }

        #[test]
        fn highest_is_the_largest_count_of_the_event_and_0_for_none() {
            let events = read_lines(&[
                line(
                    0,
                    names::SESSION_INTERRUPTED,
                    json!({ "resumes": 2, "relaunch": false, "ended_in_pass": 0 }),
                ),
                line(
                    1,
                    names::SESSION_INTERRUPTED,
                    json!({ "resumes": 5, "relaunch": false, "ended_in_pass": 0 }),
                ),
                line(
                    2,
                    names::SESSION_INTERRUPTED,
                    json!({ "resumes": 3, "relaunch": false, "ended_in_pass": 0 }),
                ),
                line(3, names::SESSION_INTERRUPTED, json!({ "resumes": "7" })),
                line(
                    4,
                    names::FEEDBACK_RELAUNCHING,
                    json!({ "n": 9, "branch": "fac/8-1", "items": [], "message": "Look again." }),
                ),
            ]);
            assert_eq!(highest_resumes(&events), 5);
            assert_eq!(highest_feedback_round(&events), 9);
            assert_eq!(highest_resumes(&[]), 0);
        }

        #[test]
        fn highest_past_a_u32_is_0() {
            let events = read_lines(&[line(
                0,
                names::FEEDBACK_RELAUNCHING,
                json!({ "n": u64::from(u32::MAX) + 5, "branch": "fac/8-1", "items": [], "message": "Look again." }),
            )]);
            assert_eq!(highest_feedback_round(&events), 0);
        }

        mod typed_state {
            use super::*;

            #[test]
            fn a_state_line_whose_from_this_build_does_not_know_leaves_the_state_unknown() {
                let opened = moved(1, "building", "pr-open");
                assert_eq!(
                    seen_of(std::slice::from_ref(&opened)).state,
                    Some(State::PrOpen)
                );
                let seen = seen_of(&[opened, moved(2, "drafting", "pr-open")]);
                assert_eq!(seen.state, None);
            }
        }

        mod typed_counts {
            use super::*;

            #[test]
            fn highest_counts_no_line_that_does_not_decode() {
                let events = read_lines(&[
                    line(
                        0,
                        names::SESSION_INTERRUPTED,
                        json!({ "resumes": 2, "relaunch": false, "ended_in_pass": 0 }),
                    ),
                    line(1, names::SESSION_INTERRUPTED, json!({ "resumes": 7 })),
                    line(2, names::FEEDBACK_RELAUNCHING, json!({ "n": 4 })),
                ]);
                assert_eq!(highest_resumes(&events), 2);
                assert_eq!(highest_feedback_round(&events), 0);
            }
        }

        #[test]
        fn the_workspace_names_are_the_builds_a_resumes_and_a_rounds() {
            let run = run_of(8);
            assert_eq!(build_name(&run), "fac/8-1");
            assert_eq!(resume_name(&run, 2), "fac/8-1-r2");
            assert_eq!(feedback_name(&run, 3), "fac/8-1-f3");
        }
    }
    mod the_text_of_a_building_run {
        use super::*;
        use crate::factory::runs::testing::{
            APP_BOT, APP_SLUG, ISSUE, LABELED_AT, Rig, approval_answer, with_the_bot,
        };

        fn seen() -> Seen {
            Seen {
                approved_at: Some(LABELED_AT.into()),
                ..Seen::default()
            }
        }

        /// The project's GitHub App bot is the factory: its edit of the text after the approval
        /// leaves the text standing. With no App held for the owner it is a stranger's edit.
        #[test]
        fn stands_after_an_edit_by_the_projects_app_bot() {
            let edited_by_the_bot = || {
                with_the_bot(&approval_answer(
                    "2026-10-04T12:00:00Z",
                    "tom",
                    &[("2026-10-04T10:30:00Z", APP_SLUG)],
                ))
            };
            let mut rig = Rig::new();
            rig.project.bot = Some(APP_BOT.into());
            rig.sim.set_approval(edited_by_the_bot());
            assert_eq!(text_stop(&rig.ctx(), ISSUE, &seen()).unwrap(), None);

            let rig = Rig::new();
            rig.sim.set_approval(edited_by_the_bot());
            assert_eq!(
                text_stop(&rig.ctx(), ISSUE, &seen()).unwrap(),
                Some((StuckCode::TextChangedDuringBuild, CHANGED_DURING_BUILD))
            );
        }

        #[test]
        fn the_first_director_accepted_step_names_the_stopped_run() {
            assert_eq!(read_progress(&read_lines(&[])).director_accepted, None);
            let events = read_lines(&[
                step(0, &format!("director-accepted {}", run_of(8))),
                step(1, &format!("director-accepted {}", run_of(9))),
            ]);
            assert_eq!(read_progress(&events).director_accepted, Some(run_of(8)));
        }

        fn answered_with_the_app_recorded(rig: &Rig) -> RunId {
            let stopped = run_of(ISSUE);
            rig.ctx()
                .director
                .write(crate::factory::director_records::New {
                    run: stopped.clone(),
                    stop: foundry_proto::factory::DirectorStop::NeedsInfo {
                        mode: foundry_proto::settings::NeedsInfoMode::Draft,
                    },
                    title: "Fix it",
                    body: "Do the thing.",
                    approved_at: LABELED_AT,
                    approved_by: "tom",
                    apps: &[APP_BOT.into()],
                    state: foundry_proto::factory::DirectorState::Waiting,
                    reason: None,
                })
                .unwrap();
            stopped
        }

        #[test]
        fn stands_after_the_recorded_app_s_edit_only_in_a_run_the_director_answered() {
            for (accepted, editor, stands) in [
                (true, APP_SLUG, true),
                (false, APP_SLUG, false),
                (true, "another-app", false),
            ] {
                let rig = Rig::new();
                let stopped = answered_with_the_app_recorded(&rig);
                rig.sim.set_approval(
                    approval_answer(
                        "2026-10-04T12:00:00Z",
                        "tom",
                        &[("2026-10-04T10:30:00Z", APP_SLUG)],
                    )
                    .replace(
                        &format!(r#""__typename":"User","login":"{APP_SLUG}""#),
                        &format!(r#""__typename":"Bot","login":"{editor}""#),
                    ),
                );
                let seen = Seen {
                    director_accepted: accepted.then_some(stopped),
                    ..seen()
                };
                assert_eq!(
                    text_stop(&rig.ctx(), ISSUE, &seen).unwrap().is_none(),
                    stands,
                    "{accepted} {editor}"
                );
            }
        }
    }

    mod placement {
        use super::*;

        fn machine(n: u128) -> MachineId {
            MachineId(uuid::Uuid::from_u128(n))
        }

        fn claimed(ms: u64, on: MachineId) -> Line {
            line(
                ms,
                "claimed",
                json!({ "machine": on.0.to_string(), "github_user": "someone" }),
            )
        }

        fn read(lines: &[Line]) -> Placement {
            read_placement(&read_lines(lines))
        }

        fn placed(count: usize, given_up: bool, waiting: Option<(MachineId, bool)>) -> Placement {
            Placement {
                count,
                given_up,
                waiting,
            }
        }

        #[test]
        fn nothing_is_placed_without_a_placement_step() {
            assert_eq!(read(&[]), Placement::default());
            assert_eq!(read(&[step(0, "resume-sending 1")]), Placement::default());
        }

        #[test]
        fn a_claim_line_alone_waits_on_its_machine() {
            let a = machine(1);
            assert_eq!(read(&[claimed(0, a)]), placed(1, false, Some((a, true))));
        }

        #[test]
        fn a_claim_move_waits_on_the_new_machine() {
            let (a, b) = (machine(1), machine(2));
            let lines = [claimed(0, a), step(1, &format!("claim-moved {b}"))];
            assert_eq!(read(&lines), placed(2, false, Some((b, true))));
        }

        #[test]
        fn a_resume_machine_step_waits_on_its_target_and_is_not_the_claim() {
            let (a, b) = (machine(1), machine(2));
            let lines = [claimed(0, a), step(1, &format!("resume-machine 1 {b}"))];
            assert_eq!(read(&lines), placed(2, false, Some((b, false))));
        }

        #[test]
        fn a_feedback_machine_step_waits_on_its_target_and_is_not_the_claim() {
            let (a, b) = (machine(1), machine(2));
            let lines = [claimed(0, a), step(1, &format!("feedback-machine 3 {b}"))];
            assert_eq!(read(&lines), placed(2, false, Some((b, false))));
        }

        #[test]
        fn a_claim_give_up_names_no_machine() {
            let (a, b) = (machine(1), machine(2));
            let lines = [
                claimed(0, a),
                step(1, &format!("claim-moved {b}")),
                step(2, &format!("claim-moved-given-up {b}")),
            ];
            assert_eq!(read(&lines), placed(2, true, None));
        }

        #[test]
        fn a_resume_give_up_names_no_machine() {
            let (a, b) = (machine(1), machine(2));
            let lines = [
                claimed(0, a),
                step(1, &format!("resume-machine 1 {b}")),
                step(2, &format!("resume-machine-given-up 1 {b}")),
            ];
            assert_eq!(read(&lines), placed(2, true, None));
        }

        #[test]
        fn a_feedback_give_up_names_no_machine() {
            let (a, b) = (machine(1), machine(2));
            let lines = [
                claimed(0, a),
                step(1, &format!("feedback-machine 1 {b}")),
                step(2, &format!("feedback-machine-given-up 1 {b}")),
            ];
            assert_eq!(read(&lines), placed(2, true, None));
        }

        #[test]
        fn a_placement_after_a_give_up_decides_again() {
            let (a, b, c) = (machine(1), machine(2), machine(3));
            let lines = [
                claimed(0, a),
                step(1, &format!("resume-machine 1 {b}")),
                step(2, &format!("resume-machine-given-up 1 {b}")),
                step(3, &format!("resume-machine 1 {c}")),
            ];
            assert_eq!(read(&lines), placed(3, false, Some((c, false))));
        }

        #[test]
        fn a_launch_ends_the_wait() {
            let a = machine(1);
            let lines = [claimed(0, a), launched(1)];
            assert_eq!(read(&lines), placed(1, false, None));
        }

        #[test]
        fn a_launch_clears_a_give_up_too() {
            let (a, b) = (machine(1), machine(2));
            let lines = [
                claimed(0, a),
                step(1, &format!("claim-moved-given-up {b}")),
                launched(2),
            ];
            assert_eq!(read(&lines), placed(1, false, None));
        }

        #[test]
        fn a_round_target_that_is_not_a_machine_id_counts_and_nothing_waits() {
            let a = machine(1);
            let lines = [claimed(0, a), step(1, "resume-machine 1 not-a-machine")];
            assert_eq!(read(&lines), placed(2, false, None));
        }

        mod a_typed_claim {
            use super::*;

            #[test]
            fn a_claim_line_that_does_not_decode_counts_clears_a_give_up_and_names_no_machine() {
                let (a, b) = (machine(1), machine(2));
                let lines = [
                    claimed(0, a),
                    step(1, &format!("claim-moved-given-up {b}")),
                    line(2, "claimed", json!({ "machine": 7 })),
                ];
                assert_eq!(read(&lines), placed(2, false, None));
            }
        }

        #[test]
        fn placement_step_reads_each_kind() {
            assert_eq!(
                placement_step(&Step::parse("claim-moved m")),
                Some(PlacementStep::ClaimMoved("m"))
            );
            assert_eq!(
                placement_step(&Step::parse("claim-moved-given-up m")),
                Some(PlacementStep::ClaimGivenUp("m"))
            );
            assert_eq!(
                placement_step(&Step::parse("resume-machine 2 m")),
                Some(PlacementStep::Round {
                    kind: RoundKind::Resume,
                    count: 2,
                    target: "m",
                })
            );
            assert_eq!(
                placement_step(&Step::parse("feedback-machine 0 m")),
                Some(PlacementStep::Round {
                    kind: RoundKind::Feedback,
                    count: 0,
                    target: "m",
                })
            );
            assert_eq!(
                placement_step(&Step::parse("resume-machine-given-up 2 m")),
                Some(PlacementStep::RoundGivenUp {
                    kind: RoundKind::Resume,
                    count: 2,
                    target: "m",
                })
            );
            assert_eq!(
                placement_step(&Step::parse("feedback-machine-given-up 7")),
                Some(PlacementStep::RoundGivenUp {
                    kind: RoundKind::Feedback,
                    count: 7,
                    target: "",
                })
            );
        }

        #[test]
        fn placement_step_ignores_a_count_that_is_not_canonical_and_other_steps() {
            assert_eq!(placement_step(&Step::parse("resume-machine 01 x")), None);
            assert_eq!(placement_step(&Step::parse("resume-machine +1 x")), None);
            assert_eq!(placement_step(&Step::parse("resume-machine x y")), None);
            assert_eq!(placement_step(&Step::parse("resume-workspace 1 x")), None);
            assert_eq!(placement_step(&Step::parse("feedback-sending 1")), None);
            assert_eq!(placement_step(&Step::parse("claim-movedx")), None);
            assert_eq!(placement_step(&Step::parse("")), None);
        }
    }

    mod the_shared_rules {
        use super::*;

        fn interrupted(sent: bool) -> Seen {
            Seen {
                interruption: Some(Interruption {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: Some("fac/8-1".into()),
                    sent,
                    rate_limited: false,
                    model: None,
                }),
                ..Seen::default()
            }
        }

        #[test]
        fn no_resume_is_owed_without_an_interruption() {
            assert!(!resume_owed(&Seen::default()));
        }

        #[test]
        fn a_resume_is_owed_for_an_interruption_not_yet_sent() {
            assert!(resume_owed(&interrupted(false)));
        }

        #[test]
        fn no_resume_is_owed_for_an_interruption_already_sent() {
            assert!(!resume_owed(&interrupted(true)));
        }

        #[test]
        fn worked_ms_at_is_the_finished_stretches_with_none_under_way() {
            let seen = Seen {
                worked_ms: 10 * MINUTE,
                ..Seen::default()
            };
            assert_eq!(worked_ms_at(&seen, T0 + 60 * MINUTE, &[]), 10 * MINUTE);
        }

        #[test]
        fn worked_ms_at_adds_the_stretch_under_way_at_now() {
            let seen = Seen {
                worked_ms: 10 * MINUTE,
                working_since: Some(T0),
                ..Seen::default()
            };
            assert_eq!(worked_ms_at(&seen, T0 + 120 * MINUTE, &[]), 130 * MINUTE);
        }

        #[test]
        fn worked_ms_at_adds_nothing_for_a_now_before_the_stretch_began() {
            let seen = Seen {
                worked_ms: 10 * MINUTE,
                working_since: Some(T0),
                ..Seen::default()
            };
            assert_eq!(worked_ms_at(&seen, T0 - MINUTE, &[]), 10 * MINUTE);
        }

        #[test]
        fn worked_ms_at_leaves_out_the_excused_part_of_the_stretch_under_way() {
            let seen = Seen {
                worked_ms: 10 * MINUTE,
                working_since: Some(T0),
                ..Seen::default()
            };
            let waited = [(T0 + 30 * MINUTE, T0 + 90 * MINUTE)];
            assert_eq!(worked_ms_at(&seen, T0 + 120 * MINUTE, &waited), 70 * MINUTE);
        }

        #[test]
        fn worked_ms_at_saturates_rather_than_overflowing() {
            let seen = Seen {
                worked_ms: u64::MAX - 1,
                working_since: Some(T0),
                ..Seen::default()
            };
            assert_eq!(worked_ms_at(&seen, T0 + MINUTE, &[]), u64::MAX);
        }
    }

    mod the_owed_send {
        use super::*;

        const SENDING: Sending = Sending {
            attempt: 2,
            run_ordinal: 3,
        };

        #[test]
        fn nothing_is_owed_without_a_sending() {
            let seen = Seen {
                sent_back_attempts: BTreeSet::from([1]),
                ..Seen::default()
            };
            assert_eq!(seen.owed_send(), None);
        }

        #[test]
        fn a_sending_whose_attempt_is_not_sent_back_is_owed() {
            let seen = Seen {
                sending: Some(SENDING),
                sent_back_attempts: BTreeSet::from([1]),
                ..Seen::default()
            };
            assert_eq!(seen.owed_send(), Some(SENDING));
        }

        #[test]
        fn a_sending_whose_attempt_is_sent_back_is_not_owed() {
            let seen = Seen {
                sending: Some(SENDING),
                sent_back_attempts: BTreeSet::from([1, 2]),
                ..Seen::default()
            };
            assert_eq!(seen.owed_send(), None);
        }
    }

    mod typed_step {
        use super::*;
        use crate::factory::ledger::steps::gate_forms::{ACCEPTED, LENIENT, REJECTED};

        fn each<'a>(
            rows: impl Iterator<Item = &'a (&'static str, &'static str)>,
            variant: &str,
        ) -> Vec<&'static str> {
            rows.filter(|(name, _)| *name == variant)
                .map(|(_, text)| *text)
                .collect()
        }

        fn forms(variant: &str) -> (Vec<&'static str>, Vec<&'static str>) {
            let accepted = each(ACCEPTED.iter().chain(LENIENT), variant);
            let rejected = each(REJECTED.iter(), variant);
            assert!(!accepted.is_empty(), "{variant}");
            assert!(!rejected.is_empty(), "{variant}");
            (accepted, rejected)
        }

        #[test]
        fn a_gate_sending_step_is_read_when_it_is_one() {
            let (accepted, rejected) = forms("GateSending");
            for text in accepted {
                assert!(sending_of(&Step::parse(text)).is_some(), "{text:?}");
                assert!(seen_of(&[step(1, text)]).sending.is_some(), "{text:?}");
            }
            for text in rejected {
                assert!(sending_of(&Step::parse(text)).is_none(), "{text:?}");
                assert!(seen_of(&[step(1, text)]).sending.is_none(), "{text:?}");
            }
        }

        #[test]
        fn a_gate_passed_step_is_read_when_it_is_one() {
            let (accepted, rejected) = forms("GatePassed");
            for text in accepted {
                assert!(passed_of(&Step::parse(text)).is_some(), "{text:?}");
            }
            for text in rejected {
                assert!(passed_of(&Step::parse(text)).is_none(), "{text:?}");
            }
        }

        #[test]
        fn a_ci_waiting_step_is_read_when_it_is_one() {
            let (accepted, rejected) = forms("CiWaiting");
            for text in accepted {
                assert!(ci_waiting_of(&Step::parse(text)).is_some(), "{text:?}");
            }
            for text in rejected {
                assert!(ci_waiting_of(&Step::parse(text)).is_none(), "{text:?}");
            }
        }

        #[test]
        fn a_gate_results_commenting_step_is_read_when_it_is_one() {
            let (accepted, rejected) = forms("GateResultsCommenting");
            for text in accepted {
                assert!(
                    seen_of(&[step(1, text)]).gate_commenting.is_some(),
                    "{text:?}"
                );
            }
            for text in rejected {
                assert!(
                    seen_of(&[step(1, text)]).gate_commenting.is_none(),
                    "{text:?}"
                );
            }
        }

        #[test]
        fn a_gate_results_posted_step_is_read_when_it_is_one() {
            let (accepted, rejected) = forms("GateResultsPosted");
            for text in accepted {
                assert!(seen_of(&[step(1, text)]).results_posted, "{text:?}");
            }
            for text in rejected {
                assert!(!seen_of(&[step(1, text)]).results_posted, "{text:?}");
            }
        }
    }

    mod typed_round_step {
        use super::*;
        use crate::factory::ledger::steps::round_forms::{ACCEPTED, LENIENT, REJECTED};

        const A: &str = "00000000-0000-0000-0000-00000000000a";
        const W: &str = "00000000-0000-0000-0000-0000000000f0";
        const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];

        fn event_of(text: &str) -> RunEvent {
            let event = RunEvent {
                run: run_of(8),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: "step_changed".into(),
                data: json!({ "step": text }),
                cause: None,
            };
            assert_eq!(step_text(&event).as_deref(), Some(text));
            event
        }

        fn events_of(texts: &[String]) -> Vec<RunEvent> {
            texts.iter().map(|text| event_of(text)).collect()
        }

        fn rows(
            table: &'static [(&'static str, &'static str)],
            variant: &str,
        ) -> Vec<&'static str> {
            let rows: Vec<&'static str> = table
                .iter()
                .filter(|(name, _)| *name == variant)
                .map(|(_, text)| *text)
                .collect();
            assert!(!rows.is_empty(), "{variant}");
            rows
        }

        fn accepted(variant: &str) -> Vec<&'static str> {
            [ACCEPTED, LENIENT]
                .into_iter()
                .flat_map(|table| table.iter())
                .filter(|(name, _)| *name == variant)
                .map(|(_, text)| *text)
                .collect()
        }

        fn kind_and_count(text: &str) -> (&str, u32) {
            let (name, rest) = text.split_once(' ').unwrap();
            let count = rest.split(' ').next().unwrap().parse().unwrap();
            (name.split('-').next().unwrap(), count)
        }

        fn tail(text: &str) -> Option<&str> {
            text.splitn(3, ' ').nth(2)
        }

        fn rounds(texts: &[String]) -> Vec<(String, Option<String>)> {
            read_progress(&events_of(texts))
                .round_workspaces
                .into_iter()
                .map(|round| (round.workspace, round.machine))
                .collect()
        }

        #[test]
        fn a_round_machine_step_names_the_machine_of_its_rounds_workspace() {
            let forms = accepted("RoundMachine");
            assert!(!forms.is_empty());
            for text in forms {
                let (kind, k) = kind_and_count(text);
                let texts = [text.to_owned(), format!("{kind}-workspace {k} {W}")];
                let machine = tail(text).unwrap_or("").to_owned();
                assert_eq!(rounds(&texts), [(W.to_owned(), Some(machine))], "{text:?}");
            }
        }

        #[test]
        fn a_round_machine_given_up_step_drops_the_machine_of_its_round() {
            let forms = accepted("RoundMachineGivenUp");
            assert!(!forms.is_empty());
            for text in forms {
                let (kind, k) = kind_and_count(text);
                let texts = [
                    format!("{kind}-machine {k} {A}"),
                    text.to_owned(),
                    format!("{kind}-workspace {k} {W}"),
                ];
                assert_eq!(rounds(&texts), [(W.to_owned(), None)], "{text:?}");
            }
        }

        #[test]
        fn a_round_workspace_step_with_a_tail_is_its_rounds_workspace() {
            let forms = accepted("RoundWorkspace");
            assert!(!forms.is_empty());
            for text in forms {
                let (kind, k) = kind_and_count(text);
                let texts = [format!("{kind}-machine {k} {A}"), text.to_owned()];
                let expected: Vec<(String, Option<String>)> = tail(text)
                    .map(|id| (id.to_owned(), Some(A.to_owned())))
                    .into_iter()
                    .collect();
                assert_eq!(rounds(&texts), expected, "{text:?}");
            }
        }

        #[test]
        fn a_rejected_round_step_leaves_every_rounds_workspace_as_it_was() {
            let primed: Vec<String> = KS
                .iter()
                .flat_map(|k| {
                    ["resume", "feedback"].map(|kind| {
                        [
                            format!("{kind}-machine {k} {A}"),
                            format!("{kind}-workspace {k} {W}"),
                        ]
                    })
                })
                .flatten()
                .collect();
            let before = rounds(&primed);
            assert_eq!(before.len(), 2 * KS.len());
            assert!(!REJECTED.is_empty());
            for (_, text) in REJECTED {
                let texts = [primed.clone(), vec![(*text).to_owned()]].concat();
                assert_eq!(rounds(&texts), before, "{text:?}");
            }
        }

        #[test]
        fn an_accepted_placement_step_is_a_placement_and_a_rejected_one_is_none() {
            for variant in ["RoundMachine", "ClaimMoved"] {
                for text in accepted(variant) {
                    let placement = read_placement(&events_of(&[text.to_owned()]));
                    assert_eq!(placement.count, 1, "{text:?}");
                    assert!(!placement.given_up, "{text:?}");
                }
            }
            for variant in ["RoundMachineGivenUp", "ClaimMovedGivenUp"] {
                for text in accepted(variant) {
                    let placement = read_placement(&events_of(&[text.to_owned()]));
                    assert_eq!(placement.count, 0, "{text:?}");
                    assert!(placement.given_up, "{text:?}");
                }
            }
            for variant in [
                "RoundMachine",
                "RoundMachineGivenUp",
                "ClaimMoved",
                "ClaimMovedGivenUp",
            ] {
                for text in rows(REJECTED, variant) {
                    let placement = read_placement(&events_of(&[text.to_owned()]));
                    assert_eq!(placement, Placement::default(), "{text:?}");
                }
            }
        }

        #[test]
        fn no_other_round_step_is_a_placement() {
            for (variant, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
                if [
                    "RoundMachine",
                    "RoundMachineGivenUp",
                    "ClaimMoved",
                    "ClaimMovedGivenUp",
                ]
                .contains(variant)
                {
                    continue;
                }
                let placement = read_placement(&events_of(&[(*text).to_owned()]));
                assert_eq!(placement, Placement::default(), "{text:?}");
            }
        }
    }

    mod typed_launch_step {
        use super::*;
        use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};

        const PRIMED: &[&str] = &[
            "approved 2026-12-01T00:00:00Z",
            "stuck-commenting 3",
            "stuck-stop {}",
            "stuck-detail kept",
            "questions-commenting 4",
            "workspace-requested o-r-1-1",
            "workspace-created w1",
            "launch-model m",
            "launch-base b",
            "launch-pull-request fac/1-1 https://github.com/o/r/pull/1",
        ];

        fn rest(text: &str) -> String {
            text.split_once(' ').map_or("", |(_, rest)| rest).to_owned()
        }

        fn seen_after(before: &[&str], text: &str, after: &[&str]) -> Seen {
            let lines: Vec<Line> = before
                .iter()
                .chain([&text])
                .chain(after)
                .zip(1..)
                .map(|(text, ms)| step(ms, text))
                .collect();
            seen_of(&lines)
        }

        fn alone(text: &str) -> Seen {
            seen_after(&[], text, &[])
        }

        fn read_alone(name: &str, text: &str) -> Seen {
            let mut seen = alone("not-a-step");
            let rest = rest(text);
            match name {
                "LaunchSending" => seen.launch_sent = true,
                "LaunchSendingResumed" => {
                    seen.launch_sent = true;
                    seen.launch_resumed_from =
                        Some(rest.strip_prefix("resumed-from ").unwrap().to_owned());
                }
                "LaunchBase" => seen.launch_base = Some(rest),
                "LaunchModel" => seen.launch_model = Some(rest),
                "LaunchProvider" => {
                    let words: Vec<&str> = rest.split(' ').collect();
                    seen.launch_provider = Some(LaunchedOn {
                        provider: match words[0] {
                            "claude" => Provider::Claude,
                            _ => Provider::Codex,
                        },
                        model: words[1].to_owned(),
                        effort: words[2].to_owned(),
                    });
                }
                "LaunchResuming" => seen.launch_resumed_from = Some(rest),
                "WorkspaceRequested" => seen.workspace_requested = Some(rest),
                "WorkspaceCreated" => {
                    seen.workspace = Some(rest.clone());
                    seen.current = Some(Current {
                        workspace: rest,
                        session: None,
                        launch_sent: false,
                    });
                }
                "Approved" => seen.approved_at = Some(rest),
                "ApprovalWithdrawn" => seen.withdrawn = true,
                "ApprovalRechecked" => seen.rechecked = true,
                "ResumeByComment" => seen.resume_by_comment = true,
                "StuckCommenting" => seen.stuck_commenting = Some(rest.parse().unwrap_or(0)),
                "StuckStop" => seen.stuck_stop = Some(rest),
                "StuckDetail" => seen.stuck_detail = Some(rest),
                "QuestionsCommenting" => {
                    seen.questions_intent_since_launch = true;
                    seen.questions_commenting = if text == "questions-commenting" {
                        Some(0)
                    } else {
                        rest.parse().ok()
                    };
                }
                "LaunchPullRequest"
                | "LaunchResending"
                | "LaunchEndingSessions"
                | "SandboxWaiting"
                | "MachineWaiting"
                | "MachineWaitOver"
                | "LaunchTaken"
                | "LaunchResent" => {}
                other => panic!("{other} has no reading here"),
            }
            seen
        }

        #[test]
        fn an_accepted_launch_step_alone_is_read_into_its_field_and_no_other() {
            let rows: Vec<_> = ACCEPTED.iter().chain(LENIENT).collect();
            assert!(!rows.is_empty());
            for (name, text) in rows {
                assert_eq!(alone(text), read_alone(name, text), "{text:?}");
            }
        }

        #[test]
        fn an_accepted_launch_pull_request_step_is_the_pull_request_of_the_branch_it_names() {
            let rows: Vec<&str> = ACCEPTED
                .iter()
                .chain(LENIENT)
                .filter(|(name, _)| *name == "LaunchPullRequest")
                .map(|(_, text)| *text)
                .collect();
            assert!(!rows.is_empty());
            for text in rows {
                let rest = rest(text);
                let (branch, url) = match rest.split_once(' ') {
                    Some((branch, url)) => (branch.to_owned(), Some(url.to_owned())),
                    None => (rest.clone(), None),
                };
                let resuming = format!("launch-resuming {branch}");
                let seen = seen_after(&[], text, &[&resuming]);
                assert_eq!(seen.launch_resumed_from, Some(branch.clone()), "{text:?}");
                assert_eq!(seen.launch_resumed_pr, url, "{text:?}");
                let sending = format!("launch-sending resumed-from {branch}");
                let seen = seen_after(&[], text, &[&sending]);
                assert_eq!(seen.launch_resumed_pr, url, "{text:?}");
            }
        }

        #[test]
        fn a_later_accepted_launch_pull_request_step_replaces_a_pending_one() {
            let resuming = ["launch-resuming fac/1-1"];
            let primed = seen_after(PRIMED, "not-a-step", &resuming);
            assert_eq!(
                primed.launch_resumed_pr.as_deref(),
                Some("https://github.com/o/r/pull/1")
            );
            for (name, text) in ACCEPTED.iter().chain(LENIENT) {
                if *name != "LaunchPullRequest" {
                    continue;
                }
                let seen = seen_after(PRIMED, text, &resuming);
                let expected = rest(text).strip_prefix("fac/1-1 ").map(str::to_owned);
                assert_eq!(seen.launch_resumed_pr, expected, "{text:?}");
            }
        }

        #[test]
        fn a_rejected_launch_step_reads_as_no_step() {
            assert!(!REJECTED.is_empty());
            let nothing = alone("not-a-step");
            for (_, text) in REJECTED {
                assert_eq!(alone(text), nothing, "{text:?}");
            }
        }

        #[test]
        fn an_accepted_questions_commenting_step_keeps_the_earlier_id_when_its_own_is_no_number() {
            let primed = seen_after(PRIMED, "not-a-step", &[]);
            assert_eq!(primed.questions_commenting, Some(4));
            let rows: Vec<&str> = ACCEPTED
                .iter()
                .chain(LENIENT)
                .filter(|(name, _)| *name == "QuestionsCommenting")
                .map(|(_, text)| *text)
                .collect();
            assert!(
                rows.iter()
                    .any(|text| rest(text).parse::<u64>().is_err()
                        && *text != "questions-commenting")
            );
            for text in rows {
                let seen = seen_after(PRIMED, text, &[]);
                let id = if text == "questions-commenting" {
                    Some(0)
                } else {
                    rest(text).parse().ok().or(Some(4))
                };
                assert_eq!(seen.questions_commenting, id, "{text:?}");
                assert!(seen.questions_intent_since_launch, "{text:?}");
            }
        }

        #[test]
        fn a_rejected_launch_step_leaves_a_read_ledger_as_it_was() {
            let after: &[&[&str]] = &[
                &[],
                &["launch-resuming fac/1-1"],
                &["launch-sending resumed-from fac/1-1"],
            ];
            for after in after {
                let before = seen_after(PRIMED, "not-a-step", after);
                for (_, text) in REJECTED {
                    assert_eq!(seen_after(PRIMED, text, after), before, "{text:?}");
                }
            }
        }

        #[test]
        fn only_the_first_accepted_approved_step_is_the_approval_and_its_actor_is_the_approver() {
            let rows: Vec<&str> = ACCEPTED
                .iter()
                .chain(LENIENT)
                .filter(|(name, _)| *name == "Approved")
                .map(|(_, text)| *text)
                .collect();
            assert!(!rows.is_empty());
            for text in rows {
                let lines = [
                    with_cause(
                        step(1, text),
                        json!({"step": "start", "reason": "approved", "actor": "octo"}),
                    ),
                    with_cause(
                        step(2, "approved later"),
                        json!({"step": "start", "reason": "approved", "actor": "other"}),
                    ),
                ];
                let seen = seen_of(&lines);
                assert_eq!(seen.approved_at, Some(rest(text)), "{text:?}");
                assert_eq!(seen.approved_by.as_deref(), Some("octo"), "{text:?}");
            }
        }
    }

    mod typed_send_step {
        use super::*;
        use crate::factory::ledger::steps::send_forms::{ACCEPTED, LENIENT, REJECTED};
        use crate::factory::runs::{TurnMode, turn_mode};

        const COMMAND: &str = "softfac:o/r#1:comment:7";

        fn rest(text: &str) -> String {
            text.split_once(' ').map_or("", |(_, rest)| rest).to_owned()
        }

        fn number(text: &str) -> u32 {
            rest(text).parse().unwrap()
        }

        fn accepted(name: &str) -> Vec<&'static str> {
            let rows: Vec<&str> = ACCEPTED
                .iter()
                .chain(LENIENT)
                .filter(|(tag, _)| *tag == name)
                .map(|(_, text)| *text)
                .collect();
            assert!(!rows.is_empty(), "{name}");
            rows
        }

        fn sending(ms: u64, text: &str) -> Line {
            with_cause(
                step(ms, text),
                json!({"step": "forward", "reason": "seed", "command": COMMAND}),
            )
        }

        fn alone(text: &str) -> Seen {
            seen_of(&[step(1, text)])
        }

        fn read_alone(name: &str, text: &str) -> Seen {
            let mut seen = alone("not-a-step");
            let rest = rest(text);
            match name {
                "SendIntent" => {
                    let (key, count) = rest.rsplit_once(' ').unwrap();
                    seen.sends.insert(
                        key.to_owned(),
                        SendTries {
                            count: count.parse().unwrap(),
                            tries: 1,
                            refused: 0,
                            typed: false,
                        },
                    );
                }
                "TurnRead" => seen.turn_read = Some(rest.parse().unwrap()),
                "ResultLineReminding" => {
                    if let Ok(k) = rest.parse::<u32>() {
                        seen.reminding = Some(k);
                        seen.waiting_after = Some(k);
                        seen.last_wait = Some(k);
                    }
                }
                "ResultLineReminded" => seen.reminded = true,
                "AgentDiedResumed" => {
                    let k = rest.parse().unwrap();
                    seen.waiting_after = Some(k);
                    seen.last_wait = Some(k);
                }
                "ForwardWait" => {
                    let k = rest.parse().unwrap();
                    seen.idle_forward_wait = Some(k);
                    seen.waiting_after = Some(k);
                    seen.last_wait = Some(k);
                }
                "BodyEditForwarded" | "BodyEditDropped" => {
                    seen.body_edits.insert(rest);
                }
                "CommentDropped" => {
                    seen.dropped.insert(rest);
                }
                "CommentsUnreadFrom" => {
                    seen.comments_unread_from = Some(rest.parse().unwrap());
                }
                "SendRefused"
                | "SendTyped"
                | "InterruptionSent"
                | "RateLimitedSent"
                | "ServerErrorRetry"
                | "ForwardWaitCancelled"
                | "CommentRefused"
                | "BodyEditRefused"
                | "ClaimRepairedFinished"
                | "ClaimRepairedReleased"
                | "ClaimAssigning"
                | "TurnModeRelay" => {}
                other => panic!("{other} has no reading here"),
            }
            seen
        }

        fn primed() -> Vec<Line> {
            vec![
                step(1, "send-intent k 3"),
                step(2, "turn-read 4"),
                step(3, "body-edit-dropped kept"),
                step(4, "comment-dropped 9"),
                line(
                    5,
                    "session_interrupted",
                    json!({"resumes": 1, "run_ordinal": 2, "relaunch": false, "ended_in_pass": 0}),
                ),
                sending(6, "forward-wait 2"),
            ]
        }

        #[test]
        fn an_accepted_send_step_alone_is_read_into_its_field_and_no_other() {
            for (name, text) in ACCEPTED.iter().chain(LENIENT) {
                assert_eq!(alone(text), read_alone(name, text), "{text:?}");
            }
        }

        #[test]
        fn a_rejected_send_step_reads_as_no_step() {
            assert!(!REJECTED.is_empty());
            let nothing = alone("not-a-step");
            for (_, text) in REJECTED {
                assert_eq!(alone(text), nothing, "{text:?}");
            }
        }

        #[test]
        fn a_rejected_send_step_leaves_a_read_ledger_as_it_was() {
            let primed = primed();
            let before = seen_of(&primed);
            assert!(before.interruption.is_some());
            assert_eq!(before.idle_forward_wait, Some(2));
            for (_, text) in REJECTED {
                for line in [step(7, text), sending(7, text)] {
                    let lines = plus(&primed, vec![line]);
                    assert_eq!(seen_of(&lines), before, "{text:?}");
                }
            }
        }

        #[test]
        fn an_accepted_send_refused_or_typed_step_is_of_the_send_its_key_names() {
            for text in accepted("SendRefused") {
                let key = rest(text);
                let intent = format!("send-intent {key} 3");
                let seen = seen_of(&[step(1, &intent), step(2, text)]);
                let sent = &seen.sends[&key];
                assert_eq!(
                    (sent.tries, sent.refused, sent.typed),
                    (1, 1, false),
                    "{text:?}"
                );
            }
            for text in accepted("SendTyped") {
                let key = rest(text);
                let intent = format!("send-intent {key} 3");
                let seen = seen_of(&[step(1, &intent), step(2, text)]);
                let sent = &seen.sends[&key];
                assert_eq!(
                    (sent.tries, sent.refused, sent.typed),
                    (1, 0, true),
                    "{text:?}"
                );
            }
        }

        #[test]
        fn an_accepted_turn_read_step_keeps_the_highest_turn_read() {
            for text in accepted("TurnRead") {
                let n: u64 = rest(text).parse().unwrap();
                let seen = seen_of(&plus(&primed(), vec![step(7, text)]));
                assert_eq!(seen.turn_read, Some(n.max(4)), "{text:?}");
            }
        }

        #[test]
        fn an_accepted_forward_wait_cancelled_step_cancels_only_the_wait_it_names() {
            for text in accepted("ForwardWaitCancelled") {
                let k = number(text);
                let wait = format!("forward-wait {k}");
                let seen = seen_of(&[step(1, &wait), step(2, text)]);
                assert_eq!(seen.idle_forward_wait, None, "{text:?}");
                assert_eq!(seen.waiting_after, None, "{text:?}");
                assert_eq!(seen.last_wait, None, "{text:?}");
                let other = format!("forward-wait {}", k.wrapping_add(1));
                let seen = seen_of(&[step(1, &other), step(2, text)]);
                assert_eq!(seen.idle_forward_wait, Some(k.wrapping_add(1)), "{text:?}");
            }
        }

        #[test]
        fn an_accepted_refusal_step_proves_the_idle_wait_refused() {
            let rows: Vec<&str> = accepted("CommentRefused")
                .into_iter()
                .chain(accepted("BodyEditRefused"))
                .collect();
            for text in rows {
                let seen = seen_of(&[sending(1, "forward-wait 2"), sending(2, text)]);
                assert_eq!(seen.refused_forward_wait, Some(2), "{text:?}");
            }
        }

        #[test]
        fn an_accepted_interruption_sent_step_marks_sent_only_the_interruption_it_names() {
            for text in accepted("InterruptionSent") {
                let k = number(text);
                let interrupted = |resumes: u32| {
                    line(
                        1,
                        "session_interrupted",
                        json!({"resumes": resumes, "run_ordinal": 2, "relaunch": false, "ended_in_pass": 0}),
                    )
                };
                let seen = seen_of(&[interrupted(k), step(2, text)]);
                assert!(seen.interruption.unwrap().sent, "{text:?}");
                let seen = seen_of(&[interrupted(k.wrapping_add(1)), step(2, text)]);
                assert!(!seen.interruption.unwrap().sent, "{text:?}");
            }
        }

        #[test]
        fn an_accepted_rate_limited_sent_step_marks_sent_only_the_run_it_names() {
            for text in accepted("RateLimitedSent") {
                let k = number(text);
                let limited = |ordinal: u32| {
                    line(
                        1,
                        "session_rate_limited",
                        json!({"resumes": 0, "run_ordinal": ordinal}),
                    )
                };
                let seen = seen_of(&[limited(k), step(2, text)]);
                assert!(seen.interruption.unwrap().sent, "{text:?}");
                let seen = seen_of(&[limited(k.wrapping_add(1)), step(2, text)]);
                assert!(!seen.interruption.unwrap().sent, "{text:?}");
            }
        }

        #[test]
        fn an_accepted_body_edit_forwarded_step_ends_the_idle_wait() {
            for text in accepted("BodyEditForwarded") {
                let seen = seen_of(&[step(1, "forward-wait 2"), step(2, text)]);
                assert_eq!(seen.idle_forward_wait, None, "{text:?}");
                assert!(seen.body_edits.contains(&rest(text)), "{text:?}");
            }
        }

        #[test]
        fn only_an_accepted_turn_mode_relay_step_makes_the_run_a_relay() {
            for text in accepted("TurnModeRelay") {
                assert_eq!(turn_mode(&read_lines(&[step(1, text)])), TurnMode::Relay);
            }
            for (_, text) in REJECTED {
                let mode = turn_mode(&read_lines(&[step(1, text)]));
                assert_eq!(mode, TurnMode::Headless, "{text:?}");
            }
        }
    }

    mod arbiter {
        use foundry_proto::ids::WorkspaceId;

        use super::*;
        use crate::factory::runs::testing::{Rig, run_id, workspace_record};
        use crate::factory::worker::StoreView;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
        const VPS: &str = "00000000-0000-0000-0000-000000000002";
        const CHECK_URL: &str = "https://github.com/o/r/actions/runs/1";

        fn building() -> Vec<Line> {
            vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
            ]
        }

        fn requested(ms: u64, k: u32) -> Line {
            step(ms, &format!("ruling-requested {k} {HEAD} {VPS} f1,f2"))
        }

        fn saved(ms: u64, k: u32) -> Line {
            step(
                ms,
                &format!(
                    r#"ruling-saved {k} - [{{"id":"f1","ruling":"wrong","reason":"r"}},{{"id":"f2","ruling":"wrong","reason":"r"}}]"#
                ),
            )
        }

        fn passed(ms: u64, attempt: u32) -> Line {
            with_cause(
                step(ms, &format!("gate-passed {HEAD} 1")),
                json!({"step": "gate", "reason": "gate-passed", "attempt": attempt}),
            )
        }

        fn checkout(ms: u64, attempt: u32, base: &str) -> Line {
            line(
                ms,
                "gate_checkout",
                json!({"attempt": attempt, "dir": "/d", "sha": HEAD, "base_sha": base}),
            )
        }

        fn command(ms: u64, attempt: u32, command: &str) -> Line {
            line(
                ms,
                "gate_command",
                json!({"attempt": attempt, "command": command, "exit_code": 0, "duration_ms": 5}),
            )
        }

        fn sent_back(ms: u64, attempt: u32) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": attempt, "run_ordinal": 1}),
            )
        }

        fn green(ms: u64, attempt: u32) -> Line {
            with_cause(
                line(
                    ms,
                    "checks_read",
                    json!({"sha": HEAD, "checks": [{"name": "gate", "state": "passed",
                        "conclusion": "success", "url": CHECK_URL}]}),
                ),
                json!({"step": "gate", "reason": "required-checks-read", "attempt": attempt}),
            )
        }

        fn reopened(ms: u64) -> Vec<Line> {
            vec![
                requested(ms, 1),
                saved(ms + 1, 1),
                step(ms + 2, &format!("ruling-gate-requested 2 2 {HEAD} {VPS} 1")),
                passed(ms + 3, 2),
            ]
        }

        mod secret_wait {
            use super::*;

            #[test]
            fn the_clock_is_held_from_the_wait_and_the_later_ask_adds_none_of_it() {
                let waiting = seen_of(&plus(
                    &building(),
                    vec![step(10 * MINUTE, "ruling-secret-waiting 1")],
                ));
                assert_eq!(waiting.worked_ms, 10 * MINUTE);
                assert_eq!(waiting.working_since, None);
                let seen = seen_of(&plus(
                    &building(),
                    vec![
                        step(10 * MINUTE, "ruling-secret-waiting 1"),
                        requested(40 * MINUTE, 1),
                        saved(55 * MINUTE, 1),
                    ],
                ));
                assert_eq!(seen.worked_ms, 10 * MINUTE);
                assert_eq!(seen.working_since, Some(55 * MINUTE));
                assert_eq!(seen.worked_periods, [(0, 10 * MINUTE)]);
            }

            #[test]
            fn the_clock_runs_again_once_the_token_is_found_until_the_ruling_is_asked() {
                let seen = seen_of(&plus(
                    &building(),
                    vec![
                        step(10 * MINUTE, "ruling-secret-waiting 1"),
                        step(30 * MINUTE, "ruling-secret-held 1"),
                    ],
                ));
                assert_eq!(seen.worked_ms, 10 * MINUTE);
                assert_eq!(seen.working_since, Some(30 * MINUTE));
                let seen = seen_of(&plus(
                    &building(),
                    vec![
                        step(10 * MINUTE, "ruling-secret-waiting 1"),
                        step(30 * MINUTE, "ruling-secret-held 1"),
                        requested(60 * MINUTE, 1),
                        saved(75 * MINUTE, 1),
                    ],
                ));
                assert_eq!(seen.worked_ms, 40 * MINUTE);
                assert_eq!(seen.working_since, Some(75 * MINUTE));
                assert_eq!(
                    seen.worked_periods,
                    [(0, 10 * MINUTE), (30 * MINUTE, 60 * MINUTE)]
                );
            }

            #[test]
            fn a_token_found_for_a_ruling_already_asked_keeps_the_clock_held() {
                let seen = seen_of(&plus(
                    &building(),
                    vec![
                        requested(10 * MINUTE, 1),
                        step(20 * MINUTE, "ruling-secret-waiting 1"),
                        step(30 * MINUTE, "ruling-secret-held 1"),
                    ],
                ));
                assert_eq!(seen.worked_ms, 10 * MINUTE);
                assert_eq!(seen.working_since, None);
                let seen = seen_of(&plus(
                    &building(),
                    vec![
                        requested(10 * MINUTE, 1),
                        step(20 * MINUTE, "ruling-secret-waiting 1"),
                        step(30 * MINUTE, "ruling-secret-held 1"),
                        saved(50 * MINUTE, 1),
                    ],
                ));
                assert_eq!(seen.worked_ms, 10 * MINUTE);
                assert_eq!(seen.working_since, Some(50 * MINUTE));
            }
        }

        #[test]
        fn the_clock_is_held_from_ruling_requested_to_ruling_saved() {
            let seen = seen_of(&plus(
                &building(),
                vec![requested(10 * MINUTE, 1), saved(25 * MINUTE, 1)],
            ));
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, Some(25 * MINUTE));
            assert_eq!(seen.worked_periods, [(0, 10 * MINUTE)]);
            let ruling = seen_of(&plus(&building(), vec![requested(10 * MINUTE, 1)]));
            assert_eq!(ruling.worked_ms, 10 * MINUTE);
            assert_eq!(ruling.working_since, None);
        }

        #[test]
        fn a_ruling_unseen_keeps_the_clock_held_until_ruling_saved() {
            let seen = seen_of(&plus(
                &building(),
                vec![
                    requested(10 * MINUTE, 1),
                    step(12 * MINUTE, "ruling-unseen 1"),
                    step(14 * MINUTE, "ruling-unseen 1"),
                ],
            ));
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, None);
            let seen = seen_of(&plus(
                &building(),
                vec![
                    requested(10 * MINUTE, 1),
                    step(12 * MINUTE, "ruling-unseen 1"),
                    saved(25 * MINUTE, 1),
                ],
            ));
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, Some(25 * MINUTE));
        }

        #[test]
        fn a_ruling_saved_with_no_ruling_requested_starts_no_clock() {
            let seen = seen_of(&plus(
                &building(),
                vec![checkout(10 * MINUTE, 1, BASE), saved(25 * MINUTE, 1)],
            ));
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn a_ruling_saved_while_not_building_starts_no_clock() {
            let seen = seen_of(&plus(
                &building(),
                vec![
                    requested(10 * MINUTE, 1),
                    moved(12 * MINUTE, "building", "needs-info"),
                    saved(25 * MINUTE, 1),
                ],
            ));
            assert_eq!(seen.worked_ms, 10 * MINUTE);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn a_pass_ruling_gate_requested_opened_takes_its_lines_and_base_from_attempt_from() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        checkout(MINUTE, 1, BASE),
                        command(2 * MINUTE, 1, "cargo test"),
                        command(3 * MINUTE, 1, "cargo clippy"),
                        passed(4 * MINUTE, 1),
                        step(5 * MINUTE, "gate-results-posted"),
                        sent_back(6 * MINUTE, 1),
                    ],
                    reopened(7 * MINUTE),
                ]
                .concat(),
            ));
            let line = |command: &str| CommandLine {
                attempt: 1,
                command: command.into(),
                exit_code: 0,
                duration_ms: 5,
            };
            assert_eq!(
                seen.pass,
                Some(PassRecord {
                    attempt: 2,
                    sha: HEAD.into(),
                    base_sha: BASE.into(),
                    at_ms: 7 * MINUTE + 3,
                    lines: vec![line("cargo test"), line("cargo clippy")],
                    count: 1,
                })
            );
            assert!(seen.passed_attempts.contains(&2));
            assert!(!seen.results_posted);
        }

        #[test]
        fn a_later_checkout_of_another_attempt_does_not_take_attempt_froms_lines() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        checkout(MINUTE, 1, BASE),
                        command(2 * MINUTE, 1, "cargo test"),
                        passed(4 * MINUTE, 1),
                        sent_back(6 * MINUTE, 1),
                        checkout(7 * MINUTE, 3, ""),
                        command(8 * MINUTE, 3, "other"),
                    ],
                    reopened(9 * MINUTE),
                ]
                .concat(),
            ));
            let pass = seen.pass.expect("a pass");
            assert_eq!(pass.base_sha, BASE);
            assert_eq!(
                pass.lines
                    .iter()
                    .map(|line| line.command.as_str())
                    .collect::<Vec<_>>(),
                ["cargo test"]
            );
        }

        #[test]
        fn a_pass_from_an_attempt_gated_in_ci_takes_its_green_read() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                        passed(2 * MINUTE, 1),
                        green(2 * MINUTE + 1, 1),
                        sent_back(6 * MINUTE, 1),
                    ],
                    reopened(7 * MINUTE),
                ]
                .concat(),
            ));
            assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
            assert_eq!(
                seen.checks_passed_read,
                [CheckStatus {
                    name: "gate".into(),
                    state: CheckState::Passed,
                    conclusion: "success".into(),
                    url: Some(CHECK_URL.into()),
                }]
            );
            assert_eq!(seen.pass.map(|pass| pass.attempt), Some(2));
        }

        fn reopened_again(ms: u64) -> Vec<Line> {
            vec![
                sent_back(ms, 2),
                requested(ms + 1, 2),
                saved(ms + 2, 2),
                step(ms + 3, &format!("ruling-gate-requested 3 3 {HEAD} {VPS} 2")),
                passed(ms + 4, 3),
            ]
        }

        #[test]
        fn a_second_ruling_takes_the_lines_and_base_of_the_attempt_that_was_gated() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        checkout(MINUTE, 1, BASE),
                        command(2 * MINUTE, 1, "cargo test"),
                        passed(4 * MINUTE, 1),
                        green(5 * MINUTE, 1),
                        sent_back(6 * MINUTE, 1),
                    ],
                    reopened(7 * MINUTE),
                    reopened_again(9 * MINUTE),
                ]
                .concat(),
            ));
            assert_eq!(
                seen.pass,
                Some(PassRecord {
                    attempt: 3,
                    sha: HEAD.into(),
                    base_sha: BASE.into(),
                    at_ms: 9 * MINUTE + 4,
                    lines: vec![CommandLine {
                        attempt: 1,
                        command: "cargo test".into(),
                        exit_code: 0,
                        duration_ms: 5,
                    }],
                    count: 1,
                })
            );
            assert_eq!(seen.checks_passed, None);
            assert!(seen.checks_passed_read.is_empty());
            assert!(seen.passed_attempts.contains(&3));
        }

        #[test]
        fn a_second_ruling_takes_the_green_read_of_the_attempt_gated_in_ci() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                        passed(2 * MINUTE, 1),
                        green(2 * MINUTE + 1, 1),
                        sent_back(6 * MINUTE, 1),
                    ],
                    reopened(7 * MINUTE),
                    reopened_again(9 * MINUTE),
                ]
                .concat(),
            ));
            let pass = seen.pass.expect("a pass");
            assert_eq!(pass.attempt, 3);
            assert!(pass.lines.is_empty());
            assert_eq!(pass.base_sha, "");
            assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
            assert_eq!(
                seen.checks_passed_read,
                [CheckStatus {
                    name: "gate".into(),
                    state: CheckState::Passed,
                    conclusion: "success".into(),
                    url: Some(CHECK_URL.into()),
                }]
            );
        }

        #[test]
        fn a_chained_ruling_takes_the_green_read_from_the_intermediate_ci_attempt() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                        sent_back(2 * MINUTE, 1),
                        requested(3 * MINUTE, 1),
                        saved(3 * MINUTE + 1, 1),
                        step(
                            3 * MINUTE + 2,
                            &format!("ruling-gate-requested 2 2 {HEAD} {VPS} 1"),
                        ),
                        step(3 * MINUTE + 3, &format!("ci-waiting 2 {HEAD} 1 0 main")),
                        passed(4 * MINUTE, 2),
                        green(4 * MINUTE + 1, 2),
                    ],
                    reopened_again(6 * MINUTE),
                ]
                .concat(),
            ));
            let pass = seen.pass.expect("a pass");
            assert_eq!(pass.attempt, 3);
            assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
            assert_eq!(
                seen.checks_passed_read,
                [CheckStatus {
                    name: "gate".into(),
                    state: CheckState::Passed,
                    conclusion: "success".into(),
                    url: Some(CHECK_URL.into()),
                }]
            );
        }

        #[test]
        fn a_pass_from_an_attempt_gated_locally_takes_no_read() {
            let seen = seen_of(&plus(
                &building(),
                [
                    vec![
                        checkout(MINUTE, 1, BASE),
                        command(2 * MINUTE, 1, "cargo test"),
                        passed(4 * MINUTE, 1),
                        green(5 * MINUTE, 1),
                        sent_back(6 * MINUTE, 1),
                    ],
                    reopened(7 * MINUTE),
                ]
                .concat(),
            ));
            assert_eq!(seen.checks_passed, None);
            assert!(seen.checks_passed_read.is_empty());
        }

        #[test]
        fn a_plain_pass_still_reads_its_own_attempt() {
            let seen = seen_of(&plus(
                &building(),
                vec![
                    checkout(MINUTE, 1, BASE),
                    command(2 * MINUTE, 1, "cargo test"),
                    passed(4 * MINUTE, 1),
                    sent_back(6 * MINUTE, 1),
                    checkout(7 * MINUTE, 2, ""),
                    command(8 * MINUTE, 2, "cargo build"),
                    passed(9 * MINUTE, 2),
                ],
            ));
            let pass = seen.pass.expect("a pass");
            assert_eq!(pass.base_sha, "");
            assert_eq!(pass.lines.len(), 1);
            assert_eq!(pass.lines[0].command, "cargo build");
        }

        fn arbiter_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xa1))
        }

        fn gate_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0x93))
        }

        fn rig_holding(name: &str, id: WorkspaceId) -> Rig {
            let mut rig = Rig::new();
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, id, name))
                .build();
            rig
        }

        #[test]
        fn live_workspaces_holds_the_arbiter_workspace_counted_from_ruling_requested() {
            let run = run_id(1);
            let rig = rig_holding("fac/8-1-a1", arbiter_ws());
            assert!(live_workspaces(&rig.ctx(), &run, &rig.events(&run)).is_empty());
            rig.step(&run, &format!("ruling-requested 1 {HEAD} {VPS} f1"));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].id, arbiter_ws());
            assert!(live[0].gate);
        }

        #[test]
        fn live_workspaces_holds_every_arbiter_workspace_up_to_the_highest_k() {
            let run = run_id(1);
            let id = |n: u128| WorkspaceId(uuid::Uuid::from_u128(0xa0 + n));
            let mut rig = Rig::new();
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, id(1), "fac/8-1-a1"))
                .workspace(workspace_record(rig.machine, id(2), "fac/8-1-a2"))
                .workspace(workspace_record(rig.machine, id(3), "fac/8-1-a3"))
                .build();
            rig.step(&run, &format!("ruling-requested 2 {HEAD} {VPS} f1"));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            let mut held: Vec<(WorkspaceId, bool)> =
                live.iter().map(|live| (live.id, live.gate)).collect();
            held.sort();
            assert_eq!(held, [(id(1), true), (id(2), true)], "{live:?}");
        }

        #[test]
        fn live_workspaces_holds_the_gate_workspace_ruling_gate_requested_names() {
            let run = run_id(1);
            let rig = rig_holding("fac/8-1-g3", gate_ws());
            assert!(live_workspaces(&rig.ctx(), &run, &rig.events(&run)).is_empty());
            rig.step(&run, &format!("ruling-gate-requested 2 3 {HEAD} {VPS} 1"));
            let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].id, gate_ws());
            assert!(live[0].gate);
        }
    }

    mod relaunch_after_gate_send_back {
        use super::*;

        fn feedback_relaunching(ms: u64, n: u32) -> Line {
            line(
                ms,
                "feedback_relaunching",
                json!({
                    "n": n,
                    "branch": "t3code/abc",
                    "items": ["review:11"],
                    "message": "fix it"
                }),
            )
        }

        fn regate_relaunching(ms: u64, attempt: u32) -> Line {
            line(
                ms,
                "regate_relaunching",
                json!({
                    "attempt": attempt,
                    "branch": "t3code/abc",
                    "message": "boom"
                }),
            )
        }

        fn pr_opened(ms: u64) -> Line {
            line(
                ms,
                "pr_opened",
                json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
            )
        }

        fn gate_sent_back(ms: u64, attempt: u32, run_ordinal: u32) -> Line {
            line(
                ms,
                "gate_sent_back",
                json!({"attempt": attempt, "run_ordinal": run_ordinal}),
            )
        }

        #[test]
        fn feedback_relaunch_followed_by_gate_send_back_does_not_reopen_pending_relaunch() {
            let decided = vec![
                launched(1),
                moved(2, "triage", "building"),
                pr_opened(3),
                moved(4, "building", "pr-open"),
                feedback_relaunching(5, 1),
                moved(6, "pr-open", "building"),
                feedback_relaunching(7, 1),
            ];
            let seen_decided = seen_of(&decided);
            assert!(pending_relaunch(&seen_decided).is_some());

            let after_launch = plus(&decided, vec![launched(8)]);
            let seen_launched = seen_of(&after_launch);
            assert!(seen_launched.relaunch_launched);
            assert!(seen_launched.relaunch.is_some());
            assert_eq!(pending_relaunch(&seen_launched), None);
            assert_eq!(committing_feedback(&seen_launched), None);

            let after_send_back = plus(
                &after_launch,
                vec![
                    pr_opened(9),
                    step(10, "turn-read 1"),
                    step(11, "gate-sending 2 1"),
                    gate_sent_back(12, 2, 1),
                ],
            );
            let seen = seen_of(&after_send_back);
            assert!(seen.relaunch_launched);
            assert!(seen.relaunch.is_some());
            assert_eq!(pending_relaunch(&seen), None);
            assert_eq!(committing_feedback(&seen), None);
        }

        #[test]
        fn regate_relaunch_in_building_followed_by_gate_send_back_does_not_reopen_pending_relaunch()
        {
            let events = vec![
                launched(1),
                moved(2, "triage", "building"),
                regate_relaunching(3, 2),
                launched(4),
                pr_opened(5),
                step(6, "turn-read 1"),
                step(7, "gate-sending 3 1"),
                gate_sent_back(8, 3, 1),
            ];
            let seen = seen_of(&events);
            assert!(seen.relaunch_launched);
            assert!(seen.relaunch.is_some());
            assert_eq!(pending_relaunch(&seen), None);
        }

        #[test]
        fn a_subsequent_relaunch_after_gate_send_back_is_pending_until_launched() {
            let after_second_round = vec![
                launched(1),
                moved(2, "triage", "building"),
                pr_opened(3),
                moved(4, "building", "pr-open"),
                feedback_relaunching(5, 1),
                moved(6, "pr-open", "building"),
                feedback_relaunching(7, 1),
                launched(8),
                pr_opened(9),
                step(10, "turn-read 1"),
                step(11, "gate-sending 2 1"),
                gate_sent_back(12, 2, 1),
                pr_opened(13),
                step(14, "turn-read 2"),
                moved(15, "building", "pr-open"),
                feedback_relaunching(16, 2),
                moved(17, "pr-open", "building"),
                feedback_relaunching(18, 2),
            ];
            let seen_pending = seen_of(&after_second_round);
            assert_eq!(
                pending_relaunch(&seen_pending),
                Some(&Relaunch {
                    fixes: Fixes::Feedback { n: 2 },
                    branch: "t3code/abc".into(),
                    message: "fix it".into(),
                })
            );
            let seen_launched = seen_of(&plus(&after_second_round, vec![launched(19)]));
            assert_eq!(pending_relaunch(&seen_launched), None);
        }

        #[test]
        fn legacy_pr_open_launch_stays_committing_even_if_gate_sending_follows() {
            let events = vec![
                launched(1),
                moved(2, "building", "pr-open"),
                feedback_relaunching(3, 1),
                launched(4),
                step(5, "gate-sending 2 1"),
            ];
            let seen = seen_of(&events);
            assert_eq!(pending_relaunch(&seen), None);
            assert_ne!(committing_feedback(&seen), None);
        }
    }

    mod round_resets_and_workspace_machine {
        use super::*;

        #[test]
        fn sent_back_kind_clears_when_a_run_returns_to_building() {
            let lines = vec![
                launched(1),
                step(2, "gate-failing 1 review"),
                line(3, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
                moved(4, "building", "pr-open"),
                moved(5, "pr-open", "building"),
            ];
            assert_eq!(seen_of(&lines).sent_back_kind, None);
        }

        #[test]
        fn the_build_workspace_is_on_the_claim_machine_whatever_machine_a_later_round_is_on() {
            let claim = MachineId(uuid::Uuid::from_u128(0xa1));
            let round = MachineId(uuid::Uuid::from_u128(0xb2));
            let build = WorkspaceId(uuid::Uuid::from_u128(0xc3));
            let fresh = WorkspaceId(uuid::Uuid::from_u128(0xd4));
            let lines = vec![
                line(
                    1,
                    "claimed",
                    json!({"machine": claim.0.to_string(), "github_user": "someone"}),
                ),
                step(2, &format!("workspace-created {build}")),
                launched(3),
                step(4, &format!("feedback-machine 1 {round}")),
                step(5, &format!("feedback-workspace 1 {fresh}")),
            ];
            let seen = seen_of(&lines);
            assert_eq!(workspace_machine(&seen, build), Some(claim));
            assert_eq!(workspace_machine(&seen, fresh), Some(round));
        }

        #[test]
        fn the_build_workspace_of_a_moved_claim_is_on_the_machine_the_claim_moved_to() {
            let claim = MachineId(uuid::Uuid::from_u128(0xa1));
            let moved = MachineId(uuid::Uuid::from_u128(0xe5));
            let round = MachineId(uuid::Uuid::from_u128(0xb2));
            let build = WorkspaceId(uuid::Uuid::from_u128(0xc3));
            let fresh = WorkspaceId(uuid::Uuid::from_u128(0xd4));
            let lines = vec![
                line(
                    1,
                    "claimed",
                    json!({"machine": claim.0.to_string(), "github_user": "someone"}),
                ),
                step(2, "workspace-requested fac/8-1"),
                step(3, &format!("claim-moved {moved}")),
                step(4, &format!("workspace-created {build}")),
                launched(5),
                step(6, &format!("feedback-machine 1 {round}")),
                step(7, &format!("feedback-workspace 1 {fresh}")),
            ];
            let seen = seen_of(&lines);
            assert_eq!(workspace_machine(&seen, build), Some(moved));
            assert_eq!(workspace_machine(&seen, fresh), Some(round));
        }
    }
}
