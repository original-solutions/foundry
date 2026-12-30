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

use foundry_proto::factory::{RunEvent, RunId, RunQueue, RunQueueState};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;
use foundry_proto::state::SessionState;
use serde::Deserialize;

use super::base_merge::Needed;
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
use crate::factory::github::read::{
    Activity, BodyEdit, Comment, DropReason, Feedback as Item, FeedbackKind as ItemKind,
    InlineComment as ItemInline, PullRequest, is_safe_branch_name,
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
use crate::sessions::factory::{BODY_PATH, SendRefused};

/// Why a round that has feedback does not start when every run slot is held.
pub const NO_SLOT: &str = "no run slot is free";
/// Why a round does not start when placement gives no reason of its own.
pub const NO_MACHINE: &str = "no machine can take the round";

pub(in crate::factory::runs) const CONFLICTS_ITEM: &str = "resolve-conflicts";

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
    let takes_over = by == CauseStep::Operator && waits_unasked(&events);
    if under_way || (conflicts_pending(&events) && !takes_over) {
        return Ok(ConflictsAsk::Already);
    }
    if feedback_window(&seen).is_none() {
        return Ok(ConflictsAsk::NotWaiting);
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
        || matches!(why_asked(events), Some(QueueSentBack::Checks { .. }))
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

fn why_asked(events: &[RunEvent]) -> Option<QueueSentBack> {
    let since = conflicts_decided(events).map_or(0, |decided| decided + 1);
    events[since..]
        .iter()
        .rev()
        .find_map(|event| match Step::parse(&step_text(event)?) {
            Step::QueueSentBack { why, .. } => Some(why),
            _ => None,
        })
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
                && super::gating::gate_pass(events, ctx.config.review).is_some_and(|pass| {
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
    if pending.is_none()
        && let Some(updated_at) = &watched
        && ctx.reads().activity_holds(run, updated_at, now)
    {
        leave_unseen(ctx, run, &seen, last_seen)?;
        return Ok(done(0, false, false));
    }
    let unmoved_since_the_floor = watched
        .as_deref()
        .is_some_and(|at| is_utc_second(at) && at < since.as_str());
    if seen.pr_reported && pending.is_none() && unmoved_since_the_floor {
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
                    Outgoing::Comment(_) => sent = 1,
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
    Edit(&'a BodyEdit),
}

impl Outgoing<'_> {
    /// The key `send_once` knows the message by.
    fn key(&self) -> String {
        match self {
            Outgoing::Comment(comment) => Forward::Comment(comment.id.clone()).key(),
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

fn drop_notice(ctx: &RunContext<'_>, issue: u64, dropped: &Dropped) -> Notice {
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

const ISSUE_COMMENT_ID: &str = "issue-comment:";
const ISSUE_BODY_ID: &str = "issue-body:";

/// The id feedback on the issue carries, so that it cannot collide with a review's or a pull
/// request comment's.
fn issue_comment_feedback_id(id: &str) -> String {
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
            Some(QueueSentBack::Checks { names, run }) => (
                messages::FeedbackKind::QueueChecks,
                messages::queue_checks_text(&pull.base_ref, &names, run.as_deref()),
            ),
            Some(QueueSentBack::Conflict) | None => (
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
            .run_on(shared, agent_of(seen));
        return placing::place_claim(ctx.view, shared, who, reserved, &[], &[]);
    };
    let refused = |why: String| placing::Refused {
        reasons: vec![why],
        ..placing::Refused::default()
    };
    if !ctx.view.online(Target::Host(kind)) {
        return Err(refused(format!("host {kind} does not answer")));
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

const REVIEW_GATE_FINDING_MARKER: &str = "<!-- review-gate-v2:finding ";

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
                    .all(|inline| inline.body.starts_with(REVIEW_GATE_FINDING_MARKER))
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

fn to_message(repo: &str, issue: u64, pr: u64, item: &Item) -> messages::Feedback {
    let kind = match &item.kind {
        ItemKind::Review { state } => messages::FeedbackKind::Review {
            state: state.clone(),
        },
        ItemKind::PrComment => messages::FeedbackKind::PrComment,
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
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use foundry_proto::factory::{MachineHeld, RunEvent};
    use foundry_proto::ids::{MachineId, TerminalId, WorkspaceId};
    use foundry_proto::record::{Record, Terminal};
    use foundry_proto::settings::{Limits, Machine};
    use foundry_proto::state::{SessionState, TerminalState};
    use serde_json::{Value, json};

    use super::super::pending_send;
    use super::super::progress::{UNREACHABLE_FOR, read_progress};
    use super::super::testing::*;
    use super::*;
    use crate::factory::github::fake::Op;
    use crate::factory::github::read::{
        Activity, Comment, Feedback as Item, FeedbackKind as ItemKind, InlineComment as ItemInline,
    };
    use crate::factory::github::{FakeIssue, MergeState, Mergeable, PullRequest};
    use crate::factory::ledger::events::{Cause, CauseStep, Event, ResumedFrom};
    use crate::factory::lifecycle::State;
    use crate::factory::messages::{self, LAUNCH_FAILED};
    use crate::factory::runs::Calls;
    use crate::factory::runs::resume::BRANCH_REFUSED;
    use crate::factory::worker::{
        Call, CreateWorkspace, FleetView, FleetViewBuilder, HostCall, StoreView, Target,
        WorkerError,
    };
    use crate::sessions::factory::BODY_PATH;
    use crate::workspaces::{Checkout, FactoryTag, Setup};
    use foundry_proto::hex::Hex;
    use foundry_proto::units::Bytes;

    const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
    const OLD: &str = "00000000-0000-0000-0000-000000000a11";
    const BRANCH: &str = "feat/pr-12";
    const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const TEN_MINUTES: Duration = Duration::from_secs(600);
    const ONE_MINUTE: Duration = Duration::from_secs(60);

    /// The machine the build ran on and the round is placed on.
    fn m1() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x2))
    }

    fn old() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa11))
    }

    /// The round's workspace, as the worker answers the create.
    fn fresh() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb22))
    }

    /// The session the round starts.
    fn round_session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x5e9))
    }

    fn setup_terminal() -> TerminalId {
        TerminalId(uuid::Uuid::from_u128(0x7e1))
    }

    // ----- the fleet -----

    /// The machine online, with a sample, a token for the project's login and the skill.
    fn fleet_with(sessions: u32) -> FleetViewBuilder {
        StoreView::builder()
            .online(m1())
            .sample(sample(m1(), sessions))
            .held(
                m1(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
    }

    fn fleet() -> FleetViewBuilder {
        fleet_with(0)
    }

    /// The shared settings: the machine named `mac`, with room for `max_sessions` sessions.
    fn shared_with(max_sessions: u32) -> SharedSettings {
        SharedSettings {
            machines: vec![Machine {
                id: m1(),
                name: "mac".into(),
                address: String::new(),
                key: Hex::default(),
            }],
            limits: [(
                m1(),
                Limits {
                    max_sessions,
                    max_load_per_core: 1.0,
                    min_free_disk: Bytes(10_000_000_000),
                },
            )]
            .into(),
            ..SharedSettings::default()
        }
    }

    fn shared() -> SharedSettings {
        shared_with(4)
    }

    fn terminal_record(state: TerminalState, exit_code: Option<i32>) -> Record<Terminal> {
        Record {
            owner: m1(),
            version: 1,
            deleted: false,
            body: Terminal {
                id: setup_terminal(),
                workspace: fresh(),
                state,
                exit_code,
            },
        }
    }

    /// The fleet once the round's workspace shows, its setup done.
    fn round_view() -> StoreView {
        round_view_in(fresh(), "fac/8-1-f1")
    }

    fn round_view_in(id: WorkspaceId, name: &str) -> StoreView {
        fleet()
            .workspace(workspace_record(m1(), id, name).with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build()
    }

    // ----- a run in pr-open -----

    /// A run as the gate leaves it: built, passed, the build session ended and its workspace
    /// archived, the issue `pr-open`. `early` are steps written before it reached `pr-open`.
    fn pr_open_after(rig: &Rig, run: &RunId, early: &[&str]) {
        pr_open_on(rig, run, early, "main");
    }

    /// [`pr_open_after`] for a run whose launch recorded the base `base`.
    fn pr_open_on(rig: &Rig, run: &RunId, early: &[&str], base: &str) {
        pr_open_at(rig, run, early, base, &Target::Machine(m1()));
    }

    fn pr_open_at(rig: &Rig, run: &RunId, early: &[&str], base: &str, claimed: &Target) {
        started_at(rig, run, base, claimed);
        for step in early {
            rig.step(run, step);
        }
        rig.write(
            run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        passed_gate(rig, run);
        rig.moved(run, State::Building, State::PrOpen);
        if run.issue() != ISSUE {
            rig.fake.put_issue(
                REPO,
                run.issue(),
                FakeIssue {
                    history: approval_history(LABELED_AT, "tom", &[]),
                    ..FakeIssue::default()
                },
            );
        }
        rig.fake.set_labels(REPO, run.issue(), &["factory:pr-open"]);
        rig.fake.set_assignees(REPO, run.issue(), &[LOGIN]);
        rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, base));
    }

    fn pull(state: &str, draft: bool, head: &str, base: &str) -> PullRequest {
        PullRequest {
            number: 12,
            is_draft: draft,
            open: state == "OPEN",
            merged: state == "MERGED",
            head_ref: head.into(),
            cross_repository: false,
            base_ref: base.into(),
            head_sha: SHA.into(),
            mergeable: Mergeable::Mergeable,
            merge_state: MergeState::Clean,
            created_at: LABELED_AT.into(),
        }
    }

    /// A run as `start` leaves it: approved, claimed, its session launched on the build
    /// workspace, `building`.
    fn started(rig: &Rig, run: &RunId, base: &str) {
        started_at(rig, run, base, &Target::Machine(m1()));
    }

    fn started_at(rig: &Rig, run: &RunId, base: &str, claimed: &Target) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.write(
            run,
            Event::Claimed {
                machine: claimed.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(run, State::Ready, State::Triage);
        rig.step(run, "launch-model opus");
        rig.step(run, "workspace-requested fac/8-1");
        rig.step(run, &format!("workspace-created {OLD}"));
        rig.step(run, "approval-rechecked");
        rig.write(
            run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(OLD.into()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None::<ResumedFrom>,
                base: Some(base.into()),
                title: Some("Make it faster".into()),
            },
        );
        rig.moved(run, State::Triage, State::Building);
    }

    /// The gate passed on the pull request's head, and the build session and workspace were
    /// ended and archived.
    fn passed_gate(rig: &Rig, run: &RunId) {
        rig.write(
            run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 1000,
            },
        );
        rig.write(
            run,
            Event::StepChanged {
                step: format!("gate-passed {HEAD} 1"),
            },
        );
        rig.step(run, "build-session-ended");
        rig.step(run, "build-archiving");
        rig.step(run, "build-archived");
        rig.step(run, "gate-results-posted");
    }

    /// Everything a test of a round holds.
    struct World {
        rig: Rig,
        run: RunId,
        mark: Cell<usize>,
    }

    fn slots(runs_free: u32) -> Slots {
        Slots {
            runs_free,
            gates_free: 2,
        }
    }

    impl World {
        fn new() -> Self {
            Self::after(&[])
        }

        fn after(early: &[&str]) -> Self {
            Self::after_at(early, &Target::Machine(m1()))
        }

        fn after_at(early: &[&str], claimed: &Target) -> Self {
            let mut rig = Rig::on_fake();
            rig.view = fleet().build();
            let run = run_id(1);
            pr_open_at(&rig, &run, early, "main", claimed);
            Self::of(rig, run)
        }

        fn of(rig: Rig, run: RunId) -> Self {
            Self {
                rig,
                run,
                mark: Cell::new(0),
            }
        }

        fn reads(&self) -> Vec<String> {
            self.rig.fake.feedback_reads()[self.mark.get()..]
                .iter()
                .map(|(op, line)| match op {
                    Op::PrFeedback => format!("feedback {line}"),
                    Op::ActivitySince => format!("activity {line}"),
                    other => unreachable!("{other:?} is not a feedback read"),
                })
                .collect()
        }

        fn forget_reads(&self) {
            self.mark.set(self.rig.fake.feedback_reads().len());
        }

        fn counted(&self) -> usize {
            self.rig.fake.calls().len()
        }

        fn counted_of(&self, op: Op, line: Option<&str>) -> usize {
            self.rig
                .fake
                .calls()
                .iter()
                .filter(|(made, said)| *made == op && line.is_none_or(|line| said == line))
                .count()
        }

        fn issue_views(&self) -> usize {
            self.counted_of(Op::Issue, Some(&ISSUE.to_string()))
        }

        fn pull_views(&self) -> usize {
            self.counted_of(Op::PullRequest, None)
        }

        fn approval_reads(&self) -> usize {
            self.counted_of(Op::Approval, None)
                + self.counted_of(Op::ClaimedApproval, None)
                + self.counted_of(Op::TextCheck, None)
                + self.counted_of(Op::TextEditedSince, None)
        }

        fn fail_at(&self, index: usize, lose: bool) {
            self.rig.fake.fail_at(index, lose);
        }

        fn set_feedback(&self, items: Vec<Item>) {
            self.rig.fake.set_feedback(REPO, 12, items);
        }

        fn set_activity(&self, activity: Activity) {
            self.rig.fake.set_activity(REPO, ISSUE, activity);
        }

        fn set_closed(&self, closed: bool) {
            self.rig.fake.set_closed(REPO, ISSUE, closed);
        }

        fn labels(&self) -> Vec<String> {
            self.rig.fake.labels(REPO, ISSUE)
        }

        fn assignees(&self) -> Vec<String> {
            self.rig.fake.assignees(REPO, ISSUE)
        }

        fn comments(&self) -> Vec<String> {
            self.rig.fake.comments(REPO, ISSUE)
        }

        /// A world whose pull request has the review of [`review`] on it.
        fn reviewed() -> Self {
            let world = Self::new();
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            world
        }

        fn ctx(&self) -> RunContext<'_> {
            RunContext {
                calls: Calls::new(&self.rig.tracker, &self.rig.worker, self.rig.guard.as_ref()),
                view: &self.rig.view,
                ledger: &self.rig.ledger,
                project: &self.rig.project,
                config: &self.rig.config,
                settings: &self.rig.settings,
                clock: &self.rig.clock,
                snapshot: self.rig.snapshot.clone(),
                reads: self.rig.reads.clone(),
                director: self.rig.ledger.director_records(),
            }
        }

        fn try_pass(
            &self,
            slots: &mut Slots,
            reserved: &mut Reserved,
        ) -> Result<FeedbackStep, RunError> {
            advance(&self.ctx(), &self.run, &shared(), slots, reserved)
        }

        fn try_go(&self) -> Result<FeedbackStep, RunError> {
            self.try_pass(&mut slots(1), &mut Reserved::default())
        }

        fn go(&self) -> FeedbackStep {
            self.try_go().unwrap()
        }

        fn events(&self) -> Vec<RunEvent> {
            self.rig.events(&self.run)
        }

        fn count(&self) -> usize {
            self.events().len()
        }

        fn seen(&self) -> super::super::progress::Seen {
            read_progress(&self.events())
        }

        fn steps(&self) -> Vec<String> {
            self.rig.steps(&self.run)
        }

        fn steps_of(&self, prefix: &str) -> Vec<String> {
            self.steps()
                .into_iter()
                .filter(|step| step.starts_with(prefix))
                .collect()
        }

        /// The `feedback_relaunching` lines, as their data.
        fn decisions(&self) -> Vec<Value> {
            self.events()
                .into_iter()
                .filter(|event| event.event == "feedback_relaunching")
                .map(|event| event.data)
                .collect()
        }

        fn launches(&self) -> Vec<Value> {
            self.events()
                .into_iter()
                .filter(|event| event.event == "session_launched")
                .map(|event| event.data)
                .collect()
        }

        fn calls(&self, wanted: impl Fn(&Call) -> bool) -> Vec<Call> {
            self.rig
                .worker
                .calls()
                .into_iter()
                .filter(|call| wanted(call))
                .collect()
        }

        fn creates(&self) -> Vec<Call> {
            self.calls(|call| matches!(call, Call::Create { .. }))
        }

        fn starts(&self) -> Vec<Call> {
            self.calls(|call| matches!(call, Call::StartSession { .. }))
        }

        fn archives(&self) -> Vec<Call> {
            self.calls(|call| matches!(call, Call::Archive { .. }))
        }

        fn sends(&self) -> Vec<Call> {
            self.calls(|call| matches!(call, Call::Send { .. }))
        }

        /// Time passes on the sleep-counting clock.
        fn wait(&self, by: Duration) {
            self.rig.clock.advance(by);
        }

        /// Pads the ledger so that the wall clock has moved on by `n` seconds.
        fn pad(&self, n: usize) {
            for _ in 0..n {
                self.rig.step(&self.run, "padding");
            }
        }

        /// The run's own writes on GitHub, as one line each.
        fn writes(&self) -> Vec<String> {
            self.rig
                .fake
                .writes()
                .into_iter()
                .map(|(op, line)| format!("{op:?} {line}"))
                .collect()
        }

        /// The round up to its session: decided, the workspace asked for, its record shown,
        /// the session started.
        fn round(&mut self) -> SessionId {
            assert!(matches!(self.go(), FeedbackStep::Decided { .. }));
            self.rig.worker.on_create(Ok(fresh()));
            assert_eq!(self.go(), FeedbackStep::Preparing(Wait::Workspace));
            self.rig.view = round_view();
            self.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                self.go(),
                FeedbackStep::Started {
                    round: 1,
                    session: round_session()
                }
            );
            round_session()
        }
    }

    fn item(id: &str, kind: ItemKind, created_at: &str, body: &str) -> Item {
        Item {
            id: id.into(),
            author: "tom".into(),
            kind,
            created_at: created_at.into(),
            body: body.into(),
            inline: vec![],
            inline_unread: 0,
        }
    }

    /// A review by an instructor that asks for changes, with an inline comment.
    fn review(id: u64, created_at: &str) -> Item {
        Item {
            inline: vec![ItemInline {
                id: Some(21),
                path: "src/a.rs".into(),
                line: Some(7),
                body: "use a better name".into(),
            }],
            ..item(
                &format!("review:{id}"),
                ItemKind::Review {
                    state: "CHANGES_REQUESTED".into(),
                },
                created_at,
                "Please rename it.",
            )
        }
    }

    fn pr_comment(id: u64, created_at: &str, body: &str) -> Item {
        item(
            &format!("pr-comment:{id}"),
            ItemKind::PrComment,
            created_at,
            body,
        )
    }

    fn issue_comment(id: &str, created_at: &str, body: &str) -> Comment {
        Comment {
            id: id.into(),
            author: "tom".into(),
            created_at: created_at.into(),
            body: body.into(),
        }
    }

    fn activity(comments: Vec<Comment>) -> Activity {
        Activity {
            comments,
            body_edit: None,
            dropped: vec![],
        }
    }

    /// The feedback as the first message carries it: the messages crate's own type.
    fn block(items: &[Item]) -> messages::Message {
        let items: Vec<messages::Feedback> = items
            .iter()
            .map(|item| messages::Feedback {
                author: item.author.clone(),
                kind: match &item.kind {
                    ItemKind::Review { state } => messages::FeedbackKind::Review {
                        state: state.clone(),
                    },
                    ItemKind::PrComment => messages::FeedbackKind::PrComment,
                    ItemKind::IssueComment => messages::FeedbackKind::IssueComment,
                    ItemKind::IssueBody => messages::FeedbackKind::IssueBody,
                },
                body: item.body.clone(),
                inline: item
                    .inline
                    .iter()
                    .map(|inline| messages::InlineComment {
                        path: inline.path.clone(),
                        line: inline.line,
                        body: inline.body.clone(),
                        read_with: None,
                    })
                    .collect(),
                inline_unread: 0,
                read_with: Some(format!(
                    "gh api repos/{REPO}/issues/comments/{} --jq .body",
                    item.id.rsplit(':').next().unwrap()
                )),
            })
            .collect();
        messages::feedback(REPO, ISSUE, LOGIN, BRANCH, URL12, &items, BODY_PATH)
    }

    /// One second before `ms`, as GitHub is asked for it, spelled out without the code under
    /// test.
    fn second_before(ms: u64) -> String {
        let text = crate::factory::ledger::format_ts(ms - 1_000);
        format!("{}Z", &text[..19])
    }

    /// The two reads of a pass, with `floor` the moment the reviews are paged back to.
    fn reads(since: &str, floor: &str) -> Vec<String> {
        vec![
            format!("feedback 12 {since} {floor} tom"),
            format!("activity {ISSUE} {since} tom"),
        ]
    }

    /// The reads of a first pass: the issue from `pr_open_since`, the PR from `pr_open_reached_ms`.
    fn first_reads(world: &World) -> Vec<String> {
        let seen = world.seen();
        let since = second_before(seen.pr_open_since.expect("a pr-open run"));
        let reached = second_before(seen.pr_open_reached_ms.expect("a pr-open run"));
        vec![
            format!("feedback 12 {reached} {reached} tom"),
            format!("activity {ISSUE} {since} tom"),
        ]
    }

    fn reads_after(world: &World, floor: &str) -> Vec<String> {
        let seen = world.seen();
        let since = second_before(seen.pr_open_since.expect("a pr-open run"));
        let reached = second_before(seen.pr_open_reached_ms.expect("a pr-open run"));
        vec![
            format!("feedback 12 {reached} {floor} tom"),
            format!("activity {ISSUE} {since} tom"),
        ]
    }

    /// The wall time of the newest event whose step starts with `prefix` and ends with `suffix`.
    fn time_of(world: &World, prefix: &str, suffix: &str) -> u64 {
        world
            .events()
            .into_iter()
            .rev()
            .find(|event| {
                event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with(prefix) && step.ends_with(suffix))
            })
            .expect("such a step")
            .ms
    }

    // ===== the window =====

    mod feedback_the_window {
        use super::*;

        #[test]
        fn the_window_starts_at_the_pull_request_report_that_came_before_the_gate_pass() {
            let world = World::new();
            let pass_at = world.seen().pass.expect("a pass").at_ms;
            let report_at = world
                .events()
                .into_iter()
                .find(|event| event.event == "pr_opened")
                .expect("a report")
                .ms;
            let start = report_at.min(pass_at);
            assert_eq!(world.seen().pr_open_since, Some(start));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads(), first_reads(&world));
        }
    }

    mod feedback_the_report_window {
        use super::*;

        fn world_between_report_and_pass(between: Vec<Event>) -> World {
            let mut rig = Rig::on_fake();
            rig.view = fleet().build();
            let run = run_id(1);
            started(&rig, &run, "main");
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            for event in between {
                rig.write(&run, event);
            }
            passed_gate(&rig, &run);
            rig.moved(&run, State::Building, State::PrOpen);
            rig.fake.set_labels(REPO, run.issue(), &["factory:pr-open"]);
            rig.fake.set_assignees(REPO, run.issue(), &[LOGIN]);
            rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
            World::of(rig, run)
        }

        fn step_event(text: &str) -> Event {
            Event::StepChanged { step: text.into() }
        }

        fn ms_of(world: &World, name: &str) -> u64 {
            world
                .events()
                .into_iter()
                .find(|event| event.event == name || event.data["step"].as_str() == Some(name))
                .expect("such an event")
                .ms
        }

        fn nothing_starts(world: &World) {
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_comment_forwarded_between_the_report_and_the_pass_is_not_read_again() {
            let world = world_between_report_and_pass(vec![Event::CommentForwarded {
                comment_id: "42".into(),
            }]);
            let forwarded = ms_of(&world, "comment_forwarded");
            assert!(world.seen().pr_open_since.unwrap() <= forwarded);
            world.set_activity(activity(vec![issue_comment(
                "42",
                "2026-10-04T11:00:00Z",
                "forwarded",
            )]));
            nothing_starts(&world);
        }

        #[test]
        fn a_comment_reported_as_dropped_between_the_report_and_the_pass_is_not_read_again() {
            let world = world_between_report_and_pass(vec![step_event("comment-dropped 43")]);
            let dropped = ms_of(&world, "comment-dropped 43");
            assert!(world.seen().pr_open_since.unwrap() <= dropped);
            world.set_activity(activity(vec![issue_comment(
                "43",
                "2026-10-04T11:01:00Z",
                "dropped",
            )]));
            nothing_starts(&world);
        }

        #[test]
        fn an_issue_comment_sent_as_feedback_between_the_report_and_the_pass_is_not_read_again() {
            let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
                n: 1,
                run_ordinal: Some(1),
                items: vec!["issue-comment:44".into()],
                message: "the block".into(),
            }]);
            let sent = ms_of(&world, "feedback_forwarding");
            assert!(world.seen().pr_open_since.unwrap() <= sent);
            world.set_activity(activity(vec![issue_comment(
                "44",
                "2026-10-04T11:02:00Z",
                "sent",
            )]));
            nothing_starts(&world);
        }

        #[test]
        fn a_review_sent_as_feedback_between_the_report_and_the_pass_is_not_read_again() {
            let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
                n: 1,
                run_ordinal: Some(1),
                items: vec!["review:11".into()],
                message: "the block".into(),
            }]);
            let sent = ms_of(&world, "feedback_forwarding");
            assert!(world.seen().pr_open_since.unwrap() <= sent);
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            nothing_starts(&world);
        }

        #[test]
        fn a_forwarded_body_edit_is_never_read_by_the_pr_open_read_so_it_starts_no_round() {
            let world = world_between_report_and_pass(vec![step_event(&format!(
                "body-edit-forwarded {EDITED}"
            ))]);
            assert!(world.seen().body_edits.contains(EDITED));
            world.set_activity(Activity {
                comments: vec![],
                body_edit: Some(edit(EDITED, "tom", "new")),
                dropped: vec![],
            });
            nothing_starts(&world);
        }

        #[test]
        fn a_dropped_body_edit_is_never_read_by_the_pr_open_read_so_it_starts_no_round() {
            let world = world_between_report_and_pass(vec![step_event(&format!(
                "body-edit-dropped {EDITED}"
            ))]);
            assert!(world.seen().body_edits.contains(EDITED));
            world.set_activity(Activity {
                comments: vec![],
                body_edit: Some(edit(EDITED, "tom", "new")),
                dropped: vec![],
            });
            nothing_starts(&world);
        }

        fn at_ms(ms: u64) -> String {
            let text = crate::factory::ledger::format_ts(ms);
            format!("{}Z", &text[..19])
        }

        fn world_with_the_review_gate_round_posted() -> (World, u64) {
            let world = world_between_report_and_pass(vec![
                step_event("padding"),
                step_event("padding"),
                step_event("padding"),
            ]);
            let report = ms_of(&world, "pr_opened");
            let pass = world.seen().pass.expect("a pass").at_ms;
            assert!(pass >= report + 3_000);
            assert_eq!(world.seen().pr_open_since, Some(report));
            (world, report + 1_000)
        }

        #[test]
        fn a_pr_conversation_comment_made_between_the_report_and_the_pass_is_not_read() {
            let (world, made) = world_with_the_review_gate_round_posted();
            world.set_feedback(vec![pr_comment(31, &at_ms(made), "review-gate round")]);
            nothing_starts(&world);
        }

        #[test]
        fn a_pr_review_made_between_the_report_and_the_pass_is_not_read() {
            let (world, made) = world_with_the_review_gate_round_posted();
            world.set_feedback(vec![item(
                "review:32",
                ItemKind::Review {
                    state: "COMMENTED".into(),
                },
                &at_ms(made),
                "review-gate round",
            )]);
            nothing_starts(&world);
        }

        #[test]
        fn a_forward_that_may_have_typed_between_the_report_and_the_pass_is_not_read_again() {
            let world =
                world_between_report_and_pass(vec![step_event("send-intent forward-comment 77 1")]);
            world.set_activity(activity(vec![issue_comment(
                "77",
                "2026-10-04T11:00:00Z",
                "forwarded",
            )]));
            nothing_starts(&world);
        }

        #[test]
        fn a_forward_refused_on_every_try_between_the_report_and_the_pass_is_read_and_starts_a_round()
         {
            let world = world_between_report_and_pass(vec![
                step_event("send-intent forward-comment 78 1"),
                step_event("send-refused forward-comment 78"),
            ]);
            world.set_activity(activity(vec![issue_comment(
                "78",
                "2026-10-04T11:00:00Z",
                "not delivered",
            )]));
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["issue-comment:78"]));
        }

        #[test]
        fn an_issue_comment_made_between_the_report_and_the_pass_still_starts_a_round() {
            let (world, made) = world_with_the_review_gate_round_posted();
            world.set_activity(activity(vec![issue_comment(
                "45",
                &at_ms(made),
                "also do this",
            )]));
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        }

        #[test]
        fn the_issue_is_read_from_the_report_and_the_pull_request_from_the_pass() {
            let (world, _) = world_with_the_review_gate_round_posted();
            let report = second_before(world.seen().pr_open_since.unwrap());
            let pass = second_before(world.seen().pass.unwrap().at_ms);
            assert_ne!(report, pass);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(
                world.reads(),
                vec![
                    format!("feedback 12 {pass} {pass} tom"),
                    format!("activity {ISSUE} {report} tom"),
                ]
            );
        }

        mod a_round_whose_text_was_cut {
            use super::*;

            fn message(world: &World) -> String {
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
                world.decisions()[0]["message"]
                    .as_str()
                    .unwrap()
                    .to_string()
            }

            #[test]
            fn names_the_review_on_the_pull_request_and_its_inline_comment() {
                let world = World::new();
                world.set_feedback(vec![Item {
                    body: "a".repeat(20_001),
                    ..review(11, "2026-10-04T11:00:00Z")
                }]);
                let message = message(&world);
                for command in [
                    format!("gh api repos/{REPO}/pulls/12/reviews/11 --jq .body"),
                    format!("gh api repos/{REPO}/pulls/comments/21 --jq .body"),
                ] {
                    assert!(
                        message.contains(&format!("\n[Read all of this text with: {command}]\n")),
                        "{command}"
                    );
                }
            }

            #[test]
            fn names_the_issues_own_body() {
                let world = World::new();
                world.set_activity(Activity {
                    comments: vec![],
                    body_edit: Some(edit("2026-10-04T11:00:00Z", "tom", &"a".repeat(20_001))),
                    dropped: vec![],
                });
                let command = format!("gh issue view {ISSUE} --repo {REPO} --json body --jq .body");
                assert!(
                    message(&world)
                        .contains(&format!("\n[Read all of this text with: {command}]\n"))
                );
            }
        }

        mod a_round_that_leaves_items_out {
            use std::collections::BTreeSet;

            use super::*;

            const MADE: u32 = 1_000;

            fn comments() -> Vec<Item> {
                (1..=u64::from(MADE))
                    .map(|id| pr_comment(id, "2026-10-04T11:00:00Z", "Rename this one, please."))
                    .collect()
            }

            fn named(decision: &Value, field: &str) -> Vec<String> {
                decision[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|id| id.as_str().unwrap().to_string())
                    .collect()
            }

            fn shown(decision: &Value) -> usize {
                let message = decision["message"].as_str().unwrap();
                message.matches("\n\nFeedback ").count()
            }

            fn back_to_pr_open(world: &mut World) {
                world.pad(100);
                passed_gate(&world.rig, &world.run);
                world.rig.moved(&world.run, State::Building, State::PrOpen);
                world.rig.view = fleet().build();
                world.forget_reads();
            }

            fn world_with_items_left() -> World {
                let mut world = World::reviewed();
                world.set_feedback(comments());
                world.round();
                back_to_pr_open(&mut world);
                world
            }

            #[test]
            fn records_as_sent_only_the_items_its_message_shows() {
                let world = World::new();
                world.set_feedback(comments());
                let step = world.go();
                let decision = &world.decisions()[0];
                let sent = named(decision, "items");
                assert!(
                    sent.len() > 1 && sent.len() < MADE as usize,
                    "{}",
                    sent.len()
                );
                assert_eq!(sent.len(), shown(decision));
                assert!(matches!(step, FeedbackStep::Decided { items, .. } if items == sent.len()));
                let left = named(decision, "left");
                assert_eq!(
                    [sent, left].concat(),
                    comments()
                        .into_iter()
                        .map(|item| item.id)
                        .collect::<Vec<_>>()
                );
            }

            #[test]
            fn is_followed_by_rounds_that_send_the_rest_once_each() {
                let world = world_with_items_left();
                world.wait(TEN_MINUTES);
                let first = named(&world.decisions()[0], "items");
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                let last = world.decisions().pop().unwrap();
                assert_eq!(last["n"], 2);
                let second = named(&last, "items");
                assert_eq!(second.len(), shown(&last));
                let mut sent = BTreeSet::new();
                for id in first.iter().chain(&second) {
                    assert!(sent.insert(id.clone()), "{id} was sent twice");
                }
                let rest = named(&last, "left");
                assert_eq!(sent.len() + rest.len(), MADE as usize);
            }

            #[test]
            fn makes_the_next_one_read_from_the_report_before_it() {
                let mut world = World::reviewed();
                let reported = second_before(world.seen().pr_open_since.unwrap());
                world.set_feedback(comments());
                world.round();
                back_to_pr_open(&mut world);
                world.wait(TEN_MINUTES);
                assert!(reported < second_before(world.seen().pr_open_since.unwrap()));
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                assert_eq!(world.reads(), reads(&reported, &reported));
            }

            #[test]
            fn does_not_make_the_next_one_send_what_is_never_read_as_feedback() {
                let world = world_with_items_left();
                world.wait(TEN_MINUTES);
                let gated = world.seen().pass.unwrap().at_ms;
                let mut items = comments();
                items.push(pr_comment(
                    5_000,
                    &at_ms(gated - 5_000),
                    "review-gate round",
                ));
                items.push(pr_comment(5_001, &at_ms(gated + 5_000), "and this"));
                world.set_feedback(items);
                world.set_activity(Activity {
                    comments: vec![
                        issue_comment("51", &at_ms(gated - 5_000), "before the pass"),
                        issue_comment("52", &at_ms(gated + 5_000), "after the pass"),
                    ],
                    body_edit: None,
                    dropped: vec![],
                });
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                let last = world.decisions().pop().unwrap();
                let named = [named(&last, "items"), named(&last, "left")].concat();
                assert!(!named.contains(&"pr-comment:5000".to_string()));
                assert!(named.contains(&"pr-comment:5001".to_string()));
                assert!(!named.contains(&"issue-comment:51".to_string()));
                assert!(named.contains(&"issue-comment:52".to_string()));
            }

            #[test]
            fn is_read_again_and_carried_by_the_round_that_resolves_conflicts() {
                let world = world_with_items_left();
                let left = named(&world.decisions()[0], "left");
                assert!(!left.is_empty());
                world.rig.step(&world.run, "resolve-conflicts-asked");
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                assert!(!world.reads().is_empty());
                let last = world.decisions().pop().unwrap();
                let sent = named(&last, "items");
                assert_eq!(sent.len(), shown(&last));
                assert_eq!(sent[0], "resolve-conflicts");
                assert!(sent.len() > 1, "{sent:?}");
                assert_eq!([&sent[1..], &named(&last, "left")].concat(), left);
            }

            fn left_before_the_next_report() -> (World, Vec<String>) {
                let mut world = World::reviewed();
                let gated = world.seen().pass.unwrap().at_ms;
                let made = |seconds: u64| at_ms(gated + seconds * 1_000);
                world.set_feedback(
                    (1..=u64::from(MADE))
                        .map(|id| pr_comment(id, &made(5), "Rename this one, please."))
                        .collect(),
                );
                world.set_activity(Activity {
                    comments: vec![
                        issue_comment("41", &made(6), "and this"),
                        issue_comment("42", &made(6), "and that"),
                    ],
                    body_edit: Some(edit(&made(7), "tom", "the new brief")),
                    dropped: vec![],
                });
                world.round();
                back_to_pr_open(&mut world);
                world.wait(TEN_MINUTES);
                let seen = world.seen();
                for start in [seen.pr_open_since, seen.pr_open_reached_ms] {
                    assert!(gated + 7_000 < start.unwrap() - 1_000);
                }
                let left = named(&world.decisions()[0], "left");
                let edited = format!("issue-body:{}", made(7));
                let last = ["issue-comment:41", "issue-comment:42", edited.as_str()];
                assert!(left.len() > last.len());
                assert_eq!(left[left.len() - last.len()..], last);
                (world, left)
            }

            #[test]
            fn is_followed_by_one_that_sends_what_was_left_from_before_the_new_report() {
                let (world, left) = left_before_the_next_report();
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                let last = world.decisions().pop().unwrap();
                let sent = named(&last, "items");
                assert_eq!(sent.len(), shown(&last));
                assert_eq!([sent, named(&last, "left")].concat(), left);
            }

            #[test]
            fn has_what_it_left_sent_once_by_the_run_that_resumes_it() {
                let world = World::reviewed();
                let gated = world.seen().pass.unwrap().at_ms;
                let old = at_ms(gated - 60_000);
                let edited = format!("issue-body:{old}");
                let left = ["pr-comment:2", "issue-comment:42", edited.as_str()];
                world.rig.write(
                    &world.run,
                    Event::FeedbackLeft {
                        items: left.map(str::to_owned).to_vec(),
                        since_ms: gated - 120_000,
                    },
                );
                world.set_feedback(vec![
                    pr_comment(1, &old, "sent by the stuck run"),
                    pr_comment(2, &old, "left by it"),
                ]);
                world.set_activity(Activity {
                    comments: vec![
                        issue_comment("41", &old, "sent by the stuck run"),
                        issue_comment("42", &old, "left by it"),
                    ],
                    body_edit: Some(edit(&old, "tom", "the new brief")),
                    dropped: vec![],
                });
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 1, .. }));
                let from = second_before(gated - 120_000);
                assert_eq!(world.reads(), reads(&from, &from));
                let decision = &world.decisions()[0];
                assert_eq!(named(decision, "items"), left);
                assert_eq!(decision.get("left"), None);
            }

            #[test]
            fn keeps_the_pull_request_waiting_until_what_it_left_is_sent() {
                let mut world = world_with_items_left();
                assert!(waiting(&world.events()));
                world.wait(TEN_MINUTES);
                let left = named(&world.decisions()[0], "left");
                world.set_feedback(
                    comments()
                        .into_iter()
                        .filter(|item| left.last() == Some(&item.id))
                        .collect(),
                );
                assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
                assert_eq!(world.decisions().pop().unwrap().get("left"), None);
                let second = WorkspaceId(uuid::Uuid::from_u128(0xf2));
                world.rig.worker.on_create(Ok(second));
                assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
                world.rig.view = round_view_in(second, "fac/8-1-f2");
                world.rig.worker.on_start_session(Ok(round_session()));
                assert_eq!(
                    world.go(),
                    FeedbackStep::Started {
                        round: 2,
                        session: round_session()
                    }
                );
                back_to_pr_open(&mut world);
                assert!(!waiting(&world.events()));
            }

            #[test]
            fn keeps_the_pull_request_waiting_through_a_failed_read_until_one_finds_nothing() {
                let world = world_with_items_left();
                world.set_feedback(Vec::new());
                world.wait(TEN_MINUTES);
                world.rig.fake.fail(Op::PrFeedback, 1);
                assert!(world.try_go().is_err());
                assert!(waiting(&world.events()));
                world.wait(TEN_MINUTES);
                assert_eq!(world.go(), FeedbackStep::None);
                assert!(!waiting(&world.events()));
            }

            #[test]
            fn keeps_the_pull_request_of_the_run_that_resumes_it_waiting() {
                let world = World::reviewed();
                assert!(!waiting(&world.events()));
                world.rig.write(
                    &world.run,
                    Event::FeedbackLeft {
                        items: vec!["pr-comment:2".into()],
                        since_ms: 1,
                    },
                );
                assert!(waiting(&world.events()));
            }

            #[test]
            fn is_over_once_a_round_shows_all_that_was_left() {
                let world = world_with_items_left();
                world.wait(TEN_MINUTES);
                let left = named(&world.decisions()[0], "left");
                world.set_feedback(
                    comments()
                        .into_iter()
                        .filter(|item| left.last() == Some(&item.id))
                        .collect(),
                );
                assert!(matches!(
                    world.go(),
                    FeedbackStep::Decided {
                        round: 2,
                        items: 1,
                        ..
                    }
                ));
                assert_eq!(world.decisions().pop().unwrap().get("left"), None);
            }
        }

        mod a_body_edit_not_sent {
            use super::*;

            const LATER: &str = "2026-10-04T10:20:00Z";

            fn edited(at: &str, body: &str) -> Activity {
                Activity {
                    comments: vec![],
                    body_edit: Some(edit(at, "tom", body)),
                    dropped: vec![],
                }
            }

            fn key(at: &str) -> String {
                format!("forward-body-edit body-edit-forwarded {at}")
            }

            #[test]
            fn starts_one_round_with_its_editor_and_the_new_body() {
                let world = World::new();
                world.set_activity(edited(EDITED, "the new brief"));
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
                let decisions = world.decisions();
                assert!(decisions.iter().all(|decision| decision["n"] == 1));
                assert_eq!(
                    decisions[0]["items"],
                    json!([format!("issue-body:{EDITED}")])
                );
                let message = decisions[0]["message"].as_str().unwrap();
                for words in ["Author: tom", "Kind: edited issue body", "the new brief"] {
                    assert!(message.contains(words), "{words}: {message}");
                }
            }

            #[test]
            fn is_read_with_the_comments_in_the_order_they_were_made() {
                let world = World::new();
                world.set_activity(Activity {
                    comments: vec![
                        issue_comment("41", "2026-10-04T10:14:00Z", "before"),
                        issue_comment("42", "2026-10-04T10:16:00Z", "after"),
                    ],
                    ..edited(EDITED, "the new brief")
                });
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 3, .. }));
                assert_eq!(
                    world.decisions()[0]["items"],
                    json!([
                        "issue-comment:41",
                        format!("issue-body:{EDITED}"),
                        "issue-comment:42"
                    ])
                );
            }

            #[test]
            fn that_an_earlier_round_took_starts_no_other_and_a_later_edit_does() {
                let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
                    n: 1,
                    run_ordinal: Some(1),
                    items: vec![format!("issue-body:{EDITED}")],
                    message: "the block".into(),
                }]);
                world.set_activity(edited(EDITED, "the new brief"));
                nothing_starts(&world);

                world.set_activity(edited(LATER, "a newer brief"));
                world.wait(TEN_MINUTES);
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
                assert_eq!(
                    world.decisions()[0]["items"],
                    json!([format!("issue-body:{LATER}")])
                );
            }

            #[test]
            fn is_not_sent_again_into_the_session_of_its_round_and_a_later_edit_is() {
                let mut world = World::new();
                world.set_activity(edited(EDITED, "the new brief"));
                world.round();
                world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
                world.rig.step(&world.run, "turn-read 1");
                assert_eq!(forward_in(&world), outcome(0, false));
                assert!(world.sends().is_empty());

                world.set_activity(edited(LATER, "a newer brief"));
                world.rig.worker.on_send(Ok(1));
                assert_eq!(forward_in(&world), outcome(0, true));
                assert_eq!(world.sends().len(), 1);
            }

            #[test]
            fn whose_send_may_have_typed_starts_no_round() {
                let world = world_between_report_and_pass(vec![step_event(&format!(
                    "send-intent {} 1",
                    key(EDITED)
                ))]);
                world.set_activity(edited(EDITED, "the new brief"));
                nothing_starts(&world);
            }

            #[test]
            fn whose_send_was_refused_on_every_try_starts_a_round() {
                let world = world_between_report_and_pass(vec![
                    step_event(&format!("send-intent {} 1", key(EDITED))),
                    step_event(&format!("send-refused {}", key(EDITED))),
                ]);
                world.set_activity(edited(EDITED, "the new brief"));
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            }
        }
    }

    mod feedback_the_step {
        use super::*;

        #[test]
        fn no_feedback_leaves_the_run_untouched() {
            let world = World::new();
            let before = world.count();
            let calls_before = world.counted();
            assert_eq!(world.go(), FeedbackStep::None);
            // Two reads, and a note that they were made: no write on GitHub, no call to a worker.
            assert_eq!(world.reads(), first_reads(&world));
            let made: Vec<Op> = world.rig.fake.calls()[calls_before..]
                .iter()
                .map(|(op, _)| *op)
                .collect();
            assert_eq!(made, [Op::PrFeedback, Op::ActivitySince]);
            assert!(world.writes().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            assert_eq!(world.count(), before + 1);
            assert_eq!(world.steps_of("feedback-read").len(), 1);
            // And again, as every pass does: the window holds, so nothing is read or written.
            let after = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.count(), after);
            assert_eq!(world.reads().len(), 2);
        }

        #[test]
        fn feedback_is_read_at_most_once_every_ten_minutes_per_run() {
            let world = World::new();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads(), first_reads(&world));
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
            // A millisecond short of ten minutes later: no read, no write, nothing started.
            world.forget_reads();
            let count = world.count();
            world.wait(TEN_MINUTES - Duration::from_millis(1));
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
            assert_eq!(world.count(), count);
            assert!(world.rig.worker.calls().is_empty());
            // Ten minutes later it reads again, and records that read.
            world.wait(Duration::from_millis(1));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads().len(), 2);
            assert_eq!(
                world.steps_of("feedback-read"),
                ["feedback-read 1 0 clean", "feedback-read 1 600000 clean"]
            );
        }

        #[test]
        fn feedback_seconds_of_0_reads_on_every_pass() {
            let mut world = World::new();
            world.rig.settings.fleet.feedback_seconds = 0;
            assert_eq!(world.go(), FeedbackStep::None);
            world.forget_reads();
            world.wait(Duration::from_secs(60));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads().len(), 2);
            assert_eq!(
                world.steps_of("feedback-read"),
                ["feedback-read 1 0 clean", "feedback-read 1 60000 clean"]
            );
        }

        #[test]
        fn feedback_seconds_of_120_waits_120_seconds_between_reads() {
            let mut world = World::new();
            world.rig.settings.fleet.feedback_seconds = 120;
            assert_eq!(world.go(), FeedbackStep::None);
            world.forget_reads();
            world.wait(Duration::from_secs(119));
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
            world.wait(Duration::from_secs(1));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads().len(), 2);
            assert_eq!(
                world.steps_of("feedback-read"),
                ["feedback-read 1 0 clean", "feedback-read 1 120000 clean"]
            );
        }

        #[test]
        fn feedback_that_arrives_between_two_reads_waits_for_the_next_one() {
            let world = World::reviewed();
            // The review is on the pull request, but the run was read a moment ago.
            world.rig.step(&world.run, "feedback-read 1 0 clean");
            world.wait(Duration::from_secs(60));
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            world.wait(TEN_MINUTES);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        }

        #[test]
        fn a_read_that_fails_also_waits_for_the_next_one() {
            let world = World::new();
            world.fail_at(0, false);
            assert!(world.try_go().is_err());
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0"]);
            world.forget_reads();
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
        }

        #[test]
        fn a_missing_or_unreadable_time_of_the_last_read_or_a_clock_set_back_means_the_read_is_due()
        {
            // The time of the last read is a step of the run, measured on the sleep-counting
            // clock under the lease generation it was read under: one of another generation,
            // one in the future (a clock that was reset) and one that cannot be read leave the
            // read due.
            for (name, step) in [
                ("missing", None),
                ("garbage", Some("feedback-read soon")),
                ("empty", Some("feedback-read ")),
                ("negative", Some("feedback-read 1 -5")),
                ("padded with zeros", Some("feedback-read 1 00001")),
                ("another generation", Some("feedback-read 2 59000")),
                ("later than now", Some("feedback-read 1 1000000000")),
            ] {
                let world = World::new();
                if let Some(step) = step {
                    world.rig.step(&world.run, step);
                }
                world.wait(Duration::from_secs(60));
                assert_eq!(world.go(), FeedbackStep::None, "{name}");
                assert_eq!(world.reads(), first_reads(&world), "{name}");
                assert_eq!(
                    world.steps_of("feedback-read").last().map(String::as_str),
                    Some("feedback-read 1 60000 clean"),
                    "{name}"
                );
            }
        }

        #[test]
        fn a_read_that_finds_nothing_is_where_the_next_read_stops_paging() {
            let world = World::new();
            // The first read starts well after the run reached `pr-open`, and is clean.
            world.pad(100);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            let clean = time_of(&world, "feedback-read", " clean");
            assert!(clean > world.seen().pr_open_since.unwrap() + 90_000);
            // The next read pages back only to a minute and a second before that read.
            world.forget_reads();
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(
                world.reads(),
                reads_after(&world, &second_before(clean - 60_000))
            );
        }

        #[test]
        fn a_read_that_fails_does_not_move_the_last_clean_read() {
            let world = World::new();
            world.pad(100);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            let clean = time_of(&world, "feedback-read", " clean");
            world.wait(TEN_MINUTES);
            world.fail_at(world.counted(), false);
            assert!(world.try_go().is_err());
            // The failed read has a step of its own, with no mark of a clean read.
            assert_eq!(
                world.steps_of("feedback-read").last().map(String::as_str),
                Some("feedback-read 1 1200000")
            );
            world.forget_reads();
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(
                world.reads(),
                reads_after(&world, &second_before(clean - 60_000))
            );
        }

        #[test]
        fn a_read_that_finds_feedback_is_not_a_clean_read() {
            let world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
        }

        #[test]
        fn a_clean_read_from_before_the_run_reached_pr_open_is_ignored() {
            // A clean read in an earlier period, written before the pull request's gate passed.
            let world = World::after(&["feedback-read 1 0 clean"]);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.reads(), first_reads(&world));
        }

        #[test]
        fn a_garbled_clean_time_means_no_clean_read() {
            for (name, step) in [
                ("garbage", "feedback-read 1 0 soon"),
                ("empty", "feedback-read 1 0 "),
                ("none", "feedback-read 1 0"),
                ("more", "feedback-read 1 0 clean again"),
            ] {
                let world = World::new();
                world.pad(100);
                world.rig.step(&world.run, step);
                world.wait(TEN_MINUTES);
                assert_eq!(world.go(), FeedbackStep::None, "{name}");
                assert_eq!(world.reads(), first_reads(&world), "{name}");
            }
        }

        #[test]
        fn the_time_of_a_new_read_keeps_the_clean_time_of_the_read_before() {
            // The runner's file kept the time of the last read and, on a line of its own, the
            // last clean one; a ledger step holds each read, so a new read's step leaves the
            // clean read before it where it is.
            let world = World::new();
            world.pad(100);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            let clean = time_of(&world, "feedback-read", " clean");
            world.rig.step(&world.run, "feedback-read 1 1200000");
            world.forget_reads();
            world.wait(TEN_MINUTES * 2);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(
                world.reads(),
                reads_after(&world, &second_before(clean - 60_000))
            );
        }

        #[test]
        fn a_decided_relaunch_is_finished_within_the_ten_minutes_without_a_read() {
            let world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            let reads_made = world.reads();
            assert_eq!(reads_made.len(), 2);
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            // The decision's own pass read the feedback a moment ago: nothing is read again.
            assert_eq!(world.reads(), reads_made);
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
            assert_eq!(world.labels(), ["factory:building"]);
        }

        #[test]
        fn after_a_feedback_relaunch_feedback_is_read_from_the_pass_the_run_came_back_to_pr_open_on()
         {
            let mut world = World::reviewed();
            world.round();
            // The session ran, and the gate passed again later: the run is back in `pr-open`.
            world.pad(100);
            passed_gate(&world.rig, &world.run);
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            world.forget_reads();
            world.set_feedback(vec![]);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            // The window starts over at that pass, so what the feedback session posted as the
            // factory's login while it built is never read as new feedback.
            let again = world.seen().pr_open_since.unwrap();
            assert_eq!(again, world.seen().pass.unwrap().at_ms);
            let since = second_before(again);
            assert_eq!(world.reads(), reads(&since, &since));
        }

        #[test]
        fn the_feedback_is_asked_of_the_instructors_only() {
            let mut world = World::new();
            world.rig.config.instructors = vec!["rawphp".into(), "tom".into()];
            assert_eq!(world.go(), FeedbackStep::None);
            let seen = world.seen();
            let since = second_before(seen.pr_open_since.unwrap());
            let reached = second_before(seen.pr_open_reached_ms.unwrap());
            assert_eq!(
                world.reads(),
                vec![
                    format!("feedback 12 {reached} {reached} rawphp,tom"),
                    format!("activity {ISSUE} {since} rawphp,tom"),
                ]
            );
        }
    }

    mod feedback_a_round {
        use super::*;

        #[test]
        fn an_issue_comment_forwarded_or_reported_as_dropped_while_building_is_not_read_as_feedback()
         {
            let mut world = World::new();
            world.rig.write(
                &world.run,
                Event::CommentForwarded {
                    comment_id: "42".into(),
                },
            );
            world.rig.step(&world.run, "comment-dropped 43");
            world.set_activity(activity(vec![
                issue_comment("42", "2026-10-04T11:00:00Z", "forwarded"),
                issue_comment("43", "2026-10-04T11:01:00Z", "dropped"),
            ]));
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            // The filter is per id: a third comment in the same answer is relaunched alone.
            world.set_activity(activity(vec![
                issue_comment("42", "2026-10-04T11:00:00Z", "forwarded"),
                issue_comment("43", "2026-10-04T11:01:00Z", "dropped"),
                issue_comment("44", "2026-10-04T11:02:00Z", "new"),
            ]));
            world.wait(TEN_MINUTES);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["issue-comment:44"]));
            world.rig.view = round_view();
        }

        #[test]
        fn feedback_forwarded_into_a_paused_session_is_not_sent_again_by_a_relaunch() {
            let world = World::reviewed();
            // While the run was `building` and the session was waiting, the review went into it.
            world.rig.write(
                &world.run,
                Event::FeedbackForwarding {
                    n: 1,
                    run_ordinal: Some(1),
                    items: vec!["review:11".into()],
                    message: "the block".into(),
                },
            );
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        const REVIEW_LINE: &str = "The factory's gate session checks the acceptance criteria. The suite and the factory review run outside your session. Do not run `factory.gate`. Do not run the persona panel. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`. Merge the base branch only when your branch conflicts with it, when a required check failed because of a change on it, or when you need code that landed there, not each time it moves. Check for a conflict once, just before you report. After a merge, compile and run only the tests that cover the files the merge conflicted in and the files you changed. This replaces any rule in the skill to merge whenever the base moves.";

        #[test]
        fn a_feedback_round_carries_the_review_line_only_with_review_gate_on() {
            for on in [true, false] {
                let mut world = World::reviewed();
                world.rig.config.review_gate = on;
                world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
                assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
                world.rig.worker.on_create(Ok(fresh()));
                assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
                world.rig.view = round_view();
                world.rig.worker.on_start_session(Ok(round_session()));
                assert!(matches!(world.go(), FeedbackStep::Started { .. }));
                let Call::StartSession { first: sent, .. } = world.starts().remove(0) else {
                    unreachable!()
                };
                let base = block(&[review(11, "2026-10-04T11:00:00Z")]);
                assert_eq!(sent, messages::reviewed(base, on));
                let body = sent.body.unwrap_or_default();
                assert_eq!(body.matches(REVIEW_LINE).count(), usize::from(on), "{body}");
            }
        }

        #[test]
        fn feedback_too_long_for_one_message_keeps_the_launch_s_words_and_the_review_line() {
            for on in [true, false] {
                let mut world = World::new();
                let long = pr_comment(3, "2026-10-04T11:00:00Z", &"\u{1F600}".repeat(20_000));
                world.set_feedback(vec![long.clone()]);
                world.rig.config.review_gate = on;
                world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
                world.round();
                let Call::StartSession { first: sent, .. } = world.starts().remove(0) else {
                    unreachable!()
                };
                if !on {
                    assert_eq!(sent, block(std::slice::from_ref(&long)));
                }
                let body = sent.body.unwrap_or_default();
                assert!(body.len() <= messages::BODY_LIMIT, "{}", body.len());
                assert!(
                    body.starts_with("The factory daemon launched this session unattended"),
                    "{}",
                    body.chars().take(80).collect::<String>()
                );
                assert_eq!(body.matches(REVIEW_LINE).count(), usize::from(on));
                assert!(body.contains(messages::END_WITH_DONE));
                let kept = body.matches('\u{1F600}').count();
                assert!(kept > 14_000, "{kept} kept");
                assert!(body.ends_with(&format!(
                    "\n[Read all of this text with: gh api repos/{REPO}/issues/comments/3 --jq .body]\n\n[The factory cut this feedback at {kept} characters.]"
                )));
            }
        }

        #[test]
        fn an_instructor_review_relaunches_a_session_on_the_pr_branch_with_its_inline_comments() {
            let mut world = World::reviewed();
            world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
            let first = block(&[review(11, "2026-10-04T11:00:00Z")]);
            // The pass that decides: the label, the pull request and the decision, in order.
            assert_eq!(
                world.go(),
                FeedbackStep::Decided {
                    round: 1,
                    pr: 12,
                    items: 1
                }
            );
            let body = first.body.clone().unwrap();
            assert!(body.contains("Inline comment: src/a.rs:7\n"), "{body}");
            assert!(body.contains("use a better name"), "{body}");
            assert!(body.contains("git push origin HEAD:feat/pr-12"), "{body}");
            let decisions = world.decisions();
            assert_eq!(decisions[0]["n"], 1);
            assert_eq!(decisions[0]["branch"], BRANCH);
            assert_eq!(decisions[0]["items"], json!(["review:11"]));
            assert_eq!(decisions[0]["message"], body.as_str());
            let names = world.rig.names(&world.run);
            assert_eq!(
                &names[names.len() - 4..],
                [
                    "feedback_relaunching",
                    "step_changed",
                    "state_changed",
                    "feedback_relaunching"
                ],
                "the decision, the machine, the move, and the decision again"
            );
            assert_eq!(
                world.steps_of("feedback-machine"),
                [format!("feedback-machine 1 {}", m1())]
            );
            // GitHub: the pull request a draft again, the issue ours and `building`.
            assert_eq!(world.labels(), ["factory:building"]);
            assert_eq!(world.assignees(), [LOGIN]);
            assert_eq!(world.counted_of(Op::MarkPrDraft, Some("12")), 1);
            let building: Vec<String> = world
                .writes()
                .into_iter()
                .filter(|write| write.contains("Factory status:** building"))
                .collect();
            assert_eq!(building.len(), 1, "{building:?}");
            assert!(
                building[0].contains("- Machine: foundry-w1"),
                "{building:?}"
            );
            let moved = world
                .events()
                .into_iter()
                .rev()
                .find(|event| event.event == "state_changed")
                .unwrap();
            assert_eq!(moved.data["from"], "pr-open");
            assert_eq!(moved.data["to"], "building");
            assert!(world.rig.worker.calls().is_empty(), "no workspace is live");
            // The pass that asks for the workspace: on the pull request's branch, with its own
            // setup, named for the round.
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            let Call::Create { target, request } = world.creates().remove(0) else {
                unreachable!()
            };
            assert_eq!(target, Target::Machine(m1()));
            assert_eq!(
                request,
                CreateWorkspace {
                    project: project_id(),
                    name: "fac/8-1-f1".into(),
                    checkout: Checkout::Branch {
                        name: BRANCH.into()
                    },
                    setup: Setup::Own,
                    tag: FactoryTag {
                        project: project_id(),
                        run: world.run.to_string(),
                    },
                    turn_mode: Default::default(),
                    login: None,
                }
            );
            assert_eq!(
                world.steps_of("feedback-"),
                [
                    "feedback-read 1 0 found".to_string(),
                    format!("feedback-machine 1 {}", m1()),
                    "feedback-requested 1 fac/8-1-f1".to_string(),
                    format!("feedback-workspace 1 {}", fresh()),
                ]
            );
            // The pass that starts the session, with the first message and the launch line.
            world.rig.view = round_view();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                world.go(),
                FeedbackStep::Started {
                    round: 1,
                    session: round_session()
                }
            );
            let Call::StartSession {
                workspace,
                project,
                login,
                model,
                effort,
                first: sent,
            } = world.starts().remove(0)
            else {
                unreachable!()
            };
            assert_eq!(
                (
                    workspace,
                    project,
                    login.as_str(),
                    model.as_str(),
                    effort.as_str()
                ),
                (fresh(), project_id(), LOGIN, "opus", "high")
            );
            assert_eq!(sent, first);
            assert!(world.steps().contains(&"feedback-sending 1".to_string()));
            let launch = world.launches().pop().unwrap();
            assert_eq!(launch["thread_id"], round_session().to_string());
            assert_eq!(launch["worktree"], fresh().to_string());
            assert_eq!(launch["branch"], BRANCH);
            assert_eq!(launch["base"], "main");
            assert_eq!(launch["title"], "Make it faster");
            assert_eq!(
                launch["resumed_from"],
                json!({"run": world.run.to_string(), "branch": BRANCH})
            );
            // The status comment is written again once the session is known, naming it (the
            // comment hides the id itself, as it hides any long word).
            let (op, status) = world.rig.fake.writes().pop().unwrap();
            assert_eq!(op, Op::EditIssueComment, "{status}");
            assert!(status.contains("Factory status:** building"), "{status}");
            assert!(status.contains("- Machine: foundry-w1"), "{status}");
            assert!(!status.contains("Session: none"), "{status}");
            // The same run: no gate attempt, nothing run on the gate.
            let seen = world.seen();
            assert_eq!(seen.feedback_relaunches, 1);
            assert_eq!(seen.thread_id, Some(round_session().to_string()));
            assert_eq!(seen.state, Some(State::Building));
            assert_eq!(seen.resumed_from.as_deref(), Some(BRANCH));
            assert!(
                !world
                    .events()
                    .iter()
                    .any(|e| e.event == "gate_regate" || e.event == "gate_sent_back")
            );
        }

        #[test]
        fn a_review_a_conversation_comment_and_an_issue_comment_make_one_relaunch_in_time_order() {
            let world = World::new();
            let mut late = review(11, "2026-10-04T12:00:00Z");
            late.created_at = "2026-10-04T12:00:00Z".into();
            world.set_feedback(vec![
                late.clone(),
                pr_comment(21, "2026-10-04T11:00:00Z", "pr first"),
            ]);
            world.set_activity(activity(vec![issue_comment(
                "42",
                "2026-10-04T13:00:00Z",
                "issue last",
            )]));
            assert_eq!(
                world.go(),
                FeedbackStep::Decided {
                    round: 1,
                    pr: 12,
                    items: 3
                }
            );
            assert_eq!(
                world.decisions()[0]["items"],
                json!(["pr-comment:21", "review:11", "issue-comment:42"])
            );
            let issue = item(
                "issue-comment:42",
                ItemKind::IssueComment,
                "2026-10-04T13:00:00Z",
                "issue last",
            );
            let want = block(&[
                pr_comment(21, "2026-10-04T11:00:00Z", "pr first"),
                late,
                issue,
            ]);
            assert_eq!(world.decisions()[0]["message"], want.body.unwrap().as_str());
        }

        #[test]
        fn an_item_that_was_sent_is_not_sent_again_and_neither_is_an_edited_one() {
            let mut world = World::reviewed();
            world.set_activity(activity(vec![issue_comment(
                "42",
                "2026-10-04T13:00:00Z",
                "issue",
            )]));
            world.round();
            // The session did its work and the gate passed again: the run is back in `pr-open`,
            // its workspace archived.
            world.rig.view = fleet().build();
            passed_gate(&world.rig, &world.run);
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            // The same items are still on GitHub, one of them edited since.
            let mut edited = review(11, "2026-10-04T11:00:00Z");
            edited.body = "Edited: never mind".into();
            world.set_feedback(vec![edited]);
            world.set_activity(activity(vec![issue_comment(
                "42",
                "2026-10-04T13:00:00Z",
                "edited issue comment",
            )]));
            world.wait(TEN_MINUTES);
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.starts().len(), 1);
            assert_eq!(world.count(), count + 1, "the read's own step only");
            // A new item is sent, alone, as the second round.
            world.set_feedback(vec![
                review(11, "2026-10-04T11:00:00Z"),
                pr_comment(30, "2026-10-04T14:00:00Z", "one more"),
            ]);
            world.wait(TEN_MINUTES);
            assert_eq!(
                world.go(),
                FeedbackStep::Decided {
                    round: 2,
                    pr: 12,
                    items: 1
                }
            );
            let decided = world.decisions();
            assert_eq!(decided.len(), 4, "each round writes its decision twice");
            assert_eq!(decided[2]["n"], 2);
            assert_eq!(decided[2]["items"], json!(["pr-comment:30"]));
            assert_eq!(world.seen().feedback_relaunches, 2);
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(
                world.steps_of("feedback-requested"),
                [
                    "feedback-requested 1 fac/8-1-f1",
                    "feedback-requested 2 fac/8-1-f2"
                ]
            );
        }

        #[test]
        fn a_run_that_reached_pr_open_with_its_build_workspace_still_showing_has_it_archived_before_the_relaunch()
         {
            let mut world = World::reviewed();
            world.rig.view = fleet()
                .workspace(
                    workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()),
                )
                .build();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            // The archive of the earlier workspace is recorded, then asked for; the new
            // workspace is not asked for in the same pass.
            assert_eq!(
                world.steps_of("feedback-archiv"),
                [
                    format!("feedback-archiving 1 {}", old()),
                    "feedback-archive-asked 1".to_string()
                ]
            );
            assert_eq!(
                world.rig.worker.calls(),
                vec![Call::Archive { workspace: old() }]
            );
            // While it still shows on a machine that is heard from, the archive is asked again
            // and nothing is created.
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Archive));
            assert_eq!(world.archives().len(), 2);
            assert!(world.creates().is_empty());
            // Once it shows archived the workspace is made.
            world.rig.view = fleet().build();
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(world.creates().len(), 1);
            assert_eq!(world.archives().len(), 2);
            world.rig.view = round_view();
        }

        /// A pass cut after the archive of the earlier workspace was recorded and before it was
        /// recorded asked: the next pass asks for the archive of the recorded workspace again,
        /// and nothing is created while it shows.
        #[test]
        fn a_pass_cut_between_the_archive_and_its_record_asks_for_the_same_archive_again() {
            let showing = || {
                fleet()
                    .workspace(
                        workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()),
                    )
                    .build()
            };
            let mut found = false;
            for checks in 0..40 {
                let mut world = World::reviewed();
                world.rig.view = showing();
                world.rig.guard = Box::new(HeldFor::new(checks));
                let cut = world.try_go().is_err();
                let asked = world.archives().len();
                world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
                let between = !world.steps_of("feedback-archiving").is_empty()
                    && world.steps_of("feedback-archive-asked").is_empty();
                if between {
                    found = true;
                    let label = format!("cut after {checks} checks");
                    assert!(
                        matches!(world.go(), FeedbackStep::Decided { .. }),
                        "{label}"
                    );
                    assert_eq!(world.steps_of("feedback-archive-asked").len(), 1, "{label}");
                    assert_eq!(
                        world.go(),
                        FeedbackStep::Preparing(Wait::Archive),
                        "{label}"
                    );
                    assert!(world.creates().is_empty(), "{label}");
                    world.rig.view = fleet().build();
                    world.rig.worker.on_create(Ok(fresh()));
                    assert_eq!(
                        world.go(),
                        FeedbackStep::Preparing(Wait::Workspace),
                        "{label}"
                    );
                    assert_eq!(world.creates().len(), 1, "{label}");
                    let archives = world.archives();
                    assert_eq!(archives.len(), asked + 2, "{label}: {archives:?}");
                    assert!(
                        archives
                            .iter()
                            .all(|call| *call == Call::Archive { workspace: old() }),
                        "{label}: {archives:?}"
                    );
                }
                if !cut {
                    break;
                }
            }
            assert!(found, "a pass was cut between the archive and its record");
        }

        #[test]
        fn a_workspace_on_a_machine_unreachable_for_15_minutes_is_not_waited_for() {
            let mut world = World::reviewed();
            let gone = MachineId(uuid::Uuid::from_u128(0x3));
            let mut record =
                workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into());
            record.owner = gone;
            world.rig.view = fleet()
                .workspace(record.clone())
                .unreachable(gone, Duration::from_secs(14 * 60))
                .build();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(
                world.archives().len(),
                1,
                "asked once, in the decision's pass"
            );
            world.rig.view = fleet()
                .workspace(record)
                .unreachable(gone, Duration::from_secs(14 * 60))
                .build();
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Archive));
            let mut record =
                workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into());
            record.owner = gone;
            world.rig.view = fleet()
                .workspace(record)
                .unreachable(gone, Duration::from_secs(15 * 60))
                .build();
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(world.creates().len(), 1);
        }

        #[test]
        fn a_round_with_every_run_slot_held_waits_in_pr_open_and_adds_nothing_to_worked_time() {
            // The read that found the feedback is the one step written for the wait (a found
            // read: `feedback-read <generation> <ms> found`); nothing else is, and the wait
            // adds nothing to the time worked.
            let world = World::reviewed();
            world.pad(100);
            let before = world.count();
            let worked = world.seen().worked_ms;
            let mut none_free = slots(0);
            let mut reserved = Reserved::default();
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                FeedbackStep::Waiting {
                    reason: NO_SLOT.into()
                }
            );
            // Only the read's step is written to the ledger, nothing to GitHub, and no worker
            // is asked.
            assert_eq!(world.count(), before + 1);
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
            assert!(world.writes().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            assert_eq!(world.labels(), ["factory:pr-open"]);
            // The issue stays `pr-open`, and the wait counts for nothing.
            world.wait(Duration::from_secs(3600));
            world.pad(100);
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                FeedbackStep::Waiting {
                    reason: NO_SLOT.into()
                }
            );
            let seen = world.seen();
            assert_eq!(seen.state, Some(State::PrOpen));
            assert_eq!(seen.worked_ms, worked);
            assert_eq!(seen.working_since, None);
            // The feedback is read again when a slot is free, and the round starts then.
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.labels(), ["factory:building"]);
        }

        #[test]
        fn a_waiting_round_reads_github_once_every_feedback_seconds_and_is_still_reported_waiting()
        {
            let world = World::reviewed();
            let worked = world.seen().worked_ms;
            let mut none_free = slots(0);
            let mut reserved = Reserved::default();
            let waiting = FeedbackStep::Waiting {
                reason: NO_SLOT.into(),
            };
            // The first pass reads, finds the review, and cannot start the round.
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                waiting
            );
            assert_eq!(world.reads(), first_reads(&world));
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
            // The passes before `feedback_seconds` are over ask GitHub nothing, write nothing and
            // say the same.
            world.forget_reads();
            let (calls, count) = (world.counted(), world.count());
            for _ in 0..9 {
                world.wait(Duration::from_secs(60));
                assert_eq!(
                    world.try_pass(&mut none_free, &mut reserved).unwrap(),
                    waiting
                );
            }
            assert_eq!(world.counted(), calls);
            assert!(world.reads().is_empty());
            assert_eq!(world.count(), count);
            assert!(world.writes().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            // At `feedback_seconds` it reads again: from the same floor, as a found read is no
            // clean one.
            world.wait(Duration::from_secs(60));
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                waiting
            );
            assert_eq!(world.reads(), first_reads(&world));
            assert_eq!(
                world.steps_of("feedback-read"),
                ["feedback-read 1 0 found", "feedback-read 1 600000 found"]
            );
            // The wait is no work.
            let seen = world.seen();
            assert_eq!(seen.state, Some(State::PrOpen));
            assert_eq!(seen.worked_ms, worked);
            assert_eq!(seen.working_since, None);
        }

        #[test]
        fn a_waiting_round_starts_on_the_first_pass_a_slot_is_free_before_the_next_read_is_due() {
            let world = World::reviewed();
            let mut none_free = slots(0);
            let mut reserved = Reserved::default();
            assert!(matches!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                FeedbackStep::Waiting { .. }
            ));
            world.forget_reads();
            world.wait(Duration::from_secs(60));
            let reads = first_reads(&world);
            // A slot is free: the feedback is read now, though no read is due, and decided.
            let step = world.go();
            assert_eq!(
                step,
                FeedbackStep::Decided {
                    round: 1,
                    pr: 12,
                    items: 1
                }
            );
            assert_eq!(world.reads(), reads);
            assert_eq!(world.labels(), ["factory:building"]);
        }

        #[test]
        fn a_round_waiting_for_a_machine_reads_once_per_window_and_starts_when_one_can_take_it() {
            let mut world = World::reviewed();
            // The only machine is at its limit of sessions.
            world.rig.view = fleet_with(4).build();
            let FeedbackStep::Waiting { reason } = world.go() else {
                panic!("expected a wait");
            };
            assert!(reason.starts_with("mac:"), "{reason}");
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
            world.forget_reads();
            let (calls, count) = (world.counted(), world.count());
            world.wait(Duration::from_secs(60));
            assert_eq!(world.go(), FeedbackStep::Waiting { reason });
            assert_eq!(world.counted(), calls);
            assert_eq!(world.count(), count);
            // The machine has room: the next pass reads and decides.
            world.rig.view = fleet().build();
            world.wait(Duration::from_secs(60));
            let reads = first_reads(&world);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.reads(), reads);
        }

        #[test]
        fn a_round_waits_when_placement_has_no_machine() {
            let mut world = World::reviewed();
            // The only machine is at its limit of sessions.
            world.rig.view = fleet_with(4).build();
            let before = world.count();
            let step = world.go();
            let FeedbackStep::Waiting { reason } = step else {
                panic!("expected a wait, got {step:?}");
            };
            assert!(reason.starts_with("mac:"), "{reason}");
            // Only the found read's step is written.
            assert_eq!(world.count(), before + 1);
            assert!(world.writes().is_empty());
            assert_eq!(world.labels(), ["factory:pr-open"]);
            // No machine at all.
            world.rig.view = StoreView::builder().build();
            assert!(matches!(world.go(), FeedbackStep::Waiting { .. }));
            assert_eq!(world.count(), before + 1);
        }

        #[test]
        fn two_runs_in_one_pass_do_not_both_take_the_last_run_slot() {
            let world = World::reviewed();
            let second = RunId::new(REPO, 9, 1).unwrap();
            pr_open_after(&world.rig, &second, &[]);
            let mut last = slots(1);
            let mut reserved = Reserved::default();
            let first = advance(
                &world.ctx(),
                &world.run,
                &shared(),
                &mut last,
                &mut reserved,
            );
            assert!(matches!(first, Ok(FeedbackStep::Decided { .. })));
            assert_eq!(last.runs_free, 0);
            let other = advance(&world.ctx(), &second, &shared(), &mut last, &mut reserved);
            assert_eq!(
                other.unwrap(),
                FeedbackStep::Waiting {
                    reason: NO_SLOT.into()
                }
            );
            assert!(
                world
                    .rig
                    .events(&second)
                    .iter()
                    .all(|event| event.event != "feedback_relaunching")
            );
        }

        #[test]
        fn two_runs_in_one_pass_do_not_both_land_on_the_machine_with_one_session_of_room() {
            let world = World::reviewed();
            let second = RunId::new(REPO, 9, 1).unwrap();
            pr_open_after(&world.rig, &second, &[]);
            let mut room = slots(2);
            let mut reserved = Reserved::default();
            let one = shared_with(1);
            let first = advance(&world.ctx(), &world.run, &one, &mut room, &mut reserved);
            assert!(matches!(first, Ok(FeedbackStep::Decided { .. })));
            let other = advance(&world.ctx(), &second, &one, &mut room, &mut reserved).unwrap();
            let FeedbackStep::Waiting { reason } = other else {
                panic!("expected a wait, got {other:?}");
            };
            assert!(reason.starts_with("mac:"), "{reason}");
            assert_eq!(room.runs_free, 1, "a round that waits takes no slot");
        }

        #[test]
        fn an_issue_the_runner_left_in_pr_open_with_no_foundry_run_is_not_read_for_feedback() {
            let rig = Rig::on_fake();
            rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
            rig.fake
                .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
            rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
            let run = run_id(1);
            let world = World::of(rig, run);
            assert_eq!(world.go(), FeedbackStep::None);
            // No call to GitHub, none to a worker, and nothing written to the ledger.
            assert_eq!(world.counted(), 0);
            assert!(world.reads().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.events().is_empty());
            // A run that only began, with no session and no gate pass, is not read either.
            world
                .rig
                .step(&world.run, &format!("approved {LABELED_AT}"));
            world.rig.write(
                &world.run,
                Event::Claimed {
                    machine: m1().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.counted(), 0);
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_run_that_is_not_waiting_in_pr_open_is_left_alone() {
            // Building, with a session: the feedback step does nothing and asks GitHub nothing.
            let rig = Rig::on_fake();
            let run = run_id(1);
            pr_open_after(&rig, &run, &[]);
            rig.moved(&run, State::PrOpen, State::Building);
            rig.fake
                .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
            let building = World::of(rig, run);
            assert_eq!(building.go(), FeedbackStep::None);
            assert_eq!(building.counted(), 0);
            // Finished.
            let finished = World::reviewed();
            finished
                .rig
                .ledger
                .finish(
                    &finished.run,
                    crate::factory::ledger::events::Outcome::PrOpen,
                    None,
                    None,
                    &Cause::new(CauseStep::Gate, "seed"),
                    None,
                )
                .unwrap();
            assert_eq!(finished.go(), FeedbackStep::None);
            assert_eq!(finished.counted(), 0);
            // Stuck.
            let stuck = World::reviewed();
            stuck.rig.moved(&stuck.run, State::PrOpen, State::Stuck);
            assert_eq!(stuck.go(), FeedbackStep::None);
            assert_eq!(stuck.counted(), 0);
            // A stop asked for of a building run is the stop step's. (The line of a run in
            // `pr-open` is the gate's stale one, and the run is read: see the next case.)
            let stopping = World::reviewed();
            stopping.rig.write(
                &stopping.run,
                Event::StopRequested {
                    by: "operator".into(),
                },
            );
            stopping
                .rig
                .moved(&stopping.run, State::PrOpen, State::Building);
            assert_eq!(stopping.go(), FeedbackStep::None);
            assert_eq!(stopping.counted(), 0);
        }

        #[test]
        fn a_pr_open_run_with_a_stale_stop_line_has_its_feedback_read_as_the_runners_does() {
            // The runner's feedback.ts does not look at the stop request: the line a stop left
            // before the gate passed is still on the ledger, and the instructors are heard.
            let world = World::reviewed();
            world.rig.write(
                &world.run,
                Event::StopRequested {
                    by: "operator".into(),
                },
            );
            // The line is older than the move to pr-open in a real run; here it is newest.
            assert!(world.seen().stop_requested);
            assert_eq!(world.seen().state, Some(State::PrOpen));
            let first = first_reads(&world);
            assert_eq!(
                world.go(),
                FeedbackStep::Decided {
                    round: 1,
                    pr: 12,
                    items: 1
                }
            );
            assert_eq!(world.reads(), first);
            assert_eq!(world.decisions().len(), 2);
        }

        #[test]
        fn a_project_whose_repo_is_spelled_in_another_case_still_has_its_round_decided() {
            let mut world = World::reviewed();
            world.rig.project.repo = "RawPHP/SoftFac".into();
            assert!(matches!(world.go(), FeedbackStep::Decided { round: 1, .. }));
        }

        #[test]
        fn a_run_of_another_repo_is_left_alone_and_nothing_is_touched() {
            let world = World::reviewed();
            let other = RunId::new("acme/widgets", 8, 1).unwrap();
            pr_open_after(&world.rig, &other, &[]);
            let count = world.rig.events(&other).len();
            let step = advance(
                &world.ctx(),
                &other,
                &shared(),
                &mut slots(1),
                &mut Reserved::default(),
            );
            assert_eq!(step.unwrap(), FeedbackStep::None);
            assert_eq!(world.counted(), 0);
            assert_eq!(world.rig.events(&other).len(), count);
        }

        #[test]
        fn a_re_gate_in_progress_is_left_to_the_gate() {
            let world = World::reviewed();
            world.rig.write(
                &world.run,
                Event::GateRegate {
                    sha: HEAD.into(),
                    base_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into(),
                    previous_base_sha: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
                    conflict: false,
                },
            );
            assert!(world.seen().regating);
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.counted(), 0);
        }

        #[test]
        fn a_pending_re_gate_relaunch_holds_feedback_back_without_a_re_gate_on_record() {
            let world = World::reviewed();
            world.rig.write(
                &world.run,
                Event::RegateRelaunching {
                    attempt: 2,
                    branch: BRANCH.into(),
                    message: "boom".into(),
                },
            );
            assert!(!world.seen().regating);
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.counted(), 0);
            assert_eq!(world.count(), count, "nothing is written");
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_re_gate_relaunch_whose_session_is_recorded_is_left_to_the_gate() {
            let world = World::reviewed();
            world.rig.write(
                &world.run,
                Event::RegateRelaunching {
                    attempt: 2,
                    branch: BRANCH.into(),
                    message: "boom".into(),
                },
            );
            world.rig.write(
                &world.run,
                Event::SessionLaunched {
                    thread_id: round_session().to_string(),
                    worktree: Some(fresh().to_string()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None::<ResumedFrom>,
                    base: Some("main".into()),
                    title: None,
                },
            );
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.counted(), 0);
            assert_eq!(world.count(), count);
        }
    }

    mod factory_build_session {
        use super::*;
        use foundry_proto::messages::FACTORY_RUN_SINCE;

        fn round_view_speaking(protocol: u16) -> StoreView {
            fleet()
                .speaks(m1(), protocol)
                .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                    w.branch = BRANCH.into();
                    w.setup = Some(setup_terminal());
                }))
                .terminal(terminal_record(TerminalState::Exited, Some(0)))
                .build()
        }

        fn started_on(protocol: u16) -> World {
            let mut world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view_speaking(protocol);
            world.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                world.go(),
                FeedbackStep::Started {
                    round: 1,
                    session: round_session()
                }
            );
            world
        }

        #[test]
        fn a_feedback_rounds_session_names_its_run_on_a_machine_that_speaks_factory_run() {
            let world = started_on(FACTORY_RUN_SINCE);
            assert_eq!(world.rig.worker.started_runs(), [Some(world.run.clone())]);
        }

        #[test]
        fn a_feedback_rounds_session_on_an_older_machine_names_no_run() {
            let world = started_on(FACTORY_RUN_SINCE - 1);
            assert_eq!(world.rig.worker.started_runs(), [None]);
        }
    }

    mod codex_builds;

    mod whole_suite_elsewhere {
        use super::*;
        use foundry_proto::messages::SUITE_ELSEWHERE_SINCE;

        fn told_on(protocol: u16, review: bool) -> Vec<bool> {
            let mut world = World::reviewed();
            world.rig.config.review_gate = review;
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = fleet()
                .speaks(m1(), protocol)
                .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                    w.branch = BRANCH.into();
                    w.setup = Some(setup_terminal());
                }))
                .terminal(terminal_record(TerminalState::Exited, Some(0)))
                .build();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            world.rig.worker.started_suites_elsewhere()
        }

        #[test]
        fn a_feedback_rounds_new_session_is_told_when_review_is_on() {
            assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, true), [true]);
        }

        #[test]
        fn a_feedback_rounds_new_session_is_not_told_when_review_is_off() {
            assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, false), [false]);
        }

        #[test]
        fn a_feedback_rounds_new_session_on_an_older_machine_is_not_told() {
            assert_eq!(told_on(SUITE_ELSEWHERE_SINCE - 1, true), [false]);
        }
    }

    mod sent_back_by_the_queue {
        use super::*;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const LINK: &str = "https://github.com/o/r/actions/runs/7";

        fn sent_back(world: &World, why: &str) {
            world
                .rig
                .step(&world.run, &format!("queue-sent-back {HEAD} {why}"));
            world.rig.step(&world.run, "resolve-conflicts-asked");
        }

        fn told(world: &World) -> String {
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            let decisions = world.decisions();
            let last = decisions.last().unwrap();
            assert_eq!(last["items"], json!(["resolve-conflicts"]));
            last["message"].as_str().unwrap().to_owned()
        }

        #[test]
        fn the_session_is_told_the_checks_the_run_and_to_merge_the_default_branch_first() {
            let world = World::new();
            sent_back(&world, &format!("checks {LINK} rust, web tests"));
            let message = told(&world);
            let merge = message
                .find("git fetch origin main && git merge origin/main")
                .unwrap_or_else(|| panic!("no merge in {message}"));
            let fix = message
                .find("Then make them pass")
                .unwrap_or_else(|| panic!("no fix in {message}"));
            assert!(merge < fix, "{message}");
            assert!(message.contains("rust, web tests"), "{message}");
            assert!(message.contains(LINK), "{message}");
            assert!(
                !message.contains("conflicts with its base branch"),
                "{message}"
            );
        }

        #[test]
        fn a_step_with_no_link_names_the_checks_and_links_nothing() {
            let world = World::new();
            sent_back(&world, "checks rust");
            let message = told(&world);
            assert!(message.contains("failed on it: rust."), "{message}");
            assert!(!message.contains("Its run"), "{message}");
        }

        #[test]
        fn a_conflict_gets_the_words_of_a_press_on_resolve_conflicts() {
            let world = World::new();
            sent_back(&world, "conflict");
            let message = told(&world);
            assert!(
                message.contains(&messages::resolve_conflicts_text("main")),
                "{message}"
            );
        }

        #[test]
        fn a_round_that_asks_for_a_merge_says_once_what_to_do_about_a_closed_folder() {
            for why in ["conflict", "checks rust"] {
                for review_gate in [false, true] {
                    let mut world = World::new();
                    world.rig.config.review_gate = review_gate;
                    sent_back(&world, why);
                    let message = told(&world);
                    assert!(message.contains("git merge origin/main"), "{message}");
                    assert_eq!(
                        message
                            .matches("the sandbox keeps that folder closed to this session")
                            .count(),
                        1,
                        "{message}"
                    );
                    assert_eq!(message.matches("under .claude/").count(), 1, "{message}");
                }
            }
        }

        #[test]
        fn a_later_press_does_not_repeat_the_checks_an_earlier_round_was_told() {
            let world = World::new();
            world
                .rig
                .step(&world.run, &format!("queue-sent-back {HEAD} checks rust"));
            world.rig.write(
                &world.run,
                Event::FeedbackRelaunching {
                    n: 1,
                    branch: BRANCH.into(),
                    items: vec!["resolve-conflicts".into()],
                    left: vec![],
                    message: "earlier".into(),
                },
            );
            world.rig.step(&world.run, "resolve-conflicts-asked");
            let events = world.rig.ledger.read(&world.run).unwrap();
            assert_eq!(why_asked(&events), None);
        }
    }

    mod the_round_a_review_is_carried_through {
        use super::*;

        const TIP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

        fn asked(world: World, why: Option<&str>) -> World {
            world.rig.fake.set_tip(REPO, "main", TIP);
            if let Some(why) = why {
                world
                    .rig
                    .step(&world.run, &format!("queue-sent-back {SHA} {why}"));
            }
            world.rig.step(&world.run, "resolve-conflicts-asked");
            world
        }

        fn records(world: &World) -> Vec<String> {
            world.steps_of("resolve-conflicts-from")
        }

        #[test]
        fn is_recorded_with_the_head_it_started_on_and_the_commit_it_merges_in() {
            for why in [None, Some("conflict")] {
                let world = asked(World::new(), why);
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
                assert_eq!(
                    records(&world),
                    [format!("resolve-conflicts-from 1 {SHA} {TIP}")],
                    "{why:?}"
                );
            }
        }

        #[test]
        fn is_not_recorded_when_it_also_carries_feedback_or_failed_checks() {
            let feedback = asked(World::reviewed(), None);
            assert!(matches!(
                feedback.go(),
                FeedbackStep::Decided { items: 2, .. }
            ));
            let checks = asked(World::new(), Some("checks rust"));
            assert!(matches!(
                checks.go(),
                FeedbackStep::Decided { items: 1, .. }
            ));
            let plain = World::reviewed();
            plain.rig.fake.set_tip(REPO, "main", TIP);
            assert!(matches!(plain.go(), FeedbackStep::Decided { items: 1, .. }));
            for world in [feedback, checks, plain] {
                assert_eq!(records(&world), Vec::<String>::new());
            }
        }

        #[test]
        fn waits_for_the_tip_to_be_read_and_is_decided_once() {
            let world = asked(World::new(), None);
            world.rig.fake.fail(Op::BranchTip, 1);
            assert!(world.try_go().is_err());
            assert!(world.decisions().is_empty());
            world.wait(ONE_MINUTE);
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.decisions().len(), 2, "one round, decided once");
            assert_eq!(records(&world).len(), 1);
        }

        fn just_before_the_decision(world: &World) -> Option<String> {
            let events = world.events();
            let decided = events
                .iter()
                .position(|event| event.event == names::FEEDBACK_RELAUNCHING)?;
            step_text(&events[decided.checked_sub(1)?])
        }

        #[test]
        fn is_recorded_just_before_it_is_decided() {
            let world = asked(World::new(), None);
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(
                just_before_the_decision(&world),
                Some(format!("resolve-conflicts-from 1 {SHA} {TIP}"))
            );
        }

        #[test]
        fn is_recorded_again_when_the_decision_was_cut_off_after_its_record() {
            let world = asked(World::new(), None);
            let cut_off = format!("resolve-conflicts-from 1 {SHA} {}", "b".repeat(40));
            world.rig.step(&world.run, &cut_off);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            let decided_on = format!("resolve-conflicts-from 1 {SHA} {TIP}");
            assert_eq!(records(&world), [cut_off, decided_on.clone()]);
            assert_eq!(just_before_the_decision(&world), Some(decided_on));
        }

        #[test]
        fn is_not_recorded_when_the_pull_request_is_on_another_branch_than_the_runs() {
            for (on, recorded) in [("main", true), ("release-7", false)] {
                let mut world = asked(World::new(), None);
                world.rig.config.base = "release-7".into();
                world.rig.fake.set_tip(REPO, on, TIP);
                world
                    .rig
                    .fake
                    .set_pull(REPO, pull("OPEN", false, BRANCH, on));
                assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
                assert_eq!(!records(&world).is_empty(), recorded, "{on}");
            }
        }

        #[test]
        fn starts_without_the_record_when_the_base_branch_has_no_tip() {
            let world = World::new();
            world.rig.step(&world.run, "resolve-conflicts-asked");
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(records(&world), Vec::<String>::new());
        }
    }

    mod base_merge {
        use super::*;
        use crate::workspaces::BaseMerge;

        const CLOSED: &str = ".agents/skills/release/SKILL.md";

        fn decided_on(base: &str) -> World {
            let mut world = World::new();
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, BRANCH, base));
            assert_eq!(
                ask_to_resolve_conflicts(
                    &world.rig.ledger,
                    world.rig.guard.as_ref(),
                    &world.run,
                    CauseStep::Operator,
                )
                .unwrap(),
                ConflictsAsk::Recorded
            );
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(world.rig.worker.base_merges(), vec![]);
            world.rig.view = round_view();
            world
        }

        #[test]
        fn a_round_asked_to_merge_the_base_starts_after_the_merge_in_its_worktree() {
            let world = decided_on("release-7");
            world.rig.worker.on_merge_base(Ok(BaseMerge::InProgress {
                paths: vec!["src/lib.rs".into()],
            }));
            world.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                world.go(),
                FeedbackStep::Started {
                    round: 1,
                    session: round_session()
                }
            );
            let merges = world.rig.worker.base_merges();
            assert_eq!(merges.len(), 1, "{merges:?}");
            assert_eq!((merges[0].1, merges[0].2.as_str()), (fresh(), "release-7"));
            let started = world
                .rig
                .worker
                .calls()
                .iter()
                .position(|call| matches!(call, Call::StartSession { .. }))
                .unwrap();
            assert!(merges[0].0 <= started, "{merges:?} {started}");
            let Call::StartSession { first, .. } = world.starts().remove(0) else {
                unreachable!()
            };
            let first = first.body.unwrap();
            assert!(
                first.contains("The factory has already started merging origin/release-7"),
                "{first}"
            );
            assert!(first.ends_with("\n  src/lib.rs"), "{first}");
        }

        #[test]
        fn a_round_whose_merge_conflicts_in_a_closed_folder_is_stuck_naming_the_file() {
            let world = decided_on("release-7");
            world.rig.worker.on_merge_base(Ok(BaseMerge::Closed {
                paths: vec![CLOSED.into()],
            }));
            let FeedbackStep::Stuck { reason } = world.go() else {
                panic!("the round is stuck")
            };
            assert!(reason.contains(CLOSED), "{reason}");
            assert!(reason.contains("release-7"), "{reason}");
            assert_eq!(world.starts().len(), 0);
        }

        #[test]
        fn a_round_asked_again_after_a_closed_file_stopped_the_merge_ends_stuck() {
            let mut world = decided_on("release-7");
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            world.rig.view = session_view(SessionState::Idle, None);
            world.rig.worker.on_merge_base(Ok(BaseMerge::Closed {
                paths: vec![CLOSED.into()],
            }));
            let step = world.go();
            let FeedbackStep::Stuck { reason } = step else {
                panic!("{step:?}")
            };
            assert!(reason.contains(CLOSED), "{reason}");
            assert_eq!(world.sends(), vec![]);
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn a_round_that_answers_a_review_merges_nothing() {
            let mut world = World::reviewed();
            world.round();
            assert_eq!(world.rig.worker.base_merges(), vec![]);
        }
    }

    mod resolve_conflicts {
        use super::*;
        use crate::factory::ledger::events::Outcome;
        use crate::factory::worker::Lost;

        fn ask(world: &World) -> ConflictsAsk {
            ask_to_resolve_conflicts(
                &world.rig.ledger,
                world.rig.guard.as_ref(),
                &world.run,
                CauseStep::Operator,
            )
            .unwrap()
        }

        fn on_base(base: &str) -> World {
            let world = World::new();
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, BRANCH, base));
            world
        }

        #[test]
        fn a_request_starts_a_round_on_the_pr_branch_that_merges_the_pull_requests_base() {
            let mut world = on_base("release-7");
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            assert_eq!(
                world.steps_of("resolve-conflicts"),
                ["resolve-conflicts-asked"]
            );
            assert_eq!(world.round(), round_session());
            let decisions = world.decisions();
            assert_eq!(decisions[0]["n"], 1);
            assert_eq!(decisions[0]["branch"], BRANCH);
            assert_eq!(decisions[0]["items"], json!(["resolve-conflicts"]));
            let message = decisions[0]["message"].as_str().unwrap();
            assert!(message.contains("origin/release-7"), "{message}");
            assert!(
                message.contains("git fetch origin release-7 && git merge origin/release-7"),
                "{message}"
            );
            assert!(message.contains("resolve every conflict"), "{message}");
            assert!(
                message.contains("git push origin HEAD:feat/pr-12"),
                "{message}"
            );
            let Call::Create { request, .. } = world.creates().remove(0) else {
                unreachable!()
            };
            assert_eq!(request.name, "fac/8-1-f1");
            assert_eq!(
                request.checkout,
                Checkout::Branch {
                    name: BRANCH.into()
                }
            );
            assert_eq!(world.starts().len(), 1);
            assert_eq!(world.seen().state, Some(State::Building));
        }

        #[test]
        fn a_request_goes_in_the_same_round_as_new_feedback() {
            let world = World::reviewed();
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            assert_eq!(
                world.go(),
                FeedbackStep::Decided {
                    round: 1,
                    pr: 12,
                    items: 2
                }
            );
            let items = world.decisions()[0]["items"].clone();
            assert_eq!(items, json!(["resolve-conflicts", "review:11"]));
        }

        #[test]
        fn a_request_reads_the_feedback_before_the_next_read_is_due() {
            let world = World::new();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
            world.forget_reads();
            world.wait(Duration::from_secs(60));
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.reads().len(), 2, "{:?}", world.reads());
            assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
        }

        #[test]
        fn a_second_request_while_the_first_is_pending_or_its_round_is_under_way_adds_nothing() {
            let mut world = World::new();
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            let count = world.count();
            assert_eq!(ask(&world), ConflictsAsk::Already);
            assert_eq!(world.count(), count);
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            let count = world.count();
            assert_eq!(ask(&world), ConflictsAsk::Already);
            assert_eq!(world.count(), count);
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            let count = world.count();
            assert_eq!(ask(&world), ConflictsAsk::Already);
            assert_eq!(world.count(), count);
            assert_eq!(world.decisions().len(), 2, "one round, decided once");
            assert_eq!(world.creates().len(), 1);
            assert_eq!(world.starts().len(), 1);
        }

        #[test]
        fn a_request_for_a_run_not_in_pr_open_or_finished_is_refused_and_writes_nothing() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            started(&rig, &run, "main");
            let building = World::of(rig, run);
            let count = building.count();
            assert_eq!(ask(&building), ConflictsAsk::NotWaiting);
            assert_eq!(building.count(), count);

            let finished = World::new();
            finished.rig.write(
                &finished.run,
                Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 1,
                    review_cycles: None,
                    pr_url: Some(URL12.into()),
                    pr_end: None,
                },
            );
            let count = finished.count();
            assert_eq!(ask(&finished), ConflictsAsk::NotWaiting);
            assert_eq!(finished.count(), count);
        }

        #[test]
        fn a_request_for_a_run_with_no_ledger_or_its_lease_lost_writes_nothing() {
            let world = World::new();
            let none = RunId::new(REPO, 99, 1).unwrap();
            let asked = ask_to_resolve_conflicts(
                &world.rig.ledger,
                world.rig.guard.as_ref(),
                &none,
                CauseStep::Operator,
            );
            assert_eq!(asked.unwrap(), ConflictsAsk::NotWaiting);
            assert!(world.rig.events(&none).is_empty());
            let count = world.count();
            let error =
                ask_to_resolve_conflicts(&world.rig.ledger, &Lost, &world.run, CauseStep::Operator)
                    .unwrap_err();
            assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_request_with_no_run_slot_waits_and_is_kept_until_a_slot_is_free() {
            let world = World::new();
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            let mut none_free = slots(0);
            let mut reserved = Reserved::default();
            let waiting = FeedbackStep::Waiting {
                reason: NO_SLOT.into(),
            };
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                waiting
            );
            world.forget_reads();
            world.wait(Duration::from_secs(60));
            assert_eq!(
                world.try_pass(&mut none_free, &mut reserved).unwrap(),
                waiting
            );
            assert_eq!(world.reads(), Vec::<String>::new());
            assert!(world.decisions().is_empty());
            assert_eq!(world.labels(), ["factory:pr-open"]);
            assert_eq!(ask(&world), ConflictsAsk::Already);
            world.wait(Duration::from_secs(60));
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.reads().len(), 2, "{:?}", world.reads());
            assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
        }

        #[test]
        fn a_request_no_person_made_is_not_in_the_round_feedback_starts_once_its_reason_is_gone() {
            for (mergeable, items) in [
                (Mergeable::Conflicting, 2),
                (Mergeable::Mergeable, 1),
                (Mergeable::Unknown, 1),
            ] {
                let world = World::new();
                let by = CauseStep::Pass;
                let asked = ask_to_resolve_conflicts(
                    &world.rig.ledger,
                    world.rig.guard.as_ref(),
                    &world.run,
                    by,
                );
                assert_eq!(asked.unwrap(), ConflictsAsk::Recorded);
                let gated = read_progress(&world.events()).pass.unwrap().sha;
                let mut open = pull("OPEN", false, BRANCH, "main");
                open.head_sha = gated;
                open.mergeable = mergeable;
                world.rig.fake.set_pull(REPO, open);
                {
                    let ctx = world.rig.ctx();
                    let answer = crate::factory::runs::MergeAnswer {
                        conflicting: true,
                        auto_resolve: true,
                        blocked: None,
                        again_after: Duration::from_secs(300),
                    };
                    ctx.reads()
                        .keep_pull_request(&world.run, ctx.clock.now(), answer);
                }
                world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
                let step = world.go();
                assert!(
                    matches!(step, FeedbackStep::Decided { items: n, .. } if n == items),
                    "{mergeable:?}: {step:?}"
                );
                let decided = world.decisions()[0]["items"].to_string();
                assert_eq!(
                    decided.contains(CONFLICTS_ITEM),
                    mergeable == Mergeable::Conflicting,
                    "{decided}"
                );
            }
        }

        #[test]
        fn a_request_with_no_machine_waits_and_is_kept_until_one_can_take_the_round() {
            let mut world = World::new();
            world.rig.view = fleet_with(4).build();
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            let FeedbackStep::Waiting { reason } = world.go() else {
                panic!("expected a wait");
            };
            assert!(reason.starts_with("mac:"), "{reason}");
            world.wait(Duration::from_secs(60));
            assert_eq!(world.go(), FeedbackStep::Waiting { reason });
            assert!(world.decisions().is_empty());
            world.rig.view = fleet().build();
            world.wait(Duration::from_secs(60));
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
        }

        #[test]
        fn a_request_after_its_round_ended_and_the_run_is_back_in_pr_open_is_recorded_again() {
            let mut world = World::new();
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            world.round();
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            assert_eq!(ask(&world), ConflictsAsk::Recorded);
            assert_eq!(
                world.steps_of("resolve-conflicts"),
                ["resolve-conflicts-asked", "resolve-conflicts-asked"]
            );
        }

        #[test]
        fn a_request_on_a_pull_request_whose_base_is_not_a_plain_name_goes_stuck_with_no_round() {
            for base in ["main;curl|sh", "-x", "has space", "ünï", "a..b", ""] {
                let world = on_base(base);
                assert_eq!(ask(&world), ConflictsAsk::Recorded, "{base:?}");
                assert_eq!(
                    world.go(),
                    FeedbackStep::Stuck {
                        reason: BRANCH_REFUSED.into()
                    },
                    "{base:?}"
                );
                assert!(world.decisions().is_empty(), "{base:?}");
                assert!(world.rig.worker.calls().is_empty(), "{base:?}");
                assert_eq!(world.labels(), ["factory:stuck"], "{base:?}");
            }
            let reviewed = on_base("main;curl|sh");
            reviewed.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            assert!(matches!(
                reviewed.go(),
                FeedbackStep::Decided { items: 1, .. }
            ));
        }

        #[test]
        fn a_request_for_a_pr_open_run_that_is_stuck_or_re_gating_is_refused_and_starts_no_round() {
            let stuck = World::new();
            stuck.rig.write(
                &stuck.run,
                Event::Stuck {
                    reason: "x".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            let stuck_stop = World::new();
            stuck_stop.rig.step(
                &stuck_stop.run,
                "stuck-stop {\"code\":\"launch-failed\",\"stop\":{\"reason\":\"x\"}}",
            );
            let regating = World::new();
            regating.rig.write(
                &regating.run,
                Event::GateRegate {
                    sha: HEAD.into(),
                    base_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into(),
                    previous_base_sha: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
                    conflict: true,
                },
            );
            let relaunching = World::new();
            relaunching.rig.write(
                &relaunching.run,
                Event::RegateRelaunching {
                    attempt: 2,
                    branch: BRANCH.into(),
                    message: "boom".into(),
                },
            );
            for (name, world) in [
                ("stuck", stuck),
                ("stuck-stop", stuck_stop),
                ("regating", regating),
                ("relaunching", relaunching),
            ] {
                assert_eq!(world.seen().state, Some(State::PrOpen), "{name}");
                let count = world.count();
                assert_eq!(ask(&world), ConflictsAsk::NotWaiting, "{name}");
                assert_eq!(world.count(), count, "{name}");
                assert!(world.steps_of("resolve-conflicts").is_empty(), "{name}");
                let _ = world.go();
                assert!(world.decisions().is_empty(), "{name}");
            }
        }

        #[test]
        fn a_request_written_while_a_round_without_it_was_decided_starts_the_next_round() {
            let world = World::new();
            world.rig.step(&world.run, "resolve-conflicts-asked");
            world.rig.write(
                &world.run,
                Event::FeedbackRelaunching {
                    n: 1,
                    branch: BRANCH.into(),
                    items: vec!["review:11".into()],
                    left: vec![],
                    message: "Please rename it.".into(),
                },
            );
            world.rig.moved(&world.run, State::PrOpen, State::Building);
            assert_eq!(ask(&world), ConflictsAsk::Already);
            world.rig.write(
                &world.run,
                Event::SessionLaunched {
                    thread_id: round_session().to_string(),
                    worktree: Some(fresh().to_string()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None::<ResumedFrom>,
                    base: Some("main".into()),
                    title: None,
                },
            );
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            assert_eq!(ask(&world), ConflictsAsk::Already);
            assert!(matches!(
                world.go(),
                FeedbackStep::Decided {
                    round: 2,
                    items: 1,
                    ..
                }
            ));
            assert_eq!(world.decisions()[1]["items"], json!(["resolve-conflicts"]));
        }
    }

    mod feedback_turn_mode {
        use super::*;
        use foundry_proto::factory::TurnMode;

        fn round_mode(relay: bool) -> TurnMode {
            let world = World::reviewed();
            if relay {
                world.rig.step(&world.run, "turn-mode relay");
            }
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            let Call::Create { request, .. } = world.creates().remove(0) else {
                unreachable!()
            };
            request.turn_mode
        }

        #[test]
        fn a_feedback_round_of_a_relay_run_asks_for_its_workspace_on_the_relay() {
            assert_eq!(round_mode(true), TurnMode::Relay);
        }

        #[test]
        fn a_feedback_round_of_a_headless_run_stays_headless() {
            assert_eq!(round_mode(false), TurnMode::Headless);
        }
    }

    mod feedback_one_carry_on {
        use super::*;

        fn cause_of(world: &World, wanted: impl Fn(&RunEvent) -> bool) -> Value {
            world
                .events()
                .into_iter()
                .rfind(|event| wanted(event))
                .and_then(|event| event.cause)
                .unwrap()
        }

        #[test]
        fn a_feedback_round_is_launched_under_the_forward_step_as_resumed_from_branch() {
            let mut world = World::reviewed();
            world.round();
            let cause = cause_of(&world, |event| event.event == "session_launched");
            assert_eq!(cause["step"], "forward");
            assert_eq!(cause["reason"], "resumed-from-branch");
        }

        #[test]
        fn a_feedback_round_sent_its_first_message_again_is_caused_feedback_resend() {
            let mut world = World::reviewed();
            world.round();
            world.rig.view = session_view(SessionState::Idle, None);
            world.rig.worker.on_send(Ok(0));
            assert_eq!(
                world.go(),
                FeedbackStep::Resent {
                    session: round_session()
                }
            );
            let cause = cause_of(&world, |event| {
                event.event == "step_changed" && event.data["step"] == "feedback-resending 1 0"
            });
            assert_eq!(cause["step"], "forward");
            assert_eq!(cause["reason"], "feedback-resend");
        }

        fn ready_to_launch_with_no_approval() -> World {
            let mut world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            let written = world.events();
            let Rig { _dir, ledger, .. } = Rig::on_fake();
            world.rig.ledger = ledger;
            world.rig._dir = _dir;
            for event in written {
                if event.event == "step_changed"
                    && event.data["step"]
                        .as_str()
                        .is_some_and(|step| step.starts_with("approved "))
                {
                    continue;
                }
                let replayed: Event = serde_json::from_value(serde_json::json!({
                    "event": event.event,
                    "data": event.data,
                }))
                .unwrap();
                world.rig.write(&world.run, replayed);
            }
            world.rig.view = round_view();
            world
        }

        #[test]
        fn a_feedback_round_reaching_its_launch_with_no_recorded_approval_is_stuck_unconfirmed() {
            let world = ready_to_launch_with_no_approval();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: messages::CANNOT_CONFIRM.into()
                }
            );
            assert!(world.starts().is_empty());
            assert!(world.sends().is_empty());
        }
    }

    mod feedback_stopping_a_round {
        use super::*;

        #[test]
        fn a_changed_issue_text_sends_the_run_stuck_and_nothing_is_launched() {
            let world = World::reviewed();
            world.rig.fake.set_history(
                REPO,
                ISSUE,
                approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
            );
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: messages::CHANGED_DURING_BUILD.into()
                }
            );
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            assert!(world.seen().feedback_sent.is_empty());
            assert_eq!(world.labels(), ["factory:stuck"]);
            assert_eq!(
                world.counted_of(Op::MarkPrDraft, Some("12")),
                1,
                "a draft again"
            );
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn a_cut_off_edit_history_sends_the_run_stuck_as_unverifiable() {
            let world = World::reviewed();
            let mut history = approval_history(LABELED_AT, "tom", &[]);
            history.timeline_items.total_count = 2;
            world.rig.fake.set_history(REPO, ISSUE, history);
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: messages::CANNOT_VERIFY_DURING_BUILD.into()
                }
            );
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            assert!(world.seen().feedback_sent.is_empty());
            assert_eq!(world.labels(), ["factory:stuck"]);
            assert_eq!(world.counted_of(Op::MarkPrDraft, Some("12")), 1);
            assert_eq!(
                world.events().pop().unwrap().cause.unwrap()["reason"],
                StuckCode::EditsUnverifiable.as_str()
            );
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn an_edit_history_that_cannot_be_read_is_an_error_and_nothing_is_launched() {
            let world = World::reviewed();
            world.rig.fake.fail(Op::TextCheck, 1);
            let step = world.try_go();
            assert!(
                step.is_err(),
                "an unreadable answer is an error, not a stop"
            );
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_merged_pull_request_ends_the_run_and_the_feedback_is_not_sent() {
            let world = World::reviewed();
            world
                .rig
                .fake
                .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
            assert_eq!(world.go(), FeedbackStep::Ended);
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            let end = world.events().pop().unwrap();
            assert_eq!(end.event, "finished");
            assert_eq!(end.data["outcome"], "pr-open");
            assert_eq!(end.data["pr_end"], "merged");
            // Nothing was written on GitHub.
            assert!(world.writes().is_empty());
            assert_eq!(world.labels(), ["factory:pr-open"]);
        }

        #[test]
        fn a_closed_pull_request_ends_the_run_too() {
            let world = World::reviewed();
            world
                .rig
                .fake
                .set_pull(REPO, pull("CLOSED", false, BRANCH, "main"));
            assert_eq!(world.go(), FeedbackStep::Ended);
            assert_eq!(world.events().pop().unwrap().data["pr_end"], "closed");
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_closed_issue_is_a_persons_move_and_the_feedback_is_not_sent() {
            let world = World::reviewed();
            world.set_closed(true);
            assert_eq!(world.go(), FeedbackStep::Abandoned);
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn a_branch_that_is_not_a_plain_name_is_not_passed_to_a_session() {
            for head in ["x; rm -rf ~", "-x", "has space", "ünï", "a..b", ""] {
                let world = World::reviewed();
                world
                    .rig
                    .fake
                    .set_pull(REPO, pull("OPEN", false, head, "main"));
                assert_eq!(
                    world.go(),
                    FeedbackStep::Stuck {
                        reason: BRANCH_REFUSED.into()
                    },
                    "{head:?}"
                );
                assert!(world.decisions().is_empty(), "{head:?}");
                assert_eq!(world.labels(), ["factory:stuck"], "{head:?}");
            }
        }

        #[test]
        fn a_pull_request_branch_named_a_dot_dot_b_is_refused_before_any_workspace_is_asked_for() {
            let world = World::reviewed();
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, "a..b", "main"));
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: BRANCH_REFUSED.into()
                }
            );
            // No archive, no create, no session; and no decision for a later pass to carry on.
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            assert!(world.steps_of("feedback-machine").is_empty());
            assert!(world.steps_of("feedback-requested").is_empty());
            assert!(world.rig.finished(&world.run));
            // The comment says the factory could not launch, and holds no word of the branch.
            let comment = world.comments().join("\n");
            assert!(comment.contains(LAUNCH_FAILED), "{comment}");
            assert!(!comment.contains("a..b"), "{comment}");
        }

        /// A stuck path begun from `pr-open` by the read, cut by a failed stuck comment: the
        /// stuck line is written and the run is neither moved nor finished. The next pass
        /// finishes it once, with the words it recorded, and says nothing twice.
        fn a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
            world: &World,
            reason: &str,
            said: &str,
        ) {
            world.rig.fake.fail(Op::CreateIssueComment, 1);
            assert!(world.try_go().is_err());
            let seen = world.seen();
            assert!(seen.stuck_stop.is_some());
            assert_eq!(seen.state, Some(State::PrOpen));
            assert!(!seen.finished);
            assert!(world.comments().is_empty());
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: reason.into()
                }
            );
            assert!(world.rig.finished(&world.run));
            assert_eq!(world.labels(), ["factory:stuck"]);
            let comments = world.comments();
            let stuck: Vec<&String> = comments
                .iter()
                .filter(|comment| comment.contains("could not finish this issue"))
                .collect();
            assert_eq!(stuck.len(), 1, "{comments:?}");
            assert!(stuck[0].contains(said), "{comments:?}");
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.decisions().is_empty());
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.count(), count);
        }

        mod the_live_location {
            use super::*;

            #[test]
            fn a_pr_open_stuck_path_finished_by_the_next_pass_names_the_machine_of_the_session_it_placed()
             {
                let world = World::reviewed();
                world.rig.fake.set_history(
                    REPO,
                    ISSUE,
                    approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
                );
                world.rig.fake.fail(Op::CreateIssueComment, 1);
                assert!(world.try_go().is_err());
                assert!(matches!(world.go(), FeedbackStep::Stuck { .. }));
                let comments = world.comments();
                let stuck = comments
                    .iter()
                    .find(|comment| comment.contains("could not finish this issue"))
                    .expect("a stuck comment");
                assert!(stuck.contains("Machine:"), "{stuck}");
            }
        }

        #[test]
        fn a_text_stop_from_pr_open_cut_before_the_move_is_finished_by_the_next_pass() {
            let world = World::reviewed();
            world.rig.fake.set_history(
                REPO,
                ISSUE,
                approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
            );
            a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
                &world,
                messages::CHANGED_DURING_BUILD,
                messages::CHANGED_DURING_BUILD,
            );
        }

        #[test]
        fn a_refused_branch_cut_before_the_move_is_finished_by_the_next_pass() {
            let world = World::reviewed();
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, "a..b", "main"));
            a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
                &world,
                BRANCH_REFUSED,
                LAUNCH_FAILED,
            );
            let comment = world.comments().join("\n");
            assert!(!comment.contains("a..b"), "{comment}");
        }

        mod a_stuck_decision_replayed {
            use super::*;

            #[test]
            fn a_text_stop_cut_short_takes_no_detail_an_earlier_step_recorded() {
                let world = World::reviewed();
                world
                    .rig
                    .step(&world.run, "stuck-detail an older private detail");
                world.rig.fake.set_history(
                    REPO,
                    ISSUE,
                    approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
                );
                a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
                    &world,
                    messages::CHANGED_DURING_BUILD,
                    messages::CHANGED_DURING_BUILD,
                );
                let stuck = world
                    .rig
                    .events(&world.run)
                    .into_iter()
                    .rfind(|e| e.event == "stuck")
                    .unwrap();
                assert_eq!(stuck.data["reason"], messages::CHANGED_DURING_BUILD);
            }
        }

        /// After a round whose session launched and a gate that passed again, the next read's
        /// stuck path, cut short, is finished with nothing asked of the worker: the earlier
        /// round's workspace is not this path's, though the fleet still shows it.
        #[test]
        fn a_text_stop_after_an_earlier_round_cut_before_the_move_ends_no_session() {
            let mut world = World::reviewed();
            world.round();
            passed_gate(&world.rig, &world.run);
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            world.set_feedback(vec![
                review(11, "2026-10-04T11:00:00Z"),
                pr_comment(30, "2026-10-04T14:00:00Z", "one more"),
            ]);
            world.rig.fake.set_history(
                REPO,
                ISSUE,
                approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
            );
            world.wait(TEN_MINUTES);
            let calls = world.rig.worker.calls().len();
            world.rig.fake.fail(Op::CreateIssueComment, 1);
            assert!(world.try_go().is_err());
            assert_eq!(world.seen().state, Some(State::PrOpen));
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: messages::CHANGED_DURING_BUILD.into()
                }
            );
            assert!(world.rig.finished(&world.run));
            assert_eq!(world.rig.worker.calls().len(), calls);
        }
    }

    // ----- carrying a round on -----

    /// The round's workspace and its session in `state`, with a turn record when `turn` gives
    /// the turn and the count of prompts.
    fn session_view(state: SessionState, turn: Option<(u64, u64)>) -> StoreView {
        let mut builder = fleet()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .session(session_record(m1(), round_session(), fresh(), state));
        if let Some((turn, prompts)) = turn {
            builder = builder.turn(foundry_proto::factory::SessionTurn {
                session: round_session(),
                workspace: fresh(),
                project: project_id(),
                turn,
                prompts,
                question: false,
            });
        }
        builder.build()
    }

    /// Passes until the round's session runs, a stop or the end of the passes: each pass ten
    /// minutes after the one before, the workspace showing once a create was asked for. Each
    /// answer the worker is scripted for is given as often as it is asked for.
    fn drive(world: &mut World) -> Vec<Result<FeedbackStep, String>> {
        let mut steps = Vec::new();
        for _ in 0..14 {
            let shown = !world
                .rig
                .view
                .workspaces_named(project_id(), "fac/8-1-f1")
                .is_empty();
            if !world.creates().is_empty() && !shown {
                world.rig.view = round_view();
            }
            let step = world.try_go().map_err(|error| error.to_string());
            steps.push(step);
            if world.launches().len() == 2 {
                break;
            }
            world.wait(TEN_MINUTES);
        }
        steps
    }

    /// A world whose worker answers every create and start the way a healthy fleet does.
    fn healthy() -> World {
        let world = World::reviewed();
        for _ in 0..8 {
            world.rig.worker.on_create(Ok(fresh()));
            world.rig.worker.on_start_session(Ok(round_session()));
        }
        world
    }

    mod feedback_carrying_a_round_on {
        use super::*;

        /// A round whose recorded target is a host is refused as the fleet worker refuses a
        /// host, naming its kind, before the machine's 15 minutes are judged.
        #[test]
        fn a_round_recorded_at_a_host_is_refused_naming_the_kind() {
            let world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.step(&world.run, "feedback-machine 1 vims");
            let Err(RunError::Worker(WorkerError::Failed(said))) = world.try_go() else {
                panic!("a host is refused");
            };
            assert!(said.contains("vims"), "{said}");
            assert!(
                !world
                    .rig
                    .worker
                    .calls()
                    .iter()
                    .any(|call| matches!(call, Call::Create { .. }))
            );
        }

        #[test]
        fn building_and_resume_leave_a_round_being_set_up_alone() {
            let mut world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            // The label says `building` and the old session is not the run's: the steps that
            // follow a building session read the decision and leave the run to this step.
            assert_eq!(world.seen().state, Some(State::Building));
            assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_some());
            let before = world.count();
            let built = crate::factory::runs::building::advance(&world.ctx(), &world.run).unwrap();
            assert!(
                matches!(
                    built,
                    crate::factory::runs::building::BuildStep::Skipped { .. }
                ),
                "{built:?}"
            );
            let resumed = crate::factory::runs::resume::advance(&world.ctx(), &world.run).unwrap();
            assert!(
                matches!(
                    resumed,
                    crate::factory::runs::resume::ResumeStep::Skipped { .. }
                ),
                "{resumed:?}"
            );
            assert_eq!(world.count(), before);
            assert!(world.rig.worker.calls().is_empty());
            // The decision holds until the session is recorded, then the round is no decision.
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_some());
            world.rig.view = round_view();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_none());
        }

        #[test]
        fn a_crash_after_the_decision_starts_the_session_once() {
            let mut world = healthy();
            world.rig.guard = Box::new(HeldFor::new(0));
            assert!(world.try_go().is_err(), "a lost lease writes nothing");
            assert!(world.decisions().is_empty());
            world.rig.guard = Box::new(HeldFor::new(8));
            // The lease is lost right after the decision is recorded: the read's step and the
            // decision are on the ledger, the machine's step and the move are not.
            assert!(world.try_go().is_err(), "the cut pass fails");
            assert_eq!(world.decisions().len(), 1);
            assert!(world.steps_of("feedback-machine").is_empty());
            assert_eq!(world.seen().state, Some(State::PrOpen));
            world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            let steps = drive(&mut world);
            assert!(
                matches!(steps.last(), Some(Ok(FeedbackStep::Started { .. }))),
                "{steps:?}"
            );
            assert_eq!(world.starts().len(), 1);
            assert_eq!(world.launches().len(), 2, "the build's and the round's");
            assert!(
                world
                    .decisions()
                    .iter()
                    .all(|decision| decision["items"] == json!(["review:11"]))
            );
        }

        /// What a round cut anywhere comes to once the passes go on with a good lease: one
        /// session, started with the round's message in the round's workspace, the label
        /// `building`.
        fn assert_settles_to_one_session(world: &mut World, label: &str) {
            let steps = drive(world);
            assert_eq!(world.starts().len(), 1, "{label}: {steps:?}");
            let Call::StartSession {
                workspace, first, ..
            } = world.starts().remove(0)
            else {
                unreachable!()
            };
            assert_eq!(workspace, fresh(), "{label}");
            let decided = world.decisions().pop().expect("a decision");
            assert_eq!(
                first.body.as_deref(),
                decided["message"].as_str(),
                "{label}"
            );
            let names: Vec<_> = world
                .creates()
                .into_iter()
                .map(|call| match call {
                    Call::Create { request, .. } => request.name,
                    _ => unreachable!(),
                })
                .collect();
            assert!(names.iter().all(|name| name == "fac/8-1-f1"), "{label}");
            assert_eq!(world.launches().len(), 2, "{label}");
            assert_eq!(world.labels(), ["factory:building"], "{label}");
            assert!(!round_pending(&world.events()), "{label}");
        }

        #[test]
        fn a_pass_cut_at_any_lease_check_leaves_a_round_the_next_pass_carries_on() {
            let mut cut_with_a_decision = 0;
            for checks in 0..40 {
                let mut world = healthy();
                world.rig.guard = Box::new(HeldFor::new(checks));
                let cut = world.try_go().is_err();
                world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
                let label = format!("cut after {checks} checks");
                if !world.decisions().is_empty() {
                    // From the first decision line, a round is under way, whether or not the
                    // move to `building` and the second decision line were written.
                    assert!(round_pending(&world.events()), "{label}");
                    cut_with_a_decision += usize::from(cut);
                }
                assert_settles_to_one_session(&mut world, &label);
                if !cut {
                    break;
                }
            }
            assert!(cut_with_a_decision > 0, "a pass was cut after its decision");
        }

        #[test]
        fn a_pass_cut_after_the_move_to_building_and_before_the_second_decision_leaves_the_round_pending()
         {
            let mut found = false;
            for checks in 0..40 {
                let mut world = healthy();
                world.rig.guard = Box::new(HeldFor::new(checks));
                let cut = world.try_go().is_err();
                world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
                let names = world.rig.names(&world.run);
                let ends_at_the_move = names.last().is_some_and(|name| name == "state_changed")
                    && world.decisions().len() == 1
                    && world.seen().state == Some(State::Building);
                if ends_at_the_move {
                    found = true;
                    // The window: `Seen` holds no decision, the ledger still says a round is
                    // under way, and the pass is to call `advance`, not `building`.
                    assert!(
                        crate::factory::runs::progress::pending_relaunch(&world.seen()).is_none()
                    );
                    assert!(round_pending(&world.events()));
                    assert_settles_to_one_session(&mut world, "cut at the move");
                    // The decision is written again, once.
                    assert_eq!(world.decisions().len(), 2);
                    break;
                }
                assert!(cut, "the pass finished without being cut at the move");
            }
            assert!(
                found,
                "no cut fell between the move and the second decision"
            );
        }

        #[test]
        fn a_round_that_has_launched_is_no_longer_pending() {
            let mut world = healthy();
            assert!(!round_pending(&world.events()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert!(round_pending(&world.events()));
            drive(&mut world);
            assert!(!round_pending(&world.events()));
        }

        fn a_later_launch(world: &World) {
            world.rig.write(
                &world.run,
                Event::SessionLaunched {
                    thread_id: SessionId(uuid::Uuid::from_u128(0x5e6)).to_string(),
                    worktree: Some(fresh().to_string()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None::<ResumedFrom>,
                    base: Some("main".into()),
                    title: None,
                },
            );
        }

        #[test]
        fn a_run_with_no_round_is_not_owned_by_one() {
            let world = healthy();
            assert!(!round_owns(&world.events()));
        }

        #[test]
        fn a_round_owns_the_run_while_it_is_pending_and_after_its_launch() {
            let mut world = healthy();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert!(round_owns(&world.events()), "pending");
            drive(&mut world);
            assert!(!round_pending(&world.events()));
            assert!(
                round_owns(&world.events()),
                "the round's session is the newest"
            );
        }

        #[test]
        fn a_later_launch_ends_the_rounds_hold_on_the_run() {
            let mut world = healthy();
            drive(&mut world);
            assert!(round_owns(&world.events()));
            a_later_launch(&world);
            assert!(!round_owns(&world.events()));
        }

        #[test]
        fn a_finished_run_is_owned_by_no_round() {
            let world = healthy();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world
                .rig
                .ledger
                .finish(
                    &world.run,
                    crate::factory::ledger::events::Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Forward, "test"),
                    None,
                )
                .unwrap();
            assert!(!round_owns(&world.events()));
        }

        /// A world whose first pass was cut right after the decision was recorded: the run is
        /// still `pr-open`, its label not moved.
        fn cut_before_the_move() -> World {
            let mut world = healthy();
            world.rig.guard = Box::new(HeldFor::new(8));
            assert!(world.try_go().is_err(), "the cut pass fails");
            world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            assert_eq!(world.decisions().len(), 1);
            assert_eq!(world.seen().state, Some(State::PrOpen));
            world
        }

        #[test]
        fn a_round_carried_on_in_pr_open_waits_when_no_run_slot_is_free_and_writes_nothing() {
            let world = cut_before_the_move();
            let before = world.count();
            let mut free = slots(0);
            let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
            assert_eq!(
                step,
                FeedbackStep::Waiting {
                    reason: NO_SLOT.into()
                }
            );
            assert_eq!(world.count(), before);
            assert_eq!(free.runs_free, 0);
            assert_eq!(world.labels(), ["factory:pr-open"]);
            assert!(world.writes().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_round_carried_on_in_pr_open_takes_the_free_run_slot() {
            let world = cut_before_the_move();
            let mut free = slots(1);
            let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
            assert!(
                matches!(step, FeedbackStep::Decided { round: 1, .. }),
                "{step:?}"
            );
            assert_eq!(free.runs_free, 0);
            assert_eq!(world.labels(), ["factory:building"]);
        }

        /// A round whose machine stays away for 15 minutes before its session starts gives the
        /// machine up and is placed again: the workspace is asked for on the new machine under
        /// the round's name, and one session starts there.
        #[test]
        fn a_round_whose_machine_is_gone_for_15_minutes_is_placed_again_and_starts_once() {
            let mut world = World::reviewed();
            let m2 = MachineId(uuid::Uuid::from_u128(0x9));
            let mut two = shared();
            two.machines.push(Machine {
                id: m2,
                name: "studio".into(),
                address: String::new(),
                key: Hex::default(),
            });
            two.limits.insert(
                m2,
                Limits {
                    max_sessions: 4,
                    max_load_per_core: 1.0,
                    min_free_disk: Bytes(10_000_000_000),
                },
            );
            let pass = |world: &World| {
                advance(
                    &world.ctx(),
                    &world.run,
                    &two,
                    &mut slots(1),
                    &mut Reserved::default(),
                )
                .unwrap()
            };
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(pass(&world), FeedbackStep::Decided { .. }));
            assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
            // m1 answered the create and then went away; m2 can take the round.
            let away = |span| {
                StoreView::builder()
                    .unreachable(m1(), span)
                    .online(m2)
                    .sample(sample(m2, 0))
                    .held(
                        m2,
                        MachineHeld {
                            logins: vec![LOGIN.into()],
                            skill: true,
                            sandbox: Some(true),
                            ..Default::default()
                        },
                    )
            };
            world.rig.view = away(Duration::from_secs(14 * 60)).build();
            assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
            assert!(world.steps_of("feedback-machine-given-up").is_empty());
            world.rig.view = away(UNREACHABLE_FOR).build();
            assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(
                world.steps_of("feedback-machine"),
                [
                    format!("feedback-machine 1 {}", m1()),
                    format!("feedback-machine-given-up 1 {}", m1()),
                    format!("feedback-machine 1 {m2}"),
                ]
            );
            // The next pass asks m2 for the round's workspace, once.
            let ours = WorkspaceId(uuid::Uuid::from_u128(0xb23));
            world.rig.worker.on_create(Ok(ours));
            assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
            let creates: Vec<(Target, String)> = world
                .creates()
                .into_iter()
                .map(|call| match call {
                    Call::Create { target, request } => (target, request.name),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(
                creates,
                [
                    (Target::Machine(m1()), "fac/8-1-f1".into()),
                    (Target::Machine(m2), "fac/8-1-f1".into())
                ]
            );
            // Its record shows on m2 with the setup done: the session starts there, once.
            let mut record = workspace_record(m1(), ours, "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            });
            record.owner = m2;
            let mut terminal = terminal_record(TerminalState::Exited, Some(0));
            terminal.owner = m2;
            terminal.body.workspace = ours;
            world.rig.view = away(UNREACHABLE_FOR)
                .workspace(record)
                .terminal(terminal)
                .build();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert_eq!(
                pass(&world),
                FeedbackStep::Started {
                    round: 1,
                    session: round_session()
                }
            );
            let starts = world.starts();
            assert_eq!(starts.len(), 1);
            let Call::StartSession { workspace, .. } = &starts[0] else {
                unreachable!()
            };
            assert_eq!(*workspace, ours);
            assert_eq!(world.launches().len(), 2, "the build's and the round's");
            assert!(!matches!(pass(&world), FeedbackStep::Started { .. }));
            assert_eq!(world.starts().len(), 1);
        }

        /// A round cut before its machine was recorded, carried on in `pr-open` with no machine
        /// to place it on, waits and leaves the slot free for the rest of the pass.
        #[test]
        fn a_round_carried_on_in_pr_open_that_cannot_be_placed_takes_no_run_slot() {
            let mut world = cut_before_the_move();
            assert!(world.steps_of("feedback-machine").is_empty());
            // The only machine is at its limit of sessions.
            world.rig.view = fleet_with(4).build();
            let mut free = slots(1);
            let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
            let FeedbackStep::Waiting { reason } = step else {
                panic!("expected a wait, got {step:?}");
            };
            assert!(reason.starts_with("mac:"), "{reason}");
            assert_eq!(free.runs_free, 1, "a round that waits takes no slot");
            assert_eq!(world.labels(), ["factory:pr-open"]);
        }

        #[test]
        fn a_round_carried_on_in_building_has_its_slot_already_and_takes_none() {
            let mut world = healthy();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.seen().state, Some(State::Building));
            world.rig.worker.on_create(Ok(fresh()));
            let mut free = slots(2);
            let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
            assert_eq!(step, FeedbackStep::Preparing(Wait::Workspace));
            assert_eq!(free.runs_free, 2);
            // With none free it goes on all the same: the round holds the slot it took.
            world.rig.view = round_view();
            world.rig.worker.on_start_session(Ok(round_session()));
            let mut none = slots(0);
            let step = world.try_pass(&mut none, &mut Reserved::default()).unwrap();
            assert!(matches!(step, FeedbackStep::Started { .. }), "{step:?}");
            assert_eq!(none.runs_free, 0);
        }

        #[test]
        fn a_launch_that_is_cut_short_after_the_session_is_recorded_is_finished_without_a_second_launch()
         {
            // The lease is lost after each number of checks in turn, up to the pass that starts
            // the session and writes its launch line: wherever it was cut, one session started.
            let mut cut_after_a_start = 0;
            for checks in 0..40 {
                let mut world = healthy();
                assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
                assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
                world.rig.view = round_view();
                world.rig.guard = Box::new(HeldFor::new(checks));
                let cut = world.try_go().is_err();
                world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
                if world.starts().len() == 1 {
                    // The session exists, whether or not its line was written: the fleet
                    // shows it with its turn.
                    world.rig.view = session_view(SessionState::Working, Some((1, 1)));
                    cut_after_a_start += usize::from(cut && world.launches().len() == 1);
                }
                let steps = drive(&mut world);
                assert_eq!(world.starts().len(), 1, "after {checks} checks: {steps:?}");
                assert_eq!(world.launches().len(), 2, "after {checks} checks");
                if !cut {
                    break;
                }
            }
            assert!(cut_after_a_start > 0, "a start with no launch line was cut");
        }

        #[test]
        fn a_rate_limit_between_the_ledger_and_the_tracker_write_is_finished_by_the_next_call() {
            let mut world = healthy();
            // The pull request's draft mark is the first write of the round: a rate limit there
            // leaves the decision recorded and the label where it was.
            world.rig.fake.fail(Op::MarkPrDraft, 1);
            assert!(world.try_go().is_err());
            assert_eq!(world.decisions().len(), 1);
            assert_eq!(world.labels(), ["factory:pr-open"]);
            assert_eq!(world.seen().state, Some(State::PrOpen));
            assert!(world.starts().is_empty());
            // The next pass finishes the move, with no read of the feedback.
            world.forget_reads();
            let step = world.go();
            assert!(
                matches!(step, FeedbackStep::Decided { round: 1, .. }),
                "{step:?}"
            );
            assert!(world.reads().is_empty());
            assert_eq!(world.labels(), ["factory:building"]);
            assert_eq!(world.seen().state, Some(State::Building));
            let steps = drive(&mut world);
            assert!(matches!(
                steps.last(),
                Some(Ok(FeedbackStep::Started { .. }))
            ));
            assert_eq!(world.starts().len(), 1);
        }

        #[test]
        fn a_feedback_relaunch_survives_a_failure_of_each_call() {
            // The calls to GitHub of a whole round, counted on a run of its own.
            let mut reference = healthy();
            let steps = drive(&mut reference);
            assert!(matches!(
                steps.last(),
                Some(Ok(FeedbackStep::Started { .. }))
            ));
            let ops: Vec<Op> = reference
                .rig
                .fake
                .calls()
                .into_iter()
                .map(|(op, _)| op)
                .collect();
            assert_eq!(
                ops,
                [
                    Op::PrFeedback,
                    Op::ActivitySince,
                    Op::PullRequest,
                    Op::Issue,
                    Op::TextCheck,
                    Op::MarkPrDraft,
                    Op::Assign,
                    Op::SetState,
                    Op::IssueComments,
                    Op::CreateIssueComment,
                    Op::Issue,
                    Op::PullRequest,
                    Op::Issue,
                    Op::PullRequest,
                    Op::TextCheck,
                    Op::IssueComments,
                    Op::EditIssueComment,
                ]
            );
            let calls = ops.len();
            for call in 0..calls {
                for lose in [false, true] {
                    let label = format!("call {call}, effect kept: {lose}");
                    let mut world = healthy();
                    world.fail_at(call, lose);
                    let _steps = drive(&mut world);
                    // However the round was cut, one session started and one round was made.
                    assert_eq!(world.starts().len(), 1, "{label}");
                    assert_eq!(world.launches().len(), 2, "{label}");
                    assert_eq!(world.seen().feedback_relaunches, 1, "{label}");
                    assert_eq!(world.seen().state, Some(State::Building), "{label}");
                    assert_eq!(world.labels(), ["factory:building"], "{label}");
                    assert_eq!(world.assignees(), [LOGIN], "{label}");
                    let names: Vec<_> = world
                        .creates()
                        .into_iter()
                        .map(|call| match call {
                            Call::Create { request, .. } => request.name,
                            _ => unreachable!(),
                        })
                        .collect();
                    assert!(names.iter().all(|name| name == "fac/8-1-f1"), "{label}");
                    assert!(
                        world
                            .decisions()
                            .iter()
                            .all(|decision| decision["items"] == json!(["review:11"])),
                        "{label}"
                    );
                }
            }
        }

        #[test]
        fn a_gh_failure_in_the_middle_of_a_round_leaves_it_to_be_carried_on_with_no_second_session()
        {
            let mut world = healthy();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            // The text is read again before the session starts, and that read fails.
            world.fail_at(world.counted(), false);
            assert!(world.try_go().is_err());
            assert!(world.starts().is_empty());
            // The next pass carries the round on: one session, started once.
            let step = world.go();
            assert!(
                matches!(step, FeedbackStep::Started { round: 1, .. }),
                "{step:?}"
            );
            assert_eq!(world.starts().len(), 1);
            assert_eq!(world.launches().len(), 2);
            // Nothing more is started by later passes.
            world.rig.view = session_view(SessionState::Working, Some((1, 1)));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.starts().len(), 1);
        }

        #[test]
        fn a_worker_that_cannot_be_reached_is_asked_again_and_the_session_starts_once() {
            let mut world = World::reviewed();
            world
                .rig
                .worker
                .on_create(Err(WorkerError::Unreachable("down".into())));
            world.rig.worker.on_create(Ok(fresh()));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            world.rig.worker.on_start_session(Ok(round_session()));
            let steps = drive(&mut world);
            assert!(
                matches!(steps.last(), Some(Ok(FeedbackStep::Started { .. }))),
                "{steps:?}"
            );
            assert_eq!(
                world.starts().len(),
                2,
                "the second answers the first's lost one"
            );
            assert_eq!(world.launches().len(), 2);
            // The start that may have gone out is ended before the second, recorded first.
            assert!(
                world
                    .rig
                    .worker
                    .calls()
                    .contains(&Call::EndSessions { workspace: fresh() })
            );
            let steps = world.steps_of("feedback-");
            let sending = steps
                .iter()
                .position(|s| s == "feedback-sending 1")
                .unwrap();
            let ending = steps
                .iter()
                .position(|s| s == "feedback-ending-sessions 1")
                .unwrap();
            assert!(sending < ending);
        }

        #[test]
        fn a_start_the_machine_refuses_for_the_sandbox_waits_and_starts_when_it_can() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            for _ in 0..3 {
                world.rig.worker.on_start_session(Err(WorkerError::Held(
                    crate::sandbox::SANDBOX_REASON.into(),
                )));
                let error = world.try_go().unwrap_err().to_string();
                assert!(error.contains(crate::sandbox::SANDBOX_REASON), "{error}");
            }
            assert!(!world.rig.finished(&world.run));
            assert!(!world.labels().contains(&"factory:stuck".to_owned()));
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            assert_eq!(world.starts().len(), 4);
        }

        mod sandbox_wait {
            use std::sync::atomic::Ordering;

            use super::*;
            use crate::sandbox::SANDBOX_REASON;

            #[test]
            fn a_round_refused_for_the_sandbox_for_fifteen_minutes_is_stuck_with_that_reason() {
                let mut world = World::reviewed();
                world.rig.worker.on_create(Ok(fresh()));
                assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
                assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
                world.rig.view = round_view();
                let cell = clocked(&mut world.rig);
                let refuse = |world: &World| {
                    world
                        .rig
                        .worker
                        .on_start_session(Err(WorkerError::Held(SANDBOX_REFUSAL.into())));
                };
                for after in [0, SANDBOX_LAST_WAIT - 1] {
                    cell.fetch_add(after, Ordering::SeqCst);
                    refuse(&world);
                    assert!(world.try_go().is_err());
                }
                cell.fetch_add(1, Ordering::SeqCst);
                refuse(&world);
                assert_eq!(
                    world.go(),
                    FeedbackStep::Stuck {
                        reason: SANDBOX_REFUSAL.into()
                    }
                );
                assert_eq!(world.labels(), ["factory:stuck"]);
                let comments = format!("{:?}", world.comments());
                assert!(comments.contains(SANDBOX_REASON), "{comments}");
                assert!(!comments.contains("No permissions"), "{comments}");
            }
        }

        #[test]
        fn a_refused_start_goes_stuck_without_saying_a_session_may_exist() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Failed("no such model".into())));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            let FeedbackStep::Stuck { reason } = world.go() else {
                panic!("expected stuck");
            };
            assert!(!reason.contains(messages::SESSION_MAY_EXIST), "{reason}");
            assert_eq!(world.labels(), ["factory:stuck"]);
            // The workspace is kept for a person to look at.
            assert!(world.archives().is_empty());
        }

        #[test]
        fn a_refused_second_start_says_a_session_may_exist_under_the_feedback_name() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Failed("no such model".into())));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            assert!(world.try_go().is_err(), "the machine could not be reached");
            let FeedbackStep::Stuck { reason } = world.go() else {
                panic!("expected stuck");
            };
            assert!(reason.contains(messages::SESSION_MAY_EXIST), "{reason}");
            assert!(
                reason.contains(&format!(
                    "(launch command id foundry:{}:feedback-1)",
                    world.run
                )),
                "{reason}"
            );
        }

        #[test]
        fn a_setup_that_runs_is_waited_for_and_one_that_failed_goes_stuck_with_its_tail() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            let with_setup = |state, code| {
                fleet()
                    .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                        w.branch = BRANCH.into();
                        w.setup = Some(setup_terminal());
                    }))
                    .terminal(terminal_record(state, code))
                    .build()
            };
            world.rig.view = with_setup(TerminalState::Running, None);
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Setup));
            assert!(world.starts().is_empty());
            world.rig.view = with_setup(TerminalState::Exited, Some(2));
            world.rig.worker.on_tail(Ok("npm ERR! boom".into()));
            let FeedbackStep::Stuck { .. } = world.go() else {
                panic!("expected stuck");
            };
            assert!(world.starts().is_empty());
            assert_eq!(world.labels(), ["factory:stuck"]);
            let comments = world.comments().join("\n");
            assert!(comments.contains("npm ERR! boom"), "{comments}");
            // Its workspace is kept for a person to look at.
            assert!(world.archives().is_empty());
        }

        #[test]
        fn a_setup_that_runs_is_advanced_each_pass_and_one_that_exited_is_not() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            let with_setup = |state, code| {
                fleet()
                    .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                        w.branch = BRANCH.into();
                        w.setup = Some(setup_terminal());
                    }))
                    .terminal(terminal_record(state, code))
                    .build()
            };
            world.rig.view = with_setup(TerminalState::Running, None);
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Setup));
            let advanced: Vec<_> = world
                .rig
                .worker
                .host_calls()
                .into_iter()
                .map(|(_, call)| call)
                .collect();
            assert_eq!(advanced, [HostCall::Advance { workspace: fresh() }]);
            world.rig.view = with_setup(TerminalState::Exited, Some(0));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            assert_eq!(world.rig.worker.host_calls().len(), 1);
        }

        #[test]
        fn a_text_changed_after_the_decision_stops_the_round_before_its_session_starts() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world.rig.fake.set_history(
                REPO,
                ISSUE,
                approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
            );
            assert_eq!(
                world.go(),
                FeedbackStep::Stuck {
                    reason: messages::CHANGED_DURING_BUILD.into()
                }
            );
            assert!(world.starts().is_empty());
            assert_eq!(world.labels(), ["factory:stuck"]);
        }

        /// A round's stuck path as a cut leaves it: the decision, the stuck line and the move
        /// to `stuck` are written, `finished` is not. The lease is checked before the move and
        /// not between it and `finished`, so no cut of a lease reaches this point: the lines
        /// are written as the stuck path writes them, and the issue's label and comment are
        /// what the path left (the label is `stuck` before the ledger's move).
        fn stuck_path_cut_after_the_move(world: &World, code: &str, reason: &str) {
            world.rig.step(
                &world.run,
                &format!("stuck-stop {{\"code\":\"{code}\",\"stop\":{{\"reason\":\"{reason}\"}}}}"),
            );
            world.rig.write(
                &world.run,
                Event::Stuck {
                    reason: reason.into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            world.rig.moved(&world.run, State::Building, State::Stuck);
            let seen = world.seen();
            assert_eq!(seen.state, Some(State::Stuck));
            assert!(!seen.finished);
            assert!(round_pending(&world.events()));
        }

        fn a_round_in_setup() -> World {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world
        }

        fn assert_finished_once_and_nothing_said_again(world: &World) {
            let comments = world.comments();
            let writes = world.writes();
            let calls = world.rig.worker.calls().len();
            let FeedbackStep::Stuck { .. } = world.go() else {
                panic!("the cut stuck path is finished by the next pass");
            };
            assert!(world.seen().finished);
            assert_eq!(world.events().last().unwrap().event, "finished");
            assert_eq!(world.comments(), comments);
            assert_eq!(world.writes(), writes);
            assert_eq!(world.rig.worker.calls().len(), calls);
            let count = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.count(), count);
        }

        /// The snapshot holds the issue open and the stuck path's live read finds a person
        /// closed it: the round's refused start abandons the run, and the step says so.
        #[test]
        fn a_refused_start_of_a_round_on_an_issue_a_person_closed_abandons_the_run() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Failed("no such model".into())));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            // The round's own read finds the issue open; the stuck path's live read, the second
            // issue view, finds a person closed it.
            let before = world.issue_views();
            world
                .rig
                .fake
                .close_after(REPO, ISSUE, Op::Issue, before + 1);
            let writes = world.writes();
            assert_eq!(world.go(), FeedbackStep::Abandoned);
            assert_eq!(world.issue_views(), before + 2);
            assert!(world.rig.finished(&world.run));
            assert_eq!(world.writes(), writes);
        }

        /// The same for a stuck decision of the round that the ledger holds.
        #[test]
        fn a_stuck_decision_of_a_round_on_an_issue_a_person_closed_abandons_the_run() {
            let mut world = a_round_in_setup();
            world.rig.step(
                &world.run,
                "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
            );
            world.set_closed(true);
            world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(world.go(), FeedbackStep::Abandoned);
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn a_text_stop_of_a_round_cut_after_the_move_to_stuck_is_finished_by_the_next_pass() {
            let world = a_round_in_setup();
            stuck_path_cut_after_the_move(&world, "text-changed-during-build", "said so");
            assert_finished_once_and_nothing_said_again(&world);
        }

        #[test]
        fn a_failed_setup_of_a_round_cut_after_the_move_to_stuck_is_finished_by_the_next_pass() {
            let world = a_round_in_setup();
            stuck_path_cut_after_the_move(
                &world,
                StuckCode::FeedbackSetupFailed.as_str(),
                "the setup failed",
            );
            assert_finished_once_and_nothing_said_again(&world);
        }

        #[test]
        fn a_closed_issue_ends_a_round_under_way_and_ends_the_sessions_of_its_workspace() {
            let world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            // Before any workspace is asked for there is nothing to end.
            world.set_closed(true);
            assert_eq!(world.go(), FeedbackStep::Abandoned);
            assert!(world.rig.worker.calls().is_empty());
            assert!(world.rig.finished(&world.run));
            // With the workspace made, its sessions are ended: a start may have gone out.
            let mut made = World::reviewed();
            made.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(made.go(), FeedbackStep::Decided { .. }));
            assert_eq!(made.go(), FeedbackStep::Preparing(Wait::Workspace));
            made.rig.view = round_view();
            made.set_closed(true);
            assert_eq!(made.go(), FeedbackStep::Abandoned);
            assert!(
                made.rig
                    .worker
                    .calls()
                    .contains(&Call::EndSessions { workspace: fresh() })
            );
        }

        /// A pull request merged or closed while the round is set up, its issue left open, ends
        /// the run before any workspace or session; once the workspace is made, its sessions
        /// are ended.
        #[test]
        fn a_pull_request_merged_or_closed_while_the_round_is_set_up_ends_the_run() {
            for (state, end) in [("MERGED", "merged"), ("CLOSED", "closed")] {
                let world = World::reviewed();
                assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
                world
                    .rig
                    .fake
                    .set_pull(REPO, pull(state, false, BRANCH, "main"));
                assert_eq!(world.go(), FeedbackStep::Ended, "{state}");
                assert!(world.rig.worker.calls().is_empty(), "{state}");
                let last = world.events().pop().unwrap();
                assert_eq!(last.event, "finished", "{state}");
                assert_eq!(last.data["pr_end"], end, "{state}");

                let mut made = World::reviewed();
                made.rig.worker.on_create(Ok(fresh()));
                assert!(matches!(made.go(), FeedbackStep::Decided { .. }));
                assert_eq!(made.go(), FeedbackStep::Preparing(Wait::Workspace));
                made.rig.view = round_view();
                made.rig
                    .fake
                    .set_pull(REPO, pull(state, false, BRANCH, "main"));
                assert_eq!(made.go(), FeedbackStep::Ended, "{state}");
                assert!(made.starts().is_empty(), "{state}");
                assert!(
                    made.rig
                        .worker
                        .calls()
                        .contains(&Call::EndSessions { workspace: fresh() }),
                    "{state}"
                );
                assert!(made.rig.finished(&made.run), "{state}");
            }
        }

        #[test]
        fn a_merge_that_closed_the_issue_ends_a_round_under_way() {
            let world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.set_closed(true);
            world
                .rig
                .fake
                .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
            assert_eq!(world.go(), FeedbackStep::Ended);
            let end = world.events().pop().unwrap();
            assert_eq!(end.event, "finished");
            assert_eq!(end.data["pr_end"], "merged");
        }

        #[test]
        fn a_stop_asked_for_leaves_a_round_under_way_to_the_stop_step() {
            let world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.write(
                &world.run,
                Event::StopRequested {
                    by: "operator".into(),
                },
            );
            let before = world.count();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.count(), before);
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_session_idle_with_no_prompt_a_pass_later_is_sent_the_first_message_again_by_count() {
            let mut world = World::reviewed();
            world.round();
            world.rig.view = session_view(SessionState::Idle, None);
            world.rig.worker.on_send(Ok(0));
            assert_eq!(
                world.go(),
                FeedbackStep::Resent {
                    session: round_session()
                }
            );
            assert_eq!(
                world.sends(),
                vec![Call::Send {
                    session: round_session(),
                    message: block(&[review(11, "2026-10-04T11:00:00Z")]),
                    only_if_prompts: Some(0),
                }]
            );
            assert!(
                world
                    .steps()
                    .contains(&"feedback-resending 1 0".to_string())
            );
            // The worker decides: a count that rose says the message was typed.
            world
                .rig
                .worker
                .on_send(Err(crate::sessions::factory::SendRefused::CountRose {
                    now: 1,
                }));
            assert_eq!(world.go(), FeedbackStep::None);
            // A session that took its message, as a build session does for a whole gate, gets
            // nothing again.
            world.rig.view = session_view(SessionState::Idle, Some((0, 1)));
            let sends = world.sends().len();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.sends().len(), sends);
            world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.sends().len(), sends);
        }

        #[test]
        fn a_feedback_relaunch_is_no_gate_attempt_and_the_session_is_waited_for_like_any_other() {
            use crate::factory::runs::building::{BuildStep, advance as build};
            let mut world = World::reviewed();
            world.round();
            // The same pull request, a draft again, is what the session reports.
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", true, BRANCH, "main"));
            world.rig.view = session_view(SessionState::Working, Some((0, 1)));
            let step = build(&world.ctx(), &world.run).unwrap();
            assert_eq!(step, BuildStep::Running);
            world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
            world
                .rig
                .worker
                .on_turn(Ok(crate::sessions::turns::TurnText {
                    message: format!("Fixed it.\nFACTORY-DONE: {URL12}"),
                    question: None,
                    api_error: None,
                }));
            let step = build(&world.ctx(), &world.run).unwrap();
            assert_eq!(
                step,
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
            // Reported again for the gate, and kept once; the round is no gate attempt.
            let seen = world.seen();
            assert_eq!(seen.opened, [12]);
            assert!(seen.pr_reported);
            assert!(seen.sending.is_none());
            assert_eq!(
                world
                    .events()
                    .iter()
                    .filter(|event| event.event == "pr_opened")
                    .count(),
                2
            );
        }

        #[test]
        fn forward_does_not_send_an_issue_comment_again_that_went_as_feedback() {
            let mut world = World::reviewed();
            world.set_activity(activity(vec![issue_comment(
                "42",
                "2026-10-04T13:00:00Z",
                "update the docs",
            )]));
            world.round();
            // The run is `building` again, its session idle with its first turn read, and the
            // activity still lists the comment.
            world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
            world.rig.step(&world.run, "turn-read 1");
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(world.sends().is_empty());
            // A comment that was not feedback is still sent.
            world.set_activity(activity(vec![
                issue_comment("42", "2026-10-04T13:00:00Z", "update the docs"),
                issue_comment("43", "2026-10-04T14:00:00Z", "and the changelog"),
            ]));
            world.rig.worker.on_send(Ok(1));
            assert_eq!(forward_in(&world), outcome(1, false));
            let Call::Send { message, .. } = world.sends().remove(0) else {
                unreachable!()
            };
            assert!(message.body.unwrap().contains("and the changelog"));
        }

        #[test]
        fn relaunches_on_a_run_base_and_records_it() {
            // The runner's `a run whose launch recorded a base other than the project's`: the
            // round's launch line carries the run's base, not the project's.
            let mut rig = Rig::on_fake();
            rig.view = fleet().build();
            let run = run_id(1);
            pr_open_on(&rig, &run, &[], "feature/x");
            rig.fake
                .set_pull(REPO, pull("OPEN", false, BRANCH, "feature/x"));
            rig.fake
                .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
            let mut world = World::of(rig, run);
            world.round();
            let bases: Vec<_> = world
                .launches()
                .iter()
                .map(|launch| launch["base"].clone())
                .collect();
            assert_eq!(bases, [json!("feature/x"), json!("feature/x")]);
            assert_eq!(world.seen().base.as_deref(), Some("feature/x"));
        }
    }

    mod feedback_the_budgets_start_again {
        use super::*;

        /// What `building::time_limit` measures from starts again at the round's move to
        /// `building`: the worked time and the running stint, which are what this checks.
        /// `time_limit` itself is not called: it takes "now" from the wall clock
        /// (`wall::system_ms`) and `time_limit_at`, which is given it, is private to
        /// `building`, while the ledger of a test is stamped from a fixed start, so no call to
        /// it can say a run is within its limit.
        #[test]
        fn the_stint_the_time_limit_measures_starts_at_the_move_to_building() {
            let mut world = World::reviewed();
            world.round();
            let moved = world
                .events()
                .into_iter()
                .rev()
                .find(|event| event.event == "state_changed")
                .unwrap()
                .ms;
            // The pull request waited for review for hours, and none of it counts: the time
            // `building::time_limit` measures is the worked time of the stints that ended plus
            // the one that runs, and the run's stint begins at the move to `building`.
            let seen = world.seen();
            assert!(seen.worked_ms < 60_000, "{}", seen.worked_ms);
            assert_eq!(seen.working_since, Some(moved));
            // And the wait before the round is not in it, however long it was.
            world.pad(100);
            assert_eq!(world.seen().worked_ms, seen.worked_ms);
        }

        #[test]
        fn a_round_is_a_return_to_building_after_pr_open_which_is_where_the_gate_starts_its_budget_again()
         {
            // `gating` reads a round as beginning at each `state_changed` to `building` that
            // follows `pr-open`, and `progress` zeroes the worked time at the same line: the
            // round writes exactly that line, once, last of its move.
            let mut world = World::reviewed();
            world.round();
            let moves: Vec<_> = world
                .events()
                .into_iter()
                .filter(|event| event.event == "state_changed")
                .map(|event| (event.data["from"].clone(), event.data["to"].clone()))
                .collect();
            assert_eq!(moves.last(), Some(&(json!("pr-open"), json!("building"))),);
            assert_eq!(
                moves
                    .iter()
                    .filter(|(from, to)| *from == json!("pr-open") && *to == json!("building"))
                    .count(),
                1
            );
        }
    }

    // ===== forward =====

    const EDITED: &str = "2026-10-04T10:15:00Z";

    fn the_session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x5e5))
    }

    /// The build session idle in the build workspace, its newest turn (turn 1, one prompt) read.
    fn building_view(state: SessionState, turn: Option<(u64, u64)>) -> StoreView {
        building_over(fleet(), state, turn)
    }

    fn building_over(
        fleet: FleetViewBuilder,
        state: SessionState,
        turn: Option<(u64, u64)>,
    ) -> StoreView {
        let mut builder = fleet
            .workspace(workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()))
            .session(session_record(m1(), the_session(), old(), state));
        if let Some((turn, prompts)) = turn {
            builder = builder.turn(foundry_proto::factory::SessionTurn {
                session: the_session(),
                workspace: old(),
                project: project_id(),
                turn,
                prompts,
                question: false,
            });
        }
        builder.build()
    }

    /// A building run whose session is idle, its newest turn read; GitHub hands back a comment
    /// and an edit of the body, so a missing guard would send them.
    fn forwarding() -> World {
        let mut rig = Rig::on_fake();
        rig.view = building_view(SessionState::Idle, Some((1, 1)));
        let run = run_id(1);
        started(&rig, &run, "main");
        rig.step(&run, "turn-read 1");
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        World::of(rig, run)
    }

    fn instructor_activity(world: &World) {
        script(
            world,
            vec![bare_comment("101", "tom", "one")],
            Some(edit(EDITED, "tom", "new")),
        );
    }

    fn bare_comment(id: &str, author: &str, body: &str) -> Comment {
        Comment {
            id: id.into(),
            author: author.into(),
            created_at: "2026-10-04T11:00:00Z".into(),
            body: body.into(),
        }
    }

    fn edit(at: &str, editor: &str, body: &str) -> crate::factory::github::BodyEdit {
        crate::factory::github::BodyEdit {
            edited_at: at.into(),
            editor: editor.into(),
            body: body.into(),
        }
    }

    /// What GitHub says the instructors did from now on.
    fn script(
        world: &World,
        comments: Vec<Comment>,
        body_edit: Option<crate::factory::github::BodyEdit>,
    ) {
        world.set_activity(Activity {
            comments,
            body_edit,
            dropped: vec![],
        });
    }

    fn script_dropped(world: &World, dropped: &[(&str, crate::factory::github::DropReason)]) {
        world.set_activity(Activity {
            comments: vec![],
            body_edit: None,
            dropped: dropped
                .iter()
                .map(|(id, reason)| crate::factory::github::Dropped {
                    id: (*id).into(),
                    reason: *reason,
                })
                .collect(),
        });
    }

    /// Every send the worker is asked for is taken, as a session that is idle takes it.
    fn allow(world: &World, sends: usize) {
        for _ in 0..sends {
            world.rig.worker.on_send(Ok(1));
        }
    }

    fn forward_in(world: &World) -> ForwardStep {
        forward(&world.ctx(), &world.run).unwrap()
    }

    fn outcome(comments: usize, body_edit: bool) -> ForwardStep {
        ForwardStep {
            comments,
            body_edit,
            skipped: None,
            held_back: false,
        }
    }

    fn skipped(why: Skip) -> ForwardStep {
        ForwardStep {
            comments: 0,
            body_edit: false,
            skipped: Some(why),
            held_back: false,
        }
    }

    fn comment_send(author: &str, body: &str) -> Call {
        Call::Send {
            session: the_session(),
            message: messages::Message::new(
                FORWARD_COMMENT_LINE.into(),
                messages::comment_text(REPO, ISSUE, "1", author, body),
            ),
            only_if_prompts: Some(1),
        }
    }

    fn body_send(editor: &str, body: &str) -> Call {
        Call::Send {
            session: the_session(),
            message: messages::Message::new(
                FORWARD_BODY_LINE.into(),
                messages::body_edit_text(REPO, ISSUE, editor, body),
            ),
            only_if_prompts: Some(1),
        }
    }

    fn comment_forwarded_line(id: &str) -> Event {
        Event::CommentForwarded {
            comment_id: id.into(),
        }
    }

    /// The ledger's events from the first `n`, as (event, step text or data) pairs.
    fn after(world: &World, n: usize) -> Vec<(String, Value)> {
        world
            .events()
            .into_iter()
            .skip(n)
            .map(|event| {
                let shown = event
                    .data
                    .get("step")
                    .cloned()
                    .unwrap_or_else(|| event.data.clone());
                (event.event, shown)
            })
            .collect()
    }

    fn forwarded_ids(world: &World) -> Vec<String> {
        world
            .events()
            .into_iter()
            .filter(|event| event.event == "comment_forwarded")
            .map(|event| event.data["comment_id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The run's first line cut to whole seconds, as the activity is asked for.
    fn since_first(world: &World) -> String {
        let first = world.events()[0].ms;
        let text = crate::factory::ledger::format_ts(first);
        format!("{}Z", &text[..19])
    }

    fn activity_reads(world: &World) -> Vec<String> {
        world.reads()
    }

    fn reported(world: &World) {
        world.rig.write(
            &world.run,
            Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
        );
    }

    mod a_send_that_overtakes_a_reported_pull_request {
        use super::*;

        fn sends(world: &World) -> usize {
            world
                .rig
                .worker
                .calls()
                .iter()
                .filter(|call| matches!(call, Call::Send { .. }))
                .count()
        }

        #[test]
        fn is_not_made_once_the_run_waits_in_the_gate_queue_or_for_the_checks() {
            for asked in [
                "gate-queued 1 gate 1000".to_string(),
                format!("ci-waiting 1 {HEAD} 1 1000 {HEAD}"),
            ] {
                let world = forwarding();
                instructor_activity(&world);
                reported(&world);
                world.rig.step(&world.run, &asked);
                allow(&world, 2);
                assert_eq!(forward_in(&world), skipped(Skip::NotBuilding), "{asked}");
                assert_eq!(sends(&world), 0, "{asked}");
                assert_eq!(activity_reads(&world), Vec::<String>::new(), "{asked}");
                assert!(world.seen().pr_reported, "{asked}");
            }
        }

        #[test]
        fn is_not_made_after_the_workspace_of_a_requested_gate_was_archived() {
            let world = forwarding();
            instructor_activity(&world);
            reported(&world);
            for step in [
                format!("gate-requested 1 1 {HEAD} {HEAD} 00000000-0000-0000-0000-000000000002"),
                "gate-archived 1".to_string(),
            ] {
                world.rig.step(&world.run, &step);
            }
            allow(&world, 2);
            assert_eq!(forward_in(&world), skipped(Skip::NotBuilding));
            assert_eq!(sends(&world), 0);
            assert_eq!(activity_reads(&world), Vec::<String>::new());
        }

        fn unreachable_for(away: Duration) -> World {
            let mut world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.view = building_over(
                StoreView::builder().unreachable(m1(), away),
                SessionState::Unreachable,
                Some((1, 1)),
            );
            world
        }

        #[test]
        fn is_waited_for_while_the_machine_of_the_session_is_away_for_a_short_time() {
            let world = unreachable_for(UNREACHABLE_FOR - Duration::from_millis(1));
            let step = forward_in(&world);
            assert_eq!((step.comments, step.held_back), (0, true));
            assert!(step.holds_the_gate());
        }

        #[test]
        fn is_not_waited_for_once_the_machine_of_the_session_is_away_for_long() {
            let world = unreachable_for(UNREACHABLE_FOR);
            let step = forward_in(&world);
            assert_eq!(step, skipped(Skip::SessionGone));
            assert!(!step.holds_the_gate());
            assert_eq!(sends(&world), 0);
        }

        #[test]
        fn refused_for_good_leaves_the_pull_request_reported() {
            let world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            let step = forward_in(&world);
            assert_eq!((step.comments, step.held_back), (0, false));
            assert!(!step.holds_the_gate());
            assert!(world.seen().pr_reported);
        }

        #[test]
        fn is_held_back_while_the_session_cannot_take_it() {
            let mut world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.view = building_view(SessionState::Working, Some((1, 1)));
            let step = forward_in(&world);
            assert_eq!((step.comments, step.held_back), (0, true));
            assert!(step.holds_the_gate());
            assert_eq!(sends(&world), 0);
            assert!(world.seen().pr_reported);
        }

        #[test]
        fn is_not_waited_for_when_the_session_has_ended() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let mut world = forwarding();
                script(&world, vec![bare_comment("101", "tom", "one")], None);
                reported(&world);
                world.rig.view = building_view(state, Some((1, 1)));
                assert_eq!(forward_in(&world), skipped(Skip::SessionGone), "{state:?}");
                assert_eq!(sends(&world), 0);
            }
        }

        #[test]
        fn is_left_unread_once_for_a_session_that_has_ended_or_is_not_shown() {
            for view in [
                building_view(SessionState::Finished, Some((1, 1))),
                fleet().build(),
            ] {
                let mut world = forwarding();
                script(&world, vec![bare_comment("101", "tom", "one")], None);
                reported(&world);
                world.rig.view = view;
                for _ in 0..2 {
                    assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
                }
                assert_eq!(world.steps_of("comments-unread-from").len(), 1);
            }
        }

        #[test]
        fn is_not_looked_for_on_an_unmoved_issue_whose_snapshot_is_older_than_the_report() {
            for (age, left) in [(Duration::from_secs(59), 1), (Duration::ZERO, 0)] {
                let mut world = forwarding();
                reported(&world);
                world.rig.snapshot = Some(snapshot_holding(
                    &["factory:building"],
                    &[LOGIN],
                    "2026-01-01T00:00:00Z",
                ));
                world.rig.clock.advance(age);
                assert_eq!(forward_in(&world), outcome(0, false));
                assert_eq!(activity_reads(&world), Vec::<String>::new());
                assert_eq!(world.steps_of("comments-unread-from").len(), left);
            }
        }

        #[test]
        fn whose_comment_is_gone_before_it_landed_gives_the_report_back() {
            let world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: None,
            }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(!world.seen().pr_reported);
            script(&world, vec![], None);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(world.seen().pr_reported);
        }
    }

    /// A building run's and a `pr-open` run's reads of their issue, from the pass's snapshot,
    /// and the reads that repeat only when the issue's `updatedAt` moves or a timer is due.
    mod reads_from_the_snapshot {
        use super::super::super::RUN_READS_BACKSTOP;
        use super::super::super::stop::{PR_EVERY, ReconcileStep, reconcile};
        use super::*;

        const LATER: &str = "2026-10-04T10:45:00Z";
        const PASS: Duration = Duration::from_secs(30);

        /// A building run's watch and its forward, as one pass works them.
        fn building_pass(world: &World) {
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert_eq!(forward_in(world), outcome(0, false));
        }

        fn building_in_the_snapshot(updated_at: &str) -> World {
            let mut world = forwarding();
            world.rig.snapshot = Some(snapshot_holding(
                &["factory:building"],
                &[LOGIN],
                updated_at,
            ));
            world
        }

        #[test]
        fn a_building_run_in_the_snapshot_reads_no_issue_in_its_watch_or_forward_across_ten_passes()
        {
            let world = building_in_the_snapshot(UPDATED);
            for _ in 0..10 {
                building_pass(&world);
                world.rig.clock.advance(PASS);
            }
            assert_eq!(world.issue_views(), 0);
        }

        #[test]
        fn a_building_run_whose_issue_left_the_snapshot_reads_it_once_live() {
            let mut world = forwarding();
            world.rig.snapshot = Some(snapshot_without_the_issue());
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert_eq!(world.issue_views(), 1);
        }

        #[test]
        fn a_closed_issue_that_left_the_snapshot_abandons_the_run_as_before() {
            let mut world = forwarding();
            world.rig.snapshot = Some(snapshot_without_the_issue());
            world.set_closed(true);
            assert_eq!(
                forward_in(&world).skipped,
                Some(Skip::Abandoned),
                "{:?}",
                world.steps()
            );
            assert_eq!(world.issue_views(), 1);
            assert!(world.rig.finished(&world.run));
        }

        #[test]
        fn the_text_and_activity_reads_run_once_per_change_and_again_after_the_backstop() {
            let mut world = building_in_the_snapshot(UPDATED);
            let reads = |world: &World| (world.approval_reads(), activity_reads(world).len());
            building_pass(&world);
            assert_eq!(reads(&world), (1, 1));
            // Ten passes, five minutes, nothing changed: no read.
            for _ in 0..10 {
                world.rig.clock.advance(PASS);
                building_pass(&world);
            }
            assert_eq!(reads(&world), (1, 1));
            // The issue changed: each is read once more, and not again on the passes after.
            world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], LATER));
            building_pass(&world);
            assert_eq!(reads(&world), (2, 2));
            world.rig.clock.advance(PASS);
            building_pass(&world);
            assert_eq!(reads(&world), (2, 2));
            // Thirty minutes with no change: read again.
            world.rig.clock.advance(RUN_READS_BACKSTOP - PASS);
            building_pass(&world);
            assert_eq!(reads(&world), (3, 3));
            world.rig.clock.advance(PASS);
            building_pass(&world);
            assert_eq!(reads(&world), (3, 3));
            assert_eq!(world.issue_views(), 0);
        }

        #[test]
        fn with_no_snapshot_the_text_and_activity_reads_run_every_pass() {
            let world = forwarding();
            for _ in 0..3 {
                building_pass(&world);
                world.rig.clock.advance(PASS);
            }
            assert_eq!(world.approval_reads(), 3);
            assert_eq!(activity_reads(&world).len(), 3);
        }

        /// Each kept read runs again only when the issue's `updatedAt` moves or the backstop
        /// passes, as the issue says: a change of the instructors alone reads nothing new.
        #[test]
        fn a_change_of_instructors_alone_reads_nothing_until_the_issue_changes_or_the_backstop() {
            let mut world = building_in_the_snapshot(UPDATED);
            building_pass(&world);
            world.rig.config.instructors = vec!["tom".into(), "rawphp".into()];
            world.rig.clock.advance(PASS);
            building_pass(&world);
            assert_eq!(world.approval_reads(), 1);
            assert_eq!(activity_reads(&world).len(), 1);
            // The issue changes: both are read again.
            world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], LATER));
            world.rig.clock.advance(PASS);
            building_pass(&world);
            assert_eq!(world.approval_reads(), 2);
            assert_eq!(activity_reads(&world).len(), 2);
            // Thirty minutes with no change: both are read again.
            world.rig.clock.advance(RUN_READS_BACKSTOP);
            building_pass(&world);
            assert_eq!(world.approval_reads(), 3);
            assert_eq!(activity_reads(&world).len(), 3);
        }

        /// A read that found something to send is not kept: the next pass reads again, so a
        /// second comment is not left waiting for the issue to change.
        #[test]
        fn an_activity_read_that_found_something_to_send_is_read_again_next_pass() {
            let world = building_in_the_snapshot(UPDATED);
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "Use serde here."),
                    bare_comment("102", "tom", "And add a test."),
                ],
                None,
            );
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(1, false));
            world.rig.clock.advance(PASS);
            assert_eq!(forward_in(&world), outcome(1, false));
            world.rig.clock.advance(PASS);
            assert_eq!(forward_in(&world), outcome(0, false));
            world.rig.clock.advance(PASS);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(forwarded_ids(&world), ["101", "102"]);
            // Two reads that sent, one that found nothing new, then the kept answer.
            assert_eq!(activity_reads(&world).len(), 3);
        }

        /// A read that found something to send to a session that cannot take a message yet is
        /// not kept: the next pass reads the activity again and sends it.
        #[test]
        fn an_activity_read_held_back_is_read_again_next_pass() {
            let mut world = building_in_the_snapshot(UPDATED);
            script(
                &world,
                vec![bare_comment("101", "tom", "Use serde here.")],
                None,
            );
            world.rig.view = building_view(SessionState::Idle, None);
            assert!(forward_in(&world).held_back);
            assert!(world.sends().is_empty());
            world.rig.view = building_view(SessionState::Idle, Some((1, 1)));
            allow(&world, 1);
            world.rig.clock.advance(PASS);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["101"]);
            assert_eq!(activity_reads(&world).len(), 2);
        }

        /// The kept answers of a run are dropped when the memo forgets the run.
        #[test]
        fn a_forgotten_run_is_read_again() {
            let world = building_in_the_snapshot(UPDATED);
            building_pass(&world);
            world
                .rig
                .reads
                .lock()
                .unwrap()
                .retain(|run| *run != world.run);
            world.rig.clock.advance(PASS);
            building_pass(&world);
            assert_eq!(activity_reads(&world).len(), 2);
            assert_eq!(world.approval_reads(), 2);
        }

        fn pr_open_in_the_snapshot() -> World {
            let mut world = World::new();
            world.rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[LOGIN], UPDATED));
            world
        }

        fn merged(world: &World) {
            world
                .rig
                .fake
                .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
        }

        #[test]
        fn a_pr_open_run_reads_its_pull_request_once_in_five_minutes_and_its_issue_never() {
            let world = pr_open_in_the_snapshot();
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert_eq!(world.pull_views(), 1);
            for _ in 0..9 {
                world.rig.clock.advance(PASS);
                assert_eq!(
                    reconcile(&world.ctx(), &world.run).unwrap(),
                    ReconcileStep::Unchanged
                );
            }
            assert_eq!(world.pull_views(), 1);
            world.rig.clock.advance(PR_EVERY - 9 * PASS);
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert_eq!(world.pull_views(), 2);
            assert_eq!(world.issue_views(), 0);
        }

        #[test]
        fn a_merged_pull_request_still_ends_the_run_at_the_next_read() {
            let world = pr_open_in_the_snapshot();
            reconcile(&world.ctx(), &world.run).unwrap();
            merged(&world);
            world.rig.clock.advance(PASS);
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert!(!world.rig.finished(&world.run));
            world.rig.clock.advance(PR_EVERY - PASS);
            let step = reconcile(&world.ctx(), &world.run).unwrap();
            assert_eq!(step, ReconcileStep::Ended, "{:?}", world.steps());
            assert!(world.rig.finished(&world.run));
            assert_eq!(world.pull_views(), 2);
        }

        /// The issue left the snapshot between reads of the pull request: it is read live, and
        /// a closed one has its pull request read at once, so a merge that closed it ends the
        /// run as a merge, not a person's close.
        #[test]
        fn a_closed_issue_between_reads_reads_the_pull_request_at_once() {
            let mut world = pr_open_in_the_snapshot();
            reconcile(&world.ctx(), &world.run).unwrap();
            merged(&world);
            world.set_closed(true);
            world.rig.snapshot = Some(snapshot_without_the_issue());
            world.rig.clock.advance(PASS);
            let step = reconcile(&world.ctx(), &world.run).unwrap();
            assert_eq!(step, ReconcileStep::Ended, "{:?}", world.steps());
            assert_eq!(world.issue_views(), 1);
            assert_eq!(world.pull_views(), 2);
        }

        /// An open issue that left the snapshot (relabelled) is read live, and the pull request
        /// waits for its timer.
        #[test]
        fn an_open_issue_that_left_the_snapshot_between_reads_leaves_the_run_unchanged() {
            let mut world = pr_open_in_the_snapshot();
            reconcile(&world.ctx(), &world.run).unwrap();
            world.rig.snapshot = Some(snapshot_without_the_issue());
            world.rig.clock.advance(PASS);
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            assert_eq!(world.issue_views(), 1);
            assert_eq!(world.pull_views(), 1);
        }

        /// A context with no snapshot reads as before: the pull request and the issue each pass.
        #[test]
        fn with_no_snapshot_a_pr_open_run_reads_its_pull_request_and_issue_every_pass() {
            let world = World::new();
            for _ in 0..3 {
                assert_eq!(
                    reconcile(&world.ctx(), &world.run).unwrap(),
                    ReconcileStep::Unchanged
                );
                world.rig.clock.advance(PASS);
            }
            assert_eq!(world.issue_views(), 3);
            assert_eq!(world.pull_views(), 3);
        }
    }

    mod forward_comments {
        use super::*;

        #[test]
        fn sends_each_new_comment_once_in_order_and_records_it() {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "Use serde here."),
                    bare_comment("102", "tom", "And add a test."),
                ],
                None,
            );
            allow(&world, 2);
            let before = world.count();
            // One message at a time per session: the session's count of prompts says whether the
            // first was typed, and it is read afresh each pass.
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(
                world.sends(),
                vec![
                    comment_send("tom", "Use serde here."),
                    comment_send("tom", "And add a test."),
                ]
            );
            assert_eq!(forwarded_ids(&world), ["101", "102"]);
            assert_eq!(
                activity_reads(&world),
                vec![
                    format!("activity {ISSUE} {} tom", since_first(&world)),
                    format!("activity {ISSUE} {} tom", since_first(&world)),
                ]
            );
            // Nothing is written on GitHub: the forward has no write to make.
            assert!(world.writes().is_empty());
            assert!(world.count() > before);
        }

        #[test]
        fn writes_each_line_under_the_forward_step_with_the_reason_that_names_it() {
            let world = forwarding();
            script(
                &world,
                vec![bare_comment("101", "tom", "one")],
                Some(edit(EDITED, "tom", "new")),
            );
            allow(&world, 2);
            let before = world.count();
            forward_in(&world);
            forward_in(&world);
            let causes: Vec<String> = world
                .events()
                .into_iter()
                .skip(before)
                .map(|event| {
                    let cause = event.cause.unwrap();
                    format!(
                        "{} {}",
                        cause["step"].as_str().unwrap(),
                        cause["reason"].as_str().unwrap()
                    )
                })
                .collect();
            assert_eq!(
                causes,
                [
                    "forward send-intent",
                    "forward send-typed",
                    "forward comment-forwarded",
                    "forward send-intent",
                    "forward send-typed",
                    "forward body-edit-forwarded",
                ]
            );
        }

        #[test]
        fn a_second_forward_sends_nothing_and_writes_nothing() {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                None,
            );
            allow(&world, 2);
            forward_in(&world);
            forward_in(&world);
            let count = world.count();
            let sends = world.sends().len();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends().len(), sends);
            assert_eq!(world.count(), count);
            assert_eq!(activity_reads(&world).len(), 3);
        }

        #[test]
        fn a_comment_the_ledger_already_has_is_not_sent_again_but_a_new_one_after_it_is() {
            let world = forwarding();
            world.rig.write(&world.run, comment_forwarded_line("101"));
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                None,
            );
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(world.sends(), vec![comment_send("tom", "two")]);
            assert_eq!(forwarded_ids(&world), ["101", "102"]);
        }

        mod a_cut_comment {
            use super::*;

            #[test]
            fn names_its_own_id_to_read_the_rest() {
                let world = forwarding();
                script(
                    &world,
                    vec![bare_comment("101", "tom", &"x".repeat(20_001))],
                    None,
                );
                allow(&world, 1);
                assert_eq!(forward_in(&world), outcome(1, false));
                let sends = world.sends();
                let [Call::Send { message, .. }] = sends.as_slice() else {
                    panic!("{sends:?}");
                };
                let body = message.body.as_deref().unwrap();
                assert!(
                    body.ends_with(&format!(
                        "Read the full text with: gh api repos/{REPO}/issues/comments/101 --jq .body]"
                    )),
                    "{}",
                    &body[body.len() - 200..]
                );
            }
        }

        #[test]
        fn a_comment_forwarded_out_of_order_is_still_skipped_by_its_id() {
            // The ledger knows 102 but not 101: 101 is sent, 102 is not.
            let world = forwarding();
            world.rig.write(&world.run, comment_forwarded_line("102"));
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                None,
            );
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
        }

        #[test]
        fn sends_a_comment_id_that_github_lists_twice_only_once() {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("101", "tom", "one"),
                ],
                None,
            );
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
        }

        #[test]
        fn since_is_the_first_ledger_line_cut_to_whole_seconds_and_the_instructors_are_the_configs()
        {
            let mut world = forwarding();
            world.rig.config.instructors = vec!["tom".into(), "Amy".into()];
            assert_eq!(forward_in(&world), outcome(0, false));
            // The run's first line is at 10:13:16.123: cut, not rounded.
            assert_eq!(
                activity_reads(&world),
                vec![format!("activity {ISSUE} 2026-10-04T10:13:16Z tom,Amy")]
            );
            assert!(world.sends().is_empty());
        }

        #[test]
        fn since_stays_the_runs_start_after_comments_were_forwarded() {
            let world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            allow(&world, 1);
            forward_in(&world);
            forward_in(&world);
            let since = since_first(&world);
            assert_eq!(
                activity_reads(&world),
                vec![
                    format!("activity {ISSUE} {since} tom"),
                    format!("activity {ISSUE} {since} tom"),
                ]
            );
        }

        #[test]
        fn uses_the_configs_spelling_of_the_repo_in_the_message() {
            let mut world = forwarding();
            world.rig.project.repo = "RawPHP/SoftFac".into();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            let Call::Send { message, .. } = world.sends().remove(0) else {
                unreachable!()
            };
            let body = message.body.unwrap();
            assert!(
                body.contains("Forwarded instructor comment on RawPHP/SoftFac#8 from"),
                "{body}"
            );
        }
    }

    mod resume_comment_floor {
        use super::*;

        #[test]
        fn a_resumed_runs_activity_is_read_from_its_comment_floor_cut_to_whole_seconds() {
            let world = forwarding();
            world.rig.write(
                &world.run,
                Event::CommentFloor {
                    at: "2026-10-04T09:59:59.750Z".into(),
                },
            );
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(
                activity_reads(&world),
                vec![format!("activity {ISSUE} 2026-10-04T09:59:59Z tom")]
            );
        }

        #[test]
        fn the_newest_comment_floor_is_the_one_read() {
            let world = forwarding();
            for at in ["2026-10-04T09:00:00Z", "2026-10-04T09:30:00Z"] {
                world
                    .rig
                    .write(&world.run, Event::CommentFloor { at: at.into() });
            }
            forward_in(&world);
            assert_eq!(
                activity_reads(&world),
                vec![format!("activity {ISSUE} 2026-10-04T09:30:00Z tom")]
            );
        }

        #[test]
        fn a_comment_forwarded_by_the_stuck_run_is_not_sent_again_from_below_the_floor() {
            let world = forwarding();
            world.rig.write(
                &world.run,
                Event::CommentFloor {
                    at: "2026-10-04T09:59:59Z".into(),
                },
            );
            world.rig.write(
                &world.run,
                Event::CommentForwarded {
                    comment_id: "101".into(),
                },
            );
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(world.sends().is_empty());
        }
    }

    mod forward_a_body_edit {
        use super::*;

        #[test]
        fn is_sent_once_with_its_exact_message_and_step() {
            let world = forwarding();
            script(
                &world,
                vec![],
                Some(edit(EDITED, "tom", "## Outcome\nthe new body")),
            );
            allow(&world, 1);
            let before = world.count();
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![body_send("tom", "## Outcome\nthe new body")]
            );
            let written = after(&world, before);
            assert_eq!(
                written.last().unwrap(),
                &(
                    "step_changed".to_owned(),
                    json!(format!("body-edit-forwarded {EDITED}"))
                )
            );
        }

        #[test]
        fn the_same_edit_again_sends_nothing_and_a_later_edit_is_sent_again() {
            let world = forwarding();
            script(&world, vec![], Some(edit(EDITED, "tom", "v1")));
            allow(&world, 2);
            forward_in(&world);
            let count = world.count();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends().len(), 1);
            assert_eq!(world.count(), count);
            let later = "2026-10-04T10:20:00Z";
            script(&world, vec![], Some(edit(later, "tom", "v2")));
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![body_send("tom", "v1"), body_send("tom", "v2")]
            );
            assert_eq!(
                world.steps_of("body-edit-forwarded"),
                [
                    format!("body-edit-forwarded {EDITED}"),
                    format!("body-edit-forwarded {later}")
                ]
            );
        }

        #[test]
        fn goes_in_after_the_comments_of_its_call() {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                Some(edit(EDITED, "tom", "new")),
            );
            allow(&world, 3);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![
                    comment_send("tom", "one"),
                    comment_send("tom", "two"),
                    body_send("tom", "new"),
                ]
            );
        }

        #[test]
        fn with_a_time_that_is_not_githubs_form_is_refused_before_anything_is_sent() {
            for bad in [
                "",
                "x",
                "2026-10-04 10:15:00",
                "2026-10-04T10:15:00.123Z",
                "2026-10-04T10:15:00+00:00",
                "2026-10-04T10:15:00Z\n",
                "2026-10-04T10:15:00Z:evil",
                "2026-10-04T10:15:0\u{0}Z",
            ] {
                let world = forwarding();
                script(
                    &world,
                    vec![bare_comment("101", "tom", "one")],
                    Some(edit(bad, "tom", "new")),
                );
                allow(&world, 2);
                let count = world.count();
                let error = forward(&world.ctx(), &world.run).unwrap_err();
                assert!(
                    error.to_string().contains("YYYY-MM-DDTHH:MM:SSZ"),
                    "{bad:?}: {error}"
                );
                assert!(world.sends().is_empty(), "{bad:?}");
                assert_eq!(world.count(), count, "{bad:?}");
            }
        }

        #[test]
        fn that_may_have_typed_goes_in_before_the_comments_of_its_call() {
            let world = forwarding();
            world.rig.step(
                &world.run,
                &format!("send-intent forward-body-edit body-edit-forwarded {EDITED} 1"),
            );
            script(
                &world,
                vec![bare_comment("101", "tom", "one")],
                Some(edit(EDITED, "tom", "new")),
            );
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(world.sends(), vec![body_send("tom", "new")]);
        }

        #[test]
        fn is_not_sent_twice_for_a_step_that_only_looks_like_a_forwarded_edit() {
            let world = forwarding();
            world
                .rig
                .step(&world.run, "body-edit-forwarded 2026-10-04T10:15:00");
            world
                .rig
                .step(&world.run, "body-edit-forwarded 2026-10-04T10:15:00Z ");
            world
                .rig
                .step(&world.run, &format!("body-edit-forwarded{EDITED}"));
            script(&world, vec![], Some(edit(EDITED, "tom", "new")));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(0, true));
        }
    }

    /// A building run whose ledger holds `extra` after the build started, with an instructor's
    /// comment and edit that a missing guard would send.
    fn guarded(extra: impl FnOnce(&World)) -> World {
        let world = forwarding();
        extra(&world);
        instructor_activity(&world);
        allow(&world, 4);
        world
    }

    /// `forward` skips the run for `why`: no read of the activity, no send and no write.
    fn assert_skips(world: &World, why: Skip) {
        let count = world.count();
        assert_eq!(forward_in(world), skipped(why), "{why:?}");
        assert!(activity_reads(world).is_empty(), "{why:?}");
        assert!(world.sends().is_empty(), "{why:?}");
        assert!(world.rig.worker.calls().is_empty(), "{why:?}");
        assert_eq!(world.count(), count, "{why:?}");
    }

    mod forward_guards_and_failures {
        use super::*;

        #[test]
        fn skips_a_finished_run() {
            let world = guarded(|world| {
                world
                    .rig
                    .ledger
                    .finish(
                        &world.run,
                        crate::factory::ledger::events::Outcome::Stuck,
                        None,
                        None,
                        &Cause::new(CauseStep::Gate, "seed"),
                        None,
                    )
                    .unwrap();
            });
            assert_skips(&world, Skip::Finished);
        }

        #[test]
        fn skips_a_run_with_no_session() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            rig.write(
                &run,
                Event::Claimed {
                    machine: m1().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            rig.moved(&run, State::Triage, State::Building);
            let world = World::of(rig, run);
            instructor_activity(&world);
            assert_skips(&world, Skip::NoSession);
        }

        #[test]
        fn skips_every_state_but_building() {
            // Triage, with a session.
            let rig = Rig::on_fake();
            let run = run_id(1);
            started(&rig, &run, "main");
            let world = World::of(rig, run);
            world
                .rig
                .moved(&world.run, State::Building, State::NeedsInfo);
            instructor_activity(&world);
            assert_skips(&world, Skip::NotBuilding);
            // Stuck.
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::Stuck {
                        reason: "x".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                );
                world.rig.moved(&world.run, State::Building, State::Stuck);
            });
            assert_skips(&world, Skip::NotBuilding);
            // Waiting for review.
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::PrOpened {
                        pr: 12,
                        url: URL12.into(),
                    },
                );
                passed_gate(&world.rig, &world.run);
                world.rig.moved(&world.run, State::Building, State::PrOpen);
            });
            assert_skips(&world, Skip::NotBuilding);
        }

        #[test]
        fn skips_a_run_whose_gate_pass_is_recorded() {
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::PrOpened {
                        pr: 12,
                        url: URL12.into(),
                    },
                );
                passed_gate(&world.rig, &world.run);
            });
            assert_skips(&world, Skip::NotBuilding);
        }

        #[test]
        fn skips_a_run_an_operator_asked_to_stop() {
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::StopRequested {
                        by: "operator".into(),
                    },
                );
            });
            assert_skips(&world, Skip::NotBuilding);
        }

        #[test]
        fn skips_a_transition_to_stuck_or_needs_info_that_was_cut_short() {
            // The decision is in the ledger but `state_changed`, the commit marker, is not.
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::Stuck {
                        reason: "x".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                );
            });
            assert_skips(&world, Skip::NotBuilding);
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::QuestionsPosted {
                        questions: "1. why".into(),
                    },
                );
            });
            assert_skips(&world, Skip::NotBuilding);
        }

        #[test]
        fn skips_a_run_whose_gate_send_is_pending() {
            // A gate attempt was being sent into the session and the ledger does not say it
            // arrived: a message sent now could be mistaken for the proof that it did.
            let world = guarded(|world| {
                world.rig.step(&world.run, "gate-sending 1 1");
            });
            assert_skips(&world, Skip::GateSendPending);
            // Once `gate_sent_back` is written the run is forwarded to again.
            let world = guarded(|world| {
                world.rig.step(&world.run, "gate-sending 1 1");
                world.rig.write(
                    &world.run,
                    Event::GateSentBack {
                        attempt: 1,
                        run_ordinal: 1,
                    },
                );
            });
            assert_eq!(forward_in(&world), outcome(1, false));
        }

        #[test]
        fn skips_a_run_with_a_relaunch_or_an_interruption_decided() {
            // A round being set up, an owed resume: the steps that carry them out own the run.
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::FeedbackRelaunching {
                        n: 1,
                        branch: BRANCH.into(),
                        items: vec!["review:11".into()],
                        left: vec![],
                        message: "m".into(),
                    },
                );
            });
            assert_skips(&world, Skip::Relaunching);
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::SessionInterrupted {
                        resumes: 1,
                        relaunch: false,
                        run_ordinal: None,
                        branch: None,
                        t3_error: None,
                        ended_in_pass: 0,
                    },
                );
            });
            assert_skips(&world, Skip::Relaunching);
        }

        #[test]
        fn refuses_a_run_of_another_repo_before_touching_anything() {
            let world = guarded(|_| {});
            let other = RunId::new("rawphp/other", 8, 1).unwrap();
            let step = forward(&world.ctx(), &other).unwrap();
            assert_eq!(step, skipped(Skip::OtherRepo));
            assert_eq!(world.counted(), 0);
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn compares_the_repo_case_insensitively() {
            let mut world = guarded(|_| {});
            world.rig.project.repo = "RawPHP/SoftFac".into();
            assert_eq!(forward_in(&world), outcome(1, false));
        }

        #[test]
        fn on_a_run_with_no_events_is_skipped_as_having_no_session() {
            // The runner's `on a run with no file is a ledger error`: a run's events are a read
            // of the store, and a run with none is one Foundry never ran.
            let rig = Rig::on_fake();
            let world = World::of(rig, run_id(1));
            assert_eq!(forward_in(&world), skipped(Skip::NoSession));
            assert_eq!(world.counted(), 0);
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn a_failing_activity_read_is_an_error_with_nothing_sent_or_written() {
            let world = guarded(|_| {});
            let count = world.count();
            world.fail_at(world.counted(), false);
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(world.sends().is_empty());
            assert_eq!(world.count(), count);
            // The next call, with GitHub back, does the work.
            assert_eq!(forward_in(&world), outcome(1, false));
        }

        #[test]
        fn a_failed_send_transport_stops_the_call_and_the_rest_is_sent_in_order_under_the_same_count()
         {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                    bare_comment("103", "tom", "three"),
                ],
                None,
            );
            // The first send times out: it may have been typed, so nothing is recorded as sent
            // and no other message goes before it is known.
            world
                .rig
                .worker
                .on_send(Err(crate::sessions::factory::SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: None,
                }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(forwarded_ids(&world).is_empty());
            assert_eq!(
                world.steps_of("send-intent"),
                ["send-intent forward-comment 101 1"]
            );
            allow(&world, 3);
            // The same message is sent again under the same count, then the rest in order.
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["101", "102", "103"]);
            let ids: Vec<_> = world
                .sends()
                .into_iter()
                .map(|call| match call {
                    Call::Send { message, .. } => message.body.unwrap(),
                    _ => unreachable!(),
                })
                .collect();
            assert!(ids[0].contains("one") && ids[1].contains("one"), "{ids:?}");
        }

        #[test]
        fn a_send_t3_refuses_is_dropped_with_a_notice_and_the_call_goes_on() {
            let world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            world
                .rig
                .worker
                .on_send(Err(crate::sessions::factory::SendRefused::BodyWithoutPath));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
            let notice = world.comments().join("\n");
            assert!(notice.contains("Foundry refused it"), "{notice}");
            assert!(world.steps().contains(&"comment-dropped 101".to_string()));
            let cause = world.events().pop().unwrap().cause.unwrap();
            assert_eq!(cause["reason"], "comment-dropped");
            // Never sent again, said once.
            let count = world.count();
            let notices = world.comments().len();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends().len(), 1);
            assert_eq!(world.comments().len(), notices);
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_failed_edit_send_leaves_the_comments_recorded_and_the_edit_for_the_next_call() {
            let world = forwarding();
            instructor_activity(&world);
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            world
                .rig
                .worker
                .on_send(Err(crate::sessions::factory::SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: None,
                }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert_eq!(forwarded_ids(&world), ["101"]);
            assert!(world.steps_of("body-edit-forwarded").is_empty());
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![
                    comment_send("tom", "one"),
                    body_send("tom", "new"),
                    body_send("tom", "new"),
                ]
            );
            assert_eq!(world.steps_of("body-edit-forwarded").len(), 1);
        }

        #[test]
        fn a_thread_that_no_longer_exists_skips_the_call_and_sends_nothing() {
            let mut world = forwarding();
            world.rig.view = fleet().build();
            instructor_activity(&world);
            assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
            assert!(world.sends().is_empty());
            assert!(world.comments().is_empty());
        }

        #[test]
        fn a_session_at_work_holds_what_is_to_be_sent_back_and_writes_nothing() {
            let mut world = forwarding();
            world.rig.view = building_view(SessionState::Working, Some((1, 1)));
            instructor_activity(&world);
            let count = world.count();
            let step = forward_in(&world);
            assert_eq!(
                step,
                ForwardStep {
                    held_back: true,
                    ..outcome(0, false)
                }
            );
            assert!(world.sends().is_empty());
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_newest_turn_that_building_has_not_read_is_read_first() {
            // The session's turn 2 ended and was not read: a message typed now would start a
            // turn that hides it, so the forward waits for `building` to read it.
            let mut world = forwarding();
            world.rig.view = building_view(SessionState::Idle, Some((2, 2)));
            instructor_activity(&world);
            let step = forward_in(&world);
            assert!(step.held_back);
            assert!(world.sends().is_empty());
            world.rig.step(&world.run, "turn-read 2");
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
        }

        #[test]
        fn a_session_the_fleet_shows_no_turn_for_is_waited_for() {
            let mut world = forwarding();
            world.rig.view = building_view(SessionState::Idle, None);
            instructor_activity(&world);
            assert!(forward_in(&world).held_back);
            assert!(world.sends().is_empty());
        }

        /// A session idle on a turn that was read, with a question waiting for a person, takes
        /// no message: the comment would be typed over the question.
        #[test]
        fn a_session_with_a_question_waiting_is_waited_for_and_nothing_is_written() {
            let mut world = forwarding();
            world.rig.view = fleet()
                .workspace(
                    workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()),
                )
                .session(session_record(
                    m1(),
                    the_session(),
                    old(),
                    SessionState::Idle,
                ))
                .turn(foundry_proto::factory::SessionTurn {
                    session: the_session(),
                    workspace: old(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: true,
                })
                .build();
            instructor_activity(&world);
            let count = world.count();
            assert!(forward_in(&world).held_back);
            assert!(world.sends().is_empty());
            assert_eq!(world.count(), count);
        }

        /// A session started and idle whose turn record shows no prompt has not taken its
        /// first message (the launch's, or a round's): a comment typed now would be its first
        /// prompt, and the first message's resend would then read the risen count as its own.
        #[test]
        fn a_session_that_has_not_taken_its_first_message_is_waited_for() {
            let mut world = forwarding();
            world.rig.view = building_view(SessionState::Idle, Some((0, FIRST_PROMPT_COUNT)));
            instructor_activity(&world);
            assert!(forward_in(&world).held_back);
            assert!(world.sends().is_empty());
            // Once it has taken it and its turn is read, the comment goes in.
            world.rig.view = building_view(SessionState::Idle, Some((1, 1)));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
        }
    }

    mod forward_a_closed_issue {
        use super::*;

        #[test]
        fn closed_by_a_person_abandons_the_run_and_sends_nothing() {
            let world = guarded(|_| {});
            world.set_closed(true);
            assert_eq!(forward_in(&world), skipped(Skip::Abandoned));
            assert!(activity_reads(&world).is_empty());
            assert!(world.sends().is_empty());
            // The session's workspace is ended, and the run finished by the issue's closing.
            assert_eq!(
                world.rig.worker.calls(),
                vec![Call::EndSessions { workspace: old() }]
            );
            let end = world.events().pop().unwrap();
            assert_eq!(end.event, "finished");
            assert_eq!(end.cause.unwrap()["reason"], "issue-closed");
        }

        #[test]
        fn closed_by_the_runs_own_merged_pull_request_sends_nothing_and_writes_nothing() {
            let world = guarded(|world| {
                world.rig.write(
                    &world.run,
                    Event::PrOpened {
                        pr: 12,
                        url: URL12.into(),
                    },
                );
            });
            world.set_closed(true);
            world
                .rig
                .fake
                .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
            let count = world.count();
            assert_eq!(forward_in(&world), skipped(Skip::PrMerged));
            assert!(activity_reads(&world).is_empty());
            assert!(world.sends().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            assert_eq!(world.count(), count);
        }
    }

    mod forward_dropped_comments {
        use super::*;
        use crate::factory::github::DropReason;

        fn dropped_text(id: &str, reason: messages::CommentDropReason) -> String {
            messages::dropped_comment(REPO, ISSUE, id, reason)
        }

        fn posted(world: &World) -> Vec<String> {
            world.comments()
        }

        #[test]
        fn a_dropped_comment_is_reported_once_with_the_factorys_fixed_words() {
            let world = forwarding();
            script_dropped(&world, &[("7", DropReason::EditedByOther)]);
            assert_eq!(forward_in(&world), outcome(0, false));
            // Nothing goes into the session.
            assert!(world.sends().is_empty());
            let said = posted(&world);
            assert_eq!(said.len(), 1);
            assert!(
                said[0].starts_with(&dropped_text(
                    "7",
                    messages::CommentDropReason::EditedByOther
                )),
                "{}",
                said[0]
            );
            assert!(world.steps().contains(&"comment-dropped 7".to_string()));
            assert_eq!(
                world.events().pop().unwrap().cause.unwrap()["reason"],
                "comment-dropped"
            );
            // The next pass reads the same drop and says nothing more.
            let count = world.count();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(posted(&world).len(), 1);
            assert_eq!(world.count(), count);
        }

        #[test]
        fn each_reason_has_its_own_fixed_words_and_each_drop_its_own_comment_in_order() {
            let world = forwarding();
            script_dropped(
                &world,
                &[
                    ("8", DropReason::Unverifiable),
                    ("7", DropReason::EditedByOther),
                ],
            );
            forward_in(&world);
            let said = posted(&world);
            assert_eq!(said.len(), 2);
            assert!(said[0].starts_with(&dropped_text(
                "8",
                messages::CommentDropReason::Unverifiable
            )));
            assert!(said[1].starts_with(&dropped_text(
                "7",
                messages::CommentDropReason::EditedByOther
            )));
            assert_eq!(
                world.steps_of("comment-dropped"),
                ["comment-dropped 8", "comment-dropped 7"]
            );
        }

        #[test]
        fn a_dropped_comment_comes_after_what_is_sent_and_changes_nothing_about_it() {
            let world = forwarding();
            world.set_activity(Activity {
                comments: vec![bare_comment("101", "tom", "Use serde here.")],
                body_edit: Some(edit(EDITED, "tom", "new")),
                dropped: vec![crate::factory::github::Dropped {
                    id: "7".into(),
                    reason: DropReason::EditedByOther,
                }],
            });
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![
                    comment_send("tom", "Use serde here."),
                    body_send("tom", "new")
                ]
            );
            assert_eq!(posted(&world).len(), 1, "said once, with the first pass");
            let steps = world.steps();
            let sent = steps
                .iter()
                .position(|s| s == &format!("body-edit-forwarded {EDITED}"));
            let dropped = steps.iter().position(|s| s == "comment-dropped 7").unwrap();
            let first_send = steps
                .iter()
                .position(|s| s.starts_with("send-typed"))
                .unwrap();
            assert!(first_send < dropped);
            assert!(sent.is_some());
        }

        #[test]
        fn a_failed_send_leaves_the_drop_for_the_next_pass_and_it_is_still_said_once() {
            let world = forwarding();
            world.set_activity(Activity {
                comments: vec![bare_comment("101", "tom", "one")],
                body_edit: None,
                dropped: vec![crate::factory::github::Dropped {
                    id: "7".into(),
                    reason: DropReason::EditedByOther,
                }],
            });
            world
                .rig
                .worker
                .on_send(Err(crate::sessions::factory::SendRefused::Failed {
                    reason: "timed out".into(),
                    prompts: None,
                }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(posted(&world).is_empty());
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(posted(&world).len(), 1);
        }

        #[test]
        fn a_drop_the_ledger_already_records_is_not_said_again() {
            let world = forwarding();
            world.rig.step(&world.run, "comment-dropped 7");
            script_dropped(
                &world,
                &[
                    ("7", DropReason::EditedByOther),
                    ("8", DropReason::EditedByOther),
                ],
            );
            forward_in(&world);
            let said = posted(&world);
            assert_eq!(said.len(), 1);
            assert!(said[0].starts_with(&dropped_text(
                "8",
                messages::CommentDropReason::EditedByOther
            )));
        }

        #[test]
        fn a_comment_the_issue_was_told_about_as_dropped_is_never_sent_later() {
            // The instructor was asked to post it again; a later read that lists it is not
            // followed.
            let world = forwarding();
            world.rig.step(&world.run, "comment-dropped 7");
            script(&world, vec![bare_comment("7", "tom", "one")], None);
            allow(&world, 1);
            let count = world.count();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(world.sends().is_empty());
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_comment_that_was_already_forwarded_and_was_edited_since_is_not_reported() {
            // The session has the instructor's own words. A later edit by someone else changes
            // nothing it holds.
            let world = forwarding();
            world.rig.write(&world.run, comment_forwarded_line("7"));
            script_dropped(&world, &[("7", DropReason::EditedByOther)]);
            forward_in(&world);
            assert!(posted(&world).is_empty());
        }

        #[test]
        fn an_issue_comment_sent_as_feedback_is_not_reported_as_dropped_when_someone_else_edits_it()
        {
            let world = forwarding();
            world.rig.write(
                &world.run,
                Event::FeedbackRelaunching {
                    n: 1,
                    branch: BRANCH.into(),
                    items: vec!["issue-comment:42".into()],
                    left: vec![],
                    message: "Feedback 1 of 1".into(),
                },
            );
            // The round decided is the feedback step's; once it is over the run is building
            // again and the same rule holds.
            world.rig.write(
                &world.run,
                Event::SessionLaunched {
                    thread_id: SESSION.into(),
                    worktree: Some(OLD.into()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None::<ResumedFrom>,
                    base: Some("main".into()),
                    title: None,
                },
            );
            script_dropped(&world, &[("42", DropReason::EditedByOther)]);
            let count = world.count();
            forward_in(&world);
            assert!(posted(&world).is_empty());
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_comment_that_is_both_dropped_and_listed_twice_is_said_once() {
            let world = forwarding();
            script_dropped(
                &world,
                &[
                    ("7", DropReason::EditedByOther),
                    ("7", DropReason::EditedByOther),
                ],
            );
            forward_in(&world);
            assert_eq!(posted(&world).len(), 1);
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 7"]);
        }

        #[test]
        fn a_run_forward_skips_reports_no_drops() {
            for (why, setup) in [(Skip::NotBuilding, 0), (Skip::GateSendPending, 1)] {
                let world = forwarding();
                if setup == 0 {
                    world.rig.write(
                        &world.run,
                        Event::QuestionsPosted {
                            questions: "1. why".into(),
                        },
                    );
                } else {
                    world.rig.step(&world.run, "gate-sending 1 1");
                }
                script_dropped(&world, &[("7", DropReason::EditedByOther)]);
                let count = world.count();
                assert_eq!(forward_in(&world), skipped(why), "{why:?}");
                assert!(activity_reads(&world).is_empty(), "{why:?}");
                assert!(posted(&world).is_empty(), "{why:?}");
                assert_eq!(world.count(), count, "{why:?}");
            }
        }

        #[test]
        fn a_thread_t3_no_longer_has_skips_the_call_and_reports_no_drops() {
            let mut world = forwarding();
            world.rig.view = fleet().build();
            world.set_activity(Activity {
                comments: vec![bare_comment("101", "tom", "one")],
                body_edit: None,
                dropped: vec![crate::factory::github::Dropped {
                    id: "7".into(),
                    reason: DropReason::EditedByOther,
                }],
            });
            assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
            assert!(posted(&world).is_empty());
        }

        #[test]
        fn a_failing_comment_call_is_an_error_with_no_ledger_line_and_the_next_pass_says_it() {
            let world = forwarding();
            script_dropped(&world, &[("7", DropReason::Unverifiable)]);
            let count = world.count();
            world.rig.fake.fail(Op::CreateIssueComment, 1);
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert_eq!(world.count(), count);
            forward_in(&world);
            let said = posted(&world);
            assert_eq!(said.len(), 1);
            assert!(said[0].starts_with(&dropped_text(
                "7",
                messages::CommentDropReason::Unverifiable
            )));
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 7"]);
        }
    }

    mod forward_a_send_that_is_refused {
        use super::*;
        use crate::sessions::factory::SendRefused;

        #[test]
        fn a_refused_body_edit_is_dropped_with_a_notice_and_its_step_and_a_newer_edit_is_still_sent()
         {
            let world = forwarding();
            script(&world, vec![], Some(edit(EDITED, "tom", "new")));
            world
                .rig
                .worker
                .on_send(Err(SendRefused::SecretsUnreadable));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends(), vec![body_send("tom", "new")]);
            assert_eq!(world.comments().len(), 1);
            assert!(
                world.comments()[0].starts_with(messages::REFUSED_BODY_EDIT),
                "{}",
                world.comments()[0]
            );
            assert!(
                world
                    .steps()
                    .contains(&format!("body-edit-dropped {EDITED}"))
            );
            assert_eq!(
                world.events().pop().unwrap().cause.unwrap()["reason"],
                "body-edit-dropped"
            );
            // Never sent again, said once.
            let count = world.count();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.sends().len(), 1);
            assert_eq!(world.count(), count);
            // A newer edit is sent.
            let later = "2026-10-04T10:20:00Z";
            script(&world, vec![], Some(edit(later, "tom", "newer")));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(world.sends().last(), Some(&body_send("tom", "newer")));
            assert!(
                world
                    .steps()
                    .contains(&format!("body-edit-forwarded {later}"))
            );
        }

        #[test]
        fn a_refusal_between_two_sendable_comments_stops_nothing() {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                    bare_comment("103", "tom", "three"),
                ],
                None,
            );
            allow(&world, 1);
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            // The second is refused and the third goes in the same pass.
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(
                world.sends(),
                vec![
                    comment_send("tom", "one"),
                    comment_send("tom", "two"),
                    comment_send("tom", "three"),
                ]
            );
            assert_eq!(forwarded_ids(&world), ["101", "103"]);
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 102"]);
            let said = world.comments();
            assert_eq!(said.len(), 1);
            assert!(said[0].starts_with(&messages::dropped_comment(
                REPO,
                ISSUE,
                "102",
                messages::CommentDropReason::Refused
            )));
        }

        #[test]
        fn a_refused_comment_followed_by_a_sendable_edit_sends_the_edit() {
            let world = forwarding();
            instructor_activity(&world);
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(0, true));
            assert_eq!(
                world.sends(),
                vec![comment_send("tom", "one"), body_send("tom", "new")]
            );
            assert_eq!(world.comments().len(), 1);
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
            assert!(
                world
                    .steps()
                    .contains(&format!("body-edit-forwarded {EDITED}"))
            );
        }

        #[test]
        fn a_call_whose_every_send_was_refused_sends_nothing_and_tells_the_issue_of_each() {
            // The runner's `a call whose every send was refused holds no gate and leaves no
            // wait`: there is no wait marker here to leave, and the notices come in order.
            let world = forwarding();
            instructor_activity(&world);
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.comments().len(), 2);
            assert_eq!(
                world.steps_of("comment-dropped").len() + world.steps_of("body-edit-dropped").len(),
                2
            );
            // Nothing is left to send or to wait for.
            let count = world.count();
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.count(), count);
        }

        #[test]
        fn a_crash_before_the_notice_says_it_on_the_next_call_and_the_step_comes_after_the_comment()
        {
            let world = forwarding();
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            // The notice's post fails: no step is written, so the next call says it.
            world.rig.fake.fail(Op::CreateIssueComment, 1);
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(world.steps_of("comment-dropped").is_empty());
            assert!(world.comments().is_empty());
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.comments().len(), 1);
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
            // The step follows the comment: a crash between them says the notice twice, never
            // loses it.
            let world = forwarding();
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            world.rig.fake.lose(Op::CreateIssueComment, 1);
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert_eq!(world.comments().len(), 1, "the comment landed");
            assert!(world.steps_of("comment-dropped").is_empty());
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
        }

        #[test]
        fn a_transport_failure_after_a_refusal_still_stops_the_call_and_the_refused_item_is_told_next_time()
         {
            let world = forwarding();
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                None,
            );
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            world.rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: None,
            }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert!(world.comments().is_empty(), "nothing was told yet");
            assert!(world.steps_of("comment-dropped").is_empty());
            // The next call sends the second again first, under the same count, since it may
            // have been typed; the call after it refuses the first again and tells the issue.
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["102"]);
            assert!(world.comments().is_empty());
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
            assert_eq!(world.comments().len(), 1);
        }

        #[test]
        fn a_session_that_is_not_idle_when_the_worker_looks_is_tried_again_next_pass() {
            let world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            world.rig.worker.on_send(Err(SendRefused::NotIdle));
            let step = forward_in(&world);
            assert_eq!(
                step,
                ForwardStep {
                    held_back: true,
                    ..outcome(0, false)
                }
            );
            assert!(forwarded_ids(&world).is_empty());
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
        }
    }
    /// Green already: guards the `round: MACHINE` filter `Round::read` matches on. A resume's
    /// machine steps are the same shape as a feedback round's and name another machine.
    #[test]
    fn the_feedback_round_reader_ignores_the_machine_steps_of_a_resume() {
        let (a, b, w) = (0xa, 0xb, 0xc);
        let id = |n: u128| uuid::Uuid::from_u128(n);
        let rig = Rig::on_fake();
        let run = run_id(1);
        rig.write(
            &run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["review:11".into()],
                left: vec![],
                message: "m".into(),
            },
        );
        rig.step(&run, &format!("feedback-machine 1 {}", id(a)));
        rig.step(&run, &format!("feedback-workspace 1 {}", id(w)));
        rig.step(&run, &format!("resume-machine 1 {}", id(b)));
        rig.step(&run, &format!("resume-machine-given-up 1 {}", id(b)));
        let round = Round::read(&rig.events(&run)).unwrap();
        assert_eq!(round.target, Some(Target::Machine(MachineId(id(a)))));
        assert_eq!(round.workspace, Some(WorkspaceId(id(w))));
    }

    mod typed_round_step {
        use super::*;
        use crate::factory::ledger::steps::round_forms::{ACCEPTED, LENIENT, REJECTED};
        use crate::factory::ledger::testing::run;

        const M0: &str = "00000000-0000-0000-0000-0000000000a0";
        const W0: &str = "00000000-0000-0000-0000-0000000000b0";
        const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];
        const READ_BY_THE_ROUND: &[&str] = &[
            "RoundArchiving",
            "RoundArchiveAsked",
            "RoundMachine",
            "RoundMachineGivenUp",
            "RoundRequested",
            "RoundWorkspace",
            "RoundEndingSessions",
            "RoundSending",
        ];

        fn event(name: &str, data: Value) -> RunEvent {
            RunEvent {
                run: run(8),
                generation: 1,
                ts: String::new(),
                ms: 7,
                event: name.into(),
                data,
                cause: None,
            }
        }

        fn event_of(text: &str) -> RunEvent {
            let event = event("step_changed", json!({ "step": text }));
            assert_eq!(step_text(&event).as_deref(), Some(text));
            event
        }

        fn accepted() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
            ACCEPTED.iter().chain(LENIENT)
        }

        fn count_of(text: &str) -> u32 {
            text.split(' ').nth(1).unwrap().parse().unwrap()
        }

        fn primed(n: u32) -> Vec<RunEvent> {
            vec![
                event(
                    names::FEEDBACK_RELAUNCHING,
                    json!({ "n": n, "branch": "fac/8-1", "items": [], "message": "Look again." }),
                ),
                event_of(&format!("feedback-machine {n} {M0}")),
                event_of(&format!("feedback-workspace {n} {W0}")),
            ]
        }

        fn round_after(n: u32, text: &str) -> String {
            let mut events = primed(n);
            events.push(event_of(text));
            format!("{:?}", Round::read(&events).unwrap())
        }

        fn round_of(n: u32) -> String {
            format!("{:?}", Round::read(&primed(n)).unwrap())
        }

        #[test]
        fn a_newest_round_line_that_does_not_decode_leaves_no_round_to_read() {
            let mut events = primed(1);
            events.push(event(names::FEEDBACK_RELAUNCHING, json!({ "n": 2 })));
            assert!(Round::read(&events).is_none());
        }

        #[test]
        fn a_second_decision_line_keeps_the_round_read_from_its_first() {
            let mut events = primed(1);
            events.push(primed(1).remove(0));
            assert_eq!(format!("{:?}", Round::read(&events).unwrap()), round_of(1));
        }

        #[test]
        fn an_accepted_round_step_of_a_feedback_round_is_read_by_its_round() {
            let mut read = 0;
            for (variant, text) in accepted() {
                if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("feedback-") {
                    continue;
                }
                let n = count_of(text);
                assert_ne!(round_after(n, text), round_of(n), "{text:?}");
                read += 1;
            }
            assert!(read > 0);
        }

        #[test]
        fn an_accepted_round_step_of_another_count_is_not_read_by_a_feedback_round() {
            let mut passed = 0;
            for (variant, text) in accepted() {
                if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("feedback-") {
                    continue;
                }
                let other = count_of(text).wrapping_add(1);
                assert_eq!(round_after(other, text), round_of(other), "{text:?}");
                passed += 1;
            }
            assert!(passed > 0);
        }

        #[test]
        fn a_round_step_of_a_resume_is_not_read_by_a_feedback_round() {
            let mut passed = 0;
            for (variant, text) in accepted() {
                if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("resume-") {
                    continue;
                }
                let n = count_of(text);
                assert_eq!(round_after(n, text), round_of(n), "{text:?}");
                passed += 1;
            }
            assert!(passed > 0);
        }

        #[test]
        fn a_rejected_step_is_not_read_by_a_feedback_round_of_any_number() {
            assert!(!REJECTED.is_empty());
            for (_, text) in REJECTED {
                for &n in KS {
                    assert_eq!(round_after(n, text), round_of(n), "{text:?} {n}");
                }
            }
        }

        #[test]
        fn an_accepted_feedback_read_step_is_the_newest_read() {
            let mut read = 0;
            for (variant, text) in accepted() {
                if *variant != "FeedbackRead" {
                    continue;
                }
                let parts: Vec<&str> = text.split(' ').collect();
                let log = ReadLog::read(&[event_of(text)]);
                assert_eq!(
                    log.last,
                    Some((parts[1].parse().unwrap(), parts[2].parse().unwrap())),
                    "{text:?}"
                );
                assert_eq!(log.found, parts.get(3) == Some(&"found"), "{text:?}");
                assert_eq!(
                    log.clean,
                    (parts.get(3) == Some(&"clean")).then_some(7),
                    "{text:?}"
                );
                read += 1;
            }
            assert!(read > 0);
        }

        #[test]
        fn a_rejected_step_and_any_other_round_step_is_no_read() {
            for (variant, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
                if *variant == "FeedbackRead" && !REJECTED.contains(&(*variant, *text)) {
                    continue;
                }
                let log = ReadLog::read(&[event_of(text)]);
                assert_eq!(log.last, None, "{text:?}");
                assert!(!log.found, "{text:?}");
                assert_eq!(log.clean, None, "{text:?}");
            }
        }

        #[test]
        fn a_conflict_request_that_failed_is_tried_at_once_after_a_takeover() {
            let log = ReadLog::read(&[event_of("feedback-read 1 60000")]);
            assert!(log.backs_off(1, 60_000));
            assert!(log.backs_off(1, 119_999));
            assert!(!log.backs_off(1, 120_000));
            assert!(!log.backs_off(2, 60_000));
            assert!(!log.backs_off(1, 0));
        }

        #[test]
        fn a_read_that_works_clears_the_failures_before_it() {
            let failed = event_of("feedback-read 1 0");
            let worked = event_of("feedback-read 1 0 clean");
            let twice = [failed.clone(), failed.clone()];
            assert!(ReadLog::read(&twice).backs_off(1, 119_999));
            let cleared = [
                failed.clone(),
                failed.clone(),
                worked.clone(),
                worked.clone(),
            ];
            assert!(!ReadLog::read(&cleared).backs_off(1, 0));
            let again = [&cleared[..], &[failed]].concat();
            assert!(!ReadLog::read(&again).backs_off(1, 60_000));
        }
    }

    mod found_feedback_is_owed_a_round {
        use super::*;

        fn waits_after(steps: &[&str]) -> bool {
            let world = World::after(steps);
            waiting(&world.events())
        }

        #[test]
        fn a_found_read_waits_until_a_read_finds_nothing() {
            let found = "feedback-read 1 0 found";
            let failed = "feedback-read 1 600000";
            assert!(!waits_after(&[failed]));
            assert!(waits_after(&[found]));
            assert!(waits_after(&[found, failed]));
            assert!(waits_after(&[found, failed, "feedback-read 1 1200000"]));
            assert!(!waits_after(&[found, "feedback-read 1 600000 clean"]));
            assert!(!waits_after(&[
                found,
                failed,
                "feedback-read 1 1200000 clean"
            ]));
        }

        #[test]
        fn the_round_that_was_decided_settles_the_read_that_found_it() {
            let mut world = World::reviewed();
            let mut none_free = slots(0);
            let step = world
                .try_pass(&mut none_free, &mut Reserved::default())
                .unwrap();
            assert!(matches!(step, FeedbackStep::Waiting { .. }), "{step:?}");
            assert!(waiting(&world.events()));
            world.round();
            world.pad(100);
            passed_gate(&world.rig, &world.run);
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            assert_eq!(world.seen().state, Some(State::PrOpen));
            assert!(!waiting(&world.events()));
        }

        #[test]
        fn a_failed_read_after_a_found_one_is_not_made_again_before_the_next_is_due() {
            let world = World::reviewed();
            let mut none_free = slots(0);
            world
                .try_pass(&mut none_free, &mut Reserved::default())
                .unwrap();
            world.wait(TEN_MINUTES);
            world.fail_at(world.counted(), false);
            assert!(world.try_go().is_err());
            assert!(waiting(&world.events()));
            world.forget_reads();
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
            world.wait(TEN_MINUTES);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        }

        #[test]
        fn a_round_that_fails_to_start_after_its_read_is_still_owed() {
            for fails in [Op::PullRequest, Op::Issue] {
                for waited in [true, false] {
                    let world = World::reviewed();
                    if waited {
                        no_slot_free(&world);
                    }
                    world.rig.fake.fail(fails, 1);
                    assert!(world.try_go().is_err(), "{fails:?} {waited}");
                    assert!(world.decisions().is_empty(), "{fails:?} {waited}");
                    assert!(waiting(&world.events()), "{fails:?} {waited}");
                    assert_eq!(world.go(), FeedbackStep::None, "{fails:?} {waited}");
                    world.wait(TEN_MINUTES);
                    assert!(
                        matches!(world.go(), FeedbackStep::Decided { items: 1, .. }),
                        "{fails:?} {waited}"
                    );
                }
            }
        }

        fn no_slot_free(world: &World) {
            let step = world
                .try_pass(&mut slots(0), &mut Reserved::default())
                .unwrap();
            assert!(matches!(step, FeedbackStep::Waiting { .. }), "{step:?}");
        }

        fn found_then_lost(fails: Op, waited: bool) -> World {
            let world = World::reviewed();
            if waited {
                no_slot_free(&world);
            }
            if fails == Op::PrFeedback {
                world.wait(TEN_MINUTES);
            }
            world.rig.fake.fail(fails, 1);
            assert!(world.try_go().is_err(), "{fails:?}");
            world.rig.step(&world.run, "resolve-conflicts-asked");
            world.wait(ONE_MINUTE);
            world
        }

        #[test]
        fn a_conflict_round_carries_the_feedback_a_failed_read_left_owed() {
            for (fails, waited) in [
                (Op::PrFeedback, true),
                (Op::PullRequest, true),
                (Op::Issue, true),
                (Op::PrFeedback, false),
                (Op::PullRequest, false),
                (Op::Issue, false),
            ] {
                let world = found_then_lost(fails, waited);
                assert!(
                    matches!(world.go(), FeedbackStep::Decided { items: 2, .. }),
                    "{fails:?} {waited}"
                );
                let decisions = world.decisions();
                let items = decisions[0]["items"].as_array().unwrap();
                assert_eq!(items[0], "resolve-conflicts", "{fails:?} {waited}");
                assert!(
                    items[1].as_str().unwrap().starts_with("review:"),
                    "{items:?}"
                );
            }
        }

        #[test]
        fn no_conflict_round_starts_while_the_owed_feedback_cannot_be_read() {
            let world = found_then_lost(Op::PrFeedback, true);
            world.rig.fake.fail(Op::PrFeedback, 1);
            assert!(world.try_go().is_err());
            assert!(world.decisions().is_empty());
            assert!(waiting(&world.events()));
            world.wait(2 * ONE_MINUTE);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
        }

        fn commented_on_between_reads() -> World {
            let world = World::new();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
            world.wait(Duration::from_secs(60));
            let reached = world.seen().pr_open_reached_ms.unwrap();
            let wrote = pr_comment(9, &second_before(reached + 5_000), "Rename it, please.");
            world.set_feedback(vec![wrote]);
            world.rig.step(&world.run, "resolve-conflicts-asked");
            world
        }

        #[test]
        fn a_conflict_round_between_two_reads_carries_a_comment_not_read_yet() {
            let world = commented_on_between_reads();
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
            assert_eq!(
                world.decisions()[0]["items"],
                json!(["resolve-conflicts", "pr-comment:9"])
            );
        }

        #[test]
        fn no_conflict_round_starts_between_two_reads_while_the_feedback_cannot_be_read() {
            let world = commented_on_between_reads();
            world.rig.fake.fail(Op::PrFeedback, 1);
            assert!(world.try_go().is_err());
            assert!(world.decisions().is_empty());
            assert!(waiting(&world.events()));
            world.wait(ONE_MINUTE);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
        }

        const EVERY_PASS: Duration = Duration::from_secs(10);

        fn asked_while_failing(fails: Op, times: usize, commented: bool) -> World {
            let world = if commented {
                commented_on_between_reads()
            } else {
                let world = World::new();
                assert_eq!(world.go(), FeedbackStep::None);
                world.wait(ONE_MINUTE);
                world.rig.step(&world.run, "resolve-conflicts-asked");
                world
            };
            world.rig.fake.fail(fails, times);
            world
        }

        fn failures_in(world: &World, time: Duration) -> Vec<u64> {
            let mut failed = Vec::new();
            for pass in 0..time.as_secs() / EVERY_PASS.as_secs() {
                match world.try_go() {
                    Err(_) => failed.push(pass * EVERY_PASS.as_secs()),
                    Ok(step) => assert_eq!(step, FeedbackStep::None),
                }
                world.wait(EVERY_PASS);
            }
            failed
        }

        #[test]
        fn a_conflict_request_that_keeps_failing_is_tried_less_and_less_often() {
            for (fails, commented) in [
                (Op::PrFeedback, true),
                (Op::PrFeedback, false),
                (Op::PullRequest, true),
                (Op::PullRequest, false),
                (Op::Issue, true),
                (Op::Issue, false),
                (Op::BranchTip, false),
            ] {
                let world = asked_while_failing(fails, 1000, commented);
                let failed = failures_in(&world, Duration::from_secs(3600));
                assert_eq!(
                    failed,
                    [0, 60, 180, 420, 900, 1500, 2100, 2700, 3300],
                    "{fails:?} {commented}"
                );
                let lines = world.steps_of("feedback-read").len();
                assert!(
                    lines <= 1 + 2 * failed.len(),
                    "{fails:?} {commented} {lines}"
                );
                assert!(waiting(&world.events()), "{fails:?} {commented}");
            }
        }

        #[test]
        fn a_conflict_request_starts_its_round_on_the_first_try_that_works() {
            for (fails, commented, started_on) in [
                (Op::PrFeedback, true, 2),
                (Op::PullRequest, true, 2),
                (Op::Issue, true, 2),
                (Op::BranchTip, false, 1),
            ] {
                let world = asked_while_failing(fails, 2, commented);
                assert_eq!(failures_in(&world, 3 * ONE_MINUTE), [0, 60], "{fails:?}");
                assert!(
                    matches!(world.go(), FeedbackStep::Decided { items, .. } if items == started_on),
                    "{fails:?}"
                );
            }
        }

        #[test]
        fn a_decided_round_leaves_the_next_read_to_its_interval() {
            let mut world = World::reviewed();
            world.round();
            world.pad(100);
            passed_gate(&world.rig, &world.run);
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            world.forget_reads();
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.reads().is_empty());
        }
    }

    mod feedback_recovery_gaps {
        use foundry_proto::factory::HostKind;
        use foundry_proto::ids::ProjectId;
        use foundry_proto::record::Workspace;

        use super::*;
        use crate::factory::worker::{HostSource, HostedView};

        struct Host {
            online: bool,
            workspaces: Vec<Record<Workspace>>,
        }

        impl Host {
            fn up() -> Self {
                Host {
                    online: true,
                    workspaces: Vec::new(),
                }
            }
        }

        impl HostSource for Host {
            fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
                self.workspaces
                    .iter()
                    .filter(|record| record.body.project == project && record.body.name == name)
                    .collect()
            }

            fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
                None
            }

            fn online(&self) -> bool {
                self.online
            }

            fn unreachable_for(&self) -> Duration {
                Duration::ZERO
            }
        }

        fn on_host<'a>(world: &'a World, view: &'a HostedView<'a>) -> RunContext<'a> {
            RunContext {
                calls: Calls::new(
                    &world.rig.tracker,
                    &world.rig.worker,
                    world.rig.guard.as_ref(),
                ),
                view,
                ledger: &world.rig.ledger,
                project: &world.rig.project,
                config: &world.rig.config,
                settings: &world.rig.settings,
                clock: &world.rig.clock,
                snapshot: world.rig.snapshot.clone(),
                reads: world.rig.reads.clone(),
                director: world.rig.ledger.director_records(),
            }
        }

        fn on_vims(world: &World, host: &Host) -> Result<FeedbackStep, RunError> {
            let view = HostedView {
                fleet: &world.rig.view,
                host: Some((HostKind::Vims, host)),
            };
            advance(
                &on_host(world, &view),
                &world.run,
                &shared(),
                &mut slots(1),
                &mut Reserved::default(),
            )
        }

        fn vims_world() -> World {
            let mut world = World::after_at(&[], &Target::Host(HostKind::Vims));
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            world.rig.project.host = Some(HostKind::Vims);
            world
        }

        fn round_in_setup() -> World {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world
        }

        fn machine_gone_view() -> StoreView {
            StoreView::builder()
                .unreachable(m1(), UNREACHABLE_FOR)
                .sample(sample(m1(), 0))
                .held(
                    m1(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        sandbox: Some(true),
                        ..Default::default()
                    },
                )
                .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                    w.branch = BRANCH.into();
                    w.setup = Some(setup_terminal());
                }))
                .terminal(terminal_record(TerminalState::Exited, Some(0)))
                .build()
        }

        fn sends(world: &World) -> usize {
            world
                .rig
                .worker
                .calls()
                .iter()
                .filter(|call| matches!(call, Call::Send { .. }))
                .count()
        }

        fn ended_sessions(world: &World) -> bool {
            world
                .rig
                .worker
                .calls()
                .iter()
                .any(|call| matches!(call, Call::EndSessions { .. }))
        }

        #[test]
        fn a_reported_pull_request_is_sent_instructor_comments_until_its_gate_is_asked_for() {
            let world = forwarding();
            instructor_activity(&world);
            reported(&world);
            allow(&world, 2);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(sends(&world), 1);
            assert_eq!(forwarded_ids(&world), ["101"]);
            assert!(!world.seen().pr_reported);
        }

        #[test]
        fn a_running_gate_holds_instructor_comments_back() {
            let world = forwarding();
            instructor_activity(&world);
            world.rig.step(
                &world.run,
                &format!("gate-requested 1 1 {HEAD} {HEAD} {}", Target::Machine(m1())),
            );
            allow(&world, 2);
            assert_eq!(forward_in(&world), skipped(Skip::NotBuilding));
            assert_eq!(sends(&world), 0);
        }

        fn a_failed_send_of_comment_101(world: &World) {
            script(world, vec![bare_comment("101", "tom", "one")], None);
            world.rig.worker.on_send(Err(SendRefused::Failed {
                reason: "timed out".into(),
                prompts: None,
            }));
            assert!(forward(&world.ctx(), &world.run).is_err());
            assert_eq!(pending_send(&world.seen(), ""), Some("forward-comment 101"));
        }

        #[test]
        fn a_pending_send_of_a_deleted_comment_that_never_landed_is_settled_refused() {
            let world = forwarding();
            a_failed_send_of_comment_101(&world);
            script(&world, vec![bare_comment("102", "tom", "two")], None);
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["102"]);
            assert!(
                world
                    .steps()
                    .contains(&"send-refused forward-comment 101".to_owned())
            );
            assert_eq!(pending_send(&world.seen(), ""), None);
        }

        #[test]
        fn a_pending_send_of_a_deleted_comment_the_session_counted_is_settled_typed() {
            let mut world = forwarding();
            a_failed_send_of_comment_101(&world);
            world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
            script(&world, vec![bare_comment("102", "tom", "two")], None);
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["101", "102"]);
            assert!(
                world
                    .steps()
                    .contains(&"send-typed forward-comment 101".to_owned())
            );
            assert_eq!(pending_send(&world.seen(), ""), None);
        }

        fn settled_refused(world: &World) -> bool {
            world
                .steps()
                .contains(&"send-refused forward-comment 101".to_owned())
                && pending_send(&world.seen(), "").is_none()
        }

        #[test]
        fn a_pending_send_is_settled_when_the_run_stops_taking_comments() {
            for held in ["pr", "gate", "send-back"] {
                let world = forwarding();
                a_failed_send_of_comment_101(&world);
                match held {
                    "pr" => world.rig.write(
                        &world.run,
                        Event::PrOpened {
                            pr: 12,
                            url: URL12.into(),
                        },
                    ),
                    "gate" => world.rig.step(
                        &world.run,
                        &format!("gate-requested 1 1 {HEAD} {HEAD} {}", Target::Machine(m1())),
                    ),
                    _ => world.rig.step(&world.run, "gate-sending 1 1"),
                }
                assert!(forward_in(&world).skipped.is_some(), "{held}");
                assert!(settled_refused(&world), "{held}: {:?}", world.steps());
                assert_eq!(sends(&world), 1, "{held}");
            }
        }

        #[test]
        fn a_pending_send_the_session_counted_is_forwarded_when_the_run_stops_taking_comments() {
            let mut world = forwarding();
            a_failed_send_of_comment_101(&world);
            world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
            world.rig.write(
                &world.run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            assert!(forward_in(&world).skipped.is_some());
            assert_eq!(forwarded_ids(&world), ["101"]);
            assert!(world.seen().forwarded.contains("101"));
            assert_eq!(pending_send(&world.seen(), ""), None);
        }

        #[test]
        fn a_reported_pull_request_waits_a_pass_for_the_cut_send_it_settled() {
            let world = forwarding();
            a_failed_send_of_comment_101(&world);
            world.rig.write(
                &world.run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );

            let settled = forward_in(&world);

            assert!(settled.holds_the_gate(), "{settled:?}");
            assert!(world.seen().pr_reported);
            assert_eq!(sends(&world), 1);
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["101"]);
            assert!(!world.seen().pr_reported);
        }

        #[test]
        fn a_pending_send_of_a_deleted_comment_is_settled_when_nothing_else_is_queued() {
            let world = forwarding();
            a_failed_send_of_comment_101(&world);
            script(&world, Vec::new(), None);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(settled_refused(&world), "{:?}", world.steps());
        }

        #[test]
        fn a_pending_send_is_settled_while_the_issue_activity_is_held() {
            let mut world = forwarding();
            world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            a_failed_send_of_comment_101(&world);
            world
                .ctx()
                .reads()
                .keep_activity(&world.run, UPDATED, world.ctx().clock.now());
            script(&world, Vec::new(), None);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert!(settled_refused(&world), "{:?}", world.steps());
        }

        #[test]
        fn a_pending_send_of_another_kind_is_left_to_its_owner() {
            let world = forwarding();
            world
                .rig
                .step(&world.run, "send-intent result-line-reminder 1 1");
            script(&world, vec![bare_comment("102", "tom", "two")], None);
            allow(&world, 1);
            let _ = forward(&world.ctx(), &world.run);
            assert!(
                !world
                    .steps()
                    .iter()
                    .any(|step| step.starts_with("send-refused result-line-reminder"))
            );
            assert_eq!(
                pending_send(&world.seen(), ""),
                Some("result-line-reminder 1")
            );
            assert_eq!(sends(&world), 0);
        }

        #[test]
        fn a_retry_refused_after_the_session_counted_it_drops_nothing() {
            let mut world = forwarding();
            a_failed_send_of_comment_101(&world);
            world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            allow(&world, 1);
            let _ = forward(&world.ctx(), &world.run);
            assert!(
                world.steps_of("comment-dropped").is_empty(),
                "{:?}",
                world.steps()
            );
        }

        #[test]
        fn a_pending_send_whose_retry_is_refused_does_not_hold_the_next_comment() {
            let world = forwarding();
            a_failed_send_of_comment_101(&world);
            script(
                &world,
                vec![
                    bare_comment("101", "tom", "one"),
                    bare_comment("102", "tom", "two"),
                ],
                None,
            );
            world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            assert_eq!(forwarded_ids(&world), ["102"]);
            assert_eq!(pending_send(&world.seen(), ""), None);
        }

        #[test]
        fn a_closed_issue_ends_a_round_whose_machine_is_gone() {
            let mut world = round_in_setup();
            world.rig.view = machine_gone_view();
            world
                .rig
                .worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            world.set_closed(true);
            assert_eq!(world.try_go().unwrap(), FeedbackStep::Abandoned);
            assert!(world.rig.finished(&world.run));
            assert!(!ended_sessions(&world));
        }

        #[test]
        fn a_merge_ends_a_round_whose_machine_is_gone() {
            for closed in [false, true] {
                let mut world = round_in_setup();
                world.rig.view = machine_gone_view();
                world
                    .rig
                    .worker
                    .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
                world
                    .rig
                    .fake
                    .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
                world.set_closed(closed);
                assert_eq!(world.try_go().unwrap(), FeedbackStep::Ended, "{closed}");
                assert!(world.rig.finished(&world.run), "{closed}");
                assert!(!ended_sessions(&world), "{closed}");
            }
        }

        #[test]
        fn a_failed_setup_goes_stuck_when_the_round_machine_is_gone() {
            let mut world = round_in_setup();
            world.rig.view = machine_gone_view();
            world
                .rig
                .worker
                .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
            world.rig.step(
                &world.run,
                &format!(
                    "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
                    StuckCode::FeedbackSetupFailed
                ),
            );
            assert!(matches!(
                world.try_go().unwrap(),
                FeedbackStep::Stuck { .. }
            ));
            assert!(!ended_sessions(&world));
        }

        #[test]
        fn a_failed_setup_ends_the_round_session_while_the_round_machine_answers() {
            let world = round_in_setup();
            world.rig.step(
                &world.run,
                &format!(
                    "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
                    StuckCode::FeedbackSetupFailed
                ),
            );
            assert!(matches!(
                world.try_go().unwrap(),
                FeedbackStep::Stuck { .. }
            ));
            assert!(
                world
                    .rig
                    .worker
                    .calls()
                    .contains(&Call::EndSessions { workspace: fresh() })
            );
        }

        #[test]
        fn a_round_that_failed_in_setup_leaves_its_feedback_for_the_next_run() {
            let world = round_in_setup();
            let decided = world.seen().feedback_sent;
            assert!(!decided.is_empty());
            world.rig.step(
                &world.run,
                &format!(
                    "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
                    StuckCode::FeedbackSetupFailed
                ),
            );
            assert!(matches!(
                world.try_go().unwrap(),
                FeedbackStep::Stuck { .. }
            ));
            let Some(Event::FeedbackLeft { items, .. }) = left_for_the_next_run(&world.seen())
            else {
                panic!("nothing is left for the next run");
            };
            assert_eq!(std::collections::BTreeSet::from_iter(items), decided);
        }

        #[test]
        fn a_project_on_a_host_places_its_round_on_the_host() {
            let world = vims_world();
            world.rig.worker.takes_hosts().on_create(Ok(fresh()));
            let host = Host::up();
            assert!(matches!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Decided { .. }
            ));
            assert!(
                world
                    .steps()
                    .contains(&"feedback-machine 1 vims".to_owned())
            );
            on_vims(&world, &host).unwrap();
            assert!(
                world
                    .steps()
                    .contains(&format!("feedback-workspace 1 {}", fresh()))
            );
            assert!(world.rig.worker.calls().iter().any(|call| matches!(
                call,
                Call::Create {
                    target: Target::Host(HostKind::Vims),
                    ..
                }
            )));
        }

        #[test]
        fn a_round_whose_host_workspace_is_archived_is_placed_on_the_host_again() {
            let mut world = vims_world();
            world.rig.worker.takes_hosts().on_create(Ok(fresh()));
            let host = Host::up();
            assert!(matches!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Decided { .. }
            ));
            on_vims(&world, &host).unwrap();
            world.rig.view = StoreView::builder()
                .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").gone())
                .build();
            assert_eq!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Preparing(Wait::Workspace)
            );
            assert_eq!(
                world.steps_of("feedback-machine"),
                [
                    "feedback-machine 1 vims",
                    "feedback-machine-given-up 1 vims",
                    "feedback-machine 1 vims"
                ]
            );
        }

        mod each_run_on_its_own_host {
            use super::*;

            fn create_targets(world: &World) -> Vec<Target> {
                world
                    .creates()
                    .into_iter()
                    .filter_map(|call| match call {
                        Call::Create { target, .. } => Some(target),
                        _ => None,
                    })
                    .collect()
            }

            #[test]
            fn a_vims_run_takes_its_feedback_round_on_vims_with_the_projects_vims_switch_off() {
                let mut world = vims_world();
                world.rig.project.host = None;
                world.rig.worker.takes_hosts();
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                assert_eq!(
                    world.steps_of("feedback-machine"),
                    ["feedback-machine 1 vims"]
                );
                on_vims(&world, &Host::up()).unwrap();
                assert_eq!(create_targets(&world), [Target::Host(HostKind::Vims)]);
            }

            #[test]
            fn a_vims_run_s_round_given_up_is_placed_on_vims_again_with_the_switch_off() {
                let mut world = vims_world();
                world.rig.worker.takes_hosts().on_create(Ok(fresh()));
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                world.rig.project.host = None;
                on_vims(&world, &Host::up()).unwrap();
                world.rig.view = StoreView::builder()
                    .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").gone())
                    .build();
                on_vims(&world, &Host::up()).unwrap();
                assert_eq!(
                    world.steps_of("feedback-machine"),
                    [
                        "feedback-machine 1 vims",
                        "feedback-machine-given-up 1 vims",
                        "feedback-machine 1 vims"
                    ]
                );
            }

            #[test]
            fn a_fleet_run_of_a_project_on_vims_takes_its_feedback_round_on_a_fleet_machine() {
                let mut world = World::reviewed();
                world.rig.project.host = Some(HostKind::Vims);
                world.rig.worker.takes_hosts();
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                assert_eq!(
                    world.steps_of("feedback-machine"),
                    [format!("feedback-machine 1 {}", m1())]
                );
                assert!(world.rig.worker.rooms().is_empty());
            }
        }

        mod each_run_as_its_own_hosts_login {
            use super::*;

            const HOST_LOGIN: &str = "vims-login";

            fn decided_message(world: &World) -> String {
                world.decisions()[0]["message"]
                    .as_str()
                    .expect("a decision carries its message")
                    .to_owned()
            }

            struct SetUp(Vec<Record<Workspace>>);

            impl HostSource for SetUp {
                fn workspaces_named(
                    &self,
                    project: ProjectId,
                    name: &str,
                ) -> Vec<&Record<Workspace>> {
                    self.0
                        .iter()
                        .filter(|record| record.body.project == project && record.body.name == name)
                        .collect()
                }

                fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
                    Some((TerminalState::Exited, Some(0)))
                }

                fn online(&self) -> bool {
                    true
                }

                fn unreachable_for(&self) -> Duration {
                    Duration::ZERO
                }
            }

            fn started_as(world: &World) -> String {
                let host = SetUp(vec![workspace_record(m1(), fresh(), "fac/8-1-f1").with(
                    |w| {
                        w.branch = BRANCH.into();
                        w.setup = Some(setup_terminal());
                    },
                )]);
                world.rig.worker.on_start_session(Ok(round_session()));
                let view = HostedView {
                    fleet: &world.rig.view,
                    host: Some((HostKind::Vims, &host)),
                };
                for _ in 0..4 {
                    let step = advance(
                        &on_host(world, &view),
                        &world.run,
                        &shared(),
                        &mut slots(1),
                        &mut Reserved::default(),
                    );
                    if matches!(step, Ok(FeedbackStep::Started { .. })) {
                        break;
                    }
                }
                match &world.starts()[..] {
                    [Call::StartSession { login, .. }] => login.clone(),
                    other => panic!("{other:?}"),
                }
            }

            #[test]
            fn a_vims_runs_feedback_round_starts_its_session_as_the_hosts_login() {
                let mut world = vims_world();
                world.rig.project.host_login = Some(HOST_LOGIN.into());
                world.rig.worker.takes_hosts();
                assert_eq!(started_as(&world), HOST_LOGIN);
            }

            #[test]
            fn a_vims_runs_feedback_round_starts_its_session_as_the_hosts_login_after_a_logins_edit_with_the_host_off()
             {
                let mut world = vims_world();
                world.rig.project.host = None;
                world.rig.project.fleet_login = "edited".into();
                world.rig.project.logins = vec!["edited".into()];
                world.rig.project.host_login = Some(HOST_LOGIN.into());
                world.rig.worker.takes_hosts();
                assert_eq!(started_as(&world), HOST_LOGIN);
            }

            #[test]
            fn a_vims_runs_feedback_round_acts_as_the_hosts_login() {
                let mut world = vims_world();
                world.rig.project.host_login = Some(HOST_LOGIN.into());
                world.rig.worker.takes_hosts();
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                let message = decided_message(&world);
                assert!(message.contains(&messages::token_sentence(HOST_LOGIN)));
                assert!(!message.contains(&messages::token_sentence(LOGIN)));
            }

            #[test]
            fn a_vims_runs_feedback_round_acts_as_the_hosts_login_after_a_logins_edit_with_the_host_off()
             {
                let mut world = vims_world();
                world.rig.project.host = None;
                world.rig.project.fleet_login = "edited".into();
                world.rig.project.logins = vec!["edited".into()];
                world.rig.project.host_login = Some(HOST_LOGIN.into());
                world.rig.worker.takes_hosts();
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                assert!(decided_message(&world).contains(&messages::token_sentence(HOST_LOGIN)));
            }

            #[test]
            fn a_fleet_runs_feedback_round_keeps_the_fleets_login() {
                let mut world = World::reviewed();
                world.rig.project.host = Some(HostKind::Vims);
                world.rig.project.host_login = Some(HOST_LOGIN.into());
                world.rig.worker.takes_hosts();
                assert!(matches!(
                    on_vims(&world, &Host::up()).unwrap(),
                    FeedbackStep::Decided { .. }
                ));
                let message = decided_message(&world);
                assert!(message.contains(&messages::token_sentence(LOGIN)));
                assert!(!message.contains(&messages::token_sentence(HOST_LOGIN)));
            }
        }

        #[test]
        fn a_project_on_a_host_needs_no_fleet_machine_and_asks_the_host_for_room_once() {
            let mut world = vims_world();
            world.rig.view = StoreView::builder().build();
            assert!(matches!(
                on_vims(&world, &Host::up()).unwrap(),
                FeedbackStep::Decided { .. }
            ));
            assert_eq!(world.rig.worker.rooms().len(), 1);
        }

        #[test]
        fn a_round_that_waited_for_room_on_its_host_asks_the_host_once_when_it_starts() {
            let world = vims_world();
            let host = Host::up();
            world.rig.worker.on_room(Err("no room".into()));
            assert!(matches!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Waiting { .. }
            ));
            assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
            let asked = world.rig.worker.rooms().len();
            assert!(matches!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Decided { .. }
            ));
            assert_eq!(world.rig.worker.rooms().len(), asked + 1);
        }

        #[test]
        fn a_round_on_a_host_takes_the_set_up_workspace_of_its_name_and_creates_none() {
            let world = vims_world();
            let host = Host {
                online: true,
                workspaces: vec![workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                    w.branch = BRANCH.into();
                    w.setup = Some(setup_terminal());
                })],
            };
            assert!(matches!(
                on_vims(&world, &host).unwrap(),
                FeedbackStep::Decided { .. }
            ));
            on_vims(&world, &host).unwrap();
            assert!(
                world
                    .steps()
                    .contains(&format!("feedback-workspace 1 {}", fresh()))
            );
            assert!(
                !world
                    .rig
                    .worker
                    .calls()
                    .iter()
                    .any(|call| matches!(call, Call::Create { .. }))
            );
        }

        #[test]
        fn a_round_waits_while_its_host_is_offline_or_full() {
            let world = vims_world();
            let offline = Host {
                online: false,
                workspaces: Vec::new(),
            };
            assert!(matches!(
                on_vims(&world, &offline).unwrap(),
                FeedbackStep::Waiting { .. }
            ));
            assert!(world.steps_of("feedback-machine").is_empty());
            let full = vims_world();
            full.rig.worker.on_room(Err("no room".into()));
            full.rig.worker.on_room(Err("no room".into()));
            assert!(matches!(
                on_vims(&full, &Host::up()).unwrap(),
                FeedbackStep::Waiting { .. }
            ));
            assert!(full.steps_of("feedback-machine").is_empty());
        }

        #[test]
        fn a_retried_end_of_sessions_records_its_step_once() {
            let mut world = World::reviewed();
            world.rig.worker.on_create(Ok(fresh()));
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            assert!(world.try_go().is_err());
            for _ in 0..2 {
                world
                    .rig
                    .worker
                    .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
                assert!(world.try_go().is_err());
            }
            assert_eq!(world.steps_of("feedback-ending-sessions").len(), 1);
        }

        #[test]
        fn an_archived_round_workspace_is_given_up_then_stuck_once_tries_are_spent() {
            let mut world = round_in_setup();
            let workspaces = [
                fresh(),
                WorkspaceId(uuid::Uuid::from_u128(0xf2)),
                WorkspaceId(uuid::Uuid::from_u128(0xf3)),
            ];
            for (at, workspace) in workspaces.iter().enumerate() {
                if at > 0 {
                    world.rig.worker.on_create(Ok(*workspace));
                    world.rig.view = fleet().build();
                    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace), "{at}");
                }
                world.rig.view = fleet()
                    .workspace(workspace_record(m1(), *workspace, "fac/8-1-f1").gone())
                    .build();
                let step = world.go();
                if at + 1 < workspaces.len() {
                    assert_eq!(step, FeedbackStep::Preparing(Wait::Workspace), "{at}");
                    assert_eq!(
                        world.steps_of("feedback-machine-given-up 1").len(),
                        at + 1,
                        "{at}"
                    );
                } else {
                    assert!(matches!(step, FeedbackStep::Stuck { .. }), "{step:?}");
                }
            }
        }
    }

    mod feedback_round_after_gate_send_back {
        use foundry_proto::factory::SessionTurn;

        use super::*;
        use crate::factory::runs::{building, resume, stop};
        use crate::sessions::turns::TurnText;

        #[test]
        fn a_gate_send_back_in_a_feedback_round_leaves_building_resume_stop_and_forward_working() {
            let mut world = World::reviewed();
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
            world.rig.view = round_view();
            world.rig.worker.on_start_session(Ok(round_session()));
            assert!(matches!(world.go(), FeedbackStep::Started { .. }));
            world.rig.write(
                &world.run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            world.rig.step(&world.run, "turn-read 1");
            world.rig.step(&world.run, "gate-failing 2 command");
            world.rig.step(&world.run, "gate-sending 2 1");
            world.rig.write(
                &world.run,
                Event::GateSentBack {
                    attempt: 2,
                    run_ordinal: 1,
                },
            );
            assert_eq!(
                crate::factory::runs::progress::pending_relaunch(&world.seen()),
                None
            );
            assert!(!round_pending(&world.events()));

            world.rig.view = fleet()
                .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1"))
                .session(session_record(
                    m1(),
                    round_session(),
                    fresh(),
                    SessionState::Idle,
                ))
                .turn(SessionTurn {
                    session: round_session(),
                    workspace: fresh(),
                    project: project_id(),
                    turn: 2,
                    prompts: 2,
                    question: false,
                })
                .build();
            world.rig.worker.on_turn(Ok(TurnText {
                message: format!("Fixed.\nFACTORY-DONE: {URL12}"),
                question: None,
                api_error: None,
            }));
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", true, BRANCH, "main"));

            assert_eq!(
                stop::reconcile(&world.ctx(), &world.run).unwrap(),
                stop::ReconcileStep::Unchanged
            );
            let fwd = forward(&world.ctx(), &world.run).unwrap();
            assert_ne!(fwd.skipped, Some(Skip::Relaunching));
            let res = resume::advance(&world.ctx(), &world.run).unwrap();
            assert!(
                matches!(&res, resume::ResumeStep::Skipped { reason } if !reason.contains("relaunch")),
                "{res:?}"
            );
            assert_eq!(
                building::advance(&world.ctx(), &world.run).unwrap(),
                building::BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into(),
                }
            );
        }
    }

    mod allowed_machines {
        use foundry_proto::factory::ProjectFactory;

        use super::*;

        fn round_with(studio: MachineId, allowed: MachineId) -> FeedbackStep {
            let world = World::reviewed();
            let mut settings = shared();
            settings.machines.push(Machine {
                id: studio,
                name: "studio".into(),
                ..settings.machines[0].clone()
            });
            settings.project_factory.insert(
                world.ctx().project.id,
                ProjectFactory {
                    machines: [allowed].into(),
                    ..ProjectFactory::default()
                },
            );
            advance(
                &world.ctx(),
                &world.run,
                &settings,
                &mut slots(1),
                &mut Reserved::default(),
            )
            .unwrap()
        }

        #[test]
        fn a_round_that_waits_for_its_allowed_machine_writes_when_the_wait_began() {
            let mut world = World::reviewed();
            world.rig.guard = Box::new(HeldFor::new(8));
            assert!(world.try_go().is_err());
            world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            assert_eq!(world.decisions().len(), 1);
            assert!(world.steps_of("feedback-machine").is_empty());
            let mini = MachineId::random();
            let mut settings = shared();
            settings.machines.push(Machine {
                id: mini,
                name: "mini".into(),
                ..settings.machines[0].clone()
            });
            settings.project_factory.insert(
                world.ctx().project.id,
                ProjectFactory {
                    machines: [mini].into(),
                    ..ProjectFactory::default()
                },
            );
            for _ in 0..2 {
                let waits = advance(
                    &world.ctx(),
                    &world.run,
                    &settings,
                    &mut slots(1),
                    &mut Reserved::default(),
                )
                .unwrap();
                let FeedbackStep::Waiting { reason } = waits else {
                    panic!("{waits:?}");
                };
                assert_eq!(reason, "mini: offline");
            }
            let written = world
                .events()
                .iter()
                .filter(|event| event.data["step"] == "machine-waiting")
                .count();
            assert_eq!(written, 1);
        }

        fn only_m1(world: &World) -> SharedSettings {
            let mut settings = shared();
            settings.project_factory.insert(
                world.ctx().project.id,
                ProjectFactory {
                    machines: [m1()].into(),
                    ..ProjectFactory::default()
                },
            );
            settings
        }

        fn pass(world: &World, settings: &SharedSettings, free: &mut Slots) -> FeedbackStep {
            advance(
                &world.ctx(),
                &world.run,
                settings,
                free,
                &mut Reserved::default(),
            )
            .unwrap()
        }

        fn written(world: &World, step: &str) -> usize {
            world
                .events()
                .iter()
                .filter(|event| event.data["step"] == step)
                .count()
        }

        fn given_up_with_only_its_machine_allowed() -> (World, SharedSettings) {
            let mut world = World::reviewed();
            let settings = only_m1(&world);
            world.rig.worker.on_create(Ok(fresh()));
            let first = pass(&world, &settings, &mut slots(1));
            assert!(matches!(first, FeedbackStep::Decided { .. }), "{first:?}");
            assert_eq!(
                pass(&world, &settings, &mut slots(1)),
                FeedbackStep::Preparing(Wait::Workspace)
            );
            world.rig.view = StoreView::builder()
                .unreachable(m1(), UNREACHABLE_FOR)
                .build();
            let gives_up = pass(&world, &settings, &mut slots(0));
            assert!(
                matches!(gives_up, FeedbackStep::Waiting { .. }),
                "{gives_up:?}"
            );
            assert_eq!(world.steps_of("feedback-machine-given-up").len(), 1);
            assert_eq!(written(&world, "machine-waiting"), 1);
            (world, settings)
        }

        #[test]
        fn a_round_that_gives_up_its_only_allowed_machine_writes_once_when_the_wait_began() {
            let (world, settings) = given_up_with_only_its_machine_allowed();
            let mut free = slots(1);
            let waits = pass(&world, &settings, &mut free);
            assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
            assert_eq!(free.runs_free, 1);
            assert_eq!(written(&world, "machine-waiting"), 1);
            assert_eq!(written(&world, "machine-wait-over"), 0);
        }

        #[test]
        fn a_round_that_waited_for_its_allowed_machine_takes_a_run_slot_to_go_on() {
            let (mut world, settings) = given_up_with_only_its_machine_allowed();
            world.rig.view = fleet().build();
            let before = world.count();
            assert_eq!(
                pass(&world, &settings, &mut slots(0)),
                FeedbackStep::Waiting {
                    reason: NO_SLOT.into()
                }
            );
            assert_eq!(world.count(), before);
            let mut free = slots(1);
            pass(&world, &settings, &mut free);
            assert_eq!(free.runs_free, 0);
            assert_eq!(world.steps_of("feedback-machine 1 ").len(), 2);
        }

        #[test]
        fn a_round_whose_list_is_cleared_while_it_waits_keeps_the_slot_it_took() {
            let (world, _) = given_up_with_only_its_machine_allowed();
            let mut free = slots(1);
            let waits = pass(&world, &shared(), &mut free);
            assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
            assert_eq!(free.runs_free, 0);
            assert_eq!(written(&world, "machine-wait-over"), 1);
        }

        #[test]
        fn a_feedback_round_waits_for_an_allowed_machine_though_another_is_free() {
            let studio = MachineId::random();
            assert!(matches!(
                round_with(studio, m1()),
                FeedbackStep::Decided { .. }
            ));
            let waits = round_with(studio, studio);
            assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
        }
    }

    mod review_gate_post_ignored {
        use super::*;

        fn at_ms(ms: u64) -> String {
            let text = crate::factory::ledger::format_ts(ms);
            format!("{}Z", &text[..19])
        }

        fn review_saved_step(k: u32, round: u64, comment_id: u64) -> String {
            format!(
                "review-saved {k} done {round} 5 {HEAD} 0 0 0 https://github.com/rawphp/softfac/pull/12#issuecomment-{comment_id}"
            )
        }

        fn ms_of_step(world: &World, prefix: &str) -> u64 {
            world
                .events()
                .into_iter()
                .rev()
                .find(|event| {
                    event.data["step"]
                        .as_str()
                        .is_some_and(|step| step.starts_with(prefix))
                })
                .expect("matching step")
                .ms
        }

        fn ms_of_pr_open(world: &World) -> u64 {
            world
                .events()
                .into_iter()
                .rev()
                .find(|event| {
                    event.event == "state_changed" && event.data["to"].as_str() == Some("pr-open")
                })
                .expect("pr-open state_changed")
                .ms
        }

        fn reviewed_pr_open_world(comment_id: u64) -> (World, u64, u64, u64) {
            let mut rig = Rig::on_fake();
            rig.view = fleet().build();
            let run = run_id(1);
            started(&rig, &run, "main");
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.write(
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 1000,
                },
            );
            rig.write(
                &run,
                Event::StepChanged {
                    step: format!("gate-passed {HEAD} 1"),
                },
            );
            let world = World::of(rig, run);
            let t1 = ms_of_step(&world, "gate-passed ");
            world.pad(60);
            world
                .rig
                .step(&world.run, &review_saved_step(1, 1, comment_id));
            let t2 = ms_of_step(&world, "review-saved ");
            world.rig.step(&world.run, "review-passed 1");
            world.rig.step(&world.run, "build-session-ended");
            world.rig.step(&world.run, "build-archiving");
            world.rig.step(&world.run, "build-archived");
            world.rig.step(&world.run, "gate-results-posted");
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            let t3 = ms_of_pr_open(&world);
            world
                .rig
                .fake
                .set_labels(REPO, world.run.issue(), &["factory:pr-open"]);
            world
                .rig
                .fake
                .set_assignees(REPO, world.run.issue(), &[LOGIN]);
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
            assert!(t2 >= t1 + 60_000);
            assert!(t3 > t2);
            (world, t1, t2, t3)
        }

        fn review_gate_summary(id: u64, at: &str) -> Item {
            pr_comment(
                id,
                at,
                &format!(
                    "{}\n**two-way** · risk **low** · score **5/5** · round 1 · done",
                    crate::factory::review::POSTED_MARKER
                ),
            )
        }

        fn review_gate_finding_body(finding: &str) -> String {
            format!("<!-- review-gate-v2:finding {HEAD} {finding} -->\n\n**Title** · action")
        }

        fn review_gate_inline(id: u64, at: &str, body: &str) -> Item {
            Item {
                inline: vec![ItemInline {
                    id: None,
                    path: "src/a.rs".into(),
                    line: Some(7),
                    body: body.into(),
                }],
                ..item(
                    &format!("review:{id}"),
                    ItemKind::Review {
                        state: "COMMENTED".into(),
                    },
                    at,
                    "",
                )
            }
        }

        #[test]
        fn review_gate_comment_and_inline_review_posted_after_gate_pass_do_not_start_a_round() {
            let (world, t1, t2, _) = reviewed_pr_open_world(501);
            world.set_feedback(vec![
                review_gate_summary(501, &at_ms(t2)),
                review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
            ]);
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
            let since = second_before(world.seen().pr_open_since.unwrap());
            let pr_cursor = second_before(t1);
            assert_eq!(
                world.reads(),
                vec![
                    format!("feedback 12 {pr_cursor} {pr_cursor} tom"),
                    format!("activity {ISSUE} {since} tom"),
                ]
            );
        }

        #[test]
        fn review_gate_marker_comment_clock_skewed_after_pr_open_does_not_start_a_round() {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![review_gate_summary(503, &at_ms(t3 + 30_000))]);
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn review_gate_saved_comment_id_clock_skewed_after_pr_open_does_not_start_a_round() {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![pr_comment(
                501,
                &at_ms(t3 + 30_000),
                "summary body without marker",
            )]);
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn review_gate_finding_inline_review_clock_skewed_after_pr_open_does_not_start_a_round() {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![review_gate_inline(
                504,
                &at_ms(t3 + 30_000),
                &review_gate_finding_body("f1"),
            )]);
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            assert!(world.rig.worker.calls().is_empty());
        }

        #[test]
        fn human_instructor_comment_and_review_after_pr_open_still_start_a_round() {
            let (world, _, t2, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![
                review_gate_summary(501, &at_ms(t2)),
                review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
                pr_comment(601, &at_ms(t3 + 10_000), "Please also handle empty input."),
                review(602, &at_ms(t3 + 20_000)),
            ]);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
            assert_eq!(
                world.decisions()[0]["items"],
                json!(["pr-comment:601", "review:602"])
            );
        }

        #[test]
        fn human_instructor_comment_and_review_between_gate_pass_and_pr_open_still_start_a_round() {
            let (world, t1, t2, t3) = reviewed_pr_open_world(501);
            let t_review_passed = ms_of_step(&world, "review-passed ");
            let human_comment_ms = t1 + 30_000;
            let human_review_ms = t_review_passed + 1_000;
            assert!(t1 < human_comment_ms && human_comment_ms < t2);
            assert!(t_review_passed < human_review_ms && human_review_ms < t3);
            world.set_feedback(vec![
                review_gate_summary(501, &at_ms(t2)),
                review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
                pr_comment(
                    601,
                    &at_ms(human_comment_ms),
                    "Please also handle empty input.",
                ),
                review(602, &at_ms(human_review_ms)),
            ]);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
            assert_eq!(
                world.decisions()[0]["items"],
                json!(["pr-comment:601", "review:602"])
            );
        }

        #[test]
        fn human_pr_comment_quoting_review_gate_marker_mid_body_still_starts_a_round() {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![pr_comment(
                603,
                &at_ms(t3 + 10_000),
                &format!(
                    "Please check why {} appeared here.",
                    crate::factory::review::POSTED_MARKER
                ),
            )]);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["pr-comment:603"]));
        }

        #[test]
        fn human_inline_comment_quoting_review_gate_finding_marker_mid_body_still_starts_a_round() {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![review_gate_inline(
                604,
                &at_ms(t3 + 10_000),
                &format!("Do not ignore {} comments.", REVIEW_GATE_FINDING_MARKER),
            )]);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["review:604"]));
        }

        #[test]
        fn changes_requested_review_with_blank_body_and_marker_inline_comment_still_starts_a_round()
        {
            let (world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![Item {
                inline: vec![ItemInline {
                    id: None,
                    path: "src/a.rs".into(),
                    line: Some(7),
                    body: review_gate_finding_body("f1"),
                }],
                ..item(
                    "review:605",
                    ItemKind::Review {
                        state: "CHANGES_REQUESTED".into(),
                    },
                    &at_ms(t3 + 10_000),
                    "",
                )
            }]);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(world.decisions()[0]["items"], json!(["review:605"]));
        }

        #[test]
        fn second_read_after_clean_read_does_not_pull_in_pre_pr_open_review_gate_reviews() {
            let (world, t1, t2, _) = reviewed_pr_open_world(501);
            world.set_feedback(vec![
                review_gate_summary(501, &at_ms(t2)),
                review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
            ]);
            assert_eq!(world.go(), FeedbackStep::None);
            let clean = time_of(&world, "feedback-read", " clean");
            assert!(clean.saturating_sub(CLEAN_READ_MARGIN_MS) < t2);
            world.forget_reads();
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None);
            assert!(world.decisions().is_empty());
            let since = second_before(world.seen().pr_open_since.unwrap());
            let pr_since = second_before(t1);
            let floor = second_before(t1.max(clean.saturating_sub(CLEAN_READ_MARGIN_MS)));
            assert_eq!(
                world.reads(),
                vec![
                    format!("feedback 12 {pr_since} {floor} tom"),
                    format!("activity {ISSUE} {since} tom"),
                ]
            );
        }

        #[test]
        fn review_gate_post_after_a_feedback_relaunch_does_not_retrigger_a_second_round() {
            let (mut world, _, _, t3) = reviewed_pr_open_world(501);
            world.set_feedback(vec![pr_comment(
                601,
                &at_ms(t3 + 10_000),
                "Please also handle empty input.",
            )]);
            world.round();
            world.pad(10);
            world.rig.write(
                &world.run,
                Event::GateCommand {
                    attempt: 2,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 1000,
                },
            );
            world.rig.write(
                &world.run,
                Event::StepChanged {
                    step: format!("gate-passed {HEAD} 2"),
                },
            );
            world.pad(60);
            world.rig.step(&world.run, &review_saved_step(2, 2, 701));
            let t2_second = ms_of_step(&world, "review-saved ");
            world.rig.step(&world.run, "review-passed 2");
            world.rig.step(&world.run, "build-session-ended");
            world.rig.step(&world.run, "build-archiving");
            world.rig.step(&world.run, "build-archived");
            world.rig.step(&world.run, "gate-results-posted");
            world.rig.moved(&world.run, State::Building, State::PrOpen);
            world.forget_reads();
            world.set_feedback(vec![
                review_gate_summary(701, &at_ms(t2_second)),
                review_gate_inline(702, &at_ms(t2_second), &review_gate_finding_body("f2")),
            ]);
            world.wait(TEN_MINUTES);
            let decisions_before = world.decisions().len();
            assert_eq!(world.go(), FeedbackStep::None);
            assert_eq!(world.decisions().len(), decisions_before);
            assert_eq!(world.seen().feedback_relaunches, 1);
        }
    }

    mod first_build_activity {
        use foundry_proto::factory::RunActivity;

        use super::*;
        use crate::factory::runs::activity::live_activity;

        #[test]
        fn the_events_a_feedback_round_writes_never_read_as_building_before_its_session_is_sent() {
            let mut world = World::reviewed();
            world.round();
            let events = world.events();
            let moved = events
                .iter()
                .rposition(|e| e.event == "state_changed")
                .unwrap();
            assert_eq!(events[moved].data["from"], "pr-open");
            assert_eq!(events[moved].data["to"], "building");
            let launched = events
                .iter()
                .rposition(|e| e.event == "session_launched")
                .unwrap();
            assert!(moved < launched);
            for upto in moved + 1..=launched {
                assert_ne!(
                    live_activity(&events[..upto]).0,
                    Some(RunActivity::Building),
                    "{}",
                    events[upto - 1].event
                );
            }
        }
    }
}
