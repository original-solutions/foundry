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

use foundry_proto::factory::{IssueKey, Provider, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use serde_json::Value;

use super::start::known_apps;
use super::{RunContext, RunError, StuckCode, TextAnswer};
use crate::factory::gate;
use crate::factory::github::read::{CheckState, CheckStatus};
use crate::factory::ledger::events::{CheckRead, Event, ModelOption, cause_reason, causes, names};
use crate::factory::ledger::read::field;
pub use crate::factory::ledger::steps::SendTries;
use crate::factory::ledger::steps::{Reported, RoundKind, Ruled, Step};
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::messages::{CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD};
use crate::factory::text::elapsed_ms;
use crate::factory::worker::{FleetView, Target};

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
    pub builder: String,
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
                    Step::Builder { skill } if seen.builder.is_empty() => {
                        seen.builder.clone_from(skill);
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
                    match cause_reason(event) {
                        Some(causes::SESSION_AT_WORK | causes::SESSION_ENDED) => worked.resume(ms),
                        Some(causes::GATE_QUEUE_LEFT) => worked.leave_queue(ms),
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
                    Step::RulingSaved { k, rulings, .. }
                        if !rulings.iter().any(|ruling| ruling.ruling == Ruled::Unsure)
                            && open_rulings.remove(k)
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
                        cause_reason(event) != Some(causes::GATE_PASSED_CLEAN);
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
                seen.questions_cause = cause_reason(event).map(str::to_owned);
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
                } else if cause_reason(event) == Some(causes::CHECKS_TIMED_OUT) {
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
    let run = RunId::new(repo, issue.parse::<IssueKey>().ok()?, attempt.parse().ok()?).ok()?;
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
    issue: IssueKey,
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
mod tests;
