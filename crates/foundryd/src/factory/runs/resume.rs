//! Interruptions and resumes of a run.
//!
//! Ported from the runner's `src/runner/relaunch.ts` and the interruption parts of
//! `src/runner/building.ts` (`interrupted`, `resumesUsed`, `relaunchBranchOf`,
//! `carryOutRelaunch`, `branchRefused`), with `interruption.test.ts`.
//!
//! A session whose process ended before a result line (it is gone from the fleet, or it
//! finished or failed and its newest turn is not a `FACTORY-DONE`), or whose machine has been
//! unreachable for 15 minutes ([`UNREACHABLE_FOR`]), is an interruption, unless it never got
//! going (no prompt and no turn: see "Where it differs" below). [`advance`] is one pass
//! over a run and never waits on a worker:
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
//!    `placing::place_run` and calls [`placed`], which records the machine as a step before it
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
//! A claim whose named machine has been unreachable for 15 minutes with no workspace is carried
//! on the same way ([`Placing::MovedClaim`]): [`placed`] records `claim-moved <machine>`, updates
//! the status comment, asks for `fac/<N>-<attempt>` on the new machine with the checkout
//! `start` decided, and records `workspace-created <id>`, which `start` then finds by id. No
//! resume is spent.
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
//! - Place with `placing::place_run` when [`NeedsMachine`](ResumeStep::NeedsMachine) is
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
//!   for the turn after the newest read. A turn the worker answers is written and not shown yet,
//!   so nothing is decided until it shows (`building` reads it then); one the worker says was
//!   never written (`NotWritten`) is the interruption. An unread turn that is shown is read the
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
//!   refused (review focus 2), where the runner started from the base. The runner's
//!   `pr_left` line, which recorded a pull request a stuck run left, is not written (building's
//!   doc says so too).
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
//!   while it is not heard from: placement cannot be told to leave it out, so once it is online
//!   again it is accepted, and the workspace it made of that name is found by its owner. A claim
//!   whose own machine is heard from again after a target was given up is left to `start`.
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

use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::Value;

use super::gating::{self, Interrupted};
use super::progress::{
    self, PlacementStep, RESULT_LINE_REMINDING, STUCK_DETAIL, STUCK_STOP, Seen, TEXT_CODE,
    TURN_READ, UNREACHABLE_FOR, UNVERIFIED_CODE, WORKSPACE_CREATED, WORKSPACE_REQUESTED,
    build_name, feedback_name, highest, numbered, parse_machine, pending_relaunch, placement_step,
    read_progress, resume_interrupted, resume_name, step_text,
};
use super::start::{FIRST_PROMPT_COUNT, SETUP_FAILED};
use super::{
    Closing, Progress, RunContext, RunError, Stop, StuckEnd, StuckStop, abandon, closed_issue,
    end_own_merge, finish_building, go_stuck, progress_from, recorded_reason, session_id,
    workspace_id,
};
use crate::factory::github::read::is_safe_branch_name;
use crate::factory::github::{OtherKind, TrackerError};
use crate::factory::ledger::events::{
    Cause, CauseStep, Event, ModelOption, OptionValue, ResumedFrom, names,
};
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::lifecycle::result_line::{self, SessionResult};
use crate::factory::messages::{
    self, CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD, LAUNCH_FAILED, Message,
    ResumeFrom, SESSION_GONE, prepare_output_tail, prepare_session_text,
};
use crate::factory::text;
use crate::factory::worker::{self, CreateWorkspace, FleetView, Target, WorkerError};
use crate::sessions::factory::{BODY_PATH, FactoryStart, SendRefused};
use crate::workspaces::{Checkout, FactoryTag, Setup};

/// The public reason of a run whose session's machine stayed unreachable.
pub const MACHINE_UNREACHABLE: &str = "the session's machine has been unreachable for 15 minutes";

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

/// The step written before the earlier workspace's archive is asked for:
/// `resume-archiving <k> <workspace id or none>`.
pub const ARCHIVING: &str = "resume-archiving ";
/// The step written once the archive was asked for and answered, or the machine could not be
/// reached: `resume-archive-asked <k>`.
pub const ARCHIVE_ASKED: &str = "resume-archive-asked ";
/// The step that records the machine the resume workspace is made on: `resume-machine <k> <id>`.
pub const MACHINE: &str = "resume-machine ";
/// The step written before the create: `resume-requested <k> <name>`.
pub const REQUESTED: &str = "resume-requested ";
/// The step written once the worker answered the create: `resume-workspace <k> <id>`.
pub const WORKSPACE: &str = "resume-workspace ";
/// The step written before the sessions of the new workspace are ended ahead of a second start:
/// `resume-ending-sessions <k>`.
pub const ENDING_SESSIONS: &str = "resume-ending-sessions ";
/// The step written before the session is started: `resume-sending <k>`.
pub const SENDING: &str = "resume-sending ";
/// The step written before the first message is asked for again: `resume-resending <k> <count>`.
pub const RESENDING: &str = "resume-resending ";
/// The step written when the machine recorded for the resume was unreachable for 15 minutes
/// before the session started: `resume-machine-given-up <k> <id>`. Nothing ran, so no resume is
/// spent, and placement picks another.
pub const MACHINE_GIVEN_UP: &str = "resume-machine-given-up ";
/// The step that records the machine a claim moved to: `claim-moved <id>`.
pub const CLAIM_MOVED: &str = "claim-moved ";
/// The step written when the machine a claim moved to was unreachable for 15 minutes before its
/// workspace was answered: `claim-moved-given-up <id>`.
pub const CLAIM_GIVEN_UP: &str = "claim-moved-given-up ";

/// The step written before a turn probe's first `Failed` answer is acted on:
/// `resume-turn-failing <session> <turn> <generation> <ms>`, with the lease generation and the
/// sleep-counting clock's reading it was read under. A probe that keeps failing for
/// [`TURN_FAILING_FOR`] from it sends the run stuck ([`TURN_UNREADABLE`]).
pub const TURN_FAILING: &str = "resume-turn-failing ";
/// The step written when the probe answers anything but `Failed`, or the fleet shows the
/// session unreachable, while a first failure is on record, which clears it:
/// `resume-turn-answered <session> <turn>`.
pub const TURN_ANSWERED: &str = "resume-turn-answered ";
/// How long a turn probe answers `Failed` without a break before the run goes stuck for a
/// person: the 15 minutes an unreachable machine is waited for, on the same
/// sleep-counting clock. An owner that runs an older Foundry, or answers with a body that is
/// not JSON, fails the same way on every pass, and the run would otherwise never be decided.
pub const TURN_FAILING_FOR: Duration = UNREACHABLE_FOR;
/// The step written when the worker first answers the probe of the first turn of a session that
/// never got going (no prompt, no turn shown, none read), whose turn record has not shown:
/// `resume-turn-waiting <session> <turn> <generation> <ms>`, as [`TURN_FAILING`] is written. A
/// turn that has not shown [`TURN_FAILING_FOR`] from it sends the run stuck as one that failed at
/// launch (#614).
pub const TURN_WAITING: &str = "resume-turn-waiting ";
/// The step written when the turn record of a session whose first turn was waited for shows,
/// which clears the wait: `resume-turn-shown <session> <turn>`.
pub const TURN_SHOWN: &str = "resume-turn-shown ";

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placing {
    /// The k-th resume workspace.
    Resume { resumes: u32 },
    /// The build workspace of a claim whose machine is unreachable.
    MovedClaim { unreachable: MachineId },
}

/// One pass over `run`, which builds or is claimed. See the module's words.
pub fn advance(ctx: &RunContext<'_>, run: &RunId) -> Result<ResumeStep, RunError> {
    pass(ctx, run, None)
}

/// [`advance`] after placement picked `target` for what [`ResumeStep::NeedsMachine`] asked.
/// The target is recorded as a step before anything is asked of it, and a target already
/// recorded for the resume stands. A call when nothing needs a machine is skipped, and a claim
/// is never moved to the machine it is unreachable on.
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
/// never an orphan. The names are the build's, the resumes' and the feedback rounds'; a gate's
/// is the gate's. A feedback workspace is an orphan only when a higher-numbered one shows,
/// since which one is active is the feedback step's (task 28) to record. Every workspace of a
/// run that ended is an orphan, except those of a stuck run, which are kept to be looked at.
/// It reads no worker and no clock.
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
                .and_then(|id| workspace_id(id).ok())
            {
                Some(id) => {
                    active.insert(id);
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
    let scan = scan_of(events);
    let named = named_workspaces(view, project, run, scan);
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
                    everything || newest_feedback.is_some_and(|newest| *k < newest)
                }
                Kind::Build | Kind::Resume(_) => true,
            };
            superseded
                && !active.contains(&id)
                && !being_asked.contains(&record.body.name)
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
    scan: Scan,
) -> Vec<(Kind, &'a Record<Workspace>)> {
    let mut found = Vec::new();
    found.extend(
        view.workspaces_named(project, &build_name(run))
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
    scan: Scan,
    id: WorkspaceId,
) -> Option<&'a Record<Workspace>> {
    named_workspaces(view, project, run, scan)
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
        resumes: highest(events, names::SESSION_INTERRUPTED, "resumes").saturating_add(1),
        feedback: highest(events, names::FEEDBACK_RELAUNCHING, "n").saturating_add(1),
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
    fn stop(&self) -> (&'static str, Stop) {
        match self {
            Ended::Gone => (STUCK_GONE, Stop::new(SESSION_GONE)),
            Ended::Process { what, text } => (
                STUCK_ENDED,
                Stop {
                    reason: format!("the session run ended as {what}"),
                    session_text: text.clone(),
                    ..Stop::default()
                },
            ),
            Ended::Unreachable => (STUCK_MACHINE, Stop::new(MACHINE_UNREACHABLE)),
            Ended::TurnUnreadable(error) => (
                STUCK_TURN,
                Stop {
                    reason: TURN_UNREADABLE.into(),
                    detail: Some(format!("{TURN_UNREADABLE}: {error}")),
                    ..Stop::default()
                },
            ),
            Ended::AtLaunch { session, what } => (
                STUCK_AT_LAUNCH,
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
                STUCK_AT_LAUNCH,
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
                STUCK_GATE_OWED,
                Stop::new(gate_failure_unsent(what, *attempt)),
            ),
        }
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

/// The newest `session_interrupted` line that is a resume, and the steps after it.
pub(super) fn read_round(events: &[RunEvent]) -> Option<Round> {
    let at = events.iter().rposition(resume_interrupted)?;
    let k = events[at]
        .data
        .get("resumes")
        .and_then(Value::as_u64)
        .and_then(|k| u32::try_from(k).ok())?;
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
        let Some(step) = step_text(event) else {
            continue;
        };
        if let Some(rest) = numbered(step, ARCHIVING, k) {
            round.archiving = Some(rest.to_owned());
        } else if numbered(step, ARCHIVE_ASKED, k).is_some() {
            round.archive_asked = true;
        } else if let Some(PlacementStep::RoundGivenUp {
            round: MACHINE,
            count,
            target,
        }) = placement_step(step)
            && count == k
        {
            // What the machine was asked is its own: the next machine starts the round again.
            round.gave_up.extend(parse_machine(target));
            round.target = None;
            round.requested = false;
            round.workspace = None;
            round.sending = false;
            round.ending_sessions = false;
        } else if let Some(PlacementStep::Round {
            round: MACHINE,
            count,
            target,
        }) = placement_step(step)
            && count == k
        {
            round.target = target.parse().ok();
            round.requested = false;
            round.workspace = None;
            round.sending = false;
            round.ending_sessions = false;
        } else if numbered(step, REQUESTED, k).is_some() {
            round.requested = true;
        } else if let Some(rest) = numbered(step, WORKSPACE, k) {
            round.workspace = uuid::Uuid::parse_str(rest).ok().map(WorkspaceId);
        } else if numbered(step, SENDING, k).is_some() {
            round.sending = true;
        } else if numbered(step, ENDING_SESSIONS, k).is_some() {
            round.ending_sessions = true;
        }
    }
    round.launched = first.is_some() && first == last;
    Some(round)
}

/// The machine a claim moved to since its workspace was last asked for, and the machines it
/// was moved to and given up.
pub(super) fn moved_to(events: &[RunEvent]) -> (Option<MachineId>, Vec<MachineId>) {
    let (mut moved, mut gave_up) = (None, Vec::new());
    for step in events.iter().filter_map(step_text) {
        if step.starts_with(WORKSPACE_REQUESTED) {
            moved = None;
            gave_up.clear();
        } else if let Some(PlacementStep::ClaimMoved(machine)) = placement_step(step) {
            moved = parse_machine(machine);
        } else if let Some(PlacementStep::ClaimGivenUp(machine)) = placement_step(step)
            && let Some(machine) = parse_machine(machine)
        {
            gave_up.push(machine);
            if moved == Some(machine) {
                moved = None;
            }
        }
    }
    (moved, gave_up)
}

/// `text` prepared as session text, or `None` when nothing is left of it.
fn prepared(text: &str) -> Option<String> {
    let text = prepare_session_text(text);
    (!text.is_empty()).then_some(text)
}

/// Whether `machine` has been unreachable for 15 minutes.
fn unreachable_long(ctx: &RunContext<'_>, machine: MachineId) -> bool {
    ctx.view.unreachable_for(Target::Machine(machine)) >= UNREACHABLE_FOR
}

fn skipped(run: &RunId, why: &str) -> Result<ResumeStep, RunError> {
    Ok(ResumeStep::Skipped {
        reason: format!("run {run} {why}"),
    })
}

/// A step recorded, with the lease checked first so that a lost lease writes nothing.
fn note(ctx: &RunContext<'_>, run: &RunId, step: &str, reason: &str) -> Result<(), RunError> {
    ctx.held()?;
    ctx.record_step(run, step, &Cause::new(CauseStep::Advance, reason))
}

/// Why a run is not this step's, or `None` for one that is.
fn not_this_steps(ctx: &RunContext<'_>, run: &RunId, seen: &Seen) -> Option<String> {
    let reason = if run.repo() != ctx.repo() {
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
            Some(State::Triage | State::Building) => None,
            // A stuck path cut short after its state change is finished here, or left to the
            // step that began it.
            Some(State::Stuck) if seen.stuck.is_some() || seen.stuck_stop.is_some() => None,
            state => Some(format!(
                "run {run} is in state {}, which another step owns",
                state.map_or("none", State::name)
            )),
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
    let mut at = progress_from(run, CauseStep::Advance, seen, State::Building);
    decide(ctx, run, events, seen, &mut at, ended)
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
            && event.data.get("attempt").and_then(Value::as_u64) == Some(u64::from(attempt))
    });
    (!sent).then_some(attempt)
}

fn record_sent_back(ctx: &RunContext<'_>, run: &RunId, attempt: u32) -> Result<(), RunError> {
    ctx.held()?;
    ctx.record(
        run,
        Event::GateSentBack {
            attempt,
            run_ordinal: 0,
        },
        &Cause::new(CauseStep::Advance, "gate-failed").attempt(attempt),
    )
}

/// One pass over `run`, with the machine placement picked when it was asked for one.
fn pass(ctx: &RunContext<'_>, run: &RunId, placed: Option<Target>) -> Result<ResumeStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if let Some(reason) = not_this_steps(ctx, run, &seen) {
        return Ok(ResumeStep::Skipped { reason });
    }
    let mut at = progress_from(run, CauseStep::Advance, &seen, State::Building);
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
        return carry_on(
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
        None => resend(ctx, run, &events, &seen),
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
    let own_stuck = seen.stuck_stop.as_deref().is_some_and(|raw| {
        serde_json::from_str::<StuckStop>(raw)
            .is_ok_and(|decision| OWN_STUCK_CODES.contains(&decision.code.as_str()))
    });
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
fn resumed_unread(events: &[RunEvent]) -> bool {
    let newest = |found: &dyn Fn(&RunEvent) -> bool| events.iter().rposition(found);
    let Some(interrupted) = newest(&resume_interrupted) else {
        return false;
    };
    let reported = newest(&|event| event.event == names::PR_OPENED);
    if reported.is_none_or(|reported| reported > interrupted) {
        return false;
    }
    let since: Vec<&str> = events[interrupted..].iter().filter_map(step_text).collect();
    let reminded: BTreeSet<&str> = since
        .iter()
        .filter_map(|step| step.strip_prefix(RESULT_LINE_REMINDING))
        .map(str::trim)
        .collect();
    !since
        .iter()
        .filter_map(|step| step.strip_prefix(TURN_READ))
        .any(|n| !reminded.contains(n.trim()))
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
/// else the machine the run was claimed on.
fn session_owner(ctx: &RunContext<'_>, seen: &Seen) -> Option<MachineId> {
    seen.worktree
        .as_deref()
        .and_then(|id| workspace_id(id).ok())
        .and_then(|workspace| ctx.view.session_of(workspace))
        .map(|record| record.owner)
        .or_else(|| seen.machine.as_deref().and_then(parse_machine))
}

/// The codes of the stuck paths this step begins. None is one `start` or `building` writes:
/// the two that look alike are named for this step.
const STUCK_GONE: &str = "thread-gone";
const STUCK_ENDED: &str = "session-ended-badly";
const STUCK_MACHINE: &str = "machine-unreachable";
pub(super) const STUCK_UNCONFIRMED: &str = "resume-approval-unconfirmed";
const STUCK_LAUNCH: &str = "resume-launch-failed";
const STUCK_SETUP: &str = "resume-setup-failed";
const STUCK_TURN: &str = "turn-unreadable";
const STUCK_AT_LAUNCH: &str = "session-failed-at-launch";
const STUCK_GATE_OWED: &str = "gate-failure-unsent";
/// The codes of a run that is a person's at once, with no resume spent and nothing more asked
/// of the session's machine: its owner refused the probe, or the session has ended before it got
/// going. `decide` and `finish_own_stuck` both read this list, and end no sessions for it. The
/// one call `finish_own_stuck` makes for one of them is the read again of a first turn its
/// machine answered and whose record did not show ([`first_turn_unshown`]), as the first try
/// read it.
const ASK_NOTHING_MORE: [&str; 2] = [STUCK_TURN, STUCK_AT_LAUNCH];
const OWN_STUCK_CODES: [&str; 11] = [
    STUCK_GONE,
    STUCK_GATE_OWED,
    STUCK_ENDED,
    STUCK_MACHINE,
    STUCK_TURN,
    STUCK_AT_LAUNCH,
    STUCK_UNCONFIRMED,
    STUCK_LAUNCH,
    STUCK_SETUP,
    TEXT_CODE,
    UNVERIFIED_CODE,
];

/// The machine that owns the run's newest workspace: its record's owner, else the claim's
/// machine.
fn old_owner(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Option<MachineId> {
    seen.worktree
        .as_deref()
        .or(seen.workspace.as_deref())
        .and_then(|id| workspace_id(id).ok())
        .and_then(|id| find_workspace(ctx.view, ctx.project.id, run, scan_of(events), id))
        .map(|record| record.owner)
        .or_else(|| seen.machine.as_deref().and_then(parse_machine))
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

/// The detail written for the newest decision: the `stuck-detail` step right before its
/// `stuck-stop`, which `go_stuck` writes one after the other under the same cause, so that
/// of the decision's `code`. A lone detail of an earlier decision that was decided again, and
/// has another code, is not it.
fn decision_detail(events: &[RunEvent], code: &str) -> Option<String> {
    let stop = events
        .iter()
        .rposition(|event| step_text(event).is_some_and(|step| step.starts_with(STUCK_STOP)))?;
    let before = events.get(stop.checked_sub(1)?)?;
    let same_cause = before
        .cause
        .as_ref()
        .and_then(|cause| cause.get("reason"))
        .and_then(Value::as_str)
        == Some(code);
    if !same_cause {
        return None;
    }
    step_text(before)?
        .strip_prefix(STUCK_DETAIL)
        .map(str::to_owned)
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
    let Some(raw) = &seen.stuck_stop else {
        // A `stuck` line with no decision, while a resume is owed (`building` skips such a run):
        // finished with its recorded reason, as building does.
        if resume_owed && let Some(reason) = &seen.stuck {
            if old_machine_gone(ctx, run, events, seen) {
                at.worktree = None;
            }
            let end = go_stuck(
                ctx,
                run.issue(),
                at,
                "stuck-resumed",
                Stop::new(reason.clone()),
                None,
            )?;
            return Ok(Some(stuck_step(
                end,
                ResumeStep::Stuck {
                    reason: reason.clone(),
                },
            )));
        }
        return Ok(None);
    };
    let decision: StuckStop = serde_json::from_str(raw)
        .map_err(|error| RunError::Invalid(format!("the stuck decision of {run}: {error}")))?;
    if !resume_owed && !OWN_STUCK_CODES.contains(&decision.code.as_str()) {
        return Ok(None);
    }
    let mut stop = decision.stop;
    stop.detail = decision_detail(events, &decision.code);
    let round = read_round(events).filter(|_| resume_owed);
    // The resume workspace the decision was made in, when one was recorded.
    let resume_record = round
        .as_ref()
        .and_then(|round| resume_record(ctx.view, ctx.project.id, run, round));
    if decision.code == STUCK_SETUP
        && let Some(terminal) = resume_record.and_then(|record| record.body.setup)
    {
        match ctx.tail(terminal) {
            Ok(tail) => {
                stop.session_text = Some(prepare_output_tail(&tail));
                stop.recorded_text = Some(text::sanitize(&tail, true));
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(_) => {}
        }
    }
    // What the session said, read again from its newest unread turn as the first try read it.
    if decision.code == STUCK_ENDED
        && let Some(thread) = &seen.thread_id
    {
        let session = session_id(thread)?;
        if let Some(turn) = unread_turn(ctx, seen, session) {
            ctx.held()?;
            if let Ok(said) = ctx.worker.turn(session, turn.turn) {
                stop.session_text = prepared(&said.message);
            }
        }
    }
    // A first turn its machine answered and whose record did not show, read again as the first
    // try read it (#614). A session that failed at launch otherwise is asked nothing more.
    if decision.code == STUCK_AT_LAUNCH
        && let Some(thread) = &seen.thread_id
    {
        let session = session_id(thread)?;
        // Keyed on the decision's stored words, by choice (#617's review): a reword between a
        // cut-short decision and its finish only drops the text read again from the comment.
        if stop.reason == first_turn_unshown(&session) {
            ctx.held()?;
            if let Ok(said) = ctx.worker.turn(session, 1) {
                stop.session_text = prepared(&said.message);
            }
        }
    }
    // The sessions ended are those of the workspace the decision used: the resume's when one
    // was made, else the old one, and neither when its machine is gone for good.
    at.worktree = match (&round, resume_record) {
        (Some(round), record) if round.workspace.is_some() => record
            .filter(|record| !unreachable_long(ctx, record.owner))
            .map(|record| record.body.id.to_string()),
        _ if decision.code == STUCK_MACHINE
            || ASK_NOTHING_MORE.contains(&decision.code.as_str())
            || old_machine_gone(ctx, run, events, seen) =>
        {
            None
        }
        _ => at.worktree.take(),
    };
    let reason = stop.reason.clone();
    let end = go_stuck(ctx, run.issue(), at, &decision.code, stop, None)?;
    Ok(Some(stuck_step(end, ResumeStep::Stuck { reason })))
}

/// The step of a run [`go_stuck`] ended as `end`: `stuck` when it went stuck, else the step of
/// the end it found instead (a person closed the issue, or the run's own merge did).
fn stuck_step(end: StuckEnd, stuck: ResumeStep) -> ResumeStep {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => ResumeStep::Abandoned,
        StuckEnd::Ended => ResumeStep::Ended,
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
    let Some(state) = ctx.view.session_state(session) else {
        // A session record syncs apart from its workspace's: one the view does not show while
        // its workspace still does is not gone, only not here yet. A machine that stays away
        // for 15 minutes ends it all the same.
        let shown = seen
            .worktree
            .as_deref()
            .and_then(|id| workspace_id(id).ok())
            .and_then(|id| find_workspace(ctx.view, ctx.project.id, run, scan_of(events), id));
        return Ok(match shown {
            None => Some(Ended::Gone),
            Some(record) => unreachable_long(ctx, record.owner).then_some(Ended::Unreachable),
        });
    };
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
                return Ok(match ctx.worker.turn(session, 1) {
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
            // Its turn has shown since the first one was waited for: the wait is cleared, and the
            // turn is read as any other.
            if waiting.is_some() {
                note(
                    ctx,
                    run,
                    &format!("{TURN_SHOWN}{session} 1"),
                    "resume-turn-shown",
                )?;
            }
            // The newest unread turn shown is read; with none shown, the turn after the newest
            // read is asked for, since a turn record syncs apart from its session's and can be
            // written after the session ended. A turn not shown that the worker answers is
            // written and not shown yet, so nothing is decided until it shows. One it says was
            // never written means the process ended before a result line, and so does a shown
            // one whose text went with its workspace (the owner keeps it only while the session's
            // folder is there). Any other error decides nothing: the next pass asks again, unless
            // the call has failed without a break for `TURN_FAILING_FOR` (`probe_failed`), which
            // sends the run stuck.
            let shown = unread_turn(ctx, seen, session);
            let next = shown.as_ref().map_or_else(
                || seen.turn_read.map_or(1, |read| read + 1),
                |turn| turn.turn,
            );
            let generation = ctx.held()?;
            let since = failing_since(events, session, next);
            let text = match ctx.worker.turn(session, next) {
                Ok(said) => {
                    probe_answered(ctx, run, since, session, next)?;
                    // A done message wins over the way the session ended.
                    if shown.is_none()
                        || matches!(
                            result_line::read(Some(&said.message), ctx.repo()),
                            SessionResult::Done { .. }
                        )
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
    first_since(events, TURN_FAILING, TURN_ANSWERED, session, turn)
}

/// The lease generation and clock reading of the first answer to the probe of turn `turn` of
/// `session`, a session that never got going, that is still on record: the newest
/// `resume-turn-waiting` line of that turn with no `resume-turn-shown` line of it after.
fn waiting_since(events: &[RunEvent], session: SessionId, turn: u64) -> Option<(u64, u64)> {
    first_since(events, TURN_WAITING, TURN_SHOWN, session, turn)
}

/// The lease generation and clock reading on the newest `first` line of turn `turn` of
/// `session` with no `cleared` line of that turn after it, in the ledger's order.
fn first_since(
    events: &[RunEvent],
    first: &str,
    cleared: &str,
    session: SessionId,
    turn: u64,
) -> Option<(u64, u64)> {
    let key = format!("{session} {turn}");
    let mut since = None;
    for step in events.iter().filter_map(step_text) {
        if let Some(rest) = step.strip_prefix(first) {
            let parts: Vec<&str> = rest.split(' ').collect();
            if let [id, n, generation, ms] = parts.as_slice()
                && format!("{id} {n}") == key
                && let (Ok(generation), Ok(ms)) = (generation.parse(), ms.parse())
            {
                since = Some((generation, ms));
            }
        } else if step.strip_prefix(cleared) == Some(key.as_str()) {
            since = None;
        }
    }
    since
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
    counted_out(ctx, run, since, generation, TURN_FAILING, session, turn)
}

/// An answer to the probe of turn `turn` of `session`, a session that never got going, whose
/// turn has not shown: whether it has not shown for [`TURN_FAILING_FOR`], counted on the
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
    counted_out(ctx, run, since, generation, TURN_WAITING, session, turn)
}

/// Whether [`TURN_FAILING_FOR`] has passed since `since` under `generation`, on the
/// sleep-counting clock. With no such reading, `line` is recorded now with the generation and
/// the clock's reading, and the count starts.
fn counted_out(
    ctx: &RunContext<'_>,
    run: &RunId,
    since: Option<(u64, u64)>,
    generation: u64,
    line: &str,
    session: SessionId,
    turn: u64,
) -> Result<bool, RunError> {
    let now = u64::try_from(ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
    if let Some(waited) = super::time_waited(since, generation, now) {
        return Ok(waited >= TURN_FAILING_FOR);
    }
    note(
        ctx,
        run,
        &format!("{line}{session} {turn} {generation} {now}"),
        line.trim_end(),
    )?;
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
    note(
        ctx,
        run,
        &format!("{TURN_ANSWERED}{session} {turn}"),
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

/// The run's base: the one its launch recorded, else the project's.
fn run_base(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.base
        .clone()
        .or_else(|| seen.launch_base.clone())
        .unwrap_or_else(|| ctx.config.base.clone())
}

/// The first message of a resume: on `branch` the resumed launch, else the plain launch.
fn launch_message(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    branch: Option<&str>,
) -> Result<Message, RunError> {
    let base = run_base(ctx, seen);
    let named = (base != ctx.config.base).then_some(base.as_str());
    let launch = match branch {
        Some(branch) => messages::resumed(
            ctx.repo(),
            run.issue(),
            &ctx.project.login,
            &ResumeFrom::Interrupted {
                run: run.clone(),
                branch: branch.to_owned(),
            },
            named,
            BODY_PATH,
        ),
        None => messages::launch(
            ctx.repo(),
            run.issue(),
            &ctx.project.login,
            named,
            BODY_PATH,
        ),
    };
    let room = messages::gate_failure_room(&launch);
    Ok(match gating::owed_failure(ctx, run, events, room)? {
        Some(failure) => messages::with_gate_failure(launch, failure),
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
        ending.worktree = resume_record(ctx.view, ctx.project.id, run, &round)
            .filter(|record| !unreachable_long(ctx, record.owner))
            .map(|record| record.body.id.to_string());
        ending.workspace = None;
    } else if old_machine_gone(ctx, run, events, seen) {
        ending.worktree = None;
        ending.workspace = None;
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
fn ensure_building(ctx: &RunContext<'_>, issue: u64, at: &mut Progress) -> Result<(), RunError> {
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
    code: &str,
    stop: Stop,
) -> Result<ResumeStep, RunError> {
    let reason = stop.reason.clone();
    Ok(stuck_step(
        go_stuck(ctx, run.issue(), at, code, stop, None)?,
        ResumeStep::Stuck { reason },
    ))
}

/// Where the resume continues: the open pull request's head, else the run's own branch when it
/// is on `origin`, else none. A pull request from a fork is not resumed from. A head that is
/// not a plain branch name is refused.
fn choose_branch(ctx: &RunContext<'_>, issue: u64, seen: &Seen) -> Result<Branch, RunError> {
    if let Some(last) = &seen.last_pr
        && let Some(pull) = ctx.tracker.pull_request(ctx.repo(), last.pr)?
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
            .tracker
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
        match ctx.tracker.branch_tip(ctx.repo(), candidate) {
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
        .filter(|event| resume_interrupted(event))
        .count() as u64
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
    let (code, stop) = ended.stop();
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
    if used >= ctx.config.limits.interruption_resumes {
        return stuck(ctx, run, at, code, stop);
    }
    // A resume starts a session, which the approval must stand behind.
    if seen.approved_at.is_none() {
        let stop = Stop {
            reason: CANNOT_CONFIRM.into(),
            detail: Some(recorded_reason(&stop)),
            ..Stop::default()
        };
        return stuck(ctx, run, at, STUCK_UNCONFIRMED, stop);
    }
    let branch = match choose_branch(ctx, issue, seen)? {
        Branch::Use(branch) => branch,
        Branch::Refused => {
            let stop = Stop {
                reason: LAUNCH_FAILED.into(),
                detail: Some(BRANCH_REFUSED.into()),
                ..Stop::default()
            };
            return stuck(ctx, run, at, STUCK_LAUNCH, stop);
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
        &Cause::new(CauseStep::Advance, "session-interrupted"),
    )?;
    archive_old(ctx, run, old_workspace(seen)?, k, Records::Both)
}

/// What [`archive_old`] records of the ask.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Records {
    /// The step that names the workspace, and that the archive was asked.
    Both,
    /// That the archive was asked.
    Asked,
    /// Nothing: the archive is asked again of a machine that is heard from.
    Nothing,
}

/// The earlier workspace's archive: recorded (as `records` says), then asked for. A machine
/// that cannot be reached is no error: the archive is asked again once it is heard from, or
/// the resume goes on when it has been unreachable for 15 minutes. Any other failure is asked
/// again next pass.
fn archive_old(
    ctx: &RunContext<'_>,
    run: &RunId,
    old: Option<WorkspaceId>,
    k: u32,
    records: Records,
) -> Result<ResumeStep, RunError> {
    if records == Records::Both {
        let named = old.map_or_else(|| "none".to_owned(), |id| id.to_string());
        note(
            ctx,
            run,
            &format!("{ARCHIVING}{k} {named}"),
            "resume-archiving",
        )?;
    }
    if let Some(old) = old {
        match ctx.archive(old) {
            Ok(()) | Err(RunError::Worker(WorkerError::Unreachable(_))) => {}
            Err(error) => return Err(error),
        }
    }
    if records != Records::Nothing {
        note(
            ctx,
            run,
            &format!("{ARCHIVE_ASKED}{k}"),
            "resume-archive-asked",
        )?;
    }
    Ok(ResumeStep::Archiving {
        resumes: k,
        workspace: old,
    })
}

/// A resume owed, `k`-th: the archive, the wait for it, the machine, the workspace, its setup
/// and the session, each from where the ledger shows it stopped. A call with a machine placed
/// ([`placed`]) acts only where a machine is needed.
#[allow(clippy::too_many_arguments)]
fn carry_on(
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
        return archive_old(ctx, run, old_workspace(seen)?, k, Records::Both);
    };
    let old = match archiving.as_str() {
        "none" => None,
        text => Some(workspace_id(text)?),
    };
    if !round.archive_asked {
        if placed.is_some() {
            return needs_no_machine();
        }
        return archive_old(ctx, run, old, k, Records::Asked);
    }
    // Once it shows archived, or its machine is gone for good. While it shows on a machine that
    // is heard from, the archive is asked again: an answer of unreachable may have been a
    // timeout, and the archive is safe to repeat.
    if let Some(old) = old
        && let Some(record) = find_workspace(ctx.view, ctx.project.id, run, scan, old)
        && !unreachable_long(ctx, record.owner)
    {
        if placed.is_some() {
            return needs_no_machine();
        }
        if ctx.view.online(Target::Machine(record.owner)) {
            return archive_old(ctx, run, Some(old), k, Records::Nothing);
        }
        return Ok(ResumeStep::Waiting(Wait::Archive));
    }
    let target = match (round.target, placed) {
        (Some(target), _) => target,
        (None, Some(target)) => {
            // Placement puts a resume on the fleet: a host is refused as the fleet worker
            // refuses one.
            let machine = worker::fleet_machine(target)?;
            if round.gave_up.contains(&machine) && !ctx.view.online(Target::Machine(machine)) {
                return Err(RunError::Invalid(format!(
                    "run {run} gave up on machine {machine} for resume {k}"
                )));
            }
            note(
                ctx,
                run,
                &format!("{MACHINE}{k} {target}"),
                "resume-machine",
            )?;
            target
        }
        (None, None) => return Ok(ResumeStep::NeedsMachine(Placing::Resume { resumes: k })),
    };
    // A machine that stays away for 15 minutes before the session started is given up: nothing
    // ran, so no resume is spent, and what it made is for [`orphans`] when it is heard from.
    if unreachable_long(ctx, worker::fleet_machine(target)?) {
        note(
            ctx,
            run,
            &format!("{MACHINE_GIVEN_UP}{k} {target}"),
            "resume-machine-given-up",
        )?;
        return Ok(ResumeStep::NeedsMachine(Placing::Resume { resumes: k }));
    }
    let name = resume_name(run, k);
    let named = ctx.view.workspaces_named(ctx.project.id, &name);
    let record = match round.workspace {
        Some(id) => match named.iter().find(|record| record.body.id == id) {
            Some(record) => (*record).clone(),
            // The worker answered, and the fleet does not show the record yet: wait.
            None => return Ok(ResumeStep::Waiting(Wait::Workspace)),
        },
        None => {
            if !round.requested {
                note(
                    ctx,
                    run,
                    &format!("{REQUESTED}{k} {name}"),
                    "resume-requested",
                )?;
            }
            // A record the fleet shows with its setup started is the first create's answer.
            let id = match named.iter().find(|record| {
                Target::Machine(record.owner) == target && record.body.setup.is_some()
            }) {
                Some(record) => record.body.id,
                None => {
                    let checkout = match branch {
                        Some(branch) => Checkout::Branch {
                            name: branch.to_owned(),
                        },
                        None => Checkout::NewBranch {
                            base: run_base(ctx, seen),
                            branch: Some(name.clone()),
                        },
                    };
                    ctx.create(
                        target,
                        CreateWorkspace {
                            project: ctx.project.id,
                            name: name.clone(),
                            checkout,
                            setup: Setup::Own,
                            tag: FactoryTag {
                                project: ctx.project.id,
                                run: run.to_string(),
                            },
                        },
                    )?
                }
            };
            note(
                ctx,
                run,
                &format!("{WORKSPACE}{k} {id}"),
                "resume-workspace",
            )?;
            return Ok(ResumeStep::Waiting(Wait::Workspace));
        }
    };
    let workspace = record.body.id;
    at.worktree = Some(workspace.to_string());
    if let Some(terminal) = record.body.setup {
        match ctx.view.terminal(terminal) {
            Some((TerminalState::Exited, Some(0))) => {}
            Some((TerminalState::Exited, _)) => {
                let stop = match ctx.tail(terminal) {
                    Ok(tail) => Stop {
                        reason: SETUP_FAILED.into(),
                        session_text: Some(prepare_output_tail(&tail)),
                        recorded_text: Some(text::sanitize(&tail, true)),
                        ..Stop::default()
                    },
                    Err(RunError::Worker(WorkerError::Failed(_))) => Stop::new(SETUP_FAILED),
                    Err(error) => return Err(error),
                };
                return stuck(ctx, run, at, STUCK_SETUP, stop);
            }
            _ => {
                ctx.advance(workspace)?;
                return Ok(ResumeStep::Waiting(Wait::Setup));
            }
        }
    }
    let title = detail.map(|detail| detail.into_read().title);
    let owed = gate_failure_unsent_back(events);
    let launched = Launched {
        run,
        seen,
        record: &record,
        target,
        branch,
        title,
        k,
        owed,
    };
    // A factory session the fleet already shows in the workspace (one with a turn record) for a
    // start that may have gone out: adopted, never started twice.
    if let Some(found) = ctx.view.session_of(workspace)
        && ctx.view.session_turn(found.body.id).is_some()
    {
        return launched.record(ctx, at, found.body.id);
    }
    // Before every start, the text since the approval, as the runner's `textStop` does: a
    // session that would act on text no instructor approved is not started. The approval is not
    // read again: a building issue never has `factory:ready` in force, as the claim took it off.
    let Some(approved_at) = &seen.approved_at else {
        return Err(RunError::Invalid(format!("run {run} records no approval")));
    };
    match ctx.tracker.text_check(
        ctx.repo(),
        issue,
        approved_at,
        &ctx.config.instructors,
        ctx.project.bot.as_deref(),
    )? {
        TextCheck::Unchanged => {}
        TextCheck::Changed => {
            let stop = Stop::new(CHANGED_DURING_BUILD);
            return stuck(ctx, run, at, TEXT_CODE, stop);
        }
        TextCheck::Unjudged => {
            let stop = Stop::new(CANNOT_VERIFY_DURING_BUILD);
            return stuck(ctx, run, at, UNVERIFIED_CODE, stop);
        }
    }
    let first = launch_message(ctx, run, events, seen, branch)?;
    let start = FactoryStart {
        project: ctx.project.id,
        login: ctx.project.login.clone(),
        model: model_of(ctx, seen),
        effort: ctx.settings.fleet.effort.clone(),
    };
    ctx.held()?;
    // A start that was sent and has no session recorded may have been taken whose answer was
    // lost, and the worker's start is not idempotent: the workspace's sessions are ended,
    // recorded before they are, and only then is it started again.
    if round.sending {
        note(
            ctx,
            run,
            &format!("{ENDING_SESSIONS}{k}"),
            "resume-ending-sessions",
        )?;
        ctx.end_sessions(workspace)?;
    } else {
        note(ctx, run, &format!("{SENDING}{k}"), "resume-sending")?;
    }
    match ctx.start_session(workspace, start, first) {
        Ok(session) => launched.record(ctx, at, session),
        // The worker refused: stuck, with the detail in the ledger only. A machine that cannot
        // be reached is no refusal: the next pass starts again.
        Err(RunError::Worker(WorkerError::Failed(what))) => {
            let note = if round.sending {
                messages::session_may_exist_note(&what, &format!("foundry:{run}:resume-{k}"))
            } else {
                what
            };
            let stop = Stop {
                reason: LAUNCH_FAILED.into(),
                detail: Some(note),
                ..Stop::default()
            };
            stuck(ctx, run, at, STUCK_LAUNCH, stop)
        }
        Err(error) => Err(error),
    }
}

/// The model a resumed session starts on: the one the run's launch decided, else the fleet's.
fn model_of(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.launch_model
        .clone()
        .unwrap_or_else(|| ctx.settings.fleet.model.clone())
}

/// What a `session_launched` line of a resume is written from.
struct Launched<'a> {
    run: &'a RunId,
    seen: &'a Seen,
    record: &'a Record<Workspace>,
    target: Target,
    branch: Option<&'a str>,
    title: Option<String>,
    k: u32,
    owed: Option<u32>,
}

impl Launched<'_> {
    /// The `session_launched` line, then the status comment that names the machine and the
    /// session.
    fn record(
        &self,
        ctx: &RunContext<'_>,
        at: &mut Progress,
        session: SessionId,
    ) -> Result<ResumeStep, RunError> {
        let model = model_of(ctx, self.seen);
        ctx.held()?;
        ctx.record(
            self.run,
            Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: Some(self.record.body.id.to_string()),
                branch: Some(
                    self.branch
                        .map_or_else(|| self.record.body.branch.clone(), str::to_owned),
                ),
                model_instance: None,
                model: Some(model),
                model_options: Some(vec![ModelOption {
                    id: "effort".into(),
                    value: OptionValue::Text(ctx.settings.fleet.effort.clone()),
                }]),
                resumed_from: self.branch.map(|branch| ResumedFrom {
                    run: self.run.to_string(),
                    branch: branch.to_owned(),
                }),
                base: Some(run_base(ctx, self.seen)),
                title: self.title.clone(),
            },
            &Cause::new(
                CauseStep::Advance,
                if self.branch.is_some() {
                    "resumed-from-branch"
                } else {
                    "session-launched"
                },
            ),
        )?;
        if let Some(attempt) = self.owed {
            record_sent_back(ctx, self.run, attempt)?;
        }
        at.thread_id = Some(session.to_string());
        ctx.upsert_status(
            self.run.issue(),
            &messages::status(
                State::Building,
                &ctx.target_name(self.target),
                Some(&session.to_string()),
                at.pr,
            ),
        )?;
        Ok(ResumeStep::Started {
            resumes: self.k,
            session,
        })
    }
}

/// A session whose newest launch is a resume, idle with no prompt a pass later: the first
/// message is asked for again by count, with the words the first had.
fn resend(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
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
    let session = session_id(thread)?;
    // The launch is the session's first prompt, so its count before the send is none. A session
    // that is idle with no turn ended, or whose turn record shows no prompt, has not taken it.
    let idle = ctx.view.session_state(session) == Some(SessionState::Idle);
    let untouched = ctx
        .view
        .session_turn(session)
        .is_none_or(|turn| turn.turn == 0 && turn.prompts == FIRST_PROMPT_COUNT);
    if !(idle && untouched) {
        return skipped(run, "has a session that took its first message");
    }
    let message = launch_message(ctx, run, events, seen, interruption.branch.as_deref())?;
    note(
        ctx,
        run,
        &format!("{RESENDING}{} {FIRST_PROMPT_COUNT}", round.k),
        "resume-resend",
    )?;
    match ctx.send(session, message, Some(FIRST_PROMPT_COUNT)) {
        Ok(_) => Ok(ResumeStep::Resent { session }),
        // The worker decides: its count rose, so the message was typed; or the session is not
        // idle yet, and the next pass looks again.
        Err(RunError::Send(SendRefused::CountRose { .. } | SendRefused::NotIdle)) => {
            skipped(run, "has a session that took its first message")
        }
        Err(error) => Err(error),
    }
}

/// A claim whose named machine has been unreachable for 15 minutes with no workspace is launched
/// on another machine and spends no resume. `start` carries on from the workspace by its id.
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
    if seen.state != Some(State::Triage) {
        return skipped(run, "is not claimed and waiting for its workspace");
    }
    // `start` decides first, and writes its decision before it asks.
    let Some(name) = seen.workspace_requested.clone() else {
        return skipped(run, "has no decision of start's to carry out");
    };
    if seen.workspace.is_some() {
        return skipped(run, "has its build workspace");
    }
    let Some(claimed_on) = seen.machine.as_deref().and_then(parse_machine) else {
        return skipped(run, "names no machine");
    };
    let (moved, gave_up) = moved_to(events);
    // Not yet moved: only a claim whose machine is gone for good and which made nothing is,
    // after a target was given up as before. A workspace a given-up machine made is not the
    // claim's: it is an orphan for when that machine is heard from again.
    let needs_a_machine = ResumeStep::NeedsMachine(Placing::MovedClaim {
        unreachable: claimed_on,
    });
    if moved.is_none() {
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
    let (closing, _) = closed_issue(ctx, run, seen)?;
    if let Some(step) = closing_step(ctx, run, events, seen, closing)? {
        return Ok(step);
    }
    let target = match (moved, placed) {
        (Some(machine), _) => machine,
        (None, Some(machine)) => {
            note(ctx, run, &format!("{CLAIM_MOVED}{machine}"), "claim-moved")?;
            machine
        }
        (None, None) => return Ok(needs_a_machine),
    };
    // The machine it moved to stays away for 15 minutes before it answered: given up, and the
    // pass places another.
    if unreachable_long(ctx, target) {
        note(
            ctx,
            run,
            &format!("{CLAIM_GIVEN_UP}{target}"),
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
        },
    )?;
    note(
        ctx,
        run,
        &format!("{WORKSPACE_CREATED}{workspace}"),
        "workspace-created",
    )?;
    Ok(ResumeStep::Moved {
        machine: target,
        workspace,
    })
}

#[cfg(test)]
mod tests;
