//! Instructor feedback on a `pr-open` run, and instructors' comments forwarded to a building one.
//!
//! Ported from the runner's `src/runner/feedback.ts` with `feedback.test.ts`. [`advance`] is one
//! pass over a run the gate left in `pr-open`: every `feedback_seconds` it reads what the
//! instructors wrote on the pull request and on the issue, and starts a round on it. A round
//! moves the label back to `building`, makes a workspace named `fac/<N>-<attempt>-f<k>` on the
//! pull request's branch and starts a session in it with the resumed message
//! ([`messages::feedback`]) and the feedback. No pass waits on a worker. Every step is recorded
//! before it is done and a step already recorded is not done again, so a pass cut short and
//! repeated carries on and asks nothing twice. The lease is checked, through `RunContext`'s
//! methods, before every GitHub change and every worker call.
//!
//! What a pass does, in order:
//!
//! 1. **Not this step's.** A run with no events (an issue the runner left in `pr-open`, which
//!    Foundry never ran), a finished run, one with no session or pull request recorded, one in
//!    another repo, one that is stuck, one that is building with a stop asked for (the stop
//!    line of a run in `pr-open` is a stale one, as the runner's feedback takes it), and one
//!    with a re-gate under way (`gate_regate`, or a `regate_relaunching` decision of the runner's) is left alone:
//!    [`FeedbackStep::None`], with no call to GitHub and nothing written.
//! 2. **A round under way** is carried on before anything is read: see 5 and 6.
//! 3. **The read.** Only a `pr-open` run with a window (`Seen::pr_open_since`, the earliest of
//!    the newest report, its `comments-unread-from` and the gate's pass, `Seen::pr_open_reached_ms`)
//!    is read. Every read writes a ledger step,
//!    `feedback-read <generation> <ms>`, with ` clean` after it when the read found nothing new and
//!    ` found` when it found feedback (step 4). A read is due when no such
//!    step is on record, when the newest is of another lease generation or above the clock now, or
//!    when `feedback_seconds` have passed since it. A read that fails writes its step too. What the ledger names
//!    (`feedback_sent`, `comment_forwarded`, `comment-dropped`, `body-edit-forwarded`,
//!    `body-edit-dropped`) or a forward may have typed is not new; an edited comment keeps its id.
//! 4. **A round starts only when it can.** Feedback found needs a free run slot
//!    (`slots.runs_free > 0`, which the round takes: two runs in one pass do not both take the
//!    last) and a machine from `placing::place_claim` (reserved in
//!    `reserved`). Otherwise the pass is [`FeedbackStep::Waiting`] with the reason ([`NO_SLOT`], the
//!    placement's own, or [`NO_MACHINE`]), nothing is written on GitHub, and the one ledger line is
//!    the read's step: ` found` (no clean read, so the floor does not move). The issue stays `pr-open`,
//!    the wait adds nothing to `Seen::worked_ms`, and the items are not kept.
//!    Then, as the runner does, the pull request is read (merged or closed ends the run with `end_run`), the
//!    issue (closed: `abandon`), the issue text against the approval (a text a person who is not
//!    an instructor changed, one that cannot be judged and a run with no recorded approval are
//!    stuck, as `building`'s are) and the pull request's branch: one that is not a plain branch
//!    name (`a..b`, a leading `-`, a space, a non-ASCII character) is stuck with
//!    [`BRANCH_REFUSED`] before any machine is placed or workspace asked for (review focus 2).
//! 5. **The decision.** `feedback_relaunching` (the number `n` of the round, one past the
//!    highest, the branch, the ids of the items and the body of the first message), then the
//!    step `feedback-machine <n> <id>`, then the move of the lifecycle's `pr-open` and
//!    `instructor-feedback` (the pull request a draft again, the issue assigned, the label
//!    `building`, the status comment, and `state_changed` last), then the decision again, and
//!    the earlier workspace's archive. The label moves in the pass the round starts, not when
//!    the session starts as the runner's did, because `ledger::list::holds_slot` counts a run's
//!    slot from `state_changed` to `building` and the spec has the round's session hold a
//!    slot. `Seen` clears a decision at a state change, so the decision is written again after
//!    the move: until the session is recorded, `pending_relaunch` is `Some`, which is what
//!    `building::advance` and `resume::advance` skip a run for (a `building` run whose newest
//!    session is the old, ended one would otherwise be read as an interruption). A pass cut
//!    between the move and the second line leaves it `None`: the pass's routing, below, keys
//!    on [`round_pending`] for that reason.
//!    `minutes`, `gate_retries` and `interruption_resumes` start again: see below.
//! 6. **The workspace and the session**, a step to a pass, as `resume` does. The earlier
//!    workspace (the run's newest, when the fleet still shows it: the gate archived it at
//!    `pr-open`, so normally it does not) is archived first: `feedback-archiving <n> <id>`, the
//!    call, `feedback-archive-asked <n>`, and the pass ends there; it is asked again each pass
//!    while it shows on a machine that is heard from, and the round goes on once it shows
//!    archived or its machine has been unreachable for 15 minutes. The new workspace is never
//!    asked for in a pass that asked for the archive. Then `feedback-requested <n> <name>`,
//!    the create on the machine the decision placed (`Checkout::Branch` of the pull request's
//!    head and the worktree's own setup), and `feedback-workspace <n> <id>`; a record the fleet
//!    shows under that name with its setup started is the create's answer. The setup terminal
//!    is waited for (a failed setup is stuck, with its tail), a session the fleet already shows
//!    in the workspace with a turn record is adopted, the text is checked once more against the
//!    approval, and the session starts: `feedback-sending <n>` before, or, when a start may
//!    already have gone out, `feedback-ending-sessions <n>` and the workspace's sessions are
//!    ended first. A start the worker refuses is stuck (and says a session may exist when an
//!    earlier try may have gone out); a machine that cannot be reached is tried again next
//!    pass. `session_launched` (with `resumed_from` the run and the branch, the run's base) is
//!    written after, and the status comment names the machine and the session. A machine
//!    unreachable for 15 minutes before that is given up (`feedback-machine-given-up`) and
//!    placement picks another. A round that is under way and whose issue was closed (or whose
//!    own merge closed it) ends the run and ends the sessions of its workspace; one whose pull
//!    request was merged or closed, its issue left open, is `Ended` the same way: its pull
//!    request is read on each pass the round is set up, since `stop::reconcile` leaves the run
//!    to this step until the round's session is recorded.
//! 7. **The first message again.** A session idle with no prompt a pass later has the first
//!    message asked for again by count (`feedback-resending <n> 0`), which the worker types only
//!    when its count has not risen, as `start`'s and `resume`'s resends are.
//!
//! What the pass (task 30) must do with this step, keyed on [`round_pending`] (the newest
//! `feedback_relaunching` has no `session_launched` after it, and the run is not finished) and
//! [`round_owns`] (the round is decided, the run is not finished, and the round is pending or
//! its own session is the newest launch):
//!
//! - Call [`advance`] for a run in `pr-open`, and for a run for which [`round_owns`] holds,
//!   every pass, with the `slots` and the `reserved` of the pass, after the claims' placement
//!   and before they take the slots left. That covers a run in `building` whose newest
//!   `session_launched` is the round's and shows no turn yet (the first message resent, step
//!   7). `Seen` clears a decision at a `state_changed` and the round writes its decision again
//!   after its move, so a pass cut between the two leaves a run whose `pending_relaunch` is
//!   `None` and for which [`round_pending`] still holds; [`advance`] carries the round on from
//!   the ledger's own record of it (its `Round`), not from `Seen`.
//! - Never call `start::advance` for a run while [`round_owns`] holds: its resend would type
//!   the build's launch words into the round's session, and the round has its own resend
//!   (step 7).
//! - Not call `building::advance`, `resume::advance` or `gating::advance` for a run while
//!   [`round_pending`] holds. `building` and `resume` skip a run only on `pending_relaunch`
//!   today, which is `None` in that window: they would take the build's old, ended session for
//!   an interruption. It is the pass's routing that closes the window. `gating` would read the
//!   old, ended session; it is for a run `building::advance` said `ReadyForGate` for. Once the
//!   round's session shows a turn, `building::advance` follows it as any building session, and
//!   `gating` takes a run `building` said is ready, as it does today: its pull request is
//!   gated again.
//! - Call `stop::reconcile` before this step: a merged pull request or a closed issue ends the
//!   run there, and what both write is idempotent through the ledger. It judges nothing while
//!   [`round_pending`] holds, and it leaves a stuck path of the text codes begun here to this
//!   step, as it leaves every stuck path of a run still in `pr-open` (the read's changed text
//!   or refused branch, cut before its move to `stuck`): this step finishes those.
//! - Call [`forward`] for a run in `building` every pass, before or after `building::advance`
//!   (it holds back while the session's newest turn is unread). It sends at most one message
//!   per run per pass. When `building::advance` says the run is ready for its gate, call it
//!   before the gate is asked for, and ask for none while [`ForwardStep::holds_the_gate`].
//!
//! [`forward`] ports the runner's `forward` (`src/runner/building.ts`) with `forward.test.ts`:
//! each new instructor comment on the issue and each edit of its body goes into the building
//! run's session once, in order, and is recorded; a send the worker refuses for good
//! (`BodyWithoutPath`, `SecretsUnreadable`) is dropped, and the issue is told once, in fixed
//! words ([`messages::dropped_comment`], [`messages::REFUSED_BODY_EDIT`]); a comment the
//! activity read drops (edited by someone who is not an instructor, or an edit history that
//! cannot be judged) is reported once. The send is the shared `send_once` through
//! `apply_actions`: `send-intent`, `send-refused` and `send-typed` steps under the key
//! `forward-comment <id>` or `forward-body-edit <step>`, the prompt count the session's turn
//! shows, then `comment_forwarded` or `body-edit-forwarded <edited_at>`. A run is skipped (no
//! read, no write) when it is finished, has a relaunch, an interruption or a rate limit decided,
//! has no session or no events, is not `building` (a gate asked for or passed, a stop asked for,
//! a stuck path or questions posted, begun or done), or has a gate failure being sent into its
//! session. A closed issue abandons the run, unless the run's own merge closed it.
//! What is written while the session works goes in before the pull request it reports is gated:
//! the send or the gate, never both. The send takes the report back from its `send-intent` on, so
//! the run waits for the next result line; one refused for good leaves the report, and a cut one
//! is settled in a pass of its own. What cannot be sent holds no gate back, nor does a session that
//! has ended or been away for [`UNREACHABLE_FOR`](super::progress::UNREACHABLE_FOR). Once the gate
//! is asked for nothing is sent: what comes then goes in after a failure is sent back, or else is
//! read in `pr-open`, from the report or an earlier `comments-unread-from <ms>`. The activity is
//! asked for from the run's first line in whole seconds, not a cursor. A read that found nothing
//! new is kept until the issue's `updatedAt` in the snapshot moves or [`super::RUN_READS_BACKSTOP`]
//! passes. A reported pull request whose issue has not moved since that first line is not read for.
//!
//! One message goes in per pass. The worker types a message only when the session is idle and
//! its count of prompts is the one it is sent under, and the count is read from a fleet view
//! that shows a typed message a pass later, so a second send in the pass would be refused. What
//! is left goes in the next pass. Nothing is typed (and nothing written for it) while the
//! session is not idle, shows no turn to count by, has not taken its first message (turn 0 with
//! no prompt: the launch's or a round's, which its own resend sends by count, so a message typed
//! first would take its place), has a question waiting, or has a newest turn `building` has not
//! read yet: a message typed then would start a turn that hides the unread one, and a turn is
//! acted on once. The pass shows that as [`ForwardStep::held_back`].
//! `forward` can be called before or after `building::advance` for that reason. The text of
//! what is sent is a body file named by a fixed line ([`FORWARD_COMMENT_LINE`],
//! [`FORWARD_BODY_LINE`]), since a typed line is one short line.
//!
//! The three budgets start again for the round because of what the round writes:
//!
//! - `minutes`: `Seen::worked_ms` is zeroed at a `state_changed` from `pr-open` to `building`,
//!   and the stint runs from it, so `building::time_limit` counts from the round.
//! - `gate_retries`: `gating` reads a round as beginning at each `state_changed` to `building`
//!   (its `Log::read`), so its first gate has the whole budget.
//! - `interruption_resumes`: `resume::decide` counts against the cap only the
//!   `session_interrupted` lines after the newest `feedback_relaunching`, which the round
//!   writes, so a run that used its resumes before `pr-open` is resumed on the first
//!   interruption of the round's session. The `-r<k>` names keep counting across the whole run,
//!   so no name is reused. Nothing else is written for it here: a `session_interrupted` or
//!   `session_rate_limited` line written by this step would be read as an owed resume, a
//!   relaunch or a rate limit, which `resume` and `building` skip a run for.
//!
//! Where it differs from the runner:
//!
//! - The runner launched the new session first and committed the label after; Foundry commits
//!   the label first (above), so the slot is held from the pass the round starts.
//! - The runner's relaunch was a `relaunchSession` of T3 (a thread launched under a command id,
//!   a worktree path, host and cloud messages); Foundry makes a workspace and starts a session
//!   in it, as `resume` does, and the runner's command id has become the workspace name and
//!   the recorded steps. A refused start names `foundry:<run>:feedback-<n>` where the runner
//!   named its launch command id.
//! - The runner kept the time of the last read and of the last clean read in a file under the
//!   data dir; Foundry has no such directory, so each read is a ledger step, on the
//!   sleep-counting clock under the lease generation.
//! - The old session is not stopped here: the gate ended it and archived its workspace at
//!   `pr-open` (the runner's `worktree_removed` has no counterpart). A workspace that still
//!   shows is archived by force before the round's is made.
//! - A pull request from a fork is not refused here, as the runner did not refuse it.
//!
//! Runner cases of `feedback.test.ts` that have no Rust test of the same name, each with its
//! reason. The cases not listed are ported under their names, or under the name noted.
//!
//! `feedback: the window`:
//! - `a failed regate does not move the start of the feedback window`: no re-gate; the case
//!   `the_window_starts_at_the_pull_request_report_that_came_before_the_gate_pass` pins it.
//!
//! `feedback: the step`:
//! - `a run that reached pr-open before a pass removed worktrees has its old session stopped
//!   before the relaunch`: the gate ends the session and archives the workspace at `pr-open`;
//!   a workspace that still shows is the case `a_run_that_reached_pr_open_with_its_build_workspace_still_showing_has_it_archived_before_the_relaunch`.
//! - `a time of the last read that cannot be written does not stop the read` and `a feedback
//!   directory nobody can write does not stop the read`: no file; a ledger step that cannot be
//!   written is an error, as every step's is.
//! - `the time of a new read keeps the clean time on the next line`: each read is a step of its
//!   own; the case is `the_time_of_a_new_read_keeps_the_clean_time_of_the_read_before`.
//! - `a relaunch names the login its host resolves to: the host's key, or a repo's override`,
//!   `a relaunch sends the cloud message, with the same resume and feedback, and no login
//!   check`: T3's host and cloud launch messages; a session starts as the project's login.
//! - `a crash after the decision sends the launch again under the same command id`: the case is
//!   `a_crash_after_the_decision_starts_the_session_once`.
//! - `regate leaves a pending feedback relaunch to the feedback step` and `regate leaves a
//!   feedback relaunch whose session is recorded to the feedback step`: there is no `regate`;
//!   what they protect (nothing else acts on a round being set up) is
//!   `building_and_resume_leave_a_round_being_set_up_alone`.
//! - `a feedback relaunch that is not finished is never read as unchanged by the pass`: the
//!   runner's `lastPass`; the gate's pass of a run in `building` is not read.
//! - `a refused launch goes stuck and says the feedback command id` and `a refused resend says
//!   a session may exist under the feedback command id`: the cases are `a_refused_start_goes_stuck_without_saying_a_session_may_exist`
//!   and `a_refused_second_start_says_a_session_may_exist_under_the_feedback_name`.
//! - `a run of another repo is an error and nothing is touched`: the case is
//!   `a_run_of_another_repo_is_left_alone_and_nothing_is_touched` (a run id names its repo).
//! - `a re-gate relaunch with no session recorded is left to the gate`: the runner's regate.
//! - `a conflict after a pass and a feedback relaunch gets the full send-back budget`: the
//!   gate's own cases (`review_a_round_has_its_own_budget`); here
//!   `a_round_is_a_return_to_building_after_pr_open_which_is_where_the_gate_starts_its_budget_again`.
//! - `the time limit counts from the relaunch`: the runner's within-the-limit at 89 minutes and
//!   stuck at 91 is a call of `building::time_limit`, which reads the wall clock, and
//!   `time_limit_at`, which takes the time as an argument, is private to `building.rs`, not
//!   this step's file; a test ledger is stamped from a fixed start, so no call can say a run is
//!   within its limit. The part that is this step's is
//!   `the_stint_the_time_limit_measures_starts_at_the_move_to_building`: the worked time and
//!   the stint's start (`Seen::worked_ms`, `Seen::working_since`) that `time_limit` reads.
//! - `forward does not send an issue comment again that went as feedback`: ported with `forward`.
//! - `feedback: a run whose launch recorded a base other than the project's`: the case is
//!   `relaunches_on_a_run_base_and_records_it`; the gate's read of that base's tip is the gate's.

//!
//! Runner cases of `forward.test.ts` that have no Rust test of the same name, each with its
//! reason. The cases not listed are ported under their names, or under the name noted.
//!
//! `forward: the actions` (`send a forwarded comment and then record it`, `cannot forward a
//! comment with no thread or message`, `send a forwarded body edit and then record its step`,
//! `cannot forward a body edit with no thread or step`): `apply_actions` is task 22's and is
//! tested in `runs/mod.rs` (`a_forward_goes_to_the_session_and_is_recorded`,
//! `a_forward_without_its_payload_is_an_invalid_transition`).
//!
//! `forward: guards and failures`:
//! - `on a run with no file is a ledger error`: a run's events are a read of the store, and a
//!   run with none is one Foundry never ran; the case is `on_a_run_with_no_events_is_skipped_as_having_no_session`.
//! - `a failed send (transport) stops the call, and the rest is sent in order under the same
//!   ids`: ported under that name with the count a send is guarded by in place of a command id.
//!
//! `forward: waiting for the run a message starts` (every case): the runner's wait markers
//! (`forward-wait <k>`, `forward-wait-cancelled`) and T3's run ordinals and thread status make
//! the gate wait for the run a forwarded message starts in an idle thread. Foundry has no run
//! ordinals; a session that is working takes no message, a typed message is known by the count
//! of prompts, and the gate reads the session's state and turn. What the cases protect (a
//! message is never typed into an idle session over a turn nobody read) is
//! `a_newest_turn_that_building_has_not_read_is_read_first`, `a_session_at_work_holds_what_is_to_be_sent_back_and_writes_nothing`
//! and `a_session_the_fleet_shows_no_turn_for_is_waited_for`; `a thread that no longer exists
//! skips the call and sends nothing` is ported under its name (the fleet shows no such session)
//! and `an archived thread counts as one T3 no longer has` has no counterpart.
//!
//! `forward: a send T3 refuses`: the cases about a wait marker that a refusal cancels, keeps or
//! leaves after a crash (`a refused comment followed by a sendable edit sends the edit and
//! keeps the wait`, `a call whose every send was refused holds no gate and leaves no wait`,
//! `a refused send under a marker another message used keeps the wait`, `a marker whose refusal
//! was recorded before a crash is cancelled on the next call`, `a marker whose refusal was
//! recorded is cancelled when its comment has since gone`, `a recorded refusal is cancelled
//! before the issue hears its comment was dropped`, `a marker with a send whose outcome was
//! never recorded keeps the wait`, `a refusal of another comment does not close a send a crash
//! left open`, `a send lost to a transport failure and refused when sent again is cancelled`,
//! `a send a crash left without an outcome and refused when sent again is cancelled`, `the
//! marker and the refusal of a send name its command id in their cause` and `a send lost to a
//! transport failure that goes in when sent again waits for its run`): there are no markers. A refusal is `send-refused <key>` of
//! `send_once`; the cases that port without a marker are
//! `a_refused_comment_followed_by_a_sendable_edit_sends_the_edit` and
//! `a_call_whose_every_send_was_refused_sends_nothing_and_tells_the_issue_of_each`.

use foundry_proto::factory::{IssueKey, RunEvent, RunId, RunQueue, RunQueueState};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;
use foundry_proto::state::SessionState;
use serde::Deserialize;

use super::base_merge::Needed;
use super::director_says;
use super::progress::{
    Fixes, Live, Seen, feedback_name, live_workspaces, parse_machine, pending_relaunch,
    read_progress, step_text, text_stop,
};
use super::resume::BRANCH_REFUSED;
use super::resumed::lost_for_long;
use super::round::{
    self, NoApproval, Records, RoundLaunch, RoundStep, agent_of, archive_old, decision_detail,
    note_step, stuck_step,
};
use super::start::FIRST_PROMPT_COUNT;
use super::stuck::StuckCode;
use super::{
    ActionPayload, Closing, Forward, ForwardPayload, Progress, RunContext, RunError, Stop, abandon,
    apply_actions, closed_issue, end_own_merge, end_run, finish_decision, go_stuck,
    moved_on_by_closing, pending_forward, progress_from, recorded_decision, recorded_reason,
    session_id, settle_send, workspace_id,
};
use crate::factory::director_records::{SAID_ID, Said};
use crate::factory::github::read::{
    Activity, BodyEdit, Comment, DropReason, FINDING_MARKER, Feedback as Item,
    FeedbackKind as ItemKind, InlineComment as ItemInline, PullRequest, is_safe_branch_name,
};
use crate::factory::github::{OtherKind, TrackerError};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Cause, CauseStep, Event, names};
use crate::factory::ledger::steps::{QueueSentBack, ReadResult, RoundKind, Step};
use crate::factory::lifecycle::{Event as LifecycleEvent, State, transition};
use crate::factory::messages::{self, CommentDropReason, LAUNCH_FAILED, Message};
use crate::factory::placing::{self, Reserved, Slots};
use crate::factory::queue::history;
use crate::factory::worker::{Guard, Target};
use crate::placement::Work;
use crate::sessions::factory::{BODY_PATH, SendRefused};

/// Why a round that has feedback does not start when every run slot is held.
pub const NO_SLOT: &str = "no run slot is free";
/// Why a round does not start when placement gives no reason of its own.
pub const NO_MACHINE: &str = "no machine can take the round";

pub(in crate::factory::runs) const CONFLICTS_ITEM: &str = "resolve-conflicts";

const FIX_CHECKS: &str = "fix-checks";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictsAsk {
    Recorded,
    Already,
    NotWaiting,
}

pub fn ask_to_resolve_conflicts(
    ledger: &Ledger,
    guard: &dyn Guard,
    run: &RunId,
    by: CauseStep,
) -> Result<ConflictsAsk, RunError> {
    ask_for_a_round(ledger, guard, run, by, None)
}

pub fn ask_to_fix_checks(
    ledger: &Ledger,
    guard: &dyn Guard,
    run: &RunId,
    by: CauseStep,
    head: &str,
    names: &str,
) -> Result<ConflictsAsk, RunError> {
    let sent_back = Step::QueueSentBack {
        head: head.to_owned(),
        why: QueueSentBack::Checks {
            names: names.to_owned(),
            run: None,
        },
    };
    ask_for_a_round(ledger, guard, run, by, Some(&sent_back))
}

fn ask_for_a_round(
    ledger: &Ledger,
    guard: &dyn Guard,
    run: &RunId,
    by: CauseStep,
    sent_back: Option<&Step>,
) -> Result<ConflictsAsk, RunError> {
    let events = ledger.read(run)?;
    if events.is_empty() {
        return Ok(ConflictsAsk::NotWaiting);
    }
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(ConflictsAsk::NotWaiting);
    }
    let under_way = Round::read(&events).is_some_and(|round| {
        round.items.iter().any(|item| item == CONFLICTS_ITEM)
            && (round_pending(&events) || seen.state == Some(State::Building))
    });
    let takes_over = (sent_back.is_some() || by == CauseStep::Operator) && waits_unasked(&events);
    if under_way || (conflicts_pending(&events) && !takes_over) {
        return Ok(ConflictsAsk::Already);
    }
    if feedback_window(&seen).is_none() {
        return Ok(ConflictsAsk::NotWaiting);
    }
    if let Some(step) = sent_back.filter(|_| why_asked(&events).is_none()) {
        guard.check()?;
        ledger.write(
            run,
            &Event::StepChanged {
                step: step.to_string(),
            },
            &Cause::new(by, FIX_CHECKS),
        )?;
    }
    guard.check()?;
    ledger.write(
        run,
        &Event::StepChanged {
            step: Step::ConflictsAsked.to_string(),
        },
        &Cause::new(by, CONFLICTS_ITEM),
    )?;
    Ok(ConflictsAsk::Recorded)
}

pub fn conflicts_decided(events: &[RunEvent]) -> Option<usize> {
    events.iter().rposition(|event| {
        event.event == names::FEEDBACK_RELAUNCHING
            && matches!(
                Event::from_parts(&event.event, &event.data),
                Some(Event::FeedbackRelaunching { items, .. })
                    if items.iter().any(|item| item == CONFLICTS_ITEM)
            )
    })
}

fn conflicts_round(
    ctx: &RunContext<'_>,
    events: &[RunEvent],
    round: &Round,
    pull: &PullRequest,
    base: &str,
) -> Result<Option<Step>, RunError> {
    if round.items != [CONFLICTS_ITEM]
        || pull.base_ref != base
        || matches!(why_asked(events), Some((_, QueueSentBack::Checks { .. })))
    {
        return Ok(None);
    }
    match ctx.tracker()?.branch_tip(ctx.repo(), base) {
        Ok(tip) => Ok(Some(Step::ConflictsRound {
            n: round.n,
            head: pull.head_sha.to_lowercase(),
            base: tip.to_lowercase(),
        })),
        Err(TrackerError::NotFound { .. }) => Ok(None),
        Err(fault) => Err(fault.into()),
    }
}

fn why_asked(events: &[RunEvent]) -> Option<(String, QueueSentBack)> {
    let since = conflicts_decided(events).map_or(0, |decided| decided + 1);
    events[since..]
        .iter()
        .rev()
        .find_map(|event| match Step::parse(&step_text(event)?) {
            Step::QueueSentBack { head, why } => Some((head, why)),
            _ => None,
        })
}

pub(in crate::factory) fn checks_rounds_unasked(events: &[RunEvent]) -> u64 {
    let sent_back = events.iter().filter(|event| {
        cause_step(event) == Some(CauseStep::Pass)
            && matches!(
                step_text(event).map(|text| Step::parse(&text)),
                Some(Step::QueueSentBack {
                    why: QueueSentBack::Checks { .. },
                    ..
                })
            )
    });
    sent_back.count() as u64
}

pub(in crate::factory) fn sent_back_unasked(events: &[RunEvent]) -> bool {
    why_asked(events).is_some() && !conflicts_pending(events)
}

fn conflicts_pending(events: &[RunEvent]) -> bool {
    let asked = events.iter().rposition(|event| {
        step_text(event).is_some_and(|text| Step::parse(&text) == Step::ConflictsAsked)
    });
    let decided = conflicts_decided(events);
    match (asked, decided) {
        (Some(asked), Some(decided)) => asked > decided,
        (asked, None) => asked.is_some(),
        (None, Some(_)) => false,
    }
}

fn waits_unasked(events: &[RunEvent]) -> bool {
    let since = conflicts_decided(events).map_or(0, |decided| decided + 1);
    let mut asks = events[since..]
        .iter()
        .filter(|event| {
            step_text(event).is_some_and(|text| Step::parse(&text) == Step::ConflictsAsked)
        })
        .peekable();
    asks.peek().is_some()
        && asks.all(|ask| cause_step(ask) == Some(CauseStep::Pass))
        && why_asked(events).is_none()
}

fn cause_step(event: &RunEvent) -> Option<CauseStep> {
    CauseStep::deserialize(event.cause.as_ref()?.get("step")?).ok()
}

pub(in crate::factory) fn resolves_unasked(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> bool {
    let project = &ctx.settings.project;
    let reads = ctx.reads();
    reads.should_auto_resolve(run)
        && !project.paused
        && !ctx.settings.fleet.paused
        && (project.merge_queue.is_off()
            || reads.queue.judged_under(ctx.ledger.generation())
                && history::read(events).now.joined.is_none()
                && super::gating::gate_pass(events, ctx.config).is_some_and(|pass| {
                    reads
                        .queue
                        .shown(run)
                        .is_some_and(|card| card.head == pass.head && outside_the_queue(card))
                }))
}

fn outside_the_queue(card: &RunQueue) -> bool {
    match card.state {
        RunQueueState::Out | RunQueueState::Person => true,
        RunQueueState::Testing | RunQueueState::Waiting | RunQueueState::Unknown => false,
    }
}

fn regating(seen: &Seen) -> bool {
    seen.regating
        || seen
            .relaunch
            .as_ref()
            .is_some_and(|relaunch| matches!(relaunch.fixes, Fixes::Regate { .. }))
}

fn feedback_window(seen: &Seen) -> Option<(u64, u64)> {
    let waiting = seen.thread_id.is_some()
        && seen.last_pr.is_some()
        && seen.stuck.is_none()
        && seen.stuck_stop.is_none()
        && seen.state == Some(State::PrOpen)
        && !regating(seen);
    waiting.then_some((seen.pr_open_since?, seen.pr_open_reached_ms?))
}

/// How far before the start of the last clean read the next read pages back. GitHub's clock can
/// differ from ours and a read can lag behind a write, so a review submitted just before that
/// start may not have been there to read.
const CLEAN_READ_MARGIN_MS: u64 = 60_000;

/// What a pass of [`advance`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedbackStep {
    /// Nothing to do: the run is not waiting in `pr-open` (finished, stuck, stopped, no session
    /// or pull request, a re-gate under way), no read is due, or no instructor wrote anything
    /// new. Nothing was written or asked of a worker.
    None,
    /// New feedback is waiting and no round can start now: no run slot is free, or placement
    /// has no machine. Nothing was written, and the issue stays `pr-open`.
    Waiting { reason: String },
    /// The round was decided: the decision is recorded, the label is `building` and the
    /// earlier workspace's archive was asked for if one shows.
    Decided { round: u32, pr: u64, items: usize },
    /// A round under way waits for something.
    Preparing(Wait),
    /// The round's session runs.
    Started { round: u32, session: SessionId },
    /// The first message was asked for again by count.
    Resent { session: SessionId },
    /// The run went stuck; `reason` is as the ledger records it.
    Stuck { reason: String },
    /// The pull request was merged or closed: the run ended.
    Ended,
    /// A person closed the issue: the run ended.
    Abandoned,
}

/// What a round under way waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The earlier workspace still shows.
    Archive,
    /// The create was answered and the fleet does not show the record yet, or a machine was
    /// given up on and another recorded.
    Workspace,
    /// The setup terminal runs, or its exit is not known.
    Setup,
}

/// What a pass of [`forward`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardStep {
    /// How many comments went into the session this pass.
    pub comments: usize,
    /// Whether the edited issue body went into the session this pass.
    pub body_edit: bool,
    /// Why the run was left alone, with nothing read, sent or written.
    pub skipped: Option<Skip>,
    /// What there was to send could not be typed now: the session is working or its newest turn
    /// is not read yet. Nothing was written for it.
    pub held_back: bool,
}

impl ForwardStep {
    pub fn holds_the_gate(&self) -> bool {
        self.comments > 0
            || self.body_edit
            || self.held_back
            || matches!(self.skipped, Some(Skip::Abandoned | Skip::SendSettled))
    }
}

/// Why [`forward`] left a run alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// The run is of another repo.
    OtherRepo,
    Finished,
    /// A relaunch, an interruption or a rate limit is decided: another step carries it out.
    Relaunching,
    /// The run has no events, or no session recorded.
    NoSession,
    /// The run is not building, or a stop, a stuck path, questions or a gate pass are recorded.
    NotBuilding,
    /// A gate failure was being sent into the session.
    GateSendPending,
    SendSettled,
    /// A person closed the issue: the run is ended.
    Abandoned,
    /// The run's own merged pull request closed the issue.
    PrMerged,
    /// The fleet shows no such session.
    SessionGone,
}

fn comment_floor(events: &[RunEvent]) -> Option<String> {
    let at = events
        .iter()
        .rev()
        .find(|event| event.event == names::COMMENT_FLOOR)?
        .data
        .get("at")?
        .as_str()?;
    let second = at.get(..19)?;
    Some(format!("{second}Z"))
}

/// The line of a forwarded instructor comment: the text is in the file it names.
pub const FORWARD_COMMENT_LINE: &str = "The factory forwards an instructor's comment. Read {body}";
pub const FORWARD_DIRECTOR_LINE: &str =
    "The factory forwards a comment the Director wrote for a person. Read {body}";
/// The line of a forwarded edit of the issue body: the text is in the file it names.
pub const FORWARD_BODY_LINE: &str = "The factory forwards an edit of the issue body. Read {body}";

/// The instructors' new comments and body edit sent to a building run's session. See the
/// module's words.
pub fn forward(ctx: &RunContext<'_>, run: &RunId) -> Result<ForwardStep, RunError> {
    let skip = |why| {
        Ok(ForwardStep {
            comments: 0,
            body_edit: false,
            skipped: Some(why),
            held_back: false,
        })
    };
    if !run.repo().eq_ignore_ascii_case(ctx.repo()) {
        return skip(Skip::OtherRepo);
    }
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return skip(Skip::Finished);
    }
    let decided = seen.interruption.as_ref().is_some_and(|interruption| {
        interruption.relaunch || interruption.rate_limited || !interruption.sent
    }) || pending_relaunch(&seen).is_some();
    if decided {
        return skip(Skip::Relaunching);
    }
    let (Some(thread), Some(first)) = (seen.thread_id.clone(), events.first()) else {
        return skip(Skip::NoSession);
    };
    // `state_changed` is the commit marker, so a stuck decision or posted questions without it
    // are a transition that was cut short. A recorded gate pass is not interrupted.
    if seen.state != Some(State::Building)
        || seen.pass.is_some()
        || seen.stuck.is_some()
        || seen.stuck_stop.is_some()
        || seen.stop_requested
        || seen.questions_posted
    {
        return skip(Skip::NotBuilding);
    }
    let mut seen = seen;
    let mut pending = pending_forward(&seen);
    let mut settled = false;
    if let Some(key) = &pending
        && (seen.owed_send().is_some() || seen.pr_reported || super::gating::gate_running(&events))
    {
        settle_send(
            ctx,
            run,
            CauseStep::Forward,
            &mut seen,
            session_id(&thread)?,
            key,
        )?;
        pending = None;
        settled = true;
    }
    // The gate infers that a send-back reached the session from what the session did after it,
    // so a message waits until the gate has sent the failure and recorded it.
    if seen.owed_send().is_some() {
        return skip(Skip::GateSendPending);
    }
    if seen.pr_reported && seen.gate_asked {
        return skip(Skip::NotBuilding);
    }
    // Only a run that would read the issue's activity asks whether the issue is closed. A run
    // whose own merge closed the issue gets nothing more sent.
    match closed_issue(ctx, run, &seen)?.0 {
        Closing::Open => {}
        Closing::PersonsMove => {
            abandon(ctx, run, &seen, CauseStep::Forward)?;
            return skip(Skip::Abandoned);
        }
        Closing::OwnMerge(_) => return skip(Skip::PrMerged),
    }
    if super::gating::gate_running(&events) {
        return skip(Skip::NotBuilding);
    }
    if settled {
        return skip(Skip::SendSettled);
    }
    let issue = run.issue();
    let watched = ctx.snapped(issue).map(|snapped| snapped.updated_at.clone());
    let now = ctx.clock.now();
    let done = |comments, body_edit, held_back| ForwardStep {
        comments,
        body_edit,
        skipped: None,
        held_back,
    };
    let since = comment_floor(&events)
        .unwrap_or_else(|| format!("{}Z", &crate::factory::ledger::format_ts(first.ms)[..19]));
    let last_seen = watched
        .as_deref()
        .filter(|at| is_utc_second(at) && *at > since.as_str())
        .unwrap_or(&since);
    let directors = director_says::unsent(ctx, run, &seen)?;
    if pending.is_none()
        && directors.is_empty()
        && let Some(updated_at) = &watched
        && ctx.reads().activity_holds(run, updated_at, now)
    {
        leave_unseen(ctx, run, &seen, last_seen)?;
        return Ok(done(0, false, false));
    }
    let unmoved_since_the_floor = watched
        .as_deref()
        .is_some_and(|at| is_utc_second(at) && at < since.as_str());
    if seen.pr_reported && pending.is_none() && directors.is_empty() && unmoved_since_the_floor {
        leave_unseen(ctx, run, &seen, last_seen)?;
        return Ok(done(0, false, false));
    }
    let activity =
        ctx.tracker()?
            .activity_since(ctx.repo(), issue, &since, &ctx.config.instructors)?;
    if let Some(edit) = &activity.body_edit
        && !is_utc_second(&edit.edited_at)
    {
        let shown: String = edit.edited_at.chars().take(40).collect();
        return Err(RunError::Tracker(TrackerError::Other {
            kind: OtherKind::Parse,
            message: format!(
                "`gh api graphql` returned unexpected output: expected the body edit time as YYYY-MM-DDTHH:MM:SSZ, got {shown:?}"
            ),
        }));
    }
    let (comments, body_edit) = unsent(&seen, &activity);
    let drops = unreported(&seen, &activity);
    let notices = |refused: Vec<Notice>| -> Vec<Notice> {
        refused
            .into_iter()
            .chain(drops.iter().map(|dropped| drop_notice(ctx, issue, dropped)))
            .collect()
    };
    // The comments in order, then the edit; but a message whose send may have been typed and is
    // not known typed goes first, since no other goes before it is known.
    let mut queue: Vec<Outgoing<'_>> = comments.iter().map(Outgoing::Comment).collect();
    queue.extend(directors.iter().map(Outgoing::Director));
    queue.extend(body_edit.as_ref().map(Outgoing::Edit));
    if let Some(key) = pending.take() {
        match queue.iter().position(|item| item.key() == key) {
            Some(at) => {
                let item = queue.remove(at);
                queue.insert(0, item);
                pending = Some(key);
            }
            None => {
                settle_send(
                    ctx,
                    run,
                    CauseStep::Forward,
                    &mut seen,
                    session_id(&thread)?,
                    &key,
                )?;
            }
        }
    }
    if queue.is_empty() {
        tell_issue(ctx, run, &notices(Vec::new()))?;
        if let Some(updated_at) = &watched {
            ctx.reads().keep_activity(run, updated_at, now);
        }
        return Ok(done(0, false, false));
    }
    let session = session_id(&thread)?;
    let Some(state) = ctx.view.session_state(session) else {
        leave_unread(ctx, run, &seen, &since)?;
        return skip(Skip::SessionGone);
    };
    if cannot_take_a_message(ctx, &seen, session) {
        tell_issue(ctx, run, &notices(Vec::new()))?;
        if seen.pr_reported && (state.is_ended() || lost_for_long(ctx, &seen)) {
            leave_unread(ctx, run, &seen, &since)?;
            return skip(Skip::SessionGone);
        }
        return Ok(done(0, false, true));
    }
    let mut at = progress_from(run, CauseStep::Forward, &seen, State::Building);
    let mut refused: Vec<Notice> = Vec::new();
    let (mut sent, mut edit_sent, mut held_back) = (0, false, false);
    for item in queue {
        let (actions, payload, cause) = match item {
            Outgoing::Comment(comment) => (
                transition(
                    State::Building,
                    &LifecycleEvent::InstructorCommented {
                        comment_id: comment.id.clone(),
                    },
                )?
                .1,
                ActionPayload {
                    forward: Some(ForwardPayload {
                        message: Message::new(
                            FORWARD_COMMENT_LINE.into(),
                            messages::comment_text(
                                ctx.repo(),
                                issue,
                                &comment.id,
                                &comment.author,
                                &comment.body,
                            ),
                        ),
                        step: None,
                    }),
                    ..ActionPayload::default()
                },
                Cause::new(CauseStep::Forward, "comment-forwarded"),
            ),
            Outgoing::Director(said) => (
                transition(
                    State::Building,
                    &LifecycleEvent::InstructorCommented {
                        comment_id: said.id.clone(),
                    },
                )?
                .1,
                ActionPayload {
                    forward: Some(ForwardPayload {
                        message: Message::new(
                            FORWARD_DIRECTOR_LINE.into(),
                            messages::directors_comment_text(ctx.repo(), issue, &said.text),
                        ),
                        step: None,
                    }),
                    ..ActionPayload::default()
                },
                Cause::new(CauseStep::Forward, "comment-forwarded"),
            ),
            Outgoing::Edit(edit) => (
                transition(State::Building, &LifecycleEvent::BodyEdited)?.1,
                ActionPayload {
                    forward: Some(ForwardPayload {
                        message: Message::new(
                            FORWARD_BODY_LINE.into(),
                            messages::body_edit_text(ctx.repo(), issue, &edit.editor, &edit.body),
                        ),
                        step: Some(Step::BodyEditForwarded {
                            edited_at: edit.edited_at.clone(),
                        }),
                    }),
                    ..ActionPayload::default()
                },
                Cause::new(CauseStep::Forward, "body-edit-forwarded"),
            ),
        };
        match send_outcome(apply_actions(
            ctx, issue, &mut at, &actions, &cause, &payload,
        ))? {
            Sent::Yes => {
                match item {
                    Outgoing::Comment(_) | Outgoing::Director(_) => sent = 1,
                    Outgoing::Edit(_) => edit_sent = true,
                }
                break;
            }
            Sent::Refused => {
                if pending.as_deref() == Some(item.key().as_str())
                    && settle_send(
                        ctx,
                        run,
                        CauseStep::Forward,
                        &mut at.seen,
                        session,
                        &item.key(),
                    )?
                {
                    continue;
                }
                refused.push(match item {
                    Outgoing::Comment(comment) => drop_notice(
                        ctx,
                        issue,
                        &Dropped {
                            id: comment.id.clone(),
                            reason: None,
                        },
                    ),
                    Outgoing::Director(said) => Notice {
                        body: messages::refused_directors_comment(ctx.repo(), issue),
                        step: Step::CommentDropped {
                            id: said.id.clone(),
                        },
                        reason: "comment-dropped",
                    },
                    Outgoing::Edit(edit) => Notice {
                        body: messages::REFUSED_BODY_EDIT.into(),
                        step: Step::BodyEditDropped {
                            edited_at: edit.edited_at.clone(),
                        },
                        reason: "body-edit-dropped",
                    },
                });
            }
            Sent::Later => {
                held_back = true;
                break;
            }
        }
    }
    // Last: telling the issue must not hold back what the session needs.
    tell_issue(ctx, run, &notices(refused))?;
    Ok(done(sent, edit_sent, held_back))
}

fn leave_unseen(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    last_seen: &str,
) -> Result<(), RunError> {
    let looked_ms = ctx.snapshot.as_deref().map(|snapshot| {
        let age = snapshot.age(ctx.clock.now()).as_millis();
        ctx.ledger
            .now_ms()
            .saturating_sub(u64::try_from(age).unwrap_or(u64::MAX))
    });
    if looked_ms >= seen.pr_reported_ms {
        return Ok(());
    }
    leave_unread(ctx, run, seen, last_seen)
}

fn leave_unread(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    from: &str,
) -> Result<(), RunError> {
    let (Some(reported), Some(from)) =
        (seen.pr_reported_ms, crate::factory::ledger::parse_ts(from))
    else {
        return Ok(());
    };
    if from < seen.comments_unread_from.unwrap_or(reported) {
        ctx.record(
            run,
            Event::StepChanged {
                step: Step::CommentsUnreadFrom { ms: from }.to_string(),
            },
            &Cause::new(CauseStep::Forward, "comments-unread"),
        )?;
    }
    Ok(())
}

/// A message that is to go into the session.
#[derive(Clone, Copy)]
enum Outgoing<'a> {
    Comment(&'a Comment),
    Director(&'a Said),
    Edit(&'a BodyEdit),
}

impl Outgoing<'_> {
    /// The key `send_once` knows the message by.
    fn key(&self) -> String {
        match self {
            Outgoing::Comment(comment) => Forward::Comment(comment.id.clone()).key(),
            Outgoing::Director(said) => Forward::Comment(said.id.clone()).key(),
            Outgoing::Edit(edit) => Forward::BodyEdit(edit.edited_at.clone()).key(),
        }
    }
}

/// What came of one try to send.
enum Sent {
    Yes,
    /// Refused for good: the same message is refused again.
    Refused,
    /// Not typed now, and nothing says it never will be: tried again next pass.
    Later,
}

/// A send's answer. A refusal that typed nothing and will be refused again is final; one that
/// says the session is not ready, or that a message sent before may have been typed, waits for
/// the next pass. Anything else, a send that may have been typed included, is an error.
fn send_outcome(result: Result<(), RunError>) -> Result<Sent, RunError> {
    match result {
        Ok(()) => Ok(Sent::Yes),
        Err(RunError::Send(SendRefused::BodyWithoutPath | SendRefused::SecretsUnreadable)) => {
            Ok(Sent::Refused)
        }
        Err(
            RunError::Send(
                SendRefused::NotIdle | SendRefused::CountRose { .. } | SendRefused::NoSuchSession,
            )
            | RunError::SendPending { .. }
            | RunError::NoPromptCount { .. },
        ) => Ok(Sent::Later),
        Err(error) => Err(error),
    }
}

/// Whether the session cannot be typed into now: it is not idle, it shows no turn to count
/// prompts by, it has not taken its first message (the launch's or a round's: a message typed
/// now would be its first prompt, and that message's resend would read the risen count as its
/// own), a question waits for a person, or its newest turn is not read yet (a message typed now
/// would start a turn that hides it, and `building` acts on a turn once).
fn cannot_take_a_message(ctx: &RunContext<'_>, seen: &Seen, session: SessionId) -> bool {
    if ctx.view.session_state(session) != Some(SessionState::Idle) {
        return true;
    }
    match ctx.view.session_turn(session) {
        None => true,
        Some(turn) => {
            turn.question
                || (turn.turn == 0 && turn.prompts == FIRST_PROMPT_COUNT)
                || (turn.turn > 0 && seen.turn_read.is_none_or(|read| turn.turn > read))
        }
    }
}

/// Whether `text` is a time as GitHub writes it: `YYYY-MM-DDTHH:MM:SSZ`.
fn is_utc_second(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}

/// What `forward` still has to send from one read of the instructors' activity: comments with
/// no `comment_forwarded` in the ledger, oldest first and each id once, and the body edit whose
/// time has no `body-edit-forwarded` step. What was already dropped or sent as feedback is
/// never sent later.
fn unsent(seen: &Seen, activity: &Activity) -> (Vec<Comment>, Option<BodyEdit>) {
    let mut told: std::collections::BTreeSet<&str> = seen
        .forwarded
        .iter()
        .chain(&seen.dropped)
        .map(String::as_str)
        .collect();
    let comments = activity
        .comments
        .iter()
        .filter(|comment| {
            // Nor one that went into the session as instructor feedback.
            if told.contains(comment.id.as_str())
                || seen
                    .feedback_sent
                    .contains(&issue_comment_feedback_id(&comment.id))
            {
                return false;
            }
            told.insert(comment.id.as_str());
            true
        })
        .cloned()
        .collect();
    let body_edit = activity
        .body_edit
        .clone()
        .filter(|edit| !seen.body_edits.contains(&edit.edited_at))
        .filter(|edit| {
            !seen
                .feedback_sent
                .contains(&issue_body_feedback_id(&edit.edited_at))
        });
    (comments, body_edit)
}

/// The dropped comments the issue was not told about yet, in the order read, each id once. A
/// comment already forwarded, or sent as instructor feedback, is left out: the session has the
/// instructor's own words, and a later edit by someone else changes nothing it holds.
fn unreported(seen: &Seen, activity: &Activity) -> Vec<Dropped> {
    let mut told: std::collections::BTreeSet<&str> =
        seen.dropped.iter().map(String::as_str).collect();
    activity
        .dropped
        .iter()
        .filter(|dropped| {
            if seen.forwarded.contains(&dropped.id)
                || seen
                    .feedback_sent
                    .contains(&issue_comment_feedback_id(&dropped.id))
                || told.contains(dropped.id.as_str())
            {
                return false;
            }
            told.insert(dropped.id.as_str());
            true
        })
        .map(|dropped| Dropped {
            id: dropped.id.clone(),
            reason: Some(dropped.reason),
        })
        .collect()
}

/// A comment of the factory's for the issue, and the step that records it was posted: the
/// comment first, the step after, so a crash between them posts it again (at-least-once).
struct Notice {
    body: String,
    step: Step,
    reason: &'static str,
}

/// A comment that was not forwarded, and why: `None` when the worker refused it.
struct Dropped {
    id: String,
    reason: Option<DropReason>,
}

fn drop_notice(ctx: &RunContext<'_>, issue: IssueKey, dropped: &Dropped) -> Notice {
    let reason = match dropped.reason {
        Some(DropReason::EditedByOther) => CommentDropReason::EditedByOther,
        Some(DropReason::Unverifiable) => CommentDropReason::Unverifiable,
        None => CommentDropReason::Refused,
    };
    Notice {
        body: messages::dropped_comment(ctx.repo(), issue, &dropped.id, reason),
        step: Step::CommentDropped {
            id: dropped.id.clone(),
        },
        reason: "comment-dropped",
    }
}

/// Posts each notice and records it. A failure stops the call and the rest is said on the next
/// one.
fn tell_issue(ctx: &RunContext<'_>, run: &RunId, notices: &[Notice]) -> Result<(), RunError> {
    for notice in notices {
        ctx.post_comment(run.issue(), &notice.body)?;
        note_step(ctx, run, RoundKind::Feedback, &notice.step, notice.reason)?;
    }
    Ok(())
}

/// The sleep-counting clock's reading, in milliseconds.
fn clock_ms(ctx: &RunContext<'_>) -> u64 {
    u64::try_from(ctx.clock.now().as_millis()).unwrap_or(u64::MAX)
}

/// One second before `ms`, as GitHub is asked for it: `YYYY-MM-DDTHH:MM:SSZ`.
fn second_before(ms: u64) -> String {
    let text = crate::factory::ledger::format_ts(ms.saturating_sub(1_000));
    format!("{}Z", &text[..19])
}

pub(super) const ISSUE_COMMENT_ID: &str = "issue-comment:";
const ISSUE_BODY_ID: &str = "issue-body:";

/// The id feedback on the issue carries, so that it cannot collide with a review's or a pull
/// request comment's.
pub(super) fn issue_comment_feedback_id(id: &str) -> String {
    format!("{ISSUE_COMMENT_ID}{id}")
}

fn issue_body_feedback_id(edited_at: &str) -> String {
    format!("{ISSUE_BODY_ID}{edited_at}")
}

// ----- what the ledger says of the reads -----

/// The reads of the feedback a ledger records.
#[derive(Debug, Default)]
struct ReadLog {
    /// The lease generation and clock reading of the newest read.
    last: Option<(u64, u64)>,
    /// The wall time (the event's) of the newest clean read.
    clean: Option<u64>,
    found: bool,
    owed: bool,
    left: bool,
    failures: u32,
    failed: bool,
}

const FIRST_BACKOFF: std::time::Duration = std::time::Duration::from_secs(60);

impl ReadLog {
    fn read(events: &[RunEvent]) -> Self {
        let mut log = ReadLog::default();
        for event in events {
            let names_some = |field: &str| {
                event.data[field]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
            };
            if event.event == names::FEEDBACK_RELAUNCHING {
                log.found = false;
                log.owed = false;
                log.failures = 0;
                log.failed = false;
                log.left = names_some("left");
                continue;
            }
            if event.event == names::FEEDBACK_LEFT {
                log.left = names_some("items");
                continue;
            }
            let Some(Step::FeedbackRead {
                generation,
                ms,
                result,
            }) = step_text(event).as_deref().map(Step::parse)
            else {
                continue;
            };
            log.last = Some((generation, ms));
            log.found = result == Some(ReadResult::Found);
            let failed_before = std::mem::replace(&mut log.failed, result.is_none());
            if log.failed {
                log.failures = log.failures.saturating_add(1);
            } else if !failed_before {
                log.failures = 0;
            }
            match result {
                Some(ReadResult::Found) => log.owed = true,
                Some(ReadResult::Clean) => {
                    log.owed = false;
                    log.left = false;
                    log.clean = Some(event.ms);
                }
                None => {}
            }
        }
        log
    }

    /// Whether the feedback is to be read now. A read of another generation (a takeover), or of
    /// a clock reading above this one (a clock that was reset), leaves it due, never later.
    fn due(&self, generation: u64, now: u64, seconds: u64) -> bool {
        super::time_waited(self.last, generation, now).is_none_or(|waited| {
            waited >= std::time::Duration::from_millis(seconds.saturating_mul(1000))
        })
    }

    fn backs_off(&self, generation: u64, now: u64) -> bool {
        let doubled = 2u32.saturating_pow(self.failures.saturating_sub(1));
        self.failed
            && super::time_waited(self.last, generation, now)
                .is_some_and(|waited| waited < FIRST_BACKOFF.saturating_mul(doubled))
    }
}

// ----- what the ledger says of a round -----

/// Whether a round is under way: the newest `feedback_relaunching` has no `session_launched`
/// after it, and the run is not finished. It holds from the first decision line to the round's
/// session, through the move to `building` and the second decision line, and so also in the
/// moment a pass cut between them leaves.
pub fn round_pending(events: &[RunEvent]) -> bool {
    launches_since_the_round(events) == Some(0)
}

/// Whether the newest round owns the run: it is decided, the run is not finished, and either
/// the round is pending ([`round_pending`]) or its own session is the newest launch (no
/// `session_launched` after it but the round's). A later launch, a resume's, ends it. While it
/// holds the build's launch words must never be sent again: `start::advance`'s resend would
/// type them into the round's session, which has its own resend.
pub fn round_owns(events: &[RunEvent]) -> bool {
    launches_since_the_round(events).is_some_and(|launches| launches <= 1)
}

/// The number of `session_launched` lines after the newest `feedback_relaunching`, or `None`
/// when the run is finished or has no round.
fn launches_since_the_round(events: &[RunEvent]) -> Option<usize> {
    if events.iter().any(|event| event.event == names::FINISHED) {
        return None;
    }
    let at = events
        .iter()
        .rposition(|event| event.event == names::FEEDBACK_RELAUNCHING)?;
    Some(
        events[at + 1..]
            .iter()
            .filter(|event| event.event == names::SESSION_LAUNCHED)
            .count(),
    )
}

/// What the ledger records of the newest round.
#[derive(Clone, Debug, Default)]
pub(super) struct Round {
    n: u32,
    branch: String,
    items: Vec<String>,
    left: Vec<String>,
    /// The body of the first message.
    message: String,
    target: Option<Target>,
    gave_up: Vec<MachineId>,
    /// The workspace the archive is of, as written: an id.
    archiving: Option<String>,
    archive_asked: bool,
    requested: bool,
    pub(super) workspace: Option<WorkspaceId>,
    sending: bool,
    /// The sessions launched since the decision.
    launches: usize,
}

impl Round {
    fn launched(&self) -> bool {
        self.launches > 0
    }

    pub(super) fn left_behind(&self, n: u32, owner: MachineId, id: WorkspaceId) -> bool {
        let may_be_used = match self.target {
            Some(Target::Machine(target)) => target == owner,
            Some(Target::Host(_)) => self.workspace.is_none(),
            None => false,
        };
        self.n == n && self.gave_up.contains(&owner) && self.workspace != Some(id) && !may_be_used
    }

    pub(super) fn read(events: &[RunEvent]) -> Option<Round> {
        let newest = events
            .iter()
            .rposition(|event| event.event == names::FEEDBACK_RELAUNCHING)?;
        let Some(Event::FeedbackRelaunching { .. }) =
            Event::from_parts(&events[newest].event, &events[newest].data)
        else {
            return None;
        };
        let (at, n, branch, items, left, message) = events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.event == names::FEEDBACK_RELAUNCHING)
            .filter_map(
                |(at, event)| match Event::from_parts(&event.event, &event.data) {
                    Some(Event::FeedbackRelaunching {
                        n,
                        branch,
                        items,
                        left,
                        message,
                    }) => Some((at, n, branch, items, left, message)),
                    _ => None,
                },
            )
            .reduce(|newest, next| if next.1 > newest.1 { next } else { newest })?;
        let mut round = Round {
            n,
            branch,
            items,
            left,
            message,
            ..Round::default()
        };
        for event in &events[at + 1..] {
            if event.event == names::SESSION_LAUNCHED {
                round.launches += 1;
                continue;
            }
            let Some(step) = step_text(event).as_deref().map(Step::parse) else {
                continue;
            };
            match step {
                Step::RoundArchiving {
                    kind: RoundKind::Feedback,
                    k,
                    workspace,
                } if k == n => round.archiving = Some(workspace.unwrap_or_default()),
                Step::RoundArchiveAsked {
                    kind: RoundKind::Feedback,
                    k,
                } if k == n => round.archive_asked = true,
                Step::RoundMachineGivenUp {
                    kind: RoundKind::Feedback,
                    k,
                    machine,
                } if k == n => {
                    round
                        .gave_up
                        .extend(machine.as_deref().and_then(parse_machine));
                    round.target = None;
                    round.requested = false;
                    round.workspace = None;
                    round.sending = false;
                }
                Step::RoundMachine {
                    kind: RoundKind::Feedback,
                    k,
                    machine,
                } if k == n => {
                    round.target = machine.and_then(|machine| machine.parse().ok());
                    round.requested = false;
                    round.workspace = None;
                    round.sending = false;
                }
                Step::RoundRequested {
                    kind: RoundKind::Feedback,
                    k,
                    ..
                } if k == n => round.requested = true,
                Step::RoundWorkspace {
                    kind: RoundKind::Feedback,
                    k,
                    workspace,
                } if k == n => {
                    round.workspace = workspace
                        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
                        .map(WorkspaceId);
                }
                Step::RoundSending {
                    kind: RoundKind::Feedback,
                    k,
                }
                | Step::RoundEndingSessions {
                    kind: RoundKind::Feedback,
                    k,
                } if k == n => round.sending = true,
                _ => {}
            }
        }
        Some(round)
    }
}

/// The run's build, resume or feedback workspace `id` the fleet shows, not archived: the run's
/// workspaces ([`live_workspaces`]) without the gate's (`-g<k>`), which is not one this step
/// archives.
fn live_workspace(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    id: WorkspaceId,
) -> Option<Live> {
    live_workspaces(ctx, run, events)
        .into_iter()
        .find(|live| live.id == id && !live.gate)
}

/// One pass of the feedback step over `run`. See the module's words.
pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
    reserved: &mut Reserved,
) -> Result<FeedbackStep, RunError> {
    if !run.repo().eq_ignore_ascii_case(ctx.repo()) {
        return Ok(FeedbackStep::None);
    }
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(FeedbackStep::None);
    }
    let (Some(_), Some(last)) = (&seen.thread_id, &seen.last_pr) else {
        return Ok(FeedbackStep::None);
    };
    let last = last.clone();
    let round = Round::read(&events);
    if let Some(step) = finish_stuck(ctx, run, &events, &seen, round.as_ref())? {
        return Ok(step);
    }
    // A stop asked for is the stop step's while the run is building, a round under way
    // included. The line of a run in `pr-open` is a stale one (`Seen` never clears it), and
    // the runner's feedback does not look at it either.
    if seen.stuck.is_some()
        || seen.stuck_stop.is_some()
        || (seen.stop_requested && seen.state == Some(State::Building))
        || seen.state == Some(State::Stuck)
    {
        return Ok(FeedbackStep::None);
    }
    if let Some(round) = &round {
        if !round.launched() {
            return launch_round(
                ctx, run, shared, slots, reserved, &events, &seen, round, &last,
            );
        }
        if round.launches == 1 && seen.state == Some(State::Building) {
            return resend_first(ctx, run, &seen, round, &last);
        }
    }
    let Some((since_ms, reached_ms)) = feedback_window(&seen) else {
        return Ok(FeedbackStep::None);
    };
    read_and_decide(
        ctx, run, shared, slots, reserved, &events, &seen, &last, since_ms, reached_ms,
    )
}

/// The read of the feedback, when it is due, and the round it starts.
#[allow(clippy::too_many_arguments)]
fn read_and_decide(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
    reserved: &mut Reserved,
    events: &[RunEvent],
    seen: &Seen,
    last: &super::progress::PullRequest,
    since_ms: u64,
    reached_ms: u64,
) -> Result<FeedbackStep, RunError> {
    let generation = ctx.held()?;
    let now = clock_ms(ctx);
    let log = ReadLog::read(events);
    let unasked = waits_unasked(events);
    let mut asked = conflicts_pending(events) && (!unasked || resolves_unasked(ctx, run, events));
    let due = log.due(generation, now, ctx.settings.fleet.feedback_seconds);
    let mut early = None;
    if !due {
        if !log.found && !asked {
            return Ok(FeedbackStep::None);
        }
        if log.backs_off(generation, now) {
            return Ok(FeedbackStep::None);
        }
        match room_to_start(ctx, seen, shared, slots, reserved) {
            Ok(target) => early = Some(target),
            Err(reason) => return Ok(FeedbackStep::Waiting { reason }),
        }
    }
    let failed = |error: RunError| {
        let _ = record_read(ctx, run, generation, now, None);
        error
    };
    let since = second_before(since_ms);
    let pr_since = second_before(reached_ms);
    let left_since = seen.feedback_left_since.unwrap_or(u64::MAX);
    let clean_floor = log.clean.unwrap_or(0).saturating_sub(CLEAN_READ_MARGIN_MS);
    let floor = second_before(reached_ms.min(left_since).max(clean_floor));
    let items = new_feedback(
        ctx,
        run,
        events,
        seen,
        last.pr,
        ReadWindow {
            since: &since,
            pr_since: &pr_since,
            left_since: seen.feedback_left_since.map(second_before),
            floor: &floor,
        },
    )
    .map_err(failed)?;
    let result = if items.is_empty() {
        ReadResult::Clean
    } else {
        ReadResult::Found
    };
    record_read(ctx, run, generation, now, Some(result))?;
    if items.is_empty() && !asked {
        return Ok(FeedbackStep::None);
    }
    let placed = match early.map_or_else(|| room_to_start(ctx, seen, shared, slots, reserved), Ok) {
        Ok(placed) => placed,
        Err(reason) => return Ok(FeedbackStep::Waiting { reason }),
    };

    let issue = run.issue();
    let pull = ctx
        .tracker()
        .and_then(|tracker| Ok(tracker.pull_request(ctx.repo(), last.pr)?))
        .map_err(failed)?;
    let mut at = progress_from(run, CauseStep::Forward, seen, State::PrOpen);
    // The build session ended at the gate and its workspace was archived.
    at.thread_id = None;
    at.worktree = None;
    let Some(pull) = pull.as_ref().filter(|pull| pull.open) else {
        end_run(ctx, &at, &last.url, pull.as_ref(), CauseStep::Forward).map_err(failed)?;
        return Ok(FeedbackStep::Ended);
    };
    let gated = seen.pass.as_ref().map(|pass| pass.sha.as_str());
    if asked && unasked && !super::stop::conflicts_unasked(pull, gated) {
        ctx.reads().read_pull_request_again(run);
        asked = false;
        if items.is_empty() {
            return Ok(FeedbackStep::None);
        }
    }
    let detail = ctx
        .tracker()
        .and_then(|tracker| Ok(tracker.issue(ctx.repo(), issue)?))
        .map_err(failed)?;
    if detail.closed {
        abandon(ctx, run, &seen.nothing_live(), CauseStep::Forward).map_err(failed)?;
        return Ok(FeedbackStep::Abandoned);
    }
    if let Some((code, reason)) = text_stop(ctx, issue, seen).map_err(failed)? {
        return stuck(ctx, run, &mut at, code, Stop::new(reason)).map_err(failed);
    }
    if !is_safe_branch_name(&pull.head_ref) || (asked && !is_safe_branch_name(&pull.base_ref)) {
        let stop = Stop {
            reason: LAUNCH_FAILED.into(),
            detail: Some(BRANCH_REFUSED.into()),
            ..Stop::default()
        };
        return stuck(ctx, run, &mut at, StuckCode::LaunchFailed, stop).map_err(failed);
    }
    let placed = match placed {
        Target::Host(_) => Ok(placed),
        Target::Machine(_) => place_round(ctx, seen, shared, reserved),
    };
    let Ok(target) = placed else {
        return Ok(FeedbackStep::Waiting {
            reason: NO_MACHINE.into(),
        });
    };
    slots.runs_free = slots.runs_free.saturating_sub(1);
    let n = seen.feedback_relaunches + 1;
    let mut converted: Vec<messages::Feedback> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    if asked {
        let (kind, body) = match why_asked(events) {
            Some((head, QueueSentBack::Checks { names, run })) => (
                messages::FeedbackKind::QueueChecks,
                messages::queue_checks_text(&pull.base_ref, &head, &names, run.as_deref()),
            ),
            Some((_, QueueSentBack::Conflict)) | None => (
                messages::FeedbackKind::Conflict,
                messages::resolve_conflicts_text(&pull.base_ref),
            ),
        };
        converted.push(messages::Feedback {
            author: "foundry".into(),
            kind,
            body,
            inline: vec![],
            inline_unread: 0,
            read_with: None,
        });
        ids.push(CONFLICTS_ITEM.into());
    }
    converted.extend(
        items
            .iter()
            .map(|item| to_message(ctx.repo(), issue, last.pr, item)),
    );
    ids.extend(items.iter().map(|item| item.id.clone()));
    let (first, shown) = messages::reviewed_feedback(
        ctx.repo(),
        issue,
        ctx.acting_login(seen),
        &pull.head_ref,
        &last.url,
        &converted,
        BODY_PATH,
        ctx.config.review_gate,
    );
    let left = ids.split_off(shown);
    let round = Round {
        n,
        branch: pull.head_ref.clone(),
        items: ids,
        left,
        message: first.body.unwrap_or_default(),
        ..Round::default()
    };
    let base = seen.base.as_deref().unwrap_or(&ctx.config.base);
    let from = conflicts_round(ctx, events, &round, pull, base).map_err(failed)?;
    if let Some(from) = from {
        note_step(ctx, run, RoundKind::Feedback, &from, "conflicts-round")?;
    }
    ctx.held()?;
    record_decision(ctx, run, &round)?;
    ctx.reads().forget_pull_request(run);
    note_step(
        ctx,
        run,
        RoundKind::Feedback,
        &Step::RoundMachine {
            kind: RoundKind::Feedback,
            k: n,
            machine: Some(target.to_string()),
        },
        "feedback-machine",
    )?;
    let round = Round {
        target: Some(target),
        ..round
    };
    decision_phase(ctx, run, events, seen, &round, last, &mut at)?;
    Ok(FeedbackStep::Decided {
        round: n,
        pr: last.pr,
        items: round.items.len(),
    })
}

/// Where a round could start now, or why it cannot: no run slot is free, or placement has no
/// machine for its session. Nothing is taken and nothing is reserved.
fn room_to_start(
    ctx: &RunContext<'_>,
    seen: &Seen,
    shared: &SharedSettings,
    slots: &Slots,
    reserved: &Reserved,
) -> Result<Target, String> {
    if slots.runs_free == 0 {
        return Err(NO_SLOT.into());
    }
    place_round(ctx, seen, shared, &mut reserved.counting())
        .map_err(|refused| waiting_reason(&refused.reasons))
}

fn place_round(
    ctx: &RunContext<'_>,
    seen: &Seen,
    shared: &SharedSettings,
    reserved: &mut Reserved<'_>,
) -> Result<Target, placing::Refused> {
    let Some(kind) = Target::claimed_host(seen.machine.as_deref()) else {
        let who = placing::For::project(&ctx.project.fleet_login, shared, ctx.project.id)
            .heard_in(ctx.project.id)
            .run_on(shared, agent_of(seen))
            .built_by(&seen.builder);
        return placing::place_claim(ctx.view, shared, who, reserved, &[], &[], Work::Other);
    };
    let refused = |why: String| placing::Refused {
        reasons: vec![why],
        ..placing::Refused::default()
    };
    if !ctx.view.online(Target::Host(kind)) {
        return Err(refused(format!("host {kind} does not answer")));
    }
    if let Some(why) = placing::host_start_out(ctx.view, ctx.ledger.me(), kind, &seen.builder) {
        return Err(refused(why));
    }
    let host = ctx.host().map_err(|error| refused(error.to_string()))?;
    host.map_or(Ok(()), |host| host.room(false))
        .map_err(refused)?;
    Ok(Target::Host(kind))
}

fn wait_for_a_machine(
    ctx: &RunContext<'_>,
    run: &RunId,
    refused: &placing::Refused,
) -> Result<FeedbackStep, RunError> {
    super::building::note_machine_wait(ctx, run, CauseStep::Forward, refused)?;
    Ok(FeedbackStep::Waiting {
        reason: waiting_reason(&refused.reasons),
    })
}

fn waiting_reason(reasons: &[String]) -> String {
    if reasons.is_empty() {
        NO_MACHINE.into()
    } else {
        reasons.join("; ")
    }
}

fn record_read(
    ctx: &RunContext<'_>,
    run: &RunId,
    generation: u64,
    now: u64,
    result: Option<ReadResult>,
) -> Result<(), RunError> {
    note_step(
        ctx,
        run,
        RoundKind::Feedback,
        &Step::FeedbackRead {
            generation,
            ms: now,
            result,
        },
        "feedback-read",
    )
}

struct ReadWindow<'a> {
    since: &'a str,
    pr_since: &'a str,
    left_since: Option<String>,
    floor: &'a str,
}

impl<'a> ReadWindow<'a> {
    fn from(&'a self, start: &'a str) -> &'a str {
        self.left_since
            .as_deref()
            .map_or(start, |left_since| left_since.min(start))
    }
}

pub(in crate::factory) fn waiting(events: &[RunEvent]) -> bool {
    let log = ReadLog::read(events);
    round_pending(events)
        || (conflicts_pending(events) && !waits_unasked(events))
        || log.owed
        || log.left
}

fn review_gate_comment_ids(events: &[RunEvent]) -> std::collections::BTreeSet<String> {
    events
        .iter()
        .filter_map(|event| match step_text(event).as_deref().map(Step::parse) {
            Some(Step::ReviewSaved { comment, .. }) => issuecomment_feedback_id(&comment),
            _ => None,
        })
        .collect()
}

fn issuecomment_feedback_id(url: &str) -> Option<String> {
    let (_, id) = url.rsplit_once("#issuecomment-")?;
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("pr-comment:{id}"))
}

fn is_review_gate_item(item: &Item) -> bool {
    match &item.kind {
        ItemKind::PrComment => item.body.starts_with(crate::factory::review::POSTED_MARKER),
        ItemKind::Review { state } if state == "COMMENTED" => {
            item.body.trim().is_empty()
                && !item.inline.is_empty()
                && item.inline_unread == 0
                && item
                    .inline
                    .iter()
                    .all(|inline| inline.body.starts_with(FINDING_MARKER))
        }
        ItemKind::Review { .. } | ItemKind::IssueComment | ItemKind::IssueBody => false,
    }
}

fn new_feedback(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    pr: u64,
    window: ReadWindow<'_>,
) -> Result<Vec<Item>, RunError> {
    let instructors = &ctx.config.instructors;
    let reviewed = ctx.tracker()?.pr_feedback(
        ctx.repo(),
        pr,
        window.from(window.pr_since),
        window.floor,
        instructors,
    )?;
    let activity = ctx.tracker()?.activity_since(
        ctx.repo(),
        run.issue(),
        window.from(window.since),
        instructors,
    )?;
    let wanted = |item: &Item, start: &str| {
        window.left_since.is_none()
            || item.created_at.as_str() > start
            || seen.feedback_left.contains(&item.id)
    };
    let review_gate_ids = review_gate_comment_ids(events);
    let from_pr = reviewed
        .into_iter()
        .filter(|item| !is_review_gate_item(item) && !review_gate_ids.contains(&item.id))
        .filter(|item| wanted(item, window.pr_since));
    let from_issue = activity.comments.into_iter().map(|comment| Item {
        id: issue_comment_feedback_id(&comment.id),
        author: comment.author,
        kind: ItemKind::IssueComment,
        created_at: comment.created_at,
        body: comment.body,
        inline: vec![],
        inline_unread: 0,
    });
    let from_body = activity.body_edit.into_iter().map(|edit| Item {
        id: issue_body_feedback_id(&edit.edited_at),
        author: edit.editor,
        kind: ItemKind::IssueBody,
        created_at: edit.edited_at,
        body: edit.body,
        inline: vec![],
        inline_unread: 0,
    });
    let mut items: Vec<Item> = Vec::new();
    let from_issue = from_issue
        .chain(from_body)
        .filter(|item| wanted(item, window.since));
    for item in from_pr.chain(from_issue) {
        if !is_settled(seen, &item.id) && !items.iter().any(|kept| kept.id == item.id) {
            items.push(item);
        }
    }
    // Stable, so items of the same second keep the order they were read in.
    items.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let directors = ctx.director.comments_on(ctx.repo(), run.issue())?;
    items.extend(
        directors
            .into_iter()
            .map(|said| Item {
                id: issue_comment_feedback_id(&said.id),
                author: DIRECTOR.to_owned(),
                kind: ItemKind::IssueComment,
                created_at: String::new(),
                body: said.text,
                inline: vec![],
                inline_unread: 0,
            })
            .filter(|item| !is_settled(seen, &item.id)),
    );
    Ok(items)
}

pub(super) fn left_for_the_next_run(seen: &Seen) -> Option<Event> {
    let undelivered = seen.feedback_undelivered.as_ref();
    let since_ms = undelivered
        .map(|round| round.since_ms)
        .or(seen.feedback_left_since)?;
    let decided = undelivered
        .into_iter()
        .flat_map(|round| &round.items)
        .filter(|id| *id != CONFLICTS_ITEM);
    let left = seen.feedback_left.iter().filter(|id| !is_settled(seen, id));
    let items: Vec<String> = decided.chain(left).cloned().collect();
    (!items.is_empty()).then_some(Event::FeedbackLeft { items, since_ms })
}

fn is_settled(seen: &Seen, id: &str) -> bool {
    if seen.feedback_sent.contains(id) {
        return true;
    }
    if let Some(comment) = id.strip_prefix(ISSUE_COMMENT_ID) {
        return seen.forwarded.contains(comment)
            || seen.dropped.contains(comment)
            || forward_may_have_typed(seen, &Forward::Comment(comment.into()));
    }
    id.strip_prefix(ISSUE_BODY_ID).is_some_and(|edited_at| {
        seen.body_edits.contains(edited_at)
            || forward_may_have_typed(seen, &Forward::BodyEdit(edited_at.into()))
    })
}

fn forward_may_have_typed(seen: &Seen, forward: &Forward) -> bool {
    seen.sends
        .get(&forward.key())
        .is_some_and(|sent| sent.typed || sent.may_have_typed())
}

const DIRECTOR: &str = "the factory's Director";

fn is_directors(id: &str) -> bool {
    id.strip_prefix(ISSUE_COMMENT_ID)
        .is_some_and(|comment| comment.starts_with(SAID_ID))
}

fn to_message(repo: &str, issue: IssueKey, pr: u64, item: &Item) -> messages::Feedback {
    let kind = match &item.kind {
        ItemKind::Review { state } => messages::FeedbackKind::Review {
            state: state.clone(),
        },
        ItemKind::PrComment => messages::FeedbackKind::PrComment,
        ItemKind::IssueComment if is_directors(&item.id) => {
            messages::FeedbackKind::DirectorsComment
        }
        ItemKind::IssueComment => messages::FeedbackKind::IssueComment,
        ItemKind::IssueBody => messages::FeedbackKind::IssueBody,
    };
    messages::Feedback {
        author: item.author.clone(),
        read_with: messages::feedback_command(repo, issue, pr, &kind, &item.id),
        kind,
        body: item.body.clone(),
        inline: item
            .inline
            .iter()
            .map(
                |ItemInline {
                     id,
                     path,
                     line,
                     body,
                 }| messages::InlineComment {
                    path: path.clone(),
                    line: *line,
                    body: body.clone(),
                    read_with: id.map(|id| messages::read_inline_comment(repo, id)),
                },
            )
            .collect(),
        inline_unread: usize::try_from(item.inline_unread).unwrap_or(usize::MAX),
    }
}

/// The decision of a round, as a `feedback_relaunching` line.
fn record_decision(ctx: &RunContext<'_>, run: &RunId, round: &Round) -> Result<(), RunError> {
    ctx.record(
        run,
        Event::FeedbackRelaunching {
            n: round.n,
            branch: round.branch.clone(),
            items: round.items.clone(),
            left: round.left.clone(),
            message: round.message.clone(),
        },
        &Cause::new(CauseStep::Forward, "instructor-feedback"),
    )
}

/// The run goes stuck under `code`, with `stop`.
fn stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    at: &mut Progress,
    code: StuckCode,
    stop: Stop,
) -> Result<FeedbackStep, RunError> {
    let reason = recorded_reason(&stop);
    Ok(stuck_step(
        go_stuck(ctx, run.issue(), at, code, stop, None)?,
        FeedbackStep::Stuck { reason },
        FeedbackStep::Abandoned,
        FeedbackStep::Ended,
    ))
}

/// A stuck path cut short while a round was being set up, begun here for a setup or a launch,
/// or begun here by the read of a run still in `pr-open` (a changed text or a refused branch,
/// which no other step finishes: `stop::reconcile` and `building` leave a `pr-open` run's stuck
/// path alone), finished from the ledger with the words it recorded.
fn finish_stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    round: Option<&Round>,
) -> Result<Option<FeedbackStep>, RunError> {
    let Some(decision) = recorded_decision(run, seen)? else {
        return Ok(None);
    };
    // Only this step goes stuck from `pr-open`; a round is moved to `building` before its
    // workspace is asked for.
    let read = seen.state == Some(State::PrOpen);
    let owned = round.is_some_and(|round| !round.launched())
        || decision.code == StuckCode::FeedbackSetupFailed
        || decision.code == StuckCode::FeedbackLaunchFailed
        || read;
    if !owned {
        return Ok(None);
    }
    let detail = decision_detail(events, decision.code.as_str());
    // A path begun from `pr-open` ends no session, as when it was begun: the build's ended at
    // the gate, and an earlier round's workspace is not this path's.
    let nothing_live;
    let from = if read {
        nothing_live = seen.nothing_live();
        &nothing_live
    } else {
        seen
    };
    let mut at = progress_from(run, CauseStep::Forward, from, State::Building);
    // A path cut after its move to `stuck` is finished with the one line it lacks: `go_stuck`
    // writes only `finished` for a run already there.
    match seen.state {
        Some(State::PrOpen) => at.state = State::PrOpen,
        Some(State::Stuck) => at.state = State::Stuck,
        _ => {}
    }
    let (reason, end) = finish_decision(ctx, run.issue(), &mut at, decision, detail, None)?;
    Ok(Some(stuck_step(
        end,
        FeedbackStep::Stuck { reason },
        FeedbackStep::Abandoned,
        FeedbackStep::Ended,
    )))
}

// ----- a round under way -----

/// The label and the earlier workspace of a round decided: the move to `building`, the
/// decision recorded again after it, and the archive of the earlier workspace. Each is
/// recorded before it is done and skipped when recorded. Gives back whether it did any of
/// them in this pass (`true`: the pass ends there), or `false` when there is nothing more to
/// do before the workspace, or the round has no machine yet.
fn decision_phase(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    round: &Round,
    last: &super::progress::PullRequest,
    at: &mut Progress,
) -> Result<bool, RunError> {
    let issue = run.issue();
    let mut did = false;
    let Some(target) = round.target else {
        return Ok(false);
    };
    if seen.state == Some(State::PrOpen) {
        let (_, actions) = transition(
            State::PrOpen,
            &LifecycleEvent::InstructorFeedback { pr: last.pr },
        )?;
        at.state = State::PrOpen;
        at.machine = Some(target.to_string());
        at.thread_id = None;
        apply_actions(
            ctx,
            issue,
            at,
            &actions,
            &Cause::new(CauseStep::Forward, "instructor-feedback"),
            &ActionPayload::default(),
        )?;
        did = true;
    }
    // `state_changed` ends the decision a `Seen` holds, so it is written again after the move:
    // the round is decided until its session is recorded, which is what `building` and `resume`
    // skip a run for, and the run holds its slot.
    let after = read_progress(&ctx.ledger.read(run)?);
    if pending_relaunch(&after).is_none() {
        ctx.held()?;
        record_decision(ctx, run, round)?;
        did = true;
    }
    // The earlier workspace, when the fleet still shows it, is archived in a pass of its own.
    let old = seen
        .worktree
        .as_deref()
        .map(workspace_id)
        .transpose()?
        .and_then(|id| live_workspace(ctx, run, events, id).map(|live| live.id));
    let asked = match (&round.archiving, round.archive_asked, old) {
        (None, _, Some(old)) => Some((old, Records::Both)),
        (Some(named), false, _) => Some((workspace_id(named)?, Records::Asked)),
        _ => None,
    };
    if let Some((old, records)) = asked {
        archive_old(ctx, run, RoundKind::Feedback, Some(old), round.n, records)?;
        did = true;
    }
    Ok(did)
}

/// The first message of round `round`: the launch's line and the body the decision recorded.
fn first_message(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    round: &Round,
    last: &super::progress::PullRequest,
    merged: Option<&str>,
) -> Message {
    let line = messages::feedback(
        ctx.repo(),
        run.issue(),
        ctx.acting_login(seen),
        &round.branch,
        &last.url,
        &[],
        BODY_PATH,
    )
    .line;
    let message = Message {
        line,
        body: Some(round.message.clone()),
    };
    let message = messages::built_by(message, &seen.builder);
    match merged {
        Some(merged) => messages::with_base_merge(message, merged),
        None => message,
    }
}

fn base_to_merge(
    ctx: &RunContext<'_>,
    round: &Round,
    last: &super::progress::PullRequest,
) -> Result<Option<Needed>, RunError> {
    if !round.items.iter().any(|item| item == CONFLICTS_ITEM) {
        return Ok(None);
    }
    let pull = ctx.tracker()?.pull_request(ctx.repo(), last.pr)?;
    Ok(pull.map(|pull| Needed {
        base: pull.base_ref,
    }))
}

/// A round decided and not yet launched: the machine, the label, the earlier workspace's
/// archive, the workspace, its setup and the session, each from where the ledger shows it
/// stopped.
#[allow(clippy::too_many_arguments)]
fn launch_round(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
    reserved: &mut Reserved,
    events: &[RunEvent],
    seen: &Seen,
    round: &Round,
    last: &super::progress::PullRequest,
) -> Result<FeedbackStep, RunError> {
    let issue = run.issue();
    let n = round.n;
    // A round decided with its label not moved yet takes a slot with the move, so it needs
    // one free as a round that is not decided yet does: with none, nothing is written and the
    // issue stays `pr-open`. It takes the slot once it has a machine.
    let moving = seen.state == Some(State::PrOpen);
    if moving && slots.runs_free == 0 {
        return Ok(FeedbackStep::Waiting {
            reason: NO_SLOT.into(),
        });
    }
    let mut at = progress_from(run, CauseStep::Forward, seen, State::Building);
    at.state = seen.state.unwrap_or(State::PrOpen);
    // A closed issue is a person's move, or the run's own merge.
    let mut title = None;
    if seen.state == Some(State::Building) {
        let detail = ctx.tracker()?.issue(ctx.repo(), issue)?;
        match moved_on_by_closing(ctx, seen, detail.closed)? {
            Closing::Open => {}
            Closing::PersonsMove => {
                abandon(ctx, run, seen, CauseStep::Forward)?;
                return Ok(FeedbackStep::Abandoned);
            }
            Closing::OwnMerge(pull) => {
                end_own_merge(ctx, run, seen, CauseStep::Forward, &pull)?;
                return Ok(FeedbackStep::Ended);
            }
        }
        // A pull request merged or closed with its issue left open ends the run too: no
        // workspace or session is made for a pull request that is gone. `stop::reconcile`
        // leaves a run whose round is under way to this step.
        let pull = ctx.tracker()?.pull_request(ctx.repo(), last.pr)?;
        if pull.as_ref().is_none_or(|pull| !pull.open) {
            end_run(ctx, &at, &last.url, pull.as_ref(), CauseStep::Forward)?;
            return Ok(FeedbackStep::Ended);
        }
        title = Some(detail.title);
    }
    // The machine: recorded with the decision, or placed again when the pass was cut before it.
    let waited = !moving && round.target.is_none() && super::building::waits_for_a_machine(events);
    let target = match round.target {
        Some(target) => target,
        None if waited && slots.runs_free == 0 => {
            return Ok(FeedbackStep::Waiting {
                reason: NO_SLOT.into(),
            });
        }
        None => {
            let target = match place_round(ctx, seen, shared, reserved) {
                Ok(target) => target,
                Err(refused) => {
                    let waiting = wait_for_a_machine(ctx, run, &refused)?;
                    if waited && !super::building::waits_for_a_machine(&ctx.ledger.read(run)?) {
                        slots.runs_free -= 1;
                    }
                    return Ok(waiting);
                }
            };
            note_step(
                ctx,
                run,
                RoundKind::Feedback,
                &Step::RoundMachine {
                    kind: RoundKind::Feedback,
                    k: n,
                    machine: Some(target.to_string()),
                },
                "feedback-machine",
            )?;
            target
        }
    };
    if moving || waited {
        slots.runs_free -= 1;
    }
    let placed = Round {
        target: Some(target),
        ..round.clone()
    };
    at.machine = Some(target.to_string());
    if decision_phase(ctx, run, events, seen, &placed, last, &mut at)? {
        return Ok(FeedbackStep::Decided {
            round: n,
            pr: last.pr,
            items: round.items.len(),
        });
    }
    // The earlier workspace is waited for, until it shows archived or its machine is gone.
    if let Some(named) = &round.archiving {
        let old = workspace_id(named)?;
        if let Some(live) = live_workspace(ctx, run, events, old)
            && !live.gone(ctx)
        {
            if ctx.view.online(Target::Machine(live.machine)) {
                archive_old(
                    ctx,
                    run,
                    RoundKind::Feedback,
                    Some(old),
                    n,
                    Records::Nothing,
                )?;
            }
            return Ok(FeedbackStep::Preparing(Wait::Archive));
        }
    }
    let step = round::carry_on(
        ctx,
        run,
        events,
        seen,
        &mut at,
        RoundLaunch {
            kind: RoundKind::Feedback,
            k: n,
            name: feedback_name(run, n),
            target,
            requested: round.requested,
            workspace: round.workspace,
            sending: round.sending,
            branch: Some(&round.branch),
            title,
            no_approval: NoApproval::Stuck,
            with_launch: None,
        },
        || base_to_merge(ctx, round, last),
        |merged| Ok(first_message(ctx, run, seen, round, last, merged)),
    )?;
    match step {
        RoundStep::GivenUp => {
            let next = place_round(ctx, seen, shared, reserved);
            match next {
                Ok(target) => {
                    note_step(
                        ctx,
                        run,
                        RoundKind::Feedback,
                        &Step::RoundMachine {
                            kind: RoundKind::Feedback,
                            k: n,
                            machine: Some(target.to_string()),
                        },
                        "feedback-machine",
                    )?;
                    Ok(FeedbackStep::Preparing(Wait::Workspace))
                }
                Err(refused) => wait_for_a_machine(ctx, run, &refused),
            }
        }
        RoundStep::AwaitingWorkspace => Ok(FeedbackStep::Preparing(Wait::Workspace)),
        RoundStep::AwaitingSetup => Ok(FeedbackStep::Preparing(Wait::Setup)),
        RoundStep::Started { session } => Ok(FeedbackStep::Started { round: n, session }),
        RoundStep::Resent { session } => Ok(FeedbackStep::Resent { session }),
        RoundStep::Taken => Ok(FeedbackStep::None),
        RoundStep::Stuck { code, stop } => stuck(ctx, run, &mut at, code, stop),
    }
}

/// A session whose newest launch is a round's, idle with no prompt a pass later: the first
/// message is asked for again by count, with the words the first had.
fn resend_first(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    round: &Round,
    last: &super::progress::PullRequest,
) -> Result<FeedbackStep, RunError> {
    let Some(thread) = &seen.thread_id else {
        return Ok(FeedbackStep::None);
    };
    let workspace = seen
        .worktree
        .as_deref()
        .or(seen.workspace.as_deref())
        .map(workspace_id)
        .transpose()?;
    let step = round::resend(
        ctx,
        run,
        RoundKind::Feedback,
        round.n,
        (thread, workspace),
        || base_to_merge(ctx, round, last),
        |merged| Ok(first_message(ctx, run, seen, round, last, merged)),
    )?;
    match step {
        RoundStep::Resent { session } => Ok(FeedbackStep::Resent { session }),
        RoundStep::Stuck { code, stop } => {
            let mut at = progress_from(run, CauseStep::Forward, seen, State::Building);
            stuck(ctx, run, &mut at, code, stop)
        }
        RoundStep::Taken
        | RoundStep::GivenUp
        | RoundStep::AwaitingWorkspace
        | RoundStep::AwaitingSetup
        | RoundStep::Started { .. } => Ok(FeedbackStep::None),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
