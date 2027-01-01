//! Interruptions and resumes of a run.
//!
//! Ported from the runner's `src/runner/relaunch.ts` and the interruption parts of
//! `src/runner/building.ts` (`interrupted`, `resumesUsed`, `relaunchBranchOf`,
//! `carryOutRelaunch`, `branchRefused`), with `interruption.test.ts`.
//!
//! A session whose process ended before a result line (it is gone from the fleet, it finished
//! or failed and its newest shown turn is not a `FACTORY-DONE`, or a turn it wrote has not shown
//! for [`TURN_FAILING_FOR`], whatever it says), or whose machine has been unreachable for 15
//! minutes ([`UNREACHABLE_FOR`]), is an interruption, unless it never got going (no prompt and
//! no turn, see "Where it differs"). [`advance`] is one pass, which never waits on a worker:
//!
//! 1. The first pass decides. With the cap used (`limits.interruption_resumes`) the run goes
//!    stuck. Otherwise the branch the resume continues on is decided now, before anything is
//!    asked: the open pull request's head, else the run's own branch when it is on `origin`,
//!    else none (a new branch from the base). A name that is not a plain branch name (`-x`, a
//!    space, `..`, a non-ASCII character) is refused as the runner's `branchRefused` refuses
//!    it, before any workspace is asked for. Then `session_interrupted` is written with the
//!    count and the branch, then the step `resume-archiving <k> <workspace>`, and then the
//!    earlier workspace's archive is asked for. The pass ends there ([`ResumeStep::Archiving`]):
//!    the archive and the new workspace are never asked for in one pass.
//! 2. A later pass goes on once the earlier workspace shows archived (no record of it that is
//!    not deleted) or its machine has been unreachable for 15 minutes. It returns
//!    [`ResumeStep::NeedsMachine`] until a machine is recorded: placement needs the shared
//!    settings, which a [`RunContext`] does not carry, so the pass places the run with
//!    `placing::place_claim` and calls [`placed`], which records the machine as a step before it
//!    acts. The workspace is `fac/<N>-<attempt>-r<k>`, on the pull request's branch (the
//!    checkout `Branch`, which on the machine that built the run moves the local branch to
//!    `origin`'s) or on a new branch of its own name from the base. Its create is recorded
//!    (`resume-requested`) before it is asked for and its answer (`resume-workspace`) after;
//!    a create whose answer is recorded and whose record has not arrived is waited for.
//! 3. Then the setup terminal is waited for, a session the fleet already shows in the new
//!    workspace (one with a turn record) is adopted, and otherwise the session starts with
//!    [`messages::resumed`] (or [`messages::launch`] for a new branch), recorded before it is
//!    asked for (`resume-sending`) and in `session_launched` after, which also marks the
//!    interruption sent. The status comment names the machine and the session. The first
//!    message is asked for again by count when the session is idle with no prompt a pass
//!    later, under `resume-resending <k> <count>`.
//!
//! [`orphans`] lists the workspaces of a run that has moved on, on machines that are heard from
//! again, for the pass to archive by force.
//!
//! What the pass (task 30) must do with this step:
//!
//! - Call [`advance`] BEFORE `building::advance` and `start::advance`, every pass, for a run in
//!   `triage` or `building`, and for a run in `stuck` whose stuck path is not finished while a
//!   resume is owed: while an interruption is owed `building` skips the run, a claim that is
//!   being moved must not be asked of its old machine by `start`, and `building` would
//!   otherwise finish a decision of this step's codes without its rules for a machine that is
//!   gone and for the session's text.
//! - Leave a run whose newest launch is a resume to this step's resend: `start::advance`'s
//!   resend of the launch would send the build's launch words.
//! - Place with `placing::place_claim` when [`NeedsMachine`](ResumeStep::NeedsMachine) is
//!   returned, and call [`placed`] with the machine, or call nothing when none qualifies.
//! - Not call this for a run the gate holds: a run with a recorded pass, or a pull request
//!   reported since it last entered `building`, is the gate's (`gating`, task 27, also owns a
//!   session that died after its `FACTORY-DONE`). The one exception is what
//!   [`takes_from_the_gate`] says (#367): a session with its pull request reported and no
//!   recorded pass, shown unreachable and not at rest (`gating::at_rest`) on a machine
//!   unreachable for 15 minutes, may be at work there and is an interruption as any other.
//!   The pass calls [`advance`] for it before it polls a gate in flight. The resume that
//!   interruption owes, the resumed session until a turn of it is read for anything but its
//!   reminder (its first message asked again, its end an interruption of its own), and a stuck
//!   path it began stay this step's.
//!   A gate in flight could not run before the interruption is recorded, since the gate reads
//!   no gate while the run is this step's: [`gating::interrupted`] applies the gate's own rules
//!   (a gate on a machine that is not gone archived by force first, holding its slot until it
//!   is archived or left, which is [`Wait::Gate`] while an "unreachable" answer is waited out),
//!   and a fifth failure to run is the gate's stuck, with no interruption recorded (or, if its
//!   stuck path finds the issue closed, the run's abandonment or end). A session at rest when
//!   last seen stays the gate's (#294).
//!
//! Where it differs from the runner:
//!
//! - The runner relaunches in the next attempt (a new run, a new ledger, `resume`) or sends the
//!   same thread a message. Foundry resumes in a new workspace of the same run, so the runner's
//!   attempt+1 mechanics (`carryOutRelaunch`, `endUnbegunRelaunch`, `carryStopToNext`, a worktree
//!   removed with `worktree_removed`, the next attempt's approval) have no counterpart. The
//!   count on a `session_interrupted` line (`resumes`, which names `-r<k>`) is the run's whole
//!   count, while the cap counts only the lines after the newest `feedback_relaunching`: a
//!   feedback round starts `interruption_resumes` again (task 28), and no name is reused.
//! - A session is read by the fleet, not by a thread's status: there is no T3 evidence (a T3
//!   error in the machine log, `endedInPass`, T3 starts and stops), so a session that ended is
//!   resumed up to the cap with none, where the runner needed evidence or a second end in one
//!   pass. A session the view does not show is gone only when its workspace is not shown either:
//!   a session record syncs apart from its workspace's, so one that has not arrived yet is not
//!   an interruption (the 15-minute rule still applies through its machine). A turn record
//!   syncs apart from its session's too, and its machine can write it after the session ended:
//!   a session that finished or failed with no unread turn shown is first asked of the worker
//!   for the turn after the newest read. A turn the worker answers is written and not shown yet:
//!   it is waited for up to [`TURN_FAILING_FOR`] (`resume-turn-waiting`), then is an interruption
//!   with that text, one never written (`NotWritten`) at once. An unread turn shown is read the
//!   same way, with the same answers: one whose text went with its archived workspace is
//!   `NotWritten`, an interruption with no text. Any other error of the call decides
//!   nothing, and the next pass asks again. A call that answers `Failed` without a break for
//!   [`TURN_FAILING_FOR`] (an owner that runs an older Foundry, or one whose answer is not
//!   JSON, fails the same way on every pass) sends the run stuck for a person
//!   ([`TURN_UNREADABLE`]): no resume is spent, and nothing more is asked of the owner (no
//!   archive, no sessions ended, since the session has ended), which would refuse it the same
//!   way. The workspace is kept, as any stuck run's is, until the issue leaves `stuck`. Its first
//!   failure is recorded before the error is returned (`resume-turn-failing <session> <turn>
//!   <generation> <ms>`), on the sleep-counting clock as gating's `checks-waiting` is, so a
//!   daemon restart keeps it and a takeover or a reset clock starts the count again. Any other
//!   answer to the same probe, or the fleet showing the session unreachable, clears it
//!   (`resume-turn-answered <session> <turn>`).
//! - A session that finished or failed with no prompt and no turn shown (no turn record, or turn
//!   0 with no prompt), and none of its turns read, never got going (#484). Its first turn is
//!   asked of the worker once a pass: one it answers was written and is waited for, as above,
//!   but for no longer than [`TURN_FAILING_FOR`] (#614). The first answer is recorded
//!   (`resume-turn-waiting <session> <turn> <generation> <ms>`) on the same clock and with the
//!   same rules as `resume-turn-failing`, so a takeover or a reset clock starts the count again;
//!   a turn record that shows clears it (`resume-turn-shown <session> <turn>`), and the turn is
//!   then read as any other. A turn that has not shown by the limit sends the run stuck under the
//!   code below, with its own public reason ([`first_turn_unshown`]) and the text its machine
//!   answered kept for the person; a stuck path cut short after that decision asks for the turn
//!   once more when it is finished, as a session that ended badly has its turn read again.
//!   Any other answer, an error included, sends the run stuck at once in that pass
//!   (`session-failed-at-launch`), with no resume spent, so a probe that never decides cannot
//!   leave the run to `limits.minutes`. Nothing more is asked of the session's machine (no
//!   sessions ended, since the session has ended), as for `turn-unreadable`, so an owner that
//!   refuses calls cannot hold the run either. The public reason names the session by the first
//!   block of its id, which a comment does not hide as a token; the ledger's `stuck` line holds
//!   the whole id. A session's terminal output is not kept, so there is none to quote. One that
//!   died within its first turn before its prompt's record synced, and before any turn of it was
//!   read, reads the same way.
//! - Before a resumed session starts, the issue text is checked again against the approval the
//!   ledger recorded, as the runner's `textStop` does: a text changed by someone who is not an
//!   instructor, or whose edits cannot be judged, ends the run stuck and starts nothing. The
//!   approval itself is not read again, as `start` does before a launch: a building issue never
//!   has `factory:ready` in force (the claim took it off), so the read would refuse every
//!   resume. An issue text edited since the approval is not resumed from a branch, as `start`'s
//!   own `resume_from` does (an open pull request's head still is). The refusal is stuck, not
//!   `start`'s withdraw: the resume workspace is kept, as a stuck run's is.
//!
//! - A run with no recorded approval goes stuck as `start` does ([`messages::CANNOT_CONFIRM`])
//!   in place of the runner's `thread-gone`, since a resume starts a session; the session's
//!   end is the detail of the stop in the ledger.
//! - A pull request from a fork is not resumed from, and the resume continues from the run's own
//!   branch or the base; a same-repo pull request whose head is not a plain branch name is
//!   refused (review focus 2), where the runner started from the base. A refused resume
//!   records no `pr_left`; the build step in `docs/specs/P2-factory.md` says which stops
//!   record one.
//! - A resume with no branch (a new branch from the base) starts with [`messages::launch`], not
//!   [`messages::resumed`]: the resumed paragraph tells the session "the worktree already holds
//!   its commits", which is false for a new branch from the base. This is the runner's
//!   behaviour too.
//! - A session on a machine that stays unreachable cannot be asked to end its sessions: a run
//!   stuck, abandoned or ended for it names its machine ([`MACHINE_UNREACHABLE`]) and asks
//!   nothing of it. The machine ends its own factory sessions (G10) when it is heard from again,
//!   and [`orphans`] archives its workspaces. While the earlier workspace shows on a machine
//!   that is heard from, the archive is asked again every pass, and the new workspace is never
//!   asked for in a pass that asked it.
//! - A machine recorded for a resume or a moved claim that is unreachable for 15 minutes before
//!   the session started is given up (`resume-machine-given-up`, `claim-moved-given-up`) and
//!   placement picks another, spending no resume. [`placed`] refuses a machine given up only
//!   while it is not heard from, and takes it once online again unless it keeps an archived
//!   workspace of the claim, whose branch blocks the create. A claim whose workspace was archived
//!   is placed again; one whose workspace stands on its own machine, heard from, is `start`'s.
//! - A stuck path this step began and that was cut short is finished here, from the ledger, as
//!   building finishes its own, at any cut point after its decision (`stuck-stop`), up to a
//!   `state_changed` to stuck with no `finished`; a lone `stuck-detail` decided nothing and is
//!   decided again. It keeps the first try's words (the detail, the setup's tail, the session's
//!   last turn read again) and ends the sessions of the workspace the decision used: the
//!   resume workspace when one was made, else the old one, and none on a machine unreachable
//!   for 15 minutes. Ownership: resume finishes a decision of its own codes (named for this step
//!   and shared with no other: `start`'s are `launch-failed` and `approval-unconfirmed`) and, while
//!   a resume is owed, any decision, since `building` skips such a run; otherwise the step that
//!   began it does.
//! - A stuck run's workspace is kept for a person to look at, so [`orphans`] does not list it.
//! - The moved claim's lines are written with the cause step `advance`, as the rest of this
//!   module's: `start` reads no cause step.
//! - The resume and feedback names looked for in the fleet are one past the highest the run's own
//!   ledger names (`session_interrupted`'s count, `feedback_relaunching`'s number), so the cost
//!   follows what the run did and no configured cap widens it.
//!
//! The runner cases of `interruption.test.ts` that have no Rust test of the same name, each with
//! its reason. The cases not listed are ported under their names.
//!
//! `advance: a session that ended badly` (building.rs ports none of these):
//! - `still sends a rolled back run to stuck by itself`: no `rolled_back` status in P1.
//! - `sends an ended badly run with no ordinal to stuck at once, since it cannot be waited
//!   for`: Foundry has no run ordinals; a turn always has a number.
//!
//! `advance: a pause by hand` (a person pausing a T3 thread; P1 has no such status, and a stop
//! asked for is the stop step's):
//! - `pauses an interrupted run by hand and does not call it ended badly`
//! - `does not decide a paused run as an interruption even with T3 trouble`
//! - `reads a stopped run that a person resumes in T3 as any other`
//! - `pauses a second stop after a resume again with its own line`
//! - `lifts the pause with an instructor's issue comment through forward`
//!
//! `interrupted: a resume`:
//! - `resumes two sessions that ended badly in one pass without any T3 trouble`: no T3
//!   evidence; one end is enough (the first case covers it).
//! - `sends a lone failed session with T3 healthy to stuck with the old words`, `sends a
//!   cancelled session with T3 healthy to stuck as cancelled`: the runner's T3 evidence rule.
//! - `records the pull request a session that ended badly left on its branch`, `ends a session
//!   that ended badly as stuck even when GitHub cannot list its pull requests`: `pr_left` is
//!   not written.
//!
//! `interrupted: the cap`:
//! - `used up records the pull request a gone thread left, by the ledger's branch`: `pr_left`.
//!
//! `interrupted: a T3 restart` (T3 server starts and stops and its machine log are the runner's
//! evidence; Foundry has no T3):
//! - `resumes a lone cancelled run that was running when the server started`
//! - `records the machine log's error over the start when it has one`
//! - `resumes a run a graceful shutdown ended just before the next start`
//! - `resumes a run an earlier start cut off when the server has started again since`
//! - `sends a run that ended more than ten minutes before a start with no stop on record to
//!   stuck`
//! - `resumes a run the shutdown of a server that stayed down for long cut off`
//! - `resumes a run cut off by a shutdown written more than a day before the start`
//! - `does not count a stop that belongs to an earlier restart`
//! - `sends a run that started after the server did to stuck: a person or the provider ended
//!   it`
//! - `sends a run that ended before the server started to stuck`
//! - `resumes a run the shutdown cancelled before it had started`
//! - `sends a run requested and cancelled after the server started to stuck`
//! - `sends a run that failed before it had started to stuck, even just before a shutdown`
//! - `does not relaunch a thread that is gone on the start alone`
//!
//! `interrupted: a send cut short`:
//! - `is sent again under the same command id`: there is no resume message and no command id;
//!   the cut-short archive is `a_decision_cut_short_before_its_archive_asks_it_on_the_next_pass_without_deciding_again`.
//!
//! `interrupted: a thread that is gone`:
//! - `gives the next attempt this run's approval, with the instructor who made it`: no next
//!   attempt.
//! - `with no evidence goes stuck as thread-gone`, `twice in one pass is relaunched without any
//!   T3 trouble`: the runner's T3 evidence rule.
//! - `found by a send into it relaunches and counts the resume once`: no resume message is
//!   sent.
//! - `does not pass the resumes of a stuck run to a new attempt a person relabelled`: each
//!   attempt has a ledger of its own, which this step reads alone; nothing here can carry a
//!   count over.
//!
//! `a decided relaunch` (a relaunch's next attempt, its label and the time limit, the watch and
//! forward skipping it; `building` skips a run with an interruption owed, and the stop step owns
//! a stop by hand):
//! - `is left to advance by the time limit`
//! - `is left to advance by the watch even when the text changed`
//! - `is left to advance by forward`
//! - `is finished by the pass's steps in order on a run past its limit`
//! - `does not reset the label of a next attempt that already started`
//! - `overtaken by a stop by hand ends the next attempt it made, so it holds no slot`
//! - `overtaken by a stop by hand leaves a next attempt that already started alone`
//!
//! `a relaunch finds the branch` (T3's thread and `worktree_removed`; Foundry's workspace is
//! made on the branch):
//! - `an archived thread still reports when the ledger names none`
//! - `and removes the worktree an archived thread still reports`
//!
//! `interrupted: a run with no recorded approval`:
//! - `whose thread is gone after a T3 outage goes stuck as thread-gone, not relaunched`,
//!   `found gone by its resume send goes stuck as thread-gone too`: Foundry's counterpart is
//!   `a_gone_session_with_no_recorded_approval_is_stuck_unconfirmed_naming_its_end` (stuck as
//!   unconfirmed, with the session's end as the detail), since the stuck reason differs.
//! - `with a relaunch line in its ledger is an error for advance, with nothing written`: the
//!   runner's next-attempt error; a ledger with a relaunch line is skipped.
//!
//! `the time limit`:
//! - `stops a run past limits.minutes, and the next attempt resumes from the branch it
//!   recorded`: the limit is `building::time_limit`'s (its tests are named for Foundry's
//!   words) and the continuation is `start`'s (task 22).
//!
//! `interrupted: a stop by hand`:
//! - `that lands between the ledger read and the thread read is not a relaunch`: one read of the
//!   ledger and one of the fleet; a stop that lands later is the next case.
//!
//! `a provider rate limit` (rate limits, cooldowns, `retry-after` and moving a thread to another
//! model are the runner's; P1 marks a session stuck and the factory leaves it to
//! `limits.minutes`, as building's doc says):
//! - `is told apart from a session that ended badly, and nothing is written`
//! - `is resumed after the cooldown without using an interruption resume`
//! - `keeps the count of an earlier interruption on its line`
//! - `cut short before its send is sent again under the same command id`
//! - `is not resumed once the thread has moved on, and nothing is written`
//! - `moved to another model sends the resume on it, and the run is on that model after`
//! - `moved to another model and cut short before its send is sent again on that model`
//! - `takes the provider's retry-after from the error`
//! - `with no end from T3 is placed at its start, else long ago, never at the clock`
//! - `is not resumed once a stop by hand is requested, and nothing is written`
//! - `into a thread that is gone writes nothing, and its send gone leaves the resume owed`
//! - `owed when its thread is gone charges the relaunch nothing`
//! - `moved to another model keeps the session's provider options`
//! - `is not resumed once a relaunch is decided, and nothing is written`

use std::collections::BTreeSet;
use std::time::Duration;

use foundry_proto::factory::{IssueKey, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use foundry_proto::state::SessionState;

use super::feedback;
use super::gating::{self, Interrupted};
use super::progress::{
    self, Current, Seen, UNREACHABLE_FOR, build_workspaces, feedback_name, highest_feedback_round,
    highest_resumes, is_lost, kept_workspace, parse_machine, pending_relaunch, read_progress,
    resume_interrupted, resume_name, step_text, workspace_machine,
};
use super::resumed;
use super::round::{
    self, NoApproval, Records, RoundLaunch, RoundStep, archive_old, decision_detail, note_step,
    run_base, stuck_step, unreachable_long,
};
use super::stop::standing_cause;
use super::stuck::StuckCode;
use super::{
    Closing, Progress, RunContext, RunError, Stop, abandon, closed_issue, end_own_merge,
    finish_building, finish_decision, finish_reason, go_stuck, progress_from, recorded_code,
    recorded_decision, recorded_reason, session_id, workspace_id,
};
use crate::factory::github::read::is_safe_branch_name;
use crate::factory::github::{OtherKind, TrackerError};
use crate::factory::ledger::events::{Cause, CauseStep, Event, cause_reason, causes, names};
use crate::factory::ledger::steps::{RoundKind, Step};
use crate::factory::lifecycle::State;
use crate::factory::messages::{
    self, CANNOT_CONFIRM, LAUNCH_FAILED, Message, ResumeFrom, SESSION_GONE, prepare_output_tail,
    prepared,
};
use crate::factory::text;
use crate::factory::worker::{self, CreateWorkspace, FleetView, Target, WorkerError};
use crate::lock::lock;
use crate::sessions::factory::BODY_PATH;
use crate::sessions::result_line::{self, SessionResult};
use crate::workspaces::{Checkout, FactoryTag, Setup};

/// The public reason of a run whose session's machine stayed unreachable.
pub const MACHINE_UNREACHABLE: &str = "the session's machine has been unreachable for 15 minutes";

pub const CUT_OFF: &str = "the worker had not heard from the coordinator for 10 minutes, so it \
     ended the session";

pub const SESSION_ON_VIMS_ENDED: &str = "the session on Vims ended without a result";

pub const CLAIM_BRANCH_KEPT: &str = "every allowed machine still keeps this claim's branch in an \
     archived workspace, so the claim cannot be made there again: set factory:ready to claim the \
     issue afresh";

/// The public reason of a run whose session ended and whose next turn could not be read for
/// [`TURN_FAILING_FOR`]. The call's error stays in the ledger.
pub const TURN_UNREADABLE: &str =
    "the session's last turn could not be read from its machine for 15 minutes";

/// The public reason of a run whose build session never got going as the fleet shows it (no
/// prompt, no turn shown), while its machine answered its first turn: the turn's record did not
/// show for [`TURN_FAILING_FOR`] from the first answer (#614). It goes stuck under the code of a
/// session that failed at launch. A comment hides a whole id as a token, so the session is named
/// by the first block of its id, as [`messages::session_failed_at_launch`] names it.
pub fn first_turn_unshown(session: &SessionId) -> String {
    let id = session.to_string();
    let short = id.split('-').next().unwrap_or(&id);
    format!(
        "the build session {short} wrote its first turn, and its turn record did not show for 15 \
         minutes"
    )
}

pub fn gate_failure_unsent(what: &str, attempt: u32) -> String {
    format!(
        "the build session ended as {what} while the failure of gate attempt {attempt} was owed to it"
    )
}

/// The detail of the stop of a run whose pull request's branch is not a plain branch name: the
/// runner's `branchRefused` words.
pub const BRANCH_REFUSED: &str = "the pull request's branch is not a plain branch name";

/// How long a turn probe answers `Failed` without a break before the run goes stuck for a
/// person: the 15 minutes an unreachable machine is waited for, on the same
/// sleep-counting clock. An owner that runs an older Foundry, or answers with a body that is
/// not JSON, fails the same way on every pass, and the run would otherwise never be decided.
pub const TURN_FAILING_FOR: Duration = UNREACHABLE_FOR;

pub const RESTORED_SHOWS_WITHIN: Duration = Duration::from_secs(60);

/// What one pass of [`advance`] or [`placed`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeStep {
    /// Not this step's run, or no interruption: nothing was written.
    Skipped {
        reason: String,
    },
    /// The interruption is recorded and the earlier workspace's archive was asked for. The
    /// new workspace is asked for in a later pass.
    Archiving {
        resumes: u32,
        workspace: Option<WorkspaceId>,
    },
    /// Something is not there yet: look again next pass.
    Waiting(Wait),
    /// The pass must place the run and call [`placed`].
    NeedsMachine(Placing),
    /// The session runs in the resume workspace.
    Started {
        resumes: u32,
        session: SessionId,
    },
    /// The first message was asked for again by count.
    Resent {
        session: SessionId,
    },
    /// A claim was launched on another machine: its workspace was asked for, and `start`
    /// carries on from it.
    Moved {
        machine: MachineId,
        workspace: WorkspaceId,
    },
    SentBack {
        attempt: u32,
    },
    /// The run went stuck; `reason` is the public one.
    Stuck {
        reason: String,
    },
    /// A person closed the issue: the run is ended.
    Abandoned,
    /// The run's own merged pull request closed the issue: the run is ended.
    Ended,
}

/// What a pass that returned waiting is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The earlier workspace still shows, and its machine has not been unreachable for long.
    Archive,
    /// The worker answered the create and the fleet does not show the record yet.
    Workspace,
    /// The setup terminal is running, or its exit is not known.
    Setup,
    /// The forced archive of a gate in flight, which the interruption of its run's session
    /// stops, is not done: an "unreachable" answer or a gate the fleet does not show yet,
    /// waited out by the gate's rule before the interruption is recorded (#367).
    Gate,
}

/// What the pass places a run for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placing {
    Resume { resumes: u32 },
    MovedClaim { avoid: Vec<MachineId> },
}

/// One pass over `run`, which builds or is claimed. See the module's words.
pub fn advance(ctx: &RunContext<'_>, run: &RunId) -> Result<ResumeStep, RunError> {
    pass(ctx, run, None)
}

pub fn placed(ctx: &RunContext<'_>, run: &RunId, target: Target) -> Result<ResumeStep, RunError> {
    pass(ctx, run, Some(target))
}

/// The workspaces of `run` that it has moved on from, which `view` shows on machines that are
/// online now: the pass has each archived by force, for a machine that is heard from again.
///
/// It takes the project and the run's events, not the run alone, since which workspace is the
/// active one is in the ledger: the newest session's (`session_launched`), the build workspace
/// before a session starts (`workspace-created`) and the resume workspace being made. A name
/// whose workspace is being asked for (its create requested, its answer not recorded) is
/// never an orphan, except on a machine the resume gave up before it asked another. The
/// names are the build's, the resumes' and the feedback rounds'; a gate's is the gate's. A
/// feedback workspace is an orphan when a higher-numbered one shows, or when its round gave its
/// machine up and went elsewhere. Every workspace of a run that ended is an orphan, except those
/// of a stuck run, which are kept to be looked at. It reads no worker and no clock.
pub fn orphans(
    view: &dyn FleetView,
    project: ProjectId,
    run: &RunId,
    events: &[RunEvent],
) -> Vec<WorkspaceId> {
    if events.is_empty() {
        return Vec::new();
    }
    let seen = read_progress(events);
    let round = read_round(events);
    let everything = seen.finished && !is_stuck(&seen);
    let mut active = BTreeSet::new();
    let mut being_asked: BTreeSet<String> = BTreeSet::new();
    if !everything {
        active.extend(
            seen.worktree
                .as_deref()
                .and_then(|id| workspace_id(id).ok()),
        );
        if seen.thread_id.is_none() {
            match seen
                .workspace
                .as_deref()
                .and_then(|text| Some((text, workspace_id(text).ok()?)))
            {
                Some((text, id)) => {
                    active.insert(id);
                    if moved_to(events).0.is_some() && created_on(events, text).1 {
                        being_asked.extend(seen.workspace_requested.clone());
                    }
                }
                None => {
                    being_asked.extend(seen.workspace_requested.clone());
                }
            }
        }
        if let (Some(interruption), Some(round)) = (&seen.interruption, &round)
            && !interruption.sent
            && !interruption.relaunch
        {
            match round.workspace {
                Some(id) => {
                    active.insert(id);
                }
                None if round.requested => {
                    being_asked.insert(resume_name(run, round.k));
                }
                None => {}
            }
        }
    }
    let feedback = feedback::Round::read(events);
    let scan = scan_of(events);
    let named = named_workspaces(view, project, run, &seen, scan);
    let newest_feedback = named
        .iter()
        .filter_map(|(kind, _)| match kind {
            Kind::Feedback(k) => Some(*k),
            _ => None,
        })
        .max();
    named
        .into_iter()
        .filter(|(kind, record)| {
            let id = record.body.id;
            let superseded = match kind {
                Kind::Feedback(k) => {
                    everything
                        || newest_feedback.is_some_and(|newest| *k < newest)
                        || feedback
                            .as_ref()
                            .is_some_and(|round| round.left_behind(*k, record.owner, id))
                }
                Kind::Build | Kind::Resume(_) => true,
            };
            superseded
                && !active.contains(&id)
                && (!being_asked.contains(&record.body.name)
                    || round.as_ref().is_some_and(|round| {
                        *kind == Kind::Resume(round.k) && round.left_behind(record.owner)
                    }))
                && view.online(Target::Machine(record.owner))
        })
        .map(|(_, record)| record.body.id)
        .collect()
}

/// A workspace the run names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Build,
    Resume(u32),
    Feedback(u32),
}

/// Every workspace of the project the fleet shows that is not archived and has one of the
/// run's build, resume or feedback names, in the order of the names.
fn named_workspaces<'a>(
    view: &'a dyn FleetView,
    project: ProjectId,
    run: &RunId,
    seen: &Seen,
    scan: Scan,
) -> Vec<(Kind, &'a Record<Workspace>)> {
    let mut found = Vec::new();
    found.extend(
        build_workspaces(view, project, run, seen)
            .into_iter()
            .map(|record| (Kind::Build, record)),
    );
    for k in 1..=scan.resumes {
        found.extend(
            view.workspaces_named(project, &resume_name(run, k))
                .into_iter()
                .map(|record| (Kind::Resume(k), record)),
        );
    }
    for k in 1..=scan.feedback {
        found.extend(
            view.workspaces_named(project, &feedback_name(run, k))
                .into_iter()
                .map(|record| (Kind::Feedback(k), record)),
        );
    }
    found
}

/// The record of the workspace `id` of the run, when the fleet shows it and it is not archived.
fn find_workspace<'a>(
    view: &'a dyn FleetView,
    project: ProjectId,
    run: &RunId,
    seen: &Seen,
    scan: Scan,
    id: WorkspaceId,
) -> Option<&'a Record<Workspace>> {
    named_workspaces(view, project, run, seen, scan)
        .into_iter()
        .map(|(_, record)| record)
        .find(|record| record.body.id == id)
}

/// The record of the resume workspace `round` recorded the answer of, when the fleet shows it.
fn resume_record<'a>(
    view: &'a dyn FleetView,
    project: ProjectId,
    run: &RunId,
    round: &Round,
) -> Option<&'a Record<Workspace>> {
    let id = round.workspace?;
    view.workspaces_named(project, &resume_name(run, round.k))
        .into_iter()
        .find(|record| record.body.id == id)
}

/// Whether the run ended stuck, or is stuck: its workspace is kept.
fn is_stuck(seen: &Seen) -> bool {
    seen.state == Some(State::Stuck) || seen.stuck.is_some() || seen.stuck_stop.is_some()
}

/// How many resume and feedback names of a run are looked for in the fleet, which finds a
/// workspace by name: one past the highest count the run's own ledger names, so the newest
/// resume's (or round's) workspace is always among them. Nothing configured widens it.
#[derive(Clone, Copy)]
struct Scan {
    resumes: u32,
    feedback: u32,
}

/// The names of `events`' run that can exist.
fn scan_of(events: &[RunEvent]) -> Scan {
    Scan {
        resumes: highest_resumes(events).saturating_add(1),
        feedback: highest_feedback_round(events).saturating_add(1),
    }
}

/// What a session that is not running was found to be.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ended {
    /// The fleet shows no such session.
    Gone,
    /// Its process ended as `what` says, with `text` of its newest unread turn.
    Process {
        what: &'static str,
        text: Option<String>,
    },
    OnVims,
    /// Its machine has been unreachable for 15 minutes.
    Unreachable,
    /// Its process ended and the turn after the newest read could not be read for
    /// [`TURN_FAILING_FOR`]: the call's newest error.
    TurnUnreadable(String),
    /// Its process ended, as `what` says, before it took its launch: no prompt, no turn and no
    /// turn read.
    AtLaunch {
        session: SessionId,
        what: &'static str,
    },
    /// Its process ended, as `what` says, with no prompt, no turn shown and none read, and its
    /// machine answered its first turn (`text`), whose record did not show for
    /// [`TURN_FAILING_FOR`] from the first answer (#614). It goes stuck as [`Ended::AtLaunch`]
    /// does, keeping what was answered.
    FirstTurnUnshown {
        session: SessionId,
        what: &'static str,
        text: Option<String>,
    },
    GateFailureOwed {
        attempt: u32,
        what: &'static str,
    },
}

impl Ended {
    /// The code of the stuck path and what the run says when the cap is used.
    fn stop(&self) -> (StuckCode, Stop) {
        match self {
            Ended::Gone => (StuckCode::ThreadGone, Stop::new(SESSION_GONE)),
            Ended::Process { what, text } => (
                StuckCode::SessionEndedBadly,
                Stop {
                    reason: format!("the session run ended as {what}"),
                    session_text: text.clone(),
                    ..Stop::default()
                },
            ),
            Ended::OnVims => (
                StuckCode::SessionEndedBadly,
                Stop::new(SESSION_ON_VIMS_ENDED),
            ),
            Ended::Unreachable => (
                StuckCode::MachineUnreachable,
                Stop::new(MACHINE_UNREACHABLE),
            ),
            Ended::TurnUnreadable(error) => (
                StuckCode::TurnUnreadable,
                Stop {
                    reason: TURN_UNREADABLE.into(),
                    detail: Some(format!("{TURN_UNREADABLE}: {error}")),
                    ..Stop::default()
                },
            ),
            Ended::AtLaunch { session, what } => (
                StuckCode::SessionFailedAtLaunch,
                Stop {
                    reason: messages::session_failed_at_launch(session),
                    detail: Some(format!(
                        "the build session {session} failed when it launched: it ended as {what} \
                         before it took its launch"
                    )),
                    ..Stop::default()
                },
            ),
            Ended::FirstTurnUnshown {
                session,
                what,
                text,
            } => (
                StuckCode::SessionFailedAtLaunch,
                Stop {
                    reason: first_turn_unshown(session),
                    detail: Some(format!(
                        "the build session {session} ended as {what} with no turn shown: its \
                         machine answered its first turn, and its turn record did not show for 15 \
                         minutes"
                    )),
                    session_text: text.clone(),
                    ..Stop::default()
                },
            ),
            Ended::GateFailureOwed { attempt, what } => (
                StuckCode::GateFailureUnsent,
                Stop::new(gate_failure_unsent(what, *attempt)),
            ),
        }
    }

    fn cut_off(&self) -> (StuckCode, Stop) {
        let (_, Stop { session_text, .. }) = self.stop();
        (
            StuckCode::SessionEndedBadly,
            Stop {
                session_text,
                ..Stop::new(CUT_OFF)
            },
        )
    }
}

/// Where the branch of a resume comes from.
enum Branch {
    /// Continue on this branch, or on a new branch from the base when none.
    Use(Option<String>),
    /// The pull request's branch is not one a command can be handed.
    Refused,
}

/// What the ledger records of the resume the newest `session_interrupted` line owes.
#[derive(Debug, Default)]
pub(super) struct Round {
    pub(super) k: u32,
    /// The workspace the archive is of, as written: an id or `none`.
    archiving: Option<String>,
    archive_asked: bool,
    /// The target recorded for the resume and not given up.
    target: Option<Target>,
    /// The machines recorded for it that were given up.
    gave_up: Vec<MachineId>,
    requested: bool,
    pub(super) workspace: Option<WorkspaceId>,
    /// `resume-sending <k>` is recorded since the machine.
    pub(super) sending: bool,
    /// `resume-ending-sessions <k>` is recorded since the machine: a start may have gone out,
    /// as `stop` reads it.
    pub(super) ending_sessions: bool,
    /// A session was launched since, and no launch came after it.
    launched: bool,
}

impl Round {
    fn left_behind(&self, owner: MachineId) -> bool {
        self.gave_up.contains(&owner)
            && matches!(self.target, Some(Target::Machine(target)) if target != owner)
    }
}

/// The newest `session_interrupted` line that is a resume, and the steps after it.
pub(super) fn read_round(events: &[RunEvent]) -> Option<Round> {
    let at = events.iter().rposition(resume_interrupted)?;
    let Some(Event::SessionInterrupted { resumes: k, .. }) =
        Event::from_parts(&events[at].event, &events[at].data)
    else {
        return None;
    };
    let mut round = Round {
        k,
        ..Round::default()
    };
    let (mut first, mut last) = (None, None);
    for (index, event) in events.iter().enumerate().skip(at + 1) {
        if event.event == names::SESSION_LAUNCHED {
            first.get_or_insert(index);
            last = Some(index);
            continue;
        }
        let Some(step) = step_text(event).as_deref().map(Step::parse) else {
            continue;
        };
        match step {
            Step::RoundArchiving {
                kind: RoundKind::Resume,
                k: n,
                workspace,
            } if n == k => round.archiving = Some(workspace.unwrap_or_default()),
            Step::RoundArchiveAsked {
                kind: RoundKind::Resume,
                k: n,
            } if n == k => round.archive_asked = true,
            Step::RoundMachineGivenUp {
                kind: RoundKind::Resume,
                k: n,
                machine,
            } if n == k => {
                round
                    .gave_up
                    .extend(machine.as_deref().and_then(parse_machine));
                round.target = None;
                round.requested = false;
                round.workspace = None;
                round.sending = false;
                round.ending_sessions = false;
            }
            Step::RoundMachine {
                kind: RoundKind::Resume,
                k: n,
                machine,
            } if n == k => {
                round.target = machine.and_then(|machine| machine.parse().ok());
                round.requested = false;
                round.workspace = None;
                round.sending = false;
                round.ending_sessions = false;
            }
            Step::RoundRequested {
                kind: RoundKind::Resume,
                k: n,
                ..
            } if n == k => round.requested = true,
            Step::RoundWorkspace {
                kind: RoundKind::Resume,
                k: n,
                workspace,
            } if n == k => {
                round.workspace = workspace
                    .and_then(|id| uuid::Uuid::parse_str(&id).ok())
                    .map(WorkspaceId);
            }
            Step::RoundSending {
                kind: RoundKind::Resume,
                k: n,
            } if n == k => round.sending = true,
            Step::RoundEndingSessions {
                kind: RoundKind::Resume,
                k: n,
            } if n == k => {
                round.ending_sessions = true;
            }
            _ => {}
        }
    }
    round.launched = first.is_some() && first == last;
    Some(round)
}

fn created_on(events: &[RunEvent], workspace: &str) -> (Option<MachineId>, bool) {
    let (mut on, mut created, mut moved_since) = (None, None, false);
    for step in events.iter().filter_map(step_text) {
        match Step::parse(&step) {
            Step::WorkspaceRequested { .. } => {
                on = None;
                moved_since = false;
            }
            Step::ClaimMoved { machine } => {
                on = parse_machine(&machine).or(on);
                moved_since = true;
            }
            Step::ClaimMovedGivenUp { machine } if parse_machine(&machine) == on => {
                on = None;
            }
            Step::WorkspaceCreated { workspace: made } if made == workspace => {
                created = on;
                moved_since = false;
            }
            _ => {}
        }
    }
    (created, moved_since)
}

pub(crate) fn claim_avoids(
    view: &dyn FleetView,
    project: ProjectId,
    events: &[RunEvent],
    seen: &Seen,
) -> Vec<MachineId> {
    match waiting_claim(view, project, events, seen) {
        Ok(Ok(WaitingClaim {
            avoid: Some(avoid), ..
        })) => avoid,
        _ => Vec::new(),
    }
}

struct WaitingClaim {
    name: String,
    claimed_on: MachineId,
    moved: Option<MachineId>,
    gave_up: Vec<MachineId>,
    avoid: Option<Vec<MachineId>>,
}

fn waiting_claim(
    view: &dyn FleetView,
    project: ProjectId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<Result<WaitingClaim, &'static str>, RunError> {
    if seen.state != Some(State::Triage) {
        return Ok(Err("is not claimed and waiting for its workspace"));
    }
    // `start` decides first, and writes its decision before it asks.
    let Some(name) = seen.workspace_requested.clone() else {
        return Ok(Err("has no decision of start's to carry out"));
    };
    let Some(claimed_on) = seen.machine.as_deref().and_then(parse_machine) else {
        return Ok(Err("names no machine"));
    };
    let (mut moved, gave_up) = moved_to(events);
    let avoid = match seen.workspace.as_deref() {
        None => None,
        Some(text) => {
            let workspace = workspace_id(text)?;
            let (made_on, moved_since) = created_on(events, text);
            let made_on = made_on.unwrap_or(claimed_on);
            let owner = view
                .workspaces_named(project, &name)
                .iter()
                .find(|record| record.body.id == workspace)
                .map_or(made_on, |record| record.owner);
            let archived = view.archived(workspace);
            let lost = archived
                || is_lost(view.unreachable_for(Target::Machine(owner)))
                || (moved.is_some() && moved_since);
            if seen.thread_id.is_some() || seen.launch_sent || !lost {
                return Ok(Err("has its build workspace"));
            }
            if archived && moved == Some(owner) {
                moved = None;
            }
            Some(kept_branches(view, events, claimed_on))
        }
    };
    Ok(Ok(WaitingClaim {
        name,
        claimed_on,
        moved,
        gave_up,
        avoid,
    }))
}

fn kept_branches(
    view: &dyn FleetView,
    events: &[RunEvent],
    claimed_on: MachineId,
) -> Vec<MachineId> {
    let mut kept = Vec::new();
    for step in events.iter().filter_map(step_text) {
        if let Step::WorkspaceCreated { workspace } = Step::parse(&step)
            && workspace_id(&workspace).is_ok_and(|id| view.archived(id))
        {
            let machine = created_on(events, &workspace).0.unwrap_or(claimed_on);
            if !kept.contains(&machine) {
                kept.push(machine);
            }
        }
    }
    kept
}

/// The machine a claim moved to since its workspace was last asked for, and the machines it
/// was moved to and given up.
pub(super) fn moved_to(events: &[RunEvent]) -> (Option<MachineId>, Vec<MachineId>) {
    let (mut moved, mut gave_up) = (None, Vec::new());
    for step in events.iter().filter_map(step_text) {
        match Step::parse(&step) {
            Step::WorkspaceRequested { .. } => {
                moved = None;
                gave_up.clear();
            }
            Step::ClaimMoved { machine } => moved = parse_machine(&machine),
            Step::ClaimMovedGivenUp { machine } => {
                if let Some(machine) = parse_machine(&machine) {
                    gave_up.push(machine);
                    if moved == Some(machine) {
                        moved = None;
                    }
                }
            }
            _ => {}
        }
    }
    (moved, gave_up)
}

fn skipped(run: &RunId, why: &str) -> Result<ResumeStep, RunError> {
    Ok(ResumeStep::Skipped {
        reason: format!("run {run} {why}"),
    })
}

/// Why a run is not this step's, or `None` for one that is.
fn not_this_steps(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Option<String> {
    let reason = if !run.repo().eq_ignore_ascii_case(ctx.repo()) {
        "is of another repo"
    } else if seen.finished {
        "is finished"
    } else if seen.stop_requested {
        "was asked to stop, which the stop step carries out"
    } else if seen.questions_posted || seen.questions_commenting.is_some() || seen.withdrawn {
        "has questions posted or an approval withdrawn, which building and start finish"
    } else if seen
        .interruption
        .as_ref()
        .is_some_and(|interruption| interruption.relaunch || interruption.rate_limited)
        || pending_relaunch(seen).is_some()
    {
        "has a relaunch or a rate limit decided, which are the runner's"
    } else {
        return match seen.state {
            Some(State::Triage | State::Building)
                if !progress::resume_owed(seen) && super::ruling::owns(events) =>
            {
                Some(format!(
                    "run {run} has a ruling in flight, which the ruling step finishes"
                ))
            }
            Some(State::Triage | State::Building) => None,
            // A stuck path cut short after its state change is finished here, or left to the
            // step that began it.
            Some(State::Stuck) if seen.stuck.is_some() || seen.stuck_stop.is_some() => None,
            state => Some(super::not_this_steps_state(run, state)),
        };
    };
    Some(format!("run {run} {reason}"))
}

pub(super) fn gate_failure_owed(
    ctx: &RunContext<'_>,
    run: &RunId,
    attempt: u32,
    what: &'static str,
) -> Result<ResumeStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    owed_decided(
        ctx,
        run,
        &events,
        &seen,
        &Ended::GateFailureOwed { attempt, what },
    )
}

pub(super) fn gate_failure_owed_after_a_send(
    ctx: &RunContext<'_>,
    run: &RunId,
    attempt: u32,
) -> Result<Option<ResumeStep>, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    let found = match ended(ctx, run, &events, &seen)? {
        None => return Ok(None),
        Some(Ended::Process { what, .. }) => Ended::GateFailureOwed { attempt, what },
        Some(other) => other,
    };
    owed_decided(ctx, run, &events, &seen, &found).map(Some)
}

fn owed_decided(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    ended: &Ended,
) -> Result<ResumeStep, RunError> {
    let mut at = interrupted_at(run, seen);
    decide(ctx, run, events, seen, &mut at, ended)
}

pub fn nowhere_to_move(ctx: &RunContext<'_>, run: &RunId) -> Result<ResumeStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    let (closing, _) = closed_issue(ctx, run, &seen)?;
    if let Some(step) = closing_step(ctx, run, &events, &seen, closing)? {
        return Ok(step);
    }
    stuck(
        ctx,
        run,
        &mut interrupted_at(run, &seen),
        StuckCode::ClaimBranchKept,
        Stop::new(CLAIM_BRANCH_KEPT),
    )
}

fn interrupted_at(run: &RunId, seen: &Seen) -> Progress {
    let interrupted = Seen {
        current: seen.launched(),
        ..seen.clone()
    };
    progress_from(run, CauseStep::Advance, &interrupted, State::Building)
}

fn sent_back_owed(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Option<ResumeStep>, RunError> {
    if !read_round(events).is_some_and(|round| round.launched) {
        return Ok(None);
    }
    let Some(attempt) = gate_failure_unsent_back(events) else {
        return Ok(None);
    };
    record_sent_back(ctx, run, attempt)?;
    Ok(Some(ResumeStep::SentBack { attempt }))
}

fn gate_failure_unsent_back(events: &[RunEvent]) -> Option<u32> {
    let (at, attempt) = gating::owed_attempt(events)?;
    let sent = events[at..].iter().any(|event| {
        event.event == names::GATE_SENT_BACK
            && matches!(
                Event::from_parts(&event.event, &event.data),
                Some(Event::GateSentBack { attempt: sent, .. }) if sent == attempt
            )
    });
    (!sent).then_some(attempt)
}

fn record_sent_back(ctx: &RunContext<'_>, run: &RunId, attempt: u32) -> Result<(), RunError> {
    let (event, cause) = sent_back(attempt);
    ctx.held()?;
    ctx.record(run, event, &cause)
}

fn sent_back(attempt: u32) -> (Event, Cause) {
    (
        Event::GateSentBack {
            attempt,
            run_ordinal: 0,
        },
        Cause::new(CauseStep::Advance, "gate-failed").attempt(attempt),
    )
}

/// One pass over `run`, with the machine placement picked when it was asked for one.
fn pass(ctx: &RunContext<'_>, run: &RunId, placed: Option<Target>) -> Result<ResumeStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if let Some(reason) = not_this_steps(ctx, run, &events, &seen) {
        return Ok(ResumeStep::Skipped { reason });
    }
    let mut at = interrupted_at(run, &seen);
    let resume_owed = progress::resume_owed(&seen);
    // A stuck path begun: the step that began it finishes it. Mine are finished here from the
    // ledger, as building finishes its own.
    // A decision is a `stuck-stop` line: a lone `stuck-detail` decided nothing, and is decided
    // again.
    if seen.stuck.is_some() || seen.stuck_stop.is_some() {
        if let Some(step) = finish_own_stuck(ctx, run, &events, &seen, &mut at, resume_owed)? {
            return Ok(step);
        }
        if !resume_owed {
            return skipped(
                run,
                "has a stuck path begun, which the step that began it finishes",
            );
        }
    }
    // A run in state stuck is never carried on with a workspace or a session.
    if seen.state == Some(State::Stuck) {
        return skipped(run, "is stuck, which the step that made it so finishes");
    }
    if let Some(step) = sent_back_owed(ctx, run, &events)? {
        return Ok(step);
    }
    // A resume owed: the interruption is recorded and its launch is not.
    if let Some(owed) = seen
        .interruption
        .as_ref()
        .filter(|interruption| !interruption.sent)
    {
        return owed_resume(
            ctx,
            run,
            &events,
            &seen,
            &mut at,
            owed.resumes,
            owed.branch.as_deref(),
            placed,
        );
    }
    if seen.thread_id.is_none() {
        return moved_claim(ctx, run, &events, &seen, placed);
    }
    if seen.state == Some(State::Triage) && !seen.rechecked {
        return skipped(run, "is launching, which start carries out");
    }
    // Nothing is owed, so no machine is needed.
    if placed.is_some() {
        return skipped(run, "needs no machine");
    }
    // The gate has the pull request the session reported, unless the session may be at work
    // on a machine cut off for 15 minutes: that is an interruption all the same (#367). A
    // session resumed since the report with no turn read yet (but for its reminder) is this
    // step's too.
    let with_the_gate = (seen.pr_reported && !resumed_unread(&events))
        || (seen.pass.is_some() && seen.last_pr.is_some());
    let ended = if !with_the_gate || cut_off_at_work(ctx, &seen) {
        ended(ctx, run, &events, &seen)?
    } else {
        None
    };
    match ended {
        Some(ended) => {
            // A gate in flight for the reported pull request, whoever holds the run now.
            if seen.pr_reported {
                match gating::interrupted(ctx, run, &events)? {
                    Interrupted::Clear => {}
                    Interrupted::Waiting => return Ok(ResumeStep::Waiting(Wait::Gate)),
                    Interrupted::Stuck { reason } => return Ok(ResumeStep::Stuck { reason }),
                    Interrupted::Abandoned => return Ok(ResumeStep::Abandoned),
                    Interrupted::Ended => return Ok(ResumeStep::Ended),
                }
            }
            decide(ctx, run, &events, &seen, &mut at, &ended)
        }
        None => resend_first(ctx, run, &events, &seen, &mut at),
    }
}

/// Whether this step has a run whose pull request is reported, which the gate holds otherwise
/// (#367): its session may be at work on a machine unreachable for 15 minutes, it was
/// interrupted since the report (the resume is owed, or no turn of the resumed session has
/// been read but for its reminder, so its first message and its end are this step's, as for a
/// run with no pull request reported), or a stuck path this step began is to be finished. The pass calls [`advance`]
/// for it, and polls no gate in flight first, since one is not read while the session may be
/// at work. It reads no worker and writes nothing.
pub fn takes_from_the_gate(ctx: &RunContext<'_>, events: &[RunEvent]) -> bool {
    let seen = read_progress(events);
    let own_stuck = recorded_code(&seen).is_some_and(|code| OWN_STUCK_CODES.contains(&code));
    let resumed = seen.pr_reported && seen.pass.is_none() && resumed_unread(events);
    resumed
        || own_stuck
        || gate_failure_unsent_back(events).is_some()
        || cut_off_at_work(ctx, &seen)
}

/// Whether a resume's `session_interrupted` line follows the newest `pr_opened` with no turn
/// of the session resumed since read for anything but its reminder: the session that reported
/// the pull request was interrupted, and the resumed one has not reported it. The run's
/// `pr_reported` stays set through the interruption, as `progress` reads the ledger, and
/// `building` writes no second `pr_opened` when the resumed session reports the same pull
/// request, only the turn read. A turn read for the reminder to end with a result line (its
/// `result-line-reminding <n>` written first) reports nothing. From any other turn read the run
/// is the gate's again, as any run whose session reported its pull request: one that put the
/// run in `needs-info` or `stuck` is `building`'s own.
pub(super) fn resumed_unread(events: &[RunEvent]) -> bool {
    let newest = |found: &dyn Fn(&RunEvent) -> bool| events.iter().rposition(found);
    let Some(interrupted) = newest(&resume_interrupted) else {
        return false;
    };
    let reported = newest(&|event| event.event == names::PR_OPENED);
    if reported.is_none_or(|reported| reported > interrupted) {
        return false;
    }
    let since: Vec<Step> = events[interrupted..]
        .iter()
        .filter_map(step_text)
        .map(|step| Step::parse(&step))
        .collect();
    let reminded: BTreeSet<u64> = since
        .iter()
        .filter_map(|step| match step {
            Step::ResultLineReminding { k } => Some(*k),
            _ => None,
        })
        .collect();
    !since
        .iter()
        .any(|step| matches!(step, Step::TurnRead { n } if !reminded.contains(n)))
}

/// Whether the session of a run whose pull request is reported and has no recorded pass may be
/// at work on a machine unreachable for 15 minutes: the fleet shows it unreachable, and not
/// at rest as the gate reads one (`gating::at_rest`), whose reported pull request the gate
/// takes (#294). A recorded pass is the gate's to finish, with no session.
fn cut_off_at_work(ctx: &RunContext<'_>, seen: &Seen) -> bool {
    // A stuck path begun is finished by the step that began it: the gate's, such as a fifth
    // failure to run, is the gate's to finish.
    if !seen.pr_reported || seen.pass.is_some() || seen.stuck.is_some() || seen.stuck_stop.is_some()
    {
        return false;
    }
    let Some(session) = seen
        .thread_id
        .as_deref()
        .and_then(|thread| session_id(thread).ok())
    else {
        return false;
    };
    ctx.view.session_state(session) == Some(SessionState::Unreachable)
        && !gating::at_rest(seen, ctx.view.session_turn(session))
        && session_owner(ctx, seen).is_some_and(|machine| unreachable_long(ctx, machine))
}

/// The machine a session shown in the fleet runs on: its build workspace's session's owner,
/// else the machine the ledger places that workspace on.
fn session_owner(ctx: &RunContext<'_>, seen: &Seen) -> Option<MachineId> {
    let workspace = seen
        .worktree
        .as_deref()
        .and_then(|id| workspace_id(id).ok());
    workspace
        .and_then(|workspace| ctx.view.session_of(workspace))
        .map(|record| record.owner)
        .or_else(|| match workspace {
            Some(workspace) => progress::workspace_machine(seen, workspace),
            None => progress::run_machine(seen)
                .as_deref()
                .and_then(parse_machine),
        })
}

/// The codes of a run that is a person's at once, with no resume spent and nothing more asked
/// of the session's machine: its owner refused the probe, or the session has ended before it got
/// going. `decide` and `finish_own_stuck` both read this list, and end no sessions for it. The
/// one call `finish_own_stuck` makes for one of them is the read again of a first turn its
/// machine answered and whose record did not show ([`first_turn_unshown`]), as the first try
/// read it.
const ASK_NOTHING_MORE: [StuckCode; 2] =
    [StuckCode::TurnUnreadable, StuckCode::SessionFailedAtLaunch];
const OWN_STUCK_CODES: [StuckCode; 12] = [
    StuckCode::ClaimBranchKept,
    StuckCode::ThreadGone,
    StuckCode::GateFailureUnsent,
    StuckCode::SessionEndedBadly,
    StuckCode::MachineUnreachable,
    StuckCode::TurnUnreadable,
    StuckCode::SessionFailedAtLaunch,
    StuckCode::ResumeApprovalUnconfirmed,
    StuckCode::ResumeLaunchFailed,
    StuckCode::ResumeSetupFailed,
    StuckCode::TextChangedDuringBuild,
    StuckCode::EditsUnverifiable,
];

/// The machine that owns the run's newest workspace: its record's owner, else the machine the
/// ledger places it on.
fn old_owner(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Option<MachineId> {
    let workspace = seen
        .worktree
        .as_deref()
        .or(seen.workspace.as_deref())
        .and_then(|id| workspace_id(id).ok());
    workspace
        .and_then(|id| find_workspace(ctx.view, ctx.project.id, run, seen, scan_of(events), id))
        .map(|record| record.owner)
        .or_else(|| match workspace {
            Some(workspace) => progress::workspace_machine(seen, workspace),
            None => progress::run_machine(seen)
                .as_deref()
                .and_then(parse_machine),
        })
}

/// Whether the old workspace's machine has been unreachable for 15 minutes: it cannot be asked
/// to end its sessions, and ends its own (G10).
fn old_machine_gone(ctx: &RunContext<'_>, run: &RunId, events: &[RunEvent], seen: &Seen) -> bool {
    old_owner(ctx, run, events, seen).is_some_and(|machine| unreachable_long(ctx, machine))
}

/// The newest turn of `session` that was not read since its launch: newer than the turn read
/// that `building` recorded, as `seen` holds it.
fn unread_turn(
    ctx: &RunContext<'_>,
    seen: &Seen,
    session: SessionId,
) -> Option<foundry_proto::factory::SessionTurn> {
    let read = seen.turn_read;
    ctx.view
        .session_turn(session)
        .filter(|turn| turn.turn > 0 && read.is_none_or(|read| turn.turn > read))
        .cloned()
}

/// A stuck path this step began and was cut short, finished from the ledger as building's
/// `finish_begun_stuck` finishes its own: the decision's code and words, the detail the ledger
/// keeps, and for a setup that failed the tail read again. A path begun by another step is
/// left to it (`None`), unless a resume is owed, which that step skips the run for.
fn finish_own_stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    at: &mut Progress,
    resume_owed: bool,
) -> Result<Option<ResumeStep>, RunError> {
    let Some(mut decision) = recorded_decision(run, seen)? else {
        // A `stuck` line with no decision, while a resume is owed (`building` skips such a run):
        // finished with its recorded reason, as building does.
        if resume_owed && let Some(reason) = &seen.stuck {
            if old_machine_gone(ctx, run, events, seen) {
                at.worktree = None;
            }
            let end = finish_reason(ctx, run.issue(), at, reason)?;
            return Ok(Some(stuck_step(
                end,
                ResumeStep::Stuck {
                    reason: reason.clone(),
                },
                ResumeStep::Abandoned,
                ResumeStep::Ended,
            )));
        }
        return Ok(None);
    };
    if !resume_owed && !OWN_STUCK_CODES.contains(&decision.code) {
        return Ok(None);
    }
    let detail = decision_detail(events, decision.code.as_str());
    let mut session_text = None;
    let round = read_round(events).filter(|_| resume_owed);
    // The resume workspace the decision was made in, when one was recorded.
    let resume_record = round
        .as_ref()
        .and_then(|round| resume_record(ctx.view, ctx.project.id, run, round));
    if decision.code == StuckCode::ResumeSetupFailed
        && let Some(terminal) = resume_record.and_then(|record| record.body.setup)
    {
        match ctx.tail(terminal) {
            Ok(tail) => {
                session_text = Some(prepare_output_tail(&tail));
                decision.stop.recorded_text = Some(text::sanitize(&tail, true));
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(_) => {}
        }
    }
    // What the session said, read again from its newest unread turn as the first try read it.
    if decision.code == StuckCode::SessionEndedBadly
        && let Some(thread) = &seen.thread_id
    {
        let session = session_id(thread)?;
        if let Some(turn) = unread_turn(ctx, seen, session)
            && let Ok(said) = ctx.worker()?.turn(session, turn.turn)
        {
            session_text = prepared(&said.message);
        }
    }
    // A first turn its machine answered and whose record did not show, read again as the first
    // try read it (#614). A session that failed at launch otherwise is asked nothing more.
    if decision.code == StuckCode::SessionFailedAtLaunch
        && let Some(thread) = &seen.thread_id
    {
        let session = session_id(thread)?;
        // Keyed on the decision's stored words, by choice (#617's review): a reword between a
        // cut-short decision and its finish only drops the text read again from the comment.
        if decision.stop.reason == first_turn_unshown(&session)
            && let Ok(said) = ctx.worker()?.turn(session, 1)
        {
            session_text = prepared(&said.message);
        }
    }
    // The sessions ended are those of the workspace the decision used: the resume's when one
    // was made, else the old one, and neither when its machine is gone for good.
    at.worktree = match (&round, resume_record) {
        (Some(round), record) if round.workspace.is_some() => record
            .filter(|record| !unreachable_long(ctx, record.owner))
            .map(|record| record.body.id.to_string()),
        _ if decision.code == StuckCode::MachineUnreachable
            || ASK_NOTHING_MORE.contains(&decision.code)
            || old_machine_gone(ctx, run, events, seen) =>
        {
            None
        }
        _ => at.worktree.take(),
    };
    let reason = decision.stop.reason.clone();
    let (_, end) = finish_decision(ctx, run.issue(), at, decision, detail, session_text)?;
    Ok(Some(stuck_step(
        end,
        ResumeStep::Stuck { reason },
        ResumeStep::Abandoned,
        ResumeStep::Ended,
    )))
}

fn not_shown(ctx: &RunContext<'_>, run: &RunId, seen: &Seen) -> Option<Ended> {
    let Some(workspace) = kept_workspace(run, seen) else {
        return Some(Ended::Gone);
    };
    let machine = workspace_machine(seen, workspace).map(Target::Machine);
    if machine.is_some_and(|machine| is_lost(ctx.view.unreachable_for(machine))) {
        return Some(Ended::Unreachable);
    }
    let online = machine.is_none_or(|machine| ctx.view.online(machine));
    let waited = lock(&ctx.reads).not_shown_for(run, online, ctx.clock.now());
    if online {
        (waited >= RESTORED_SHOWS_WITHIN).then_some(Ended::Gone)
    } else {
        is_lost(waited).then_some(Ended::Unreachable)
    }
}

/// How the session ended, when it has: gone from the fleet, finished or failed with no result
/// line to act on, or on a machine unreachable for 15 minutes. A session that finished with a
/// `FACTORY-DONE` is `building`'s.
fn ended(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<Option<Ended>, RunError> {
    let Some(thread) = &seen.thread_id else {
        return Ok(None);
    };
    let session = session_id(thread)?;
    let shown_now = || {
        lock(&ctx.reads).is_shown(run);
    };
    let Some(state) = ctx.view.session_state(session) else {
        // A session record syncs apart from its workspace's: one the view does not show while
        // its workspace still does is not gone, only not here yet. A machine that stays away
        // for 15 minutes ends it all the same.
        let shown = seen
            .worktree
            .as_deref()
            .and_then(|id| workspace_id(id).ok())
            .and_then(|id| {
                find_workspace(ctx.view, ctx.project.id, run, seen, scan_of(events), id)
            });
        return Ok(match shown {
            None => not_shown(ctx, run, seen),
            Some(record) => {
                shown_now();
                if ctx.view.session_ended(session) {
                    Some(Ended::OnVims)
                } else {
                    unreachable_long(ctx, record.owner).then_some(Ended::Unreachable)
                }
            }
        });
    };
    shown_now();
    match state {
        SessionState::Unreachable => {
            // The probe is not asked while the owner is away, which breaks its failures.
            let next = seen.turn_read.map_or(1, |read| read + 1);
            probe_answered(
                ctx,
                run,
                failing_since(events, session, next),
                session,
                next,
            )?;
            Ok(session_owner(ctx, seen)
                .filter(|machine| unreachable_long(ctx, *machine))
                .map(|_| Ended::Unreachable))
        }
        SessionState::Finished | SessionState::Failed => {
            let what = if state == SessionState::Failed {
                "failed"
            } else {
                "finished"
            };
            // A session shown with no prompt and no turn, and with no turn of it read, never got
            // going, unless its first turn was written and the records have not synced: the
            // worker is asked for it, once a pass. One it answers is waited for, for
            // `TURN_FAILING_FOR` from the first answer (`turn_waited_out`). Any other answer
            // decides, an error included, so a call that never decides cannot hold the run until
            // its time limit, and neither can a turn whose record never shows.
            let waiting = waiting_since(events, session, 1);
            if seen.turn_read.is_none()
                && ctx
                    .view
                    .session_turn(session)
                    .is_none_or(|turn| turn.turn == 0 && turn.prompts == 0)
            {
                let generation = ctx.held()?;
                return Ok(match ctx.worker()?.turn(session, 1) {
                    Ok(said) => {
                        turn_waited_out(ctx, run, waiting, generation, session, 1)?.then(|| {
                            Ended::FirstTurnUnshown {
                                session,
                                what,
                                text: prepared(&said.message),
                            }
                        })
                    }
                    Err(_) => Some(Ended::AtLaunch { session, what }),
                });
            }
            // The newest unread turn shown is read; with none shown, the turn after the newest
            // read is asked for, since a turn record syncs apart from its session's and can be
            // written after the session ended. A turn not shown that the worker answers is
            // written: it is waited for up to `TURN_FAILING_FOR`, then is an interruption. Never
            // written means the process ended before a result line, and so does a shown
            // one whose text went with its workspace (the owner keeps it only while the session's
            // folder is there). Any other error decides nothing: the next pass asks again, unless
            // the call has failed without a break for `TURN_FAILING_FOR` (`probe_failed`), which
            // sends the run stuck.
            let shown = unread_turn(ctx, seen, session);
            let next = shown.as_ref().map_or_else(
                || seen.turn_read.map_or(1, |read| read + 1),
                |turn| turn.turn,
            );
            let waited = waiting_since(events, session, next);
            // Its turn has shown since the first one was waited for: the wait is cleared, and the
            // turn is read as any other.
            if waiting.is_some() && next != 1 {
                note_step(
                    ctx,
                    run,
                    RoundKind::Resume,
                    &Step::ResumeTurnShown { session, turn: 1 },
                    "resume-turn-shown",
                )?;
            }
            if waited.is_some() && shown.is_some() {
                note_step(
                    ctx,
                    run,
                    RoundKind::Resume,
                    &Step::ResumeTurnShown {
                        session,
                        turn: next,
                    },
                    "resume-turn-shown",
                )?;
            }
            let generation = ctx.held()?;
            let since = failing_since(events, session, next);
            let text = match ctx.worker()?.turn(session, next) {
                Ok(said) => {
                    probe_answered(ctx, run, since, session, next)?;
                    if shown.is_none() {
                        return Ok(
                            turn_waited_out(ctx, run, waited, generation, session, next)?.then(
                                || Ended::Process {
                                    what,
                                    text: prepared(&said.message),
                                },
                            ),
                        );
                    }
                    // A done message in a shown turn wins over the way the session ended.
                    if matches!(
                        result_line::read(Some(&said.message), ctx.repo()),
                        SessionResult::Done { .. }
                    ) && !resumed::carried(ctx, run, events, seen, next)?.holds_the_turn()
                    {
                        return Ok(None);
                    }
                    prepared(&said.message)
                }
                Err(WorkerError::NotWritten(_)) => {
                    probe_answered(ctx, run, since, session, next)?;
                    None
                }
                Err(error @ WorkerError::Failed(_)) => {
                    if !probe_failed(ctx, run, since, generation, session, next)? {
                        return Err(error.into());
                    }
                    return Ok(Some(Ended::TurnUnreadable(error.to_string())));
                }
                Err(error) => {
                    probe_answered(ctx, run, since, session, next)?;
                    return Err(error.into());
                }
            };
            Ok(Some(Ended::Process { what, text }))
        }
        SessionState::Starting
        | SessionState::Working
        | SessionState::Idle
        | SessionState::WaitingForYou
        | SessionState::Stuck => Ok(None),
    }
}

/// The lease generation and clock reading of the first `Failed` answer to the probe of turn
/// `turn` of `session` that is still on record: the newest `resume-turn-failing` line of that
/// turn with no `resume-turn-answered` line of it after, in the ledger's order.
fn failing_since(events: &[RunEvent], session: SessionId, turn: u64) -> Option<(u64, u64)> {
    first_since(events, Probe::Failing, session, turn)
}

/// The lease generation and clock reading of the first answer to the probe of turn `turn` of
/// `session`, a turn its record did not show, that is still on record: the newest
/// `resume-turn-waiting` line of that turn with no `resume-turn-shown` line of it after.
fn waiting_since(events: &[RunEvent], session: SessionId, turn: u64) -> Option<(u64, u64)> {
    first_since(events, Probe::Waiting, session, turn)
}

fn first_since(
    events: &[RunEvent],
    probe: Probe,
    session: SessionId,
    turn: u64,
) -> Option<(u64, u64)> {
    let mut since = None;
    for step in events
        .iter()
        .filter_map(step_text)
        .map(|step| Step::parse(&step))
    {
        match (probe, step) {
            (
                Probe::Failing,
                Step::ResumeTurnFailing {
                    session: id,
                    turn: n,
                    generation,
                    ms,
                },
            )
            | (
                Probe::Waiting,
                Step::ResumeTurnWaiting {
                    session: id,
                    turn: n,
                    generation,
                    ms,
                },
            ) if (id, n) == (session, turn) => since = Some((generation, ms)),
            (
                Probe::Failing,
                Step::ResumeTurnAnswered {
                    session: id,
                    turn: n,
                },
            )
            | (
                Probe::Waiting,
                Step::ResumeTurnShown {
                    session: id,
                    turn: n,
                },
            ) if (id, n) == (session, turn) => {
                since = None;
            }
            _ => {}
        }
    }
    since
}

#[derive(Clone, Copy)]
enum Probe {
    Failing,
    Waiting,
}

impl Probe {
    fn since(
        self,
        session: SessionId,
        turn: u64,
        generation: u64,
        ms: u64,
    ) -> (Step, &'static str) {
        match self {
            Probe::Failing => (
                Step::ResumeTurnFailing {
                    session,
                    turn,
                    generation,
                    ms,
                },
                "resume-turn-failing",
            ),
            Probe::Waiting => (
                Step::ResumeTurnWaiting {
                    session,
                    turn,
                    generation,
                    ms,
                },
                "resume-turn-waiting",
            ),
        }
    }
}

/// A `Failed` answer to the probe of turn `turn` of `session`: whether the call has failed
/// without a break for [`TURN_FAILING_FOR`], counted on the sleep-counting clock from the
/// first failure on record (`since`). With none, or one of another lease generation or above
/// the clock now (a takeover, or a reboot that reset the clock), the first failure is recorded
/// now, before the error is returned: a takeover can lengthen the wait, never end it early. A
/// daemon restart keeps the generation and the clock, and so the first failure's time.
fn probe_failed(
    ctx: &RunContext<'_>,
    run: &RunId,
    since: Option<(u64, u64)>,
    generation: u64,
    session: SessionId,
    turn: u64,
) -> Result<bool, RunError> {
    counted_out(ctx, run, since, generation, Probe::Failing, session, turn)
}

/// An answer to the probe of turn `turn` of `session`, a turn whose record the view does not
/// show: whether it has not shown for [`TURN_FAILING_FOR`], counted on the
/// sleep-counting clock from the first answer on record (`since`), with the same rules as
/// [`probe_failed`]: with none, or one of another lease generation or above the clock now, the
/// first answer is recorded now (#614).
fn turn_waited_out(
    ctx: &RunContext<'_>,
    run: &RunId,
    since: Option<(u64, u64)>,
    generation: u64,
    session: SessionId,
    turn: u64,
) -> Result<bool, RunError> {
    counted_out(ctx, run, since, generation, Probe::Waiting, session, turn)
}

/// Whether [`TURN_FAILING_FOR`] has passed since `since` under `generation`, on the
/// sleep-counting clock. With no such reading, `line` is recorded now with the generation and
/// the clock's reading, and the count starts.
fn counted_out(
    ctx: &RunContext<'_>,
    run: &RunId,
    since: Option<(u64, u64)>,
    generation: u64,
    probe: Probe,
    session: SessionId,
    turn: u64,
) -> Result<bool, RunError> {
    let now = u64::try_from(ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
    if let Some(waited) = super::time_waited(since, generation, now) {
        return Ok(waited >= TURN_FAILING_FOR);
    }
    let (line, reason) = probe.since(session, turn, generation, now);
    note_step(ctx, run, RoundKind::Resume, &line, reason)?;
    Ok(false)
}

/// An answer to the probe of turn `turn` of `session` that is not `Failed` breaks the
/// failures: a first failure on record (`since`) is cleared. With none, nothing is written.
fn probe_answered(
    ctx: &RunContext<'_>,
    run: &RunId,
    since: Option<(u64, u64)>,
    session: SessionId,
    turn: u64,
) -> Result<(), RunError> {
    if since.is_none() {
        return Ok(());
    }
    note_step(
        ctx,
        run,
        RoundKind::Resume,
        &Step::ResumeTurnAnswered { session, turn },
        "resume-turn-answered",
    )
}

/// The workspace the run's newest session works in.
fn old_workspace(seen: &Seen) -> Result<Option<WorkspaceId>, RunError> {
    seen.worktree
        .as_deref()
        .or(seen.workspace.as_deref())
        .map(workspace_id)
        .transpose()
}

/// The first message of a resume: on `branch` the resumed launch, else the plain launch.
fn launch_message(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    branch: Option<&str>,
    owing: &gating::Owing<'_, '_>,
    merged: Option<&str>,
) -> Result<Message, RunError> {
    let base = run_base(ctx, seen);
    let named = (base != ctx.config.base).then_some(base.as_str());
    let login = ctx.acting_login(seen);
    let from = branch.map(|branch| ResumeFrom::Interrupted {
        run: run.clone(),
        branch: branch.to_owned(),
    });
    let launch = messages::directed_launch(
        ctx.repo(),
        run.issue(),
        login,
        from.as_ref(),
        super::start::paragraphs(ctx, run, events)?.as_deref(),
        named,
        BODY_PATH,
    );
    let launch = messages::built_by(launch, &seen.builder);
    let launch = messages::reviewed(launch, ctx.config.review_gate);
    let room = messages::gate_failure_room(&launch);
    let section = ctx.issue_section(run.issue())?;
    let taken = section.as_ref().map_or(0, |section| section.room(room / 2));
    let left = room.saturating_sub(taken);
    let launch = match owing.failure(Some(left), merged)? {
        Some(failure) if section.is_some() => {
            messages::with_gate_failure(launch, messages::shortened(failure, left))
        }
        Some(failure) => messages::with_gate_failure(launch, failure),
        None => launch,
    };
    Ok(match section {
        Some(section) => section.added_to(launch),
        None => launch,
    })
}

/// The step an issue that was closed ends the run with, when it was. The sessions ended are
/// those of the newest workspace a session may run in: the resume workspace once its create was
/// answered (its start may have gone out with no answer, and the earlier workspace's archive
/// ended the earlier session), else the earlier one. Neither is asked when its machine has been
/// unreachable for 15 minutes: it ends its own sessions (G10), and it cannot be asked.
fn closing_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    closing: Closing,
) -> Result<Option<ResumeStep>, RunError> {
    if closing == Closing::Open {
        return Ok(None);
    }
    let mut ending = seen.clone();
    let owed = seen
        .interruption
        .as_ref()
        .filter(|interruption| !interruption.sent);
    let round = owed.and_then(|owed| read_round(events).filter(|round| round.k == owed.resumes));
    if let Some(round) = round.filter(|round| round.workspace.is_some()) {
        // A record not shown yet ran no session: a session is started only once it shows.
        ending.current = resume_record(ctx.view, ctx.project.id, run, &round)
            .filter(|record| !unreachable_long(ctx, record.owner))
            .zip(seen.launched())
            .map(|(record, launched)| Current {
                workspace: record.body.id.to_string(),
                ..launched
            });
    } else if old_machine_gone(ctx, run, events, seen) {
        ending.current = None;
    }
    // `abandon`'s answer, a build launch sent with no session recorded, is `start`'s to report:
    // this step sends no build launch, and a resume's start that may have gone out is ended
    // above.
    match closing {
        Closing::Open => Ok(None),
        Closing::PersonsMove => {
            abandon(ctx, run, &ending, CauseStep::Advance)?;
            Ok(Some(ResumeStep::Abandoned))
        }
        Closing::OwnMerge(pull) => {
            end_own_merge(ctx, run, &ending, CauseStep::Advance, &pull)?;
            Ok(Some(ResumeStep::Ended))
        }
    }
}

/// A run that went to `triage` with a session recorded is moved to `building`.
fn ensure_building(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    at: &mut Progress,
) -> Result<(), RunError> {
    if at.state == State::Triage {
        finish_building(ctx, issue, at)?;
    }
    Ok(())
}

/// The run goes stuck under `code`, with `stop`.
fn stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    at: &mut Progress,
    code: StuckCode,
    stop: Stop,
) -> Result<ResumeStep, RunError> {
    let reason = stop.reason.clone();
    Ok(stuck_step(
        go_stuck(ctx, run.issue(), at, code, stop, None)?,
        ResumeStep::Stuck { reason },
        ResumeStep::Abandoned,
        ResumeStep::Ended,
    ))
}

/// Where the resume continues: the open pull request's head, else the run's own branch when it
/// is on `origin`, else none. A pull request from a fork is not resumed from. A head that is
/// not a plain branch name is refused.
fn choose_branch(ctx: &RunContext<'_>, issue: IssueKey, seen: &Seen) -> Result<Branch, RunError> {
    if let Some(last) = &seen.last_pr
        && let Some(pull) = ctx.tracker()?.pull_request(ctx.repo(), last.pr)?
        && pull.open
        && !pull.cross_repository
    {
        return Ok(if is_safe_branch_name(&pull.head_ref) {
            Branch::Use(Some(pull.head_ref))
        } else {
            Branch::Refused
        });
    }
    // As `start` resumes a launch: an issue text edited since the approval is not continued
    // from a branch, and the resume starts from the base.
    let edited = match &seen.approved_at {
        Some(approved_at) => ctx
            .tracker()?
            .text_edited_since(ctx.repo(), issue, approved_at)?,
        None => true,
    };
    if edited {
        return Ok(Branch::Use(None));
    }
    let mut tried: Vec<&str> = Vec::new();
    for candidate in [seen.last_branch.as_deref(), seen.resumed_from.as_deref()]
        .into_iter()
        .flatten()
    {
        if tried.contains(&candidate) || !is_safe_branch_name(candidate) {
            continue;
        }
        tried.push(candidate);
        match ctx.tracker()?.branch_tip(ctx.repo(), candidate) {
            Ok(_) => return Ok(Branch::Use(Some(candidate.to_owned()))),
            Err(
                TrackerError::NotFound { .. }
                | TrackerError::Other {
                    kind: OtherKind::InvalidArgument,
                    ..
                },
            ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Branch::Use(None))
}

/// How many resumes count against `limits.interruption_resumes`: the `session_interrupted`
/// lines after the newest `feedback_relaunching`, since a feedback round starts the cap again,
/// less a relaunch's (`relaunch: true`), which is no resume. The `-r<k>` names keep the run's
/// whole count, so no name is reused.
fn resumes_this_round(events: &[RunEvent]) -> u64 {
    let round = events
        .iter()
        .rposition(|event| event.event == names::FEEDBACK_RELAUNCHING)
        .map_or(0, |at| at + 1);
    events[round..]
        .iter()
        .filter(|event| resume_interrupted(event) && !interrupted_by_a_cut_off(event))
        .count() as u64
}

fn interrupted_by_a_cut_off(event: &RunEvent) -> bool {
    cause_reason(event) == Some(causes::SESSION_CUT_OFF)
}

fn was_cut_off(ctx: &RunContext<'_>, seen: &Seen, ended: &Ended) -> Result<bool, RunError> {
    let Some(thread) = &seen.thread_id else {
        return Ok(false);
    };
    let unreadable = matches!(ended, Ended::TurnUnreadable(_));
    Ok(!unreadable && ctx.view.session_cut_off(session_id(thread)?))
}

fn after_a_cut_off(cut_off: bool, reason: &str) -> String {
    match cut_off {
        true => format!("{CUT_OFF}, and {reason}"),
        false => reason.to_owned(),
    }
}

/// The first pass: the cap, the branch, the decision, and the archive of the earlier workspace.
fn decide(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    at: &mut Progress,
    ended: &Ended,
) -> Result<ResumeStep, RunError> {
    let issue = run.issue();
    let (closing, _) = closed_issue(ctx, run, seen)?;
    if let Some(step) = closing_step(ctx, run, events, seen, closing)? {
        return Ok(step);
    }
    ensure_building(ctx, issue, at)?;
    // The names count across the whole run; the cap counts this round's resumes only.
    let resumes = seen
        .interruption
        .as_ref()
        .map_or(0, |interruption| interruption.resumes);
    let used = resumes_this_round(events);
    let cut_off = was_cut_off(ctx, seen, ended)?;
    let (code, stop) = match cut_off {
        true => ended.cut_off(),
        false => ended.stop(),
    };
    // The machine is gone: nothing can be asked of it, and it ends its own sessions.
    if *ended == Ended::Unreachable {
        at.worktree = None;
    }
    // An owner that fails every call the same way, or a session that never got going: the run
    // is a person's at once, with no resume spent and nothing more asked of the machine, which
    // may refuse calls as it refused the probe. The session has ended, so there is none to end.
    // Its workspace is kept, as any stuck run's is.
    if ASK_NOTHING_MORE.contains(&code) {
        at.worktree = None;
        return stuck(ctx, run, at, code, stop);
    }
    if *ended == Ended::OnVims {
        let (code, stop) = match standing_cause(ctx, run, seen)? {
            Some((code, reason)) => (code, Stop::new(reason)),
            None => (code, stop),
        };
        return stuck(ctx, run, at, code, stop);
    }
    if !cut_off && used >= ctx.config.limits.interruption_resumes {
        return stuck(ctx, run, at, code, stop);
    }
    // A resume starts a session, which the approval must stand behind.
    if seen.approved_at.is_none() {
        let stop = Stop {
            reason: after_a_cut_off(cut_off, CANNOT_CONFIRM),
            detail: Some(recorded_reason(&stop)),
            ..Stop::default()
        };
        return stuck(ctx, run, at, StuckCode::ResumeApprovalUnconfirmed, stop);
    }
    let branch = match choose_branch(ctx, issue, seen)? {
        Branch::Use(branch) => branch,
        Branch::Refused => {
            let stop = Stop {
                reason: after_a_cut_off(cut_off, LAUNCH_FAILED),
                detail: Some(BRANCH_REFUSED.into()),
                ..Stop::default()
            };
            return stuck(ctx, run, at, StuckCode::ResumeLaunchFailed, stop);
        }
    };
    let k = resumes + 1;
    ctx.held()?;
    ctx.record(
        run,
        Event::SessionInterrupted {
            resumes: k,
            relaunch: false,
            run_ordinal: None,
            branch,
            t3_error: None,
            ended_in_pass: 0,
        },
        &Cause::new(
            CauseStep::Advance,
            match cut_off {
                true => causes::SESSION_CUT_OFF,
                false => "session-interrupted",
            },
        ),
    )?;
    let old = old_workspace(seen)?;
    archive_old(ctx, run, RoundKind::Resume, old, k, Records::Both)?;
    Ok(ResumeStep::Archiving {
        resumes: k,
        workspace: old,
    })
}

/// A resume owed, `k`-th: the archive, the wait for it, the machine, the workspace, its setup
/// and the session, each from where the ledger shows it stopped. A call with a machine placed
/// ([`placed`]) acts only where a machine is needed.
#[allow(clippy::too_many_arguments)]
fn owed_resume(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    at: &mut Progress,
    k: u32,
    branch: Option<&str>,
    placed: Option<Target>,
) -> Result<ResumeStep, RunError> {
    let issue = run.issue();
    let (closing, detail) = closed_issue(ctx, run, seen)?;
    if let Some(step) = closing_step(ctx, run, events, seen, closing)? {
        return Ok(step);
    }
    let round = read_round(events)
        .filter(|round| round.k == k)
        .ok_or_else(|| RunError::Invalid(format!("run {run} owes resume {k} with no decision")))?;
    let scan = scan_of(events);
    ensure_building(ctx, issue, at)?;
    let needs_no_machine = || skipped(run, "needs no machine yet");
    let Some(archiving) = &round.archiving else {
        if placed.is_some() {
            return needs_no_machine();
        }
        let old = old_workspace(seen)?;
        archive_old(ctx, run, RoundKind::Resume, old, k, Records::Both)?;
        return Ok(ResumeStep::Archiving {
            resumes: k,
            workspace: old,
        });
    };
    let old = match archiving.as_str() {
        "none" => None,
        text => Some(workspace_id(text)?),
    };
    if !round.archive_asked {
        if placed.is_some() {
            return needs_no_machine();
        }
        archive_old(ctx, run, RoundKind::Resume, old, k, Records::Asked)?;
        return Ok(ResumeStep::Archiving {
            resumes: k,
            workspace: old,
        });
    }
    // Once it shows archived, or its machine is gone for good. While it shows on a machine that
    // is heard from, the archive is asked again: an answer of unreachable may have been a
    // timeout, and the archive is safe to repeat.
    if let Some(old) = old
        && let Some(record) = find_workspace(ctx.view, ctx.project.id, run, seen, scan, old)
        && !unreachable_long(ctx, record.owner)
    {
        if placed.is_some() {
            return needs_no_machine();
        }
        if ctx.view.online(Target::Machine(record.owner)) {
            archive_old(ctx, run, RoundKind::Resume, Some(old), k, Records::Nothing)?;
            return Ok(ResumeStep::Archiving {
                resumes: k,
                workspace: Some(old),
            });
        }
        return Ok(ResumeStep::Waiting(Wait::Archive));
    }
    let target = match (round.target, placed) {
        (Some(target), _) => target,
        (None, Some(target)) => {
            if let Target::Machine(machine) = target
                && round.gave_up.contains(&machine)
                && !ctx.view.online(target)
            {
                return Err(RunError::Invalid(format!(
                    "run {run} gave up on machine {machine} for resume {k}"
                )));
            }
            note_step(
                ctx,
                run,
                RoundKind::Resume,
                &Step::RoundMachine {
                    kind: RoundKind::Resume,
                    k,
                    machine: Some(target.to_string()),
                },
                "resume-machine",
            )?;
            target
        }
        (None, None) => return Ok(ResumeStep::NeedsMachine(Placing::Resume { resumes: k })),
    };
    let owing = gating::Owing::to_a_resume(ctx, run, events);
    let title = detail
        .map(|detail| ctx.with_claimed_text(detail.into_read()))
        .transpose()?
        .map(|detail| detail.title);
    let step = round::carry_on(
        ctx,
        run,
        events,
        seen,
        at,
        RoundLaunch {
            kind: RoundKind::Resume,
            k,
            name: resume_name(run, k),
            target,
            requested: round.requested,
            workspace: round.workspace,
            sending: round.sending,
            branch,
            title,
            no_approval: NoApproval::Invalid,
            with_launch: gate_failure_unsent_back(events).map(sent_back),
        },
        || owing.base_merge(),
        |merged| launch_message(ctx, run, events, seen, branch, &owing, merged),
    )?;
    resume_step(ctx, run, at, k, step)
}

fn resume_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    at: &mut Progress,
    k: u32,
    step: RoundStep,
) -> Result<ResumeStep, RunError> {
    match step {
        RoundStep::GivenUp => Ok(ResumeStep::NeedsMachine(Placing::Resume { resumes: k })),
        RoundStep::AwaitingWorkspace => Ok(ResumeStep::Waiting(Wait::Workspace)),
        RoundStep::AwaitingSetup => Ok(ResumeStep::Waiting(Wait::Setup)),
        RoundStep::Started { session } => Ok(ResumeStep::Started {
            resumes: k,
            session,
        }),
        RoundStep::Resent { session } => Ok(ResumeStep::Resent { session }),
        RoundStep::Taken => skipped(run, "has a session that took its first message"),
        RoundStep::Stuck { code, stop } => stuck(ctx, run, at, code, stop),
    }
}

/// A session whose newest launch is a resume, idle with no prompt a pass later: the first
/// message is asked for again by count, with the words the first had.
fn resend_first(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    at: &mut Progress,
) -> Result<ResumeStep, RunError> {
    let Some(round) = read_round(events).filter(|round| round.launched) else {
        return skipped(run, "has no resume to carry on");
    };
    let (Some(interruption), Some(thread)) = (&seen.interruption, &seen.thread_id) else {
        return skipped(run, "has no resume to carry on");
    };
    if interruption.resumes != round.k {
        return skipped(run, "has no resume to carry on");
    }
    let owing = gating::Owing::to_a_resume(ctx, run, events);
    let step = round::resend(
        ctx,
        run,
        RoundKind::Resume,
        round.k,
        (thread, old_workspace(seen)?),
        || owing.base_merge(),
        |merged| {
            launch_message(
                ctx,
                run,
                events,
                seen,
                interruption.branch.as_deref(),
                &owing,
                merged,
            )
        },
    )?;
    resume_step(ctx, run, at, round.k, step)
}

fn moved_claim(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    placed: Option<Target>,
) -> Result<ResumeStep, RunError> {
    let issue = run.issue();
    // Placement puts a claim on the fleet: a host is refused as the fleet worker refuses it.
    let placed = placed.map(worker::fleet_machine).transpose()?;
    let WaitingClaim {
        name,
        claimed_on,
        moved,
        gave_up,
        avoid,
    } = match waiting_claim(ctx.view, ctx.project.id, events, seen)? {
        Ok(waiting) => waiting,
        Err(reason) => return skipped(run, reason),
    };
    let rescued = avoid.is_some();
    let kept = avoid.unwrap_or_default();
    let needs_a_machine = ResumeStep::NeedsMachine(Placing::MovedClaim {
        avoid: kept.clone(),
    });
    if moved.is_none() && !rescued {
        if ctx
            .view
            .workspaces_named(ctx.project.id, &name)
            .iter()
            .any(|record| !gave_up.contains(&record.owner))
        {
            return skipped(run, "has a build workspace");
        }
        if !unreachable_long(ctx, claimed_on) {
            return skipped(run, "has a machine that is not unreachable for long");
        }
    }
    if moved.is_none() && placed.is_none() {
        return Ok(needs_a_machine);
    }
    if let Some(machine) = placed
        && moved.is_none()
        && (machine == claimed_on || gave_up.contains(&machine))
        && !ctx.view.online(Target::Machine(machine))
    {
        return Err(RunError::Invalid(format!(
            "run {run} cannot move to machine {machine}, which it was or is unreachable on"
        )));
    }
    if let Some(machine) = placed
        && moved.is_none()
        && kept.contains(&machine)
    {
        return skipped(
            run,
            &format!(
                "waits for a machine other than {machine}, which keeps its archived workspace's \
                 branch"
            ),
        );
    }
    let (closing, _) = closed_issue(ctx, run, seen)?;
    if let Some(step) = closing_step(ctx, run, events, seen, closing)? {
        return Ok(step);
    }
    let target = match (moved, placed) {
        (Some(machine), _) => machine,
        (None, Some(machine)) => {
            note_step(
                ctx,
                run,
                RoundKind::Resume,
                &Step::ClaimMoved {
                    machine: machine.to_string(),
                },
                "claim-moved",
            )?;
            machine
        }
        (None, None) => return Ok(needs_a_machine),
    };
    // The machine it moved to stays away for 15 minutes before it answered: given up, and the
    // pass places another.
    if unreachable_long(ctx, target) {
        note_step(
            ctx,
            run,
            RoundKind::Resume,
            &Step::ClaimMovedGivenUp {
                machine: target.to_string(),
            },
            "claim-moved-given-up",
        )?;
        return Ok(needs_a_machine);
    }
    ctx.upsert_status(
        issue,
        &messages::status(
            State::Triage,
            &ctx.target_name(Target::Machine(target)),
            None,
            None,
        ),
    )?;
    let checkout = match &seen.launch_resumed_from {
        Some(branch) => Checkout::Branch {
            name: branch.clone(),
        },
        None => Checkout::NewBranch {
            base: seen
                .launch_base
                .clone()
                .unwrap_or_else(|| ctx.config.base.clone()),
            branch: Some(name.clone()),
        },
    };
    // A create whose answer is lost is asked again: the worker answers with the first by tag
    // and name.
    let workspace = ctx.create(
        Target::Machine(target),
        CreateWorkspace {
            project: ctx.project.id,
            name,
            checkout,
            setup: Setup::Own,
            tag: FactoryTag {
                project: ctx.project.id,
                run: run.to_string(),
            },
            turn_mode: super::turn_mode(events),
            login: None,
        },
    )?;
    note_step(
        ctx,
        run,
        RoundKind::Resume,
        &Step::WorkspaceCreated {
            workspace: workspace.to_string(),
        },
        "workspace-created",
    )?;
    Ok(ResumeStep::Moved {
        machine: target,
        workspace,
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
