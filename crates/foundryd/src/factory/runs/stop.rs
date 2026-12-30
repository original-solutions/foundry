//! How a run ends: stopped by hand, stopped by a person's move, or done.
//!
//! Ported from `src/runner/stop.ts`, the stop-run part of `src/control.ts`, the runner's `watch`
//! (the text check of `src/runner/building.ts`, which `building` leaves to this module) and the
//! ends of a run `src/pass.ts` calls (`closedStuck`, and the merged or closed pull request of a
//! `pr-open` run, which `gating` leaves to this module). Three steps:
//!
//! - [`request`] records a stop asked for by hand. The runner left a file for the pass to take
//!   into the ledger; Foundry has no data dir, and a Stop from the Factory view is carried to
//!   the lease holder (spec, "When things go wrong"), which calls this with its ledger and its
//!   guard. A finished run is refused, then a run that is not `building` (so a stale line of a
//!   run that left `building` is never answered "already"), then a stop already on record,
//!   else the `stop_requested` line is written (cause `operator`, `stop-requested`) after the
//!   lease is checked. [`not_building_message`], [`requested_message`],
//!   [`already_requested_message`] and [`StopRequest::answer`] are the words of `stop.ts` and
//!   `control.ts` for the route that calls it.
//! - [`advance`] carries out a stop on the next pass: a building run goes stuck with
//!   `stop-requested` and [`STOPPED_BY_HAND`] (the runner's code and words), its session ended
//!   and its workspace kept, and a stuck path cut short is finished from the ledger with the
//!   words it recorded. A closed issue is a person's move or the run's own merge and ends the
//!   run first, as the runner's `advance` does. While a feedback round is decided and not
//!   launched (`feedback::round_pending`) the session to end is the round's, in its workspace
//!   (none before it has one): the build's ended at the gate and its workspace is archived.
//! - [`reconcile`] is the runner's `watch` and what the spec says of a person's edit and of the
//!   end of a run: see below.
//!
//! What the pass (task 30) must do with them:
//!
//! - Call [`advance`] for a run in `building` (or a `stuck` one not finished) whose ledger has
//!   `stop_requested`, BEFORE `resume::advance`, `building::advance` and `start::advance`:
//!   all three skip such a run ("stop owns it"). It answers [`StopStep::GateHolds`] while a
//!   gate is in flight or a pass is recorded and not yet finished, and writes nothing: the
//!   run is then `gating::advance`'s, which sticks it itself (it must be called for such a
//!   run though `building` skips it), and the line is not acted on while the run is `pr-open`
//!   ([`StopStep::Skipped`] `not-building`), as the runner's `work_runs` and `prOpenRuns` do.
//!   It is not cleared: the runner never clears `stopRequested` either (`progress.ts`), and a
//!   later feedback round that moves the run back to `building` is stopped by it, as the
//!   runner's is (`building.ts` sticks a building run that carries it).
//!   A pass that finds [`StopStep::Stuck`] says "stopped by hand"; wake the loop after a
//!   [`request`] that answered `Recorded`.
//! - Call [`reconcile`] for every run of the project that is not `triage` or `needs-info`,
//!   before `building::advance` and after `resume::advance` (as the runner calls `watch`
//!   before `advance`): for a `building` run, a `pr-open` run (its pull request read once per
//!   [`PR_EVERY`], [`PR_WAITING_EVERY`] or [`PR_UNKNOWN_EVERY`] when the context carries a snapshot, and every pass when it does not), a run
//!   whose stuck path this step began, and a finished run, which
//!   costs no read of GitHub unless the fleet still shows a workspace of a stuck one. A stuck
//!   run's issue is read only while a workspace of it is kept, and the pass is to read it no
//!   more often than the runner's `STUCK_READ_EVERY_MS` (10 minutes): nothing here remembers
//!   the last read. A run [`ReconcileStep::Skipped`] or [`ReconcileStep::Unchanged`] is for
//!   its other steps; [`ReconcileStep::Stopped`], [`ReconcileStep::Ended`] and
//!   [`ReconcileStep::Abandoned`] end the pass for it (say so; no other step runs on that
//!   run this pass); [`ReconcileStep::Archived`] says what was archived;
//!   [`ReconcileStep::Waiting`] is a machine that did not answer, asked again next pass.
//!   `resume::orphans` stays the backstop for a machine heard from again later.
//!
//! What [`reconcile`] decides, in order:
//!
//! 1. A finished run: its workspaces are swept. One that did not go stuck has none to
//!    keep (a closed issue's abandon is not a kept stuck run); a stuck one's are kept while its
//!    issue is open and labelled `factory:stuck`, and archived by force once the issue is
//!    closed, gone, or no longer so labelled. The ledger of a finished run takes no line, so
//!    this is the one place a workspace is archived with nothing recorded first: the fleet no
//!    longer showing it says it is done, and "not a live workspace" counts as archived.
//! 2. A stuck path begun with this step's codes is finished with the words it recorded;
//!    another step's is its own (`Skipped`, `not-building`).
//! 3. A `pr-open` run: a pull request merged, closed or gone ends it (`end_run`, as merged or
//!    closed); an open one with a closed issue abandons it. Nothing else is judged: a person's
//!    work on a pull request is feedback. With a snapshot, the issue is open while the snapshot
//!    holds it, and the pull request, once read open, is not read again for [`PR_EVERY`], [`PR_WAITING_EVERY`] or [`PR_UNKNOWN_EVERY`]: the
//!    run is `Unchanged` in between, unless its issue has left the snapshot and a live read
//!    finds it closed, when the pull request is read at once to tell its merge from a person's
//!    close.
//! 4. A `building` run, as the runner's `watch`: skipped when a relaunch or resume is decided
//!    or a feedback round is under way (`feedback::round_pending`: decided, and its session not
//!    launched, which includes the moment a cut leaves between the round's move and its second
//!    decision line), with no session, with a stuck decision, a stop, questions posted, the gate holding it or a
//!    pass recorded. Then the issue text since the approval (read again only when the issue's
//!    `updatedAt` in the snapshot moves, or after `RUN_READS_BACKSTOP`): changed by someone who is not an
//!    instructor (`text-changed-during-build`), a history that cannot be judged
//!    (`edits-unverifiable`) or no approval on record (`approval-unconfirmed`, no read) stops
//!    the run, its session ended and its workspace kept; a run that reported a pull request
//!    whose merge closed the issue (read live) is skipped (`pr-merged`) for `advance` to end. Then the
//!    issue itself, one read (none while the snapshot holds it): a person's close abandons the run, the run's own merge ends it,
//!    and otherwise the label and the assignee are judged (see below): a person's move the
//!    snapshot shows is judged again on a live read before the run is stopped, since the
//!    snapshot's search can trail a write.
//!
//! The end of a run (a merged or closed pull request, a closed issue, or a run orphaned by a
//! lost label, through `wind_up_orphaned`) winds its workspaces up BEFORE the run is finished, as
//! the ledger takes no line after: the session is ended (`reconcile-session-ended`), then each
//! workspace the fleet shows under a name of the run (`fac/<N>-<attempt>`, `-r<k>`, `-f<k>`,
//! `-g<k>`) is archived by force, `reconcile-archiving <id>` before the call and
//! `reconcile-archived <id>` after; only then does `end_run`, `abandon` or `end_own_merge` write
//! the summary. An answered workspace is not asked again; a pass cut short carries on. A machine
//! unreachable for `progress::UNREACHABLE_FOR` (15 minutes; a gate's `gate::MACHINE_GONE_AFTER`)
//! is left (`reconcile-left <id> its machine is gone`) with no call; one not answering is waited
//! for. An end the router refuses as it holds no record of the workspace is recorded once,
//! `reconcile-end-refused <id>` (a later launch clears it), and counts done UNREACHABLE_FOR on.
//!
//! Where it differs from the runner:
//!
//! - A removed label and an assignee. The runner at the pinned commit has no rule for a
//!   building run's label or assignee (it checks `factory:triage` and the assignee only for a
//!   triage run, in `start`). The spec says "A person who edits the title, removes the label or
//!   assigns someone stops the run at the next reconcile, as with the runner", and this build
//!   reads it so (the orchestrator's decision): a `building` run, not a `triage` one (`start`
//!   owns the claim's label and assignee), whose open issue no longer has `factory:building`
//!   ([`LABEL_REMOVED`], code `label-removed`), or has an assignee other than the project's
//!   login ([`ASSIGNEE_CHANGED`], code `assignee-changed`; nobody assigned is not a person's
//!   assigning), is stopped as a stop by hand is: stuck, its session ended, its workspace kept.
//!   The reasons are fixed words that quote nothing from the issue. Neither is judged while a
//!   transition of the factory's own is in flight (a stuck decision, questions begun or
//!   posted, an approval withdrawn, a stop, a relaunch or resume or a feedback round decided
//!   and not launched, a recorded pass, a gate in flight): the label moves before the ledger's
//!   `state_changed`, so those would read as a person's move. A relaunch whose session is
//!   recorded is over: a feedback round's run is judged again from its `session_launched`.
//! - The session is ended and the workspace kept for a stop (the spec's stuck workspace); the
//!   runner archived the thread and removed the worktree, and wrote `worktree_removed`, which
//!   Foundry never does. A machine unreachable for 15 minutes is not asked to end its session
//!   (it ends its own, G10); one unreachable for less is an error and asked again.
//! - `watch` is not called while the gate holds the run, as the runner's `work_runs` does not.
//!   A closed issue and a merged pull request while a gate runs are `gating`'s.
//! - `watch` is one step with the closed-issue and label judgement here, and a `pr-open` run
//!   ends here: the runner's `regate` ended it, and `gating` leaves it to this module (its doc
//!   says "the feedback step's"; the feedback step reads comments, and this one the pull
//!   request). The runner's `feedback` also ended a run whose pull request was merged when
//!   feedback existed, which this covers without reading comments.
//! - A stop by hand is a ledger line written by the lease holder, not a file taken by the pass,
//!   and the state is checked before a stop already on record (the runner's `leaveStopRequest`
//!   order, not `requestStop`'s). A stale `stop_requested` line stays in a run's ledger after
//!   the gate passed: `progress::read_progress` never clears it. The feedback step does not look
//!   at it for a run in `pr-open` (the runner's does not either), so a round starts; once the
//!   round has returned the run to `building`, this step reads the line as a stop and the run
//!   goes stuck as stopped by hand, its session ended in the round's workspace (the runner has
//!   the same edge).
//! - A stop here records no pull request its session left (`recordLeftPullRequest`, `pr_left`):
//!   the build step in `docs/specs/P2-factory.md` says which stops do.
//!
//! Runner cases with no counterpart here:
//!
//! - `takeStopRequest`, `leaveStopRequest` and `stopRequestPath` (every case of the
//!   `takeStopRequest` group of `stop.test.ts`, and the cases of `leaveStopRequest` that are
//!   about a file): a directory of request files per run, a file left, a race on the file, a
//!   file that cannot be written and a file kept when the ledger cannot be read. `request`
//!   writes the ledger line itself. The cases of `leaveStopRequest` that are about the state
//!   are ported: `refuses a pr-open run with a stale stop line, as not building` under its
//!   name (`refuses_a_pr_open_run_with_a_stale_stop_line_as_not_building`), `is already-requested
//!   when a building run's ledger has the stop line, and leaves no file` as the second ask of
//!   `request_stop::records_a_stop_for_a_building_run_once` (there is no file to leave), and
//!   `refuses a finished run and a run with no state yet` as `writes_nothing_to_a_run_that_finished`
//!   and `writes_nothing_to_a_run_with_no_state_yet`.
//! - `control.test.ts`'s `refuses a run that left building with a stale stop line, instead of
//!   answering already` is ported as `refuses_a_pr_open_run_with_a_stale_stop_line_as_not_building`
//!   (the same test as `leaveStopRequest`'s case above, through [`request`]).
//! - `control.ts`'s claims pause and resume, `showRun` and `parseId` (and `stopRun`'s
//!   `not-found` and `invalid` answers: a route has a `RunId`): settings and ledger reads, other
//!   tasks'.
//! - `watch refuses a run of another repo before touching anything`: ported as
//!   `a_run_of_another_repo::is_skipped_before_anything_is_read_or_touched`, a skip
//!   (`other-repo`) where the runner's `WrongRepoError` stood.
//! - `watch does not let a thread T3 no longer knows stop the stop`, and the cases of the
//!   thread's archive (T3 threads): the session is the fleet's, and a session the fleet does
//!   not show has nothing to end.
//! - `is recorded when the watch stops the run, from the branch the thread reports` and `in the
//!   watch, stops the run even when GitHub cannot list them` (`pr_left`, see above), and the
//!   cases of `building.test.ts` about the time limit, which `building` has.
//! - `does nothing for a run that is finished ...` is split: a finished run is swept
//!   (`does_nothing_for_a_run_that_is_finished_and_holds_no_workspace`).
//!
//! Runner cases ported with another outcome, because Foundry's behaviour changes it:
//!
//! - `is an error with nothing written when the archive fails and the next pass retries`: the
//!   call that fails is the end of the session (the workspace is kept, not archived).
//! - `watch skips a run whose own merged pull request closed the issue` skips as the runner's
//!   does, for `building::advance` to end; the end of a run found by the label check (a closed
//!   issue with the text unchanged) is this step's, and ends it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::ids::WorkspaceId;
use foundry_proto::state::SessionState;

use super::feedback;
use super::gating;
use super::progress::{
    Live, Seen, is_lost, kept_workspace, live_workspaces, pending_relaunch, read_progress,
    step_text, text_stop, watched_text_stop,
};
use super::stuck::StuckCode;
use super::{
    Closing, MergeAnswer, Progress, RunContext, RunError, Stop, StuckEnd, TextAnswer, abandon,
    closed_issue, closed_issue_live, end_own_merge, end_run, finish_decision, finish_reason,
    go_stuck, issue_detail, machine_gone, moved_on_by_closing, progress_from, recorded_code,
    recorded_decision, session_id, without_session, workspace_id,
};
use crate::factory::github::{
    IssueDetail, MergeState, Mergeable, PullRequest, PullSummary, TrackerError,
};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Cause, CauseStep, Event, names};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::messages::STOPPED_BY_HAND;
use crate::factory::worker::Target;
use crate::factory::worker::{Guard, WorkerError};
use crate::workspaces::{Checks, Review};

/// How long a `pr-open` run's pull request, read open, is not read again: a pull request can
/// merge or close without moving its issue's `updatedAt`.
pub const PR_EVERY: Duration = Duration::from_secs(5 * 60);

pub const PR_WAITING_EVERY: Duration = Duration::from_secs(60);
pub const PR_UNKNOWN_EVERY: Duration = Duration::from_secs(10);

const NEW_COMMITS: &str = "New commits since the gate passed";
const IS_DRAFT: &str = "The pull request is a draft";
const BEHIND_BASE: &str = "Behind its base branch";
const CHECKS_RUNNING: &str = "Checks still running";
const CHECKS_FAILING: &str = "Checks failing";
const CHANGES_ASKED: &str = "A reviewer asked for changes";
const NEEDS_REVIEW: &str = "Needs a review";
const BRANCH_RULES: &str = "Blocked by the branch's rules on GitHub";
const WORKING_OUT: &str = "GitHub is working out whether it can merge";

/// What [`request`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopOutcome {
    Recorded,
    AlreadyRequested,
    NotBuilding,
    Finished,
}

/// A stop asked for by hand, with the progress it was decided from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopRequest {
    pub outcome: StopOutcome,
    pub seen: Seen,
}

/// Records a stop by hand for `run`, as the runner's `requestStop` does, with the progress the
/// decision was made from. The state is checked before a stop already on record (as the
/// runner's `leaveStopRequest` does), so a stale line of a run that left `building` is refused
/// as not building and never answered "already". The lease is checked only before the one
/// write.
pub fn request(ledger: &Ledger, guard: &dyn Guard, run: &RunId) -> Result<StopRequest, RunError> {
    let events = ledger.read(run)?;
    if events.is_empty() {
        return Err(RunError::Invalid(format!("run {run} has no ledger")));
    }
    let seen = read_progress(&events);
    let outcome = if seen.finished {
        StopOutcome::Finished
    } else if seen.state != Some(State::Building) {
        StopOutcome::NotBuilding
    } else if seen.stop_requested {
        StopOutcome::AlreadyRequested
    } else {
        guard.check()?;
        ledger.write(
            run,
            &Event::StopRequested {
                by: "operator".into(),
            },
            &Cause::new(CauseStep::Operator, "stop-requested"),
        )?;
        StopOutcome::Recorded
    };
    Ok(StopRequest { outcome, seen })
}

/// Why a stop by hand is refused for a run that is not building, in the words of the runner's
/// `stop-run.sh`: `seen` is the run's progress, and the tail says how the run ends instead.
pub fn not_building_message(id: &str, seen: &Seen) -> String {
    let why = if seen.finished {
        "it is finished".to_owned()
    } else {
        match seen.state {
            None => "it has no state yet".to_owned(),
            Some(state) => format!("its state is {}", state.name()),
        }
    };
    let tail = if seen.finished {
        ""
    } else {
        match seen.state {
            None | Some(State::Triage | State::NeedsInfo) => " To end it, close its issue.",
            Some(State::PrOpen) => " It ends when its pull request is merged or closed.",
            Some(_) => "",
        }
    };
    format!("run {id} is not building: {why}. Only a building run is stopped this way.{tail}")
}

/// What `control.ts`'s `stopRun` says of a stop it left.
pub fn requested_message(id: &str) -> String {
    format!("stop requested: {id}; the issue goes to factory:stuck on the next pass")
}

/// What `stopRun` says of a stop already on record.
pub fn already_requested_message(id: &str) -> String {
    format!("stop already requested: {id}; the issue goes to factory:stuck on the next pass")
}

/// What a route answers to a stop: `control.ts`'s `stopped` (with `already`) and `refused`. The
/// caller wakes the loop when the stop is new.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopAnswer {
    Stopped { already: bool, message: String },
    Refused { message: String },
}

impl StopRequest {
    /// The answer for run `id`, in the words of `control.ts`.
    pub fn answer(&self, id: &str) -> StopAnswer {
        match self.outcome {
            StopOutcome::Recorded => StopAnswer::Stopped {
                already: false,
                message: requested_message(id),
            },
            StopOutcome::AlreadyRequested => StopAnswer::Stopped {
                already: true,
                message: already_requested_message(id),
            },
            StopOutcome::NotBuilding | StopOutcome::Finished => StopAnswer::Refused {
                message: not_building_message(id, &self.seen),
            },
        }
    }
}

/// What one pass of [`advance`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopStep {
    /// The run went stuck as stopped by hand; `reason` is what the ledger records.
    Stuck { reason: String },
    /// A person closed the issue: the run is ended.
    Abandoned,
    /// The run's own merged pull request closed its issue: the run is ended.
    Ended,
    /// The gate holds the run, and its own step carries out the stop.
    GateHolds,
    /// Not this step's run: nothing was written.
    Skipped { why: &'static str },
}

/// One pass over a run a stop was asked for: see the module's words.
pub fn advance(ctx: &RunContext<'_>, run: &RunId) -> Result<StopStep, RunError> {
    if !run.repo().eq_ignore_ascii_case(ctx.repo()) {
        return Ok(StopStep::Skipped { why: "other-repo" });
    }
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(StopStep::Skipped { why: "finished" });
    }
    if !seen.stop_requested {
        return Ok(StopStep::Skipped {
            why: "no-stop-requested",
        });
    }
    // A line that is there for a run past `building` is stale: the gate passed, and the stop is
    // dropped. A stuck path begun is carried out, whoever began it: `building` skips this run.
    let running = matches!(seen.state, Some(State::Building | State::Stuck));
    if !running {
        return Ok(StopStep::Skipped {
            why: "not-building",
        });
    }
    let mut at = progress_from(run, CauseStep::Advance, &seen, State::Building);
    if begun(&seen) {
        forget_unreachable_session(ctx, run, &events, &mut at);
        let (reason, end) = finish_begun(ctx, run, &seen, &mut at)?;
        return Ok(stop_step(end, StopStep::Stuck { reason }));
    }
    if seen.state != Some(State::Building) {
        return Ok(StopStep::Skipped {
            why: "not-building",
        });
    }
    // The gate decides first, as the runner's `work_runs` leaves the run to it: its own step
    // sticks the run, and a stop asked for while it ran is dropped once it passed.
    if gating::gate_running(&events) || seen.pass.is_some() {
        return Ok(StopStep::GateHolds);
    }
    // A closed issue is a person's move, or the run's own merge, before the stop is carried out:
    // read live, since the stop must not rest on the snapshot.
    let closing = closed_issue_live(ctx, run, &seen)?;
    let unreachable = session_unreachable(ctx, run, &events, &at);
    let bare;
    let session_seen = if unreachable {
        bare = without_session(&seen);
        &bare
    } else {
        &seen
    };
    match closing {
        Closing::PersonsMove => {
            abandon(ctx, run, session_seen, CauseStep::Advance)?;
            return Ok(StopStep::Abandoned);
        }
        Closing::OwnMerge(pull) => {
            end_own_merge(ctx, run, session_seen, CauseStep::Advance, &pull)?;
            return Ok(StopStep::Ended);
        }
        Closing::Open => {}
    }
    if unreachable {
        at.worktree = None;
    }
    let end = go_stuck(
        ctx,
        run.issue(),
        &mut at,
        StuckCode::StopRequested,
        Stop::new(STOPPED_BY_HAND),
        None,
    )?;
    Ok(stop_step(
        end,
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into(),
        },
    ))
}

/// The step of a run [`go_stuck`] ended as `end`: `stuck` when it went stuck, else the step of
/// the end it found instead (a person closed the issue, or the run's own merge did).
fn stop_step(end: StuckEnd, stuck: StopStep) -> StopStep {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => StopStep::Abandoned,
        StuckEnd::Ended => StopStep::Ended,
    }
}

/// The step of a run [`go_stuck`] ended as `end`: `stuck` when it went stuck, else the step of
/// the end it found instead (a person closed the issue, or the run's own merge did).
fn reconcile_step(end: StuckEnd, stuck: ReconcileStep) -> ReconcileStep {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => ReconcileStep::Abandoned,
        StuckEnd::Ended => ReconcileStep::Ended,
    }
}

/// A stuck decision is on record and the run is not finished.
fn begun(seen: &Seen) -> bool {
    seen.stuck.is_some() || seen.stuck_stop.is_some()
}

/// Carries out the stuck path the ledger shows begun, with the words it recorded, and answers
/// the reason it records, with how the run ended (a closed issue ends it as abandoned or merged
/// instead). The session's text is not in the decision and is not quoted again.
fn finish_begun(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    at: &mut Progress,
) -> Result<(String, StuckEnd), RunError> {
    let issue = run.issue();
    if let Some(decision) = recorded_decision(run, seen)? {
        return finish_decision(ctx, issue, at, decision, seen.stuck_detail.clone(), None);
    }
    let Some(reason) = &seen.stuck else {
        return Err(RunError::Invalid(format!("run {run} has no stuck path")));
    };
    let end = finish_reason(ctx, issue, at, reason)?;
    Ok((reason.clone(), end))
}

/// Whether the machine of the workspace the run's session is in has been unreachable for as
/// long as its machine's workspaces are given up on: nothing is asked of it, and it ends its
/// own factory sessions when it is heard from again.
fn session_unreachable(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    at: &Progress,
) -> bool {
    let Some(id) = at
        .worktree
        .as_deref()
        .and_then(|worktree| workspace_id(worktree).ok())
    else {
        return false;
    };
    live_workspaces(ctx, run, events)
        .iter()
        .any(|live| live.id == id && live.gone(ctx))
}

/// Stops the stuck path asking a machine that is given up on to end the session.
fn forget_unreachable_session(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    at: &mut Progress,
) {
    if session_unreachable(ctx, run, events, at) {
        at.worktree = None;
    }
}

/// The public reason of a run a person took `factory:building` off.
pub const LABEL_REMOVED: &str = "a person removed factory:building from the issue";

/// The public reason of a run a person assigned someone else on.
pub const ASSIGNEE_CHANGED: &str = "a person assigned someone else to the issue";

/// What one pass of [`reconcile`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconcileStep {
    /// Nothing to do, nothing written.
    Unchanged,
    /// Not a run this step judges: nothing written.
    Skipped { why: &'static str },
    /// The run went stuck; `reason` is the public reason.
    Stopped { reason: String },
    /// The run's pull request was merged or closed, or its own merge closed its issue.
    Ended,
    /// A person closed the issue.
    Abandoned,
    /// Workspaces of a finished run were archived by force.
    Archived { workspaces: Vec<WorkspaceId> },
    /// A machine does not answer yet: nothing is finished, and the next pass asks again.
    Waiting { workspaces: Vec<WorkspaceId> },
}

/// The codes `feedback` also begins, for the same text checks, while it sets a round up.
const SHARED_CODES: [StuckCode; 3] = [
    StuckCode::TextChangedDuringBuild,
    StuckCode::EditsUnverifiable,
    StuckCode::ApprovalUnconfirmed,
];
const OWN_CODES: [StuckCode; 5] = [
    StuckCode::TextChangedDuringBuild,
    StuckCode::EditsUnverifiable,
    StuckCode::ApprovalUnconfirmed,
    StuckCode::LabelRemoved,
    StuckCode::AssigneeChanged,
];

/// What a person's move and the end of a run mean for it: see the module's words.
pub fn reconcile(ctx: &RunContext<'_>, run: &RunId) -> Result<ReconcileStep, RunError> {
    if !run.repo().eq_ignore_ascii_case(ctx.repo()) {
        return Ok(ReconcileStep::Skipped { why: "other-repo" });
    }
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return sweep(ctx, run, &events, &seen);
    }
    if begun(&seen) {
        // A stuck path begun is its owner's to finish: this step's own is finished here.
        let code = recorded_code(&seen);
        let own = code.as_ref().is_some_and(|code| OWN_CODES.contains(code));
        // While a feedback round is decided and not launched, the stuck path of the codes
        // `feedback` shares is its own: it finishes it from the round's workspace.
        let shared = code
            .as_ref()
            .is_some_and(|code| SHARED_CODES.contains(code));
        if shared && feedback::round_pending(&events) {
            return Ok(ReconcileStep::Skipped { why: "relaunching" });
        }
        if own && matches!(seen.state, Some(State::Building | State::Stuck)) {
            let mut at = progress_from(run, CauseStep::Watch, &seen, State::Building);
            forget_unreachable_session(ctx, run, &events, &mut at);
            let (reason, end) = finish_begun(ctx, run, &seen, &mut at)?;
            return Ok(reconcile_step(end, ReconcileStep::Stopped { reason }));
        }
        return Ok(ReconcileStep::Skipped {
            why: "not-building",
        });
    }
    match seen.state {
        Some(State::PrOpen) => pr_open(ctx, run, &events, &seen),
        Some(State::Building) => {
            ctx.reads().forget_pull_request(run);
            building(ctx, run, &events, &seen)
        }
        _ => Ok(ReconcileStep::Skipped {
            why: "not-building",
        }),
    }
}

/// What a `pr-open` run's pull request and issue say: a pull request that is merged, closed or
/// gone ends it, and so does a closed issue. The label, the assignee and the text are not
/// judged: the gate passed, and a person's work on the pull request is feedback.
fn pr_open(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<ReconcileStep, RunError> {
    let Some(last) = &seen.last_pr else {
        return Ok(ReconcileStep::Skipped {
            why: "no-pull-request",
        });
    };
    let now = ctx.clock.now();
    // With a snapshot, a pull request read open is read again once its interval has passed. In
    // between, only the issue is asked about, by the snapshot (a live read when it has left
    // it): an open one leaves the run as it is, and a closed one has the pull request read at
    // once, since its merge may be what closed it.
    let kept = ctx.snapshot.is_some() && ctx.reads().pull_request_holds(run, now);
    let closed = if kept {
        let closed = issue_detail(ctx, run.issue())?.read().closed;
        if !closed {
            return Ok(ReconcileStep::Unchanged);
        }
        Some(closed)
    } else {
        None
    };
    let pull = ctx.tracker()?.pull_request(ctx.repo(), last.pr)?;
    let Some(open) = pull.as_ref().filter(|pull| pull.open) else {
        if let Wound::Waiting(workspaces) = wind_up(
            ctx,
            run,
            events,
            seen,
            CauseStep::Watch,
            NoRecord::CountEnded,
        )? {
            return Ok(ReconcileStep::Waiting { workspaces });
        }
        let bare = without_session(seen);
        let at = progress_from(run, CauseStep::Watch, &bare, State::PrOpen);
        end_run(ctx, &at, &last.url, pull.as_ref(), CauseStep::Watch)?;
        ctx.reads().forget_all_pull_requests();
        return Ok(ReconcileStep::Ended);
    };
    let gated = seen.pass.as_ref().map(|pass| pass.sha.as_str());
    let before = ctx.reads().merge_answer(run);
    let merge = merge_answer(open, gated, before, || {
        ctx.tracker()?
            .pull_request_summary(ctx.repo(), last.pr)
            .map_err(RunError::from)
    });
    ctx.reads().keep_pull_request(run, now, merge);
    let closed = match closed {
        Some(closed) => closed,
        None => issue_detail(ctx, run.issue())?.read().closed,
    };
    if closed {
        return abandoned(ctx, run, events, seen);
    }
    Ok(ReconcileStep::Unchanged)
}

fn holds_gated(pull: &PullRequest, gated: Option<&str>) -> bool {
    gated.is_some_and(|sha| sha.eq_ignore_ascii_case(&pull.head_sha))
}

pub(super) fn conflicts_unasked(pull: &PullRequest, gated: Option<&str>) -> bool {
    pull.mergeable == Mergeable::Conflicting && !pull.is_draft && holds_gated(pull, gated)
}

fn merge_answer(
    pull: &PullRequest,
    gated: Option<&str>,
    before: Option<MergeAnswer>,
    summary: impl FnOnce() -> Result<PullSummary, RunError>,
) -> MergeAnswer {
    let answer = |blocked| MergeAnswer {
        conflicting: false,
        auto_resolve: false,
        blocked,
        again_after: PR_EVERY,
    };
    if pull.mergeable == Mergeable::Conflicting {
        return MergeAnswer {
            conflicting: true,
            auto_resolve: conflicts_unasked(pull, gated),
            ..answer(None)
        };
    }
    if !holds_gated(pull, gated) {
        return answer(Some(NEW_COMMITS));
    }
    if pull.is_draft {
        return answer(Some(IS_DRAFT));
    }
    let answer = |blocked| MergeAnswer {
        again_after: if pull.mergeable == Mergeable::Unknown {
            PR_UNKNOWN_EVERY
        } else {
            PR_EVERY
        },
        ..answer(blocked)
    };
    match pull.merge_state {
        MergeState::Behind => answer(Some(BEHIND_BASE)),
        MergeState::Blocked => match summary() {
            Ok(summary) if summary.checks_running => MergeAnswer {
                again_after: PR_WAITING_EVERY,
                ..answer(Some(CHECKS_RUNNING))
            },
            Ok(summary) => answer(Some(match (summary.pr.checks, summary.pr.review) {
                (Checks::Failing, _) => CHECKS_FAILING,
                (_, Review::ChangesRequested) => CHANGES_ASKED,
                (_, Review::Required) => NEEDS_REVIEW,
                _ => BRANCH_RULES,
            })),
            Err(error) => {
                tracing::debug!(pull = pull.number, %error, "could not read why a pull request is blocked");
                answer(Some(BRANCH_RULES))
            }
        },
        MergeState::Unknown => {
            let conflicting = pull.mergeable == Mergeable::Unknown
                && before.is_some_and(|before| before.conflicting);
            let kept = before.filter(|before| {
                before.conflicting == conflicting
                    && !matches!(before.blocked, Some(NEW_COMMITS | IS_DRAFT))
            });
            MergeAnswer {
                conflicting,
                auto_resolve: conflicting && before.is_some_and(|before| before.auto_resolve),
                blocked: kept.map_or(Some(WORKING_OUT), |before| before.blocked),
                again_after: PR_UNKNOWN_EVERY,
            }
        }
        MergeState::Clean
        | MergeState::Dirty
        | MergeState::Draft
        | MergeState::HasHooks
        | MergeState::Unstable => answer(None),
    }
}

/// The runner's `watch` for a building run, and what a person's label or assignee means.
fn building(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<ReconcileStep, RunError> {
    let skipped = |why| Ok(ReconcileStep::Skipped { why });
    if seen
        .interruption
        .as_ref()
        .is_some_and(|interruption| interruption.relaunch || !interruption.sent)
        || pending_relaunch(seen).is_some()
        || feedback::round_pending(events)
    {
        return skipped("relaunching");
    }
    if seen.thread_id.is_none() {
        return skipped("no-session");
    }
    if seen.stop_requested || seen.questions_posted {
        return skipped("not-building");
    }
    // The gate has the run: nothing else is done for it, and its own step decides.
    if gating::gate_running(events) {
        return skipped("gate-running");
    }
    // The gate checks the text itself before it records a pass, and after one the session is done.
    if seen.pass.is_some() {
        return skipped("gate-passed");
    }
    if let Some((code, reason)) = watched_text_stop(ctx, run, seen)? {
        // Only a run that has reported a pull request can have been closed by its own merge: no
        // read for any other, and a live one for it, since the stop must not rest on the
        // snapshot. `advance` ends that run; a closed issue otherwise changes nothing here.
        if !seen.opened.is_empty()
            && let Closing::OwnMerge(_) = closed_issue_live(ctx, run, seen)?
        {
            return skipped("pr-merged");
        }
        return stuck(ctx, run, events, seen, code, reason);
    }
    let (closing, detail) = closed_issue(ctx, run, seen)?;
    if let Some(step) = closed_step(ctx, run, events, seen, closing)? {
        return Ok(step);
    }
    let Some(issue) = detail else {
        return Err(RunError::Invalid(format!("run {run}'s issue was not read")));
    };
    // A move of the factory's own, begun and not finished, is not a person's.
    if !committed(seen) || persons_move(ctx, issue.read()).is_none() {
        return Ok(ReconcileStep::Unchanged);
    }
    // A person's move is judged on a live read: the snapshot's search can trail a write, the
    // factory's own move to `factory:building` among them. One read live already is that read.
    let snapped = issue.snapped();
    let detail = issue.live(ctx)?;
    if snapped {
        let closing = moved_on_by_closing(ctx, seen, detail.closed)?;
        if let Some(step) = closed_step(ctx, run, events, seen, closing)? {
            return Ok(step);
        }
    }
    match persons_move(ctx, &detail) {
        Some((code, reason)) => stuck(ctx, run, events, seen, code, reason),
        None => Ok(ReconcileStep::Unchanged),
    }
}

/// What a closed issue does to a building run: a person's close abandons it, and its own
/// merge ends it. `None` for an open issue.
fn closed_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    closing: Closing,
) -> Result<Option<ReconcileStep>, RunError> {
    match closing {
        Closing::PersonsMove => abandoned(ctx, run, events, seen).map(Some),
        Closing::OwnMerge(pull) => {
            if let Wound::Waiting(workspaces) = wind_up(
                ctx,
                run,
                events,
                seen,
                CauseStep::Watch,
                NoRecord::CountEnded,
            )? {
                return Ok(Some(ReconcileStep::Waiting { workspaces }));
            }
            end_own_merge(ctx, run, &without_session(seen), CauseStep::Watch, &pull)?;
            Ok(Some(ReconcileStep::Ended))
        }
        Closing::Open => Ok(None),
    }
}

/// The stuck path a person's move on a building run's open issue sends it down, as its code
/// and reason: `factory:building` removed, or someone other than the login assigned.
fn persons_move(ctx: &RunContext<'_>, detail: &IssueDetail) -> Option<(StuckCode, &'static str)> {
    if !detail
        .labels
        .iter()
        .any(|label| label == State::Building.label())
    {
        return Some((StuckCode::LabelRemoved, LABEL_REMOVED));
    }
    if detail
        .assignees
        .iter()
        .any(|assignee| !ctx.project.identity().is_own_login(assignee))
    {
        return Some((StuckCode::AssigneeChanged, ASSIGNEE_CHANGED));
    }
    None
}

pub(super) fn standing_cause(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<TextAnswer, RunError> {
    let text = text_stop(ctx, run.issue(), seen)?;
    if text.is_some() {
        return Ok(text);
    }
    let detail = issue_detail(ctx, run.issue())?.live(ctx)?;
    Ok(persons_move(ctx, &detail))
}

/// Whether no transition of the factory's own is in flight for a building run: no questions
/// begun, no approval being withdrawn, no re-gate, no relaunch decided and not launched (one
/// whose session is recorded is over: the run is building and a person's move counts again),
/// and no stuck comment begun.
fn committed(seen: &Seen) -> bool {
    seen.questions_commenting.is_none()
        && !seen.withdrawn
        && !seen.regating
        && pending_relaunch(seen).is_none()
        && seen.stuck_commenting.is_none()
}

/// The run goes stuck with `reason`, its session ended and its workspace kept.
fn stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    code: StuckCode,
    reason: &str,
) -> Result<ReconcileStep, RunError> {
    let mut at = progress_from(run, CauseStep::Watch, seen, State::Building);
    forget_unreachable_session(ctx, run, events, &mut at);
    Ok(reconcile_step(
        go_stuck(ctx, run.issue(), &mut at, code, Stop::new(reason), None)?,
        ReconcileStep::Stopped {
            reason: reason.into(),
        },
    ))
}

/// A person closed the issue: the run's workspaces are wound up, then the run is ended.
fn abandoned(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<ReconcileStep, RunError> {
    if let Wound::Waiting(workspaces) = wind_up(
        ctx,
        run,
        events,
        seen,
        CauseStep::Watch,
        NoRecord::CountEnded,
    )? {
        return Ok(ReconcileStep::Waiting { workspaces });
    }
    abandon(ctx, run, &without_session(seen), CauseStep::Watch)?;
    Ok(ReconcileStep::Abandoned)
}

/// What winding up the workspaces of a run that ends came to.
pub(super) enum Wound {
    /// Every workspace is archived or left, and the session is ended.
    Done,
    /// A machine did not answer: asked again next pass, nothing finished.
    Waiting(Vec<WorkspaceId>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoRecord {
    CountEnded,
    AskItsMachine,
}

/// What the ledger records of a run's winding up.
#[derive(Default)]
struct Recorded {
    session_ended: bool,
    end_refused: BTreeMap<String, u64>,
    /// The workspaces whose archive was about to be asked for.
    archiving: BTreeSet<String>,
    /// The workspaces archived or left.
    done: BTreeSet<String>,
}

impl Recorded {
    fn read(events: &[RunEvent]) -> Self {
        let mut recorded = Self::default();
        for event in events {
            if event.event == names::SESSION_LAUNCHED {
                recorded.session_ended = false;
                recorded.end_refused.clear();
            }
            let Some(step) = step_text(event) else {
                continue;
            };
            match Step::parse(&step) {
                Step::ReconcileSessionEnded => recorded.session_ended = true,
                Step::LaunchSending | Step::LaunchSendingResumed { .. } => {
                    recorded.session_ended = false;
                    recorded.end_refused.clear();
                }
                Step::ReconcileEndRefused { workspace } => {
                    recorded.end_refused.entry(workspace).or_insert(event.ms);
                }
                Step::ReconcileArchiving { workspace } => {
                    recorded.archiving.insert(workspace);
                }
                Step::ReconcileArchived { workspace } | Step::ReconcileLeft { workspace, .. } => {
                    recorded.done.insert(workspace);
                }
                _ => {}
            }
        }
        recorded
    }
}

/// The run's session ended, then every workspace of it the fleet shows archived by force, each
/// recorded before it is asked and each once. A machine gone is left with no call, one that does
/// not answer is waited for, and an end the router refuses for want of the workspace's record
/// counts done UNREACHABLE_FOR after its `reconcile-end-refused`. A failed call is an error.
pub(super) fn wind_up(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    step: CauseStep,
    no_record: NoRecord,
) -> Result<Wound, RunError> {
    ctx.held()?;
    let live = live_workspaces(ctx, run, events);
    let recorded = Recorded::read(events);
    if !recorded.session_ended {
        let at = progress_from(run, step, seen, State::Triage);
        let session = at.thread_id.is_some() || at.launch_sent;
        if let (true, Some(id)) = (session, own_workspace_id(&at)) {
            let asked = match own_workspace(&at, &live) {
                Some(own) => end_sessions_in(ctx, own)?,
                None => end_unlisted(ctx, run, id, &at, (&recorded, step), no_record)?,
            };
            if asked != EndAsked::Done {
                return Ok(Wound::Waiting(vec![id]));
            }
        }
        ctx.write_step(
            run,
            &Step::ReconcileSessionEnded,
            &Cause::new(step, "reconcile-session-ended"),
        )?;
    }
    let mut waiting = Vec::new();
    for workspace in &live {
        if archive_one(ctx, run, workspace, Some((&recorded, step)))? == Archived::Waiting {
            waiting.push(workspace.id);
        }
    }
    Ok(if waiting.is_empty() {
        Wound::Done
    } else {
        Wound::Waiting(waiting)
    })
}

/// What asking for a workspace's archive came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Archived {
    Done,
    Left,
    Waiting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndAsked {
    Done,
    Waiting,
    Unrouted,
}

fn own_workspace_id(at: &Progress) -> Option<WorkspaceId> {
    at.worktree
        .as_deref()
        .and_then(|worktree| workspace_id(worktree).ok())
}

fn own_workspace<'a>(at: &Progress, live: &'a [Live]) -> Option<&'a Live> {
    own_workspace_id(at).and_then(|id| live.iter().find(|live| live.id == id))
}

fn end_sessions_in(ctx: &RunContext<'_>, live: &Live) -> Result<EndAsked, RunError> {
    if live.gone(ctx) {
        return Ok(EndAsked::Done);
    }
    ask_end_sessions(ctx, live.id)
}

fn end_unlisted(
    ctx: &RunContext<'_>,
    run: &RunId,
    id: WorkspaceId,
    at: &Progress,
    (recorded, step): (&Recorded, CauseStep),
    no_record: NoRecord,
) -> Result<EndAsked, RunError> {
    let machine = at.machine.as_deref();
    let gone = match ctx.view.session_of(id) {
        Some(session) => session.body.state.is_ended() || machine_gone(ctx, id, machine),
        None => match no_record {
            NoRecord::CountEnded => true,
            NoRecord::AskItsMachine => {
                ctx.view.archived(id)
                    || Target::claimed_host(machine).is_some()
                    || machine_gone(ctx, id, machine)
            }
        },
    };
    if gone {
        return Ok(EndAsked::Done);
    }
    let asked = ask_end_sessions(ctx, id)?;
    if asked != EndAsked::Unrouted {
        return Ok(asked);
    }
    let workspace = id.0.to_string();
    let Some(&first) = recorded.end_refused.get(&workspace) else {
        ctx.write_step(
            run,
            &Step::ReconcileEndRefused { workspace },
            &Cause::new(step, "reconcile-end-refused"),
        )?;
        return Ok(EndAsked::Waiting);
    };
    let refused_for = Duration::from_millis(ctx.ledger.now_ms().saturating_sub(first));
    Ok(if is_lost(refused_for) {
        EndAsked::Done
    } else {
        EndAsked::Waiting
    })
}

fn ask_end_sessions(ctx: &RunContext<'_>, id: WorkspaceId) -> Result<EndAsked, RunError> {
    match ctx.end_sessions(id) {
        Ok(()) => Ok(EndAsked::Done),
        Err(RunError::Worker(WorkerError::Gone(_))) => Ok(EndAsked::Done),
        Err(RunError::Worker(WorkerError::NotRouted(_))) => Ok(EndAsked::Unrouted),
        Err(RunError::Worker(WorkerError::Unreachable(_))) => Ok(EndAsked::Waiting),
        Err(error) => Err(error),
    }
}

/// One workspace archived by force. With `log` (a run not finished) the intent is recorded
/// before the call and the answer after, and one already answered is not asked again; without
/// it (a finished run's ledger takes no line) the call is asked while the fleet shows the
/// workspace, and a workspace the worker no longer knows counts as archived.
fn archive_one(
    ctx: &RunContext<'_>,
    run: &RunId,
    live: &Live,
    log: Option<(&Recorded, CauseStep)>,
) -> Result<Archived, RunError> {
    let id = live.id.0.to_string();
    if log.is_some_and(|(recorded, _)| recorded.done.contains(&id)) {
        return Ok(Archived::Done);
    }
    if live.gone(ctx) {
        if let Some((_, step)) = log {
            let left = Step::ReconcileLeft {
                workspace: id,
                why: "its machine is gone".into(),
            };
            ctx.write_step(run, &left, &Cause::new(step, "reconcile-left"))?;
        }
        return Ok(Archived::Left);
    }
    if let Some((recorded, step)) = log
        && !recorded.archiving.contains(&id)
    {
        let archiving = Step::ReconcileArchiving {
            workspace: id.clone(),
        };
        ctx.write_step(run, &archiving, &Cause::new(step, "reconcile-archiving"))?;
    }
    match ctx.archive(live.id) {
        Ok(()) | Err(RunError::Worker(WorkerError::Gone(_))) => {}
        Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
            return Ok(Archived::Waiting);
        }
        Err(error) => return Err(error),
    }
    if let Some((_, step)) = log {
        let archived = Step::ReconcileArchived { workspace: id };
        ctx.write_step(run, &archived, &Cause::new(step, "reconcile-archived"))?;
    }
    Ok(Archived::Done)
}

/// How long a stuck run's workspace on a host is kept after the stop, at most (P2c, V7): a
/// stopped Vims workspace keeps its files, and Foundry's own rule removes it after 14 days.
pub const HOST_KEPT_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Whether a finished run claimed at a host has kept its workspaces for [`HOST_KEPT_FOR`] since
/// its `finished` event, on the wall clock events are stamped with: the time is the run's own,
/// so a new lease holder counts from the same stop. A run claimed on the fleet keeps its
/// workspaces while its issue is stuck, however long, whatever host the project has since.
fn kept_long_enough(ctx: &RunContext<'_>, events: &[RunEvent], seen: &Seen) -> bool {
    if Target::claimed_host(seen.machine.as_deref()).is_none() {
        return false;
    }
    let Some(stopped) = events.iter().rev().find(|e| e.event == names::FINISHED) else {
        return false;
    };
    let kept = u64::try_from(HOST_KEPT_FOR.as_millis()).unwrap_or(u64::MAX);
    ctx.ledger.now_ms() >= stopped.ms.saturating_add(kept)
}

/// The workspaces of a run that is finished: a run that did not go stuck has none to keep, and
/// a stuck run's are kept until its issue leaves `factory:stuck`, or is closed or gone, or, for
/// a run claimed at a host, until [`HOST_KEPT_FOR`] after the stop. The
/// ledger of a finished run takes no line, so nothing is recorded: the fleet no longer showing
/// a workspace is what says it was archived, and a call asked twice before it does is answered
/// "not a live workspace".
fn sweep(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
) -> Result<ReconcileStep, RunError> {
    let live = live_workspaces(ctx, run, events);
    if live.is_empty() || a_later_attempt_holds(ctx, run, &live)? {
        return Ok(ReconcileStep::Unchanged);
    }
    if (seen.state == Some(State::Stuck) || begun(seen)) && !kept_long_enough(ctx, events, seen) {
        match ctx.tracker()?.issue(ctx.repo(), run.issue()) {
            Ok(detail)
                if !detail.closed
                    && detail
                        .labels
                        .iter()
                        .any(|label| label == State::Stuck.label()) =>
            {
                return end_kept_session(ctx, run, &live, seen);
            }
            Ok(_) | Err(TrackerError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let (mut archived, mut waiting) = (Vec::new(), Vec::new());
    for workspace in &live {
        match archive_one(ctx, run, workspace, None)? {
            Archived::Done => archived.push(workspace.id),
            Archived::Left => {}
            Archived::Waiting => waiting.push(workspace.id),
        }
    }
    Ok(if !waiting.is_empty() {
        ReconcileStep::Waiting {
            workspaces: waiting,
        }
    } else if archived.is_empty() {
        ReconcileStep::Unchanged
    } else {
        ReconcileStep::Archived {
            workspaces: archived,
        }
    })
}

fn a_later_attempt_holds(
    ctx: &RunContext<'_>,
    run: &RunId,
    live: &[Live],
) -> Result<bool, RunError> {
    if ctx.ledger.resume_starting(run)? {
        return Ok(true);
    }
    let next = ctx.ledger.next_attempt(run.repo(), run.issue())?;
    for attempt in run.attempt().saturating_add(1)..next {
        let later = RunId::new(run.repo(), run.issue(), attempt).map_err(RunError::Invalid)?;
        let seen = read_progress(&ctx.ledger.read(&later)?);
        if kept_workspace(&later, &seen).is_some_and(|kept| live.iter().any(|w| w.id == kept))
            && (!seen.finished || ctx.ledger.resume_starting(&later)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn end_kept_session(
    ctx: &RunContext<'_>,
    run: &RunId,
    live: &[Live],
    seen: &Seen,
) -> Result<ReconcileStep, RunError> {
    if Target::claimed_host(seen.machine.as_deref()).is_some() {
        return Ok(ReconcileStep::Unchanged);
    }
    let at = progress_from(run, CauseStep::Watch, seen, State::Stuck);
    if at.thread_id.is_none() && !at.launch_sent {
        return Ok(ReconcileStep::Unchanged);
    }
    let Some(workspace) = own_workspace(&at, live) else {
        return Ok(ReconcileStep::Unchanged);
    };
    let session = match at.thread_id.as_deref() {
        Some(text) => session_id(text).ok(),
        None => ctx
            .view
            .session_of(workspace.id)
            .map(|session| session.body.id)
            .filter(|id| ctx.view.session_turn(*id).is_some()),
    };
    let running = session
        .and_then(|id| ctx.view.session_state(id))
        .is_some_and(|state| !state.is_ended() && state != SessionState::Unreachable);
    if !running {
        return Ok(ReconcileStep::Unchanged);
    }
    Ok(match end_sessions_in(ctx, workspace)? {
        EndAsked::Done => ReconcileStep::Unchanged,
        EndAsked::Waiting | EndAsked::Unrouted => ReconcileStep::Waiting {
            workspaces: vec![workspace.id],
        },
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::time::Duration;

    use foundry_proto::ids::WorkspaceId;

    use super::*;
    use crate::factory::github::FakePull;
    use crate::factory::github::fake::Op;
    use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome};
    use crate::factory::lifecycle::State;
    use crate::factory::messages::STOPPED_BY_HAND;
    use crate::factory::runs::Calls;
    use crate::factory::runs::testing::*;
    use crate::factory::worker::{Call, Lost, StoreView};

    const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
    const WS: &str = "00000000-0000-0000-0000-000000000a11";
    const BRANCH: &str = "fac/8-1";

    fn ws() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa11))
    }

    /// The fleet with the build machine online and the build workspace on it.
    fn fleet(rig: &Rig) -> StoreView {
        StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .build()
    }

    /// The build machine has been unreachable for `span`, its workspace as it left it.
    fn cut_off(rig: &Rig, span: Duration) -> StoreView {
        StoreView::builder()
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .unreachable(rig.machine, span)
            .build()
    }

    /// A run as `start` leaves it building: approved, claimed, launched, labelled and assigned.
    fn built(rig: &mut Rig, run: &RunId) {
        let machine = rig.machine.to_string();
        built_at(rig, run, &machine);
    }

    fn built_at(rig: &mut Rig, run: &RunId, claimed: &str) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.write(
            run,
            Event::Claimed {
                machine: claimed.into(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(run, State::Ready, State::Triage);
        rig.step(run, &format!("workspace-created {WS}"));
        rig.step(run, "approval-rechecked");
        rig.write(
            run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(WS.into()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            },
        );
        rig.moved(run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = fleet(rig);
    }

    fn calls(rig: &Rig) -> Vec<Call> {
        rig.worker.calls()
    }

    #[derive(Clone, Copy)]
    enum PullState {
        Open,
        Merged,
        Closed,
    }

    fn pull(state: PullState) -> crate::factory::github::PullRequest {
        let mut pull = FakePull::new(12, BRANCH, SHA).pull;
        pull.open = matches!(state, PullState::Open);
        pull.merged = matches!(state, PullState::Merged);
        pull
    }

    fn stuck_comments(rig: &Rig) -> usize {
        rig.fake
            .comments(REPO, ISSUE)
            .iter()
            .filter(|body| body.contains("could not finish this issue"))
            .count()
    }

    fn seed(rig: &Rig, run: &RunId, events: &[Event]) {
        for event in events {
            rig.write(run, event.clone());
        }
    }

    fn claimed() -> Event {
        Event::Claimed {
            machine: "mac-mini".into(),
            github_user: LOGIN.into(),
        }
    }

    fn moved(from: State, to: State) -> Event {
        Event::StateChanged { from, to }
    }

    fn building() -> Vec<Event> {
        vec![
            claimed(),
            moved(State::Ready, State::Triage),
            moved(State::Triage, State::Building),
        ]
    }

    fn finish(rig: &Rig, run: &RunId) {
        rig.ledger
            .finish(
                run,
                Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Start, "seed"),
                None,
            )
            .unwrap();
    }

    fn stop_line() -> Event {
        Event::StopRequested {
            by: "operator".into(),
        }
    }

    fn ask(rig: &Rig, run: &RunId) -> StopRequest {
        request(&rig.ledger, rig.guard.as_ref(), run).unwrap()
    }

    fn event_count(rig: &Rig, run: &RunId) -> usize {
        rig.events(run).len()
    }

    // ----- the runner's `requestStop` -----

    mod request_stop {
        use super::*;

        #[test]
        fn records_a_stop_for_a_building_run_once() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            assert_eq!(ask(&rig, &run).outcome, StopOutcome::Recorded);
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(last.event, "stop_requested");
            assert_eq!(last.data, serde_json::json!({"by": "operator"}));
            assert_eq!(
                last.cause,
                Some(serde_json::json!({"step": "operator", "reason": "stop-requested"}))
            );
            let before = event_count(&rig, &run);
            assert_eq!(ask(&rig, &run).outcome, StopOutcome::AlreadyRequested);
            assert_eq!(event_count(&rig, &run), before);
        }

        #[test]
        fn writes_nothing_to_a_run_that_finished() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            finish(&rig, &run);
            let before = event_count(&rig, &run);
            assert_eq!(ask(&rig, &run).outcome, StopOutcome::Finished);
            assert_eq!(event_count(&rig, &run), before);
        }

        #[test]
        fn writes_nothing_to_a_run_in_triage_needs_info_or_pr_open() {
            for state in [State::Triage, State::NeedsInfo, State::PrOpen] {
                let rig = Rig::on_fake();
                let run = run_id(1);
                seed(&rig, &run, &[claimed(), moved(State::Ready, state)]);
                let before = event_count(&rig, &run);
                assert_eq!(ask(&rig, &run).outcome, StopOutcome::NotBuilding, "{state}");
                assert_eq!(event_count(&rig, &run), before, "{state}");
            }
        }

        #[test]
        fn writes_nothing_to_a_run_with_no_state_yet() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &[claimed()]);
            assert_eq!(ask(&rig, &run).outcome, StopOutcome::NotBuilding);
            assert_eq!(event_count(&rig, &run), 1);
        }

        #[test]
        fn fails_for_a_run_with_no_ledger() {
            let rig = Rig::on_fake();
            let error = request(&rig.ledger, rig.guard.as_ref(), &run_id(1)).unwrap_err();
            assert!(matches!(error, RunError::Invalid(_)), "{error}");
        }

        #[test]
        fn returns_the_progress_it_read_so_a_refusal_needs_no_second_read() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            let mut events = building();
            events.push(moved(State::Building, State::PrOpen));
            seed(&rig, &run, &events);
            let asked = ask(&rig, &run);
            assert_eq!(asked.outcome, StopOutcome::NotBuilding);
            assert_eq!(asked.seen.state, Some(State::PrOpen));
            assert!(not_building_message("id", &asked.seen).contains("its state is pr-open"));
        }

        #[test]
        fn refuses_a_pr_open_run_with_a_stale_stop_line_as_not_building() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            let mut events = building();
            events.push(stop_line());
            events.push(moved(State::Building, State::PrOpen));
            seed(&rig, &run, &events);
            let asked = ask(&rig, &run);
            assert_eq!(asked.outcome, StopOutcome::NotBuilding);
            assert!(
                matches!(asked.answer("ID"), StopAnswer::Refused { message } if message.contains("its state is pr-open"))
            );
        }

        #[test]
        fn is_not_written_when_the_lease_is_lost() {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            rig.guard = Box::new(Lost);
            let before = event_count(&rig, &run);
            let error = request(&rig.ledger, rig.guard.as_ref(), &run).unwrap_err();
            assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
            assert_eq!(event_count(&rig, &run), before);
            let refused = Rig::on_fake();
            seed(&refused, &run, &[claimed()]);
            assert_eq!(
                request(&refused.ledger, &Lost, &run).unwrap().outcome,
                StopOutcome::NotBuilding
            );
        }
    }

    // ----- the runner's `notBuildingMessage` -----

    mod not_building_message {
        use super::*;

        fn message_for(events: &[Event]) -> String {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, events);
            not_building_message("ID", &rig.ctx().seen(&run).unwrap())
        }

        fn in_state(state: State) -> Vec<Event> {
            vec![claimed(), moved(State::Ready, state)]
        }

        #[test]
        fn says_a_finished_run_is_finished_with_no_way_out() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            finish(&rig, &run);
            assert_eq!(
                not_building_message("ID", &rig.ctx().seen(&run).unwrap()),
                "run ID is not building: it is finished. Only a building run is stopped this way."
            );
        }

        #[test]
        fn says_how_a_run_in_another_state_ends_instead() {
            let base = "run ID is not building: its state is";
            let tail = "Only a building run is stopped this way.";
            assert_eq!(
                message_for(&in_state(State::PrOpen)),
                format!(
                    "{base} pr-open. {tail} It ends when its pull request is merged or closed."
                )
            );
            assert_eq!(
                message_for(&in_state(State::Triage)),
                format!("{base} triage. {tail} To end it, close its issue.")
            );
            assert_eq!(
                message_for(&in_state(State::NeedsInfo)),
                format!("{base} needs-info. {tail} To end it, close its issue.")
            );
            assert_eq!(
                message_for(&in_state(State::Stuck)),
                format!("{base} stuck. {tail}")
            );
        }

        #[test]
        fn says_a_run_with_no_state_has_none_yet() {
            assert_eq!(
                message_for(&[claimed()]),
                "run ID is not building: it has no state yet. Only a building run is stopped this way. To end it, close its issue."
            );
        }
    }

    // ----- `control.ts`'s `stopRun` words -----

    mod stop_run {
        use super::*;

        #[test]
        fn leaves_a_stop_for_a_building_run_once_and_says_so() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Stopped {
                    already: false,
                    message: "stop requested: ID; the issue goes to factory:stuck on the next pass"
                        .into(),
                }
            );
            assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Stopped {
                    already: true,
                    message:
                        "stop already requested: ID; the issue goes to factory:stuck on the next pass"
                            .into(),
                }
            );
            assert_eq!(
                requested_message("X"),
                "stop requested: X; the issue goes to factory:stuck on the next pass"
            );
            assert_eq!(
                already_requested_message("X"),
                "stop already requested: X; the issue goes to factory:stuck on the next pass"
            );
        }

        #[test]
        fn refuses_a_run_waiting_on_its_pull_request_and_says_how_it_ends() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            let mut events = building();
            events.push(moved(State::Building, State::PrOpen));
            seed(&rig, &run, &events);
            let before = event_count(&rig, &run);
            assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Refused {
                    message: "run ID is not building: its state is pr-open. Only a building run is stopped this way. It ends when its pull request is merged or closed.".into(),
                }
            );
            assert_eq!(event_count(&rig, &run), before);
        }

        #[test]
        fn refuses_a_finished_run_and_a_run_in_triage_with_the_way_to_end_it() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &building());
            finish(&rig, &run);
            assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Refused {
                    message: "run ID is not building: it is finished. Only a building run is stopped this way.".into(),
                }
            );
            let triage = Rig::on_fake();
            seed(
                &triage,
                &run,
                &[claimed(), moved(State::Ready, State::Triage)],
            );
            assert!(matches!(
                ask(&triage, &run).answer("ID"),
                StopAnswer::Refused { message } if message.contains("To end it, close its issue.")
            ));
        }
    }

    // ----- a requested stop is stuck on the next pass -----

    mod advance_a_requested_stop {
        use super::*;

        fn pass(rig: &Rig, run: &RunId) -> StopStep {
            advance(&rig.ctx(), run).unwrap()
        }

        fn requested() -> (Rig, RunId) {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            built(&mut rig, &run);
            rig.write(&run, stop_line());
            (rig, run)
        }

        #[test]
        fn is_stuck_on_the_next_pass_with_its_session_ended_and_its_workspace_kept() {
            let (rig, run) = requested();
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
            assert_eq!(rig.fake.assignees(REPO, ISSUE), Vec::<String>::new());
            assert_eq!(stuck_comments(&rig), 1);
            assert!(
                rig.fake
                    .comments(REPO, ISSUE)
                    .iter()
                    .any(|c| c.contains(STOPPED_BY_HAND))
            );
            assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
            assert!(rig.finished(&run));
            let causes: Vec<_> = rig
                .events(&run)
                .into_iter()
                .skip_while(|e| e.event != "stop_requested")
                .filter(|e| ["stuck", "state_changed", "finished"].contains(&e.event.as_str()))
                .map(|e| e.cause.unwrap())
                .collect();
            assert_eq!(causes.len(), 3);
            assert!(causes.iter().all(|cause| cause
                == &serde_json::json!({"step": "advance", "reason": "stop-requested"})));
        }

        const ROUND_WS: &str = "00000000-0000-0000-0000-000000000f11";

        fn round_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xf11))
        }

        fn round_being_set_up(steps: &[String]) -> (Rig, RunId) {
            let (mut rig, run) = (Rig::on_fake(), run_id(1));
            built(&mut rig, &run);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
            );
            rig.moved(&run, State::Building, State::PrOpen);
            let decision = Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["review:11".into()],
                left: vec![],
                message: "Please rename it.".into(),
            };
            rig.write(&run, decision.clone());
            rig.moved(&run, State::PrOpen, State::Building);
            rig.write(&run, decision);
            for step in steps {
                rig.step(&run, step);
            }
            rig.write(&run, stop_line());
            rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
            rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
            let mut view = StoreView::builder().online(rig.machine);
            if steps
                .iter()
                .any(|step| step.starts_with("feedback-workspace"))
            {
                view = view.workspace(workspace_record(rig.machine, round_ws(), "fac/8-1-f1"));
            }
            rig.view = view.build();
            (rig, run)
        }

        #[test]
        fn during_a_rounds_set_up_ends_the_sessions_of_the_rounds_workspace_not_the_old_one() {
            let (rig, run) = round_being_set_up(&[
                "feedback-requested 1 fac/8-1-f1".into(),
                format!("feedback-workspace 1 {ROUND_WS}"),
                "feedback-sending 1".into(),
            ]);
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: round_ws()
                }]
            );
            assert!(rig.finished(&run));
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        }

        #[test]
        fn before_a_round_has_a_workspace_ends_nothing_and_still_goes_stuck() {
            let (rig, run) = round_being_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
            assert!(rig.finished(&run));
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        }

        const RESUME_WS: &str = "00000000-0000-0000-0000-000000000b11";

        fn resume_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xb11))
        }

        /// A building run whose session was interrupted, a resume decided (`resumes` 1), the
        /// steps of its set-up recorded, and a stop asked for. The old workspace is archived
        /// once the resume has one, and shows no more.
        fn resume_being_set_up(steps: &[String]) -> (Rig, RunId) {
            let (mut rig, run) = requested();
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: None,
                    branch: Some(BRANCH.into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            for step in steps {
                rig.step(&run, step);
            }
            if steps
                .iter()
                .any(|step| step.starts_with("resume-workspace"))
            {
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, resume_ws(), "fac/8-1-r1"))
                    .build();
            }
            (rig, run)
        }

        #[test]
        fn during_a_resumes_set_up_ends_the_sessions_of_the_resumes_workspace_not_the_old_one() {
            let (rig, run) = resume_being_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".into(),
            ]);
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: resume_ws()
                }]
            );
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_stop_after_a_resume_started_ending_its_sessions_ends_them_again() {
            let (rig, run) = resume_being_set_up(&[
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".into(),
                "resume-ending-sessions 1".into(),
            ]);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: resume_ws()
                }]
            );
        }

        /// `resume-ending-sessions <k>` alone says a start may have gone out, as
        /// `resume-sending <k>` does. A cut ledger: the factory writes it only after a
        /// `resume-sending <k>`.
        #[test]
        fn a_stop_after_a_resumes_ending_sessions_step_alone_ends_them() {
            let (rig, run) = resume_being_set_up(&[
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-ending-sessions 1".into(),
            ]);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: resume_ws()
                }]
            );
        }

        #[test]
        fn a_stop_after_a_resume_workspace_and_before_its_start_ends_nothing() {
            let (rig, run) = resume_being_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
            ]);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
            assert!(rig.finished(&run));
        }

        /// A start sent (and its sessions being ended again) on one machine is that machine's:
        /// once the resume's machine changes and the workspace made on it is shown with no start
        /// yet, a stop ends nothing.
        #[test]
        fn a_stop_after_a_new_machines_resume_workspace_and_before_its_start_ends_nothing() {
            const NEXT_MACHINE: &str = "00000000-0000-0000-0000-000000000c22";
            for moved in ["resume-machine", "resume-machine-given-up"] {
                for ended in [false, true] {
                    let mut steps = vec![
                        "resume-requested 1 fac/8-1-r1".to_owned(),
                        format!("resume-workspace 1 {RESUME_WS}"),
                        "resume-sending 1".to_owned(),
                    ];
                    if ended {
                        steps.push("resume-ending-sessions 1".into());
                    }
                    steps.extend([
                        format!("{moved} 1 {NEXT_MACHINE}"),
                        "resume-requested 1 fac/8-1-r1".into(),
                        format!("resume-workspace 1 {RESUME_WS}"),
                    ]);
                    let (rig, run) = resume_being_set_up(&steps);
                    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
                    assert!(calls(&rig).is_empty(), "{moved} {ended}: {:?}", calls(&rig));
                    assert!(rig.finished(&run));
                }
            }
        }

        #[test]
        fn a_machine_given_up_after_a_resume_workspace_is_not_the_stops_target() {
            let (rig, run) = resume_being_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".into(),
                format!("resume-machine-given-up 1 {RESUME_WS}"),
            ]);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
        }

        #[test]
        fn a_rate_limited_interruption_after_an_older_resume_does_not_aim_the_stop_at_its_workspace()
         {
            let (rig, run) = resume_being_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".into(),
            ]);
            rig.write(
                &run,
                Event::SessionRateLimited {
                    run_ordinal: 2,
                    branch: None,
                    resumes: 1,
                    model: None,
                },
            );
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
        }

        #[test]
        fn before_a_resume_has_a_workspace_a_stop_keeps_ending_the_builds_session() {
            let (rig, run) = resume_being_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
        }

        mod the_live_location {
            use super::*;

            fn stuck_comment(rig: &Rig) -> String {
                rig.fake
                    .comments(REPO, ISSUE)
                    .into_iter()
                    .find(|body| body.contains("could not finish this issue"))
                    .expect("a stuck comment")
            }

            #[test]
            fn a_stop_during_a_resumes_set_up_names_the_machine_of_the_session_it_placed() {
                let (rig, run) = resume_being_set_up(&[
                    "resume-requested 1 fac/8-1-r1".into(),
                    format!("resume-workspace 1 {RESUME_WS}"),
                ]);
                assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
                let comment = stuck_comment(&rig);
                assert!(comment.contains("Machine:"), "{comment}");
            }

            #[test]
            fn a_stop_before_a_round_has_a_workspace_names_the_machine_of_the_session_it_placed() {
                let (rig, run) = round_being_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
                assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
                let comment = stuck_comment(&rig);
                assert!(comment.contains("Machine:"), "{comment}");
            }

            #[test]
            fn a_stop_of_the_builds_session_names_its_machine_in_its_comment() {
                let (rig, run) = resume_being_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
                assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
                let comment = stuck_comment(&rig);
                assert!(comment.contains("Machine:"), "{comment}");
            }
        }

        #[test]
        fn is_never_stuck_twice() {
            let (rig, run) = requested();
            pass(&rig, &run);
            let events = rig.events(&run).len();
            let writes = rig.fake.writes().len();
            assert_eq!(pass(&rig, &run), StopStep::Skipped { why: "finished" });
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(rig.fake.writes().len(), writes);
            assert_eq!(calls(&rig).len(), 1);
        }

        #[test]
        fn cut_short_is_finished_once_from_the_ledger() {
            let (rig, run) = requested();
            rig.fake.fail(Op::CreateIssueComment, 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(
                rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("stuck-stop"))
            );
            assert!(
                rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("stuck-commenting"))
            );
            assert_eq!(stuck_comments(&rig), 0);
            assert!(!rig.finished(&run));
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert!(rig.finished(&run));
            assert_eq!(stuck_comments(&rig), 1);
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
            assert_eq!(pass(&rig, &run), StopStep::Skipped { why: "finished" });
            assert_eq!(stuck_comments(&rig), 1);
        }

        #[test]
        fn finishes_the_stuck_decision_another_step_began_with_its_words() {
            let (rig, run) = requested();
            rig.step(
                &run,
                "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"the session said it was stuck\"}}",
            );
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: "the session said it was stuck".into()
                }
            );
            assert!(rig.finished(&run));
            assert_eq!(stuck_comments(&rig), 1);
        }

        mod a_stuck_decision_replayed {
            use super::*;

            #[test]
            fn finishes_with_the_newest_detail_step_in_the_ledger_and_keeps_it_off_the_issue() {
                let (rig, run) = requested();
                rig.step(&run, "stuck-detail the private words");
                rig.step(
                    &run,
                    "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
                );
                assert_eq!(
                    pass(&rig, &run),
                    StopStep::Stuck {
                        reason: "the private words".into()
                    }
                );
                let stuck = rig
                    .events(&run)
                    .into_iter()
                    .rfind(|e| e.event == "stuck")
                    .unwrap();
                assert_eq!(stuck.data["reason"], "the private words");
                let comments = rig.fake.comments(REPO, ISSUE);
                assert!(
                    comments.iter().any(|c| c.contains("Reason: said so")),
                    "{comments:?}"
                );
                assert!(
                    comments.iter().all(|c| !c.contains("the private words")),
                    "{comments:?}"
                );
            }

            #[test]
            fn a_stuck_line_with_no_decision_is_finished_as_resumed_with_its_words_and_no_second_comment()
             {
                let (rig, run) = requested();
                rig.write(
                    &run,
                    Event::Stuck {
                        reason: "gave up".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                );
                let before = rig.events(&run).len();
                assert_eq!(
                    pass(&rig, &run),
                    StopStep::Stuck {
                        reason: "gave up".into()
                    }
                );
                assert!(rig.finished(&run));
                let finished = rig
                    .events(&run)
                    .into_iter()
                    .rfind(|e| e.event == "finished")
                    .unwrap();
                assert_eq!(
                    finished.cause.unwrap()["reason"],
                    StuckCode::StuckResumed.as_str()
                );
                assert!(
                    rig.events(&run)[before..]
                        .iter()
                        .all(|e| e.event != "stuck")
                );
                assert_eq!(stuck_comments(&rig), 0);
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert!(rig.fake.assignees(REPO, ISSUE).is_empty());
            }
        }

        #[test]
        fn a_stuck_decision_begun_on_an_issue_a_person_closed_abandons_the_run() {
            let (mut rig, run) = requested();
            rig.step(
                &run,
                "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
            );
            rig.fake.set_closed(REPO, ISSUE, true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), StopStep::Abandoned);
            assert!(rig.finished(&run));
            assert!(rig.fake.writes().is_empty());
        }

        #[test]
        fn is_left_to_gating_while_the_gate_holds_the_run() {
            let (rig, run) = requested();
            rig.step(
                &run,
                &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
            );
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), StopStep::GateHolds);
            assert_eq!(rig.events(&run).len(), events);
            assert!(calls(&rig).is_empty());
            assert!(rig.fake.writes().is_empty());
        }

        #[test]
        fn is_left_to_gating_while_a_recorded_pass_is_finished() {
            let (rig, run) = requested();
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("gate-passed {SHA} 1"),
                    },
                    &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
                )
                .unwrap();
            assert_eq!(pass(&rig, &run), StopStep::GateHolds);
            assert!(calls(&rig).is_empty());
            assert!(!rig.finished(&run));
        }

        #[test]
        fn is_dropped_once_the_gate_passed_and_the_run_is_in_pr_open() {
            let (rig, run) = requested();
            rig.moved(&run, State::Building, State::PrOpen);
            let events = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                StopStep::Skipped {
                    why: "not-building"
                }
            );
            assert_eq!(rig.events(&run).len(), events);
            assert!(calls(&rig).is_empty());
            assert!(rig.fake.writes().is_empty());
        }

        #[test]
        fn skips_a_run_nobody_asked_to_stop() {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            built(&mut rig, &run);
            assert_eq!(
                pass(&rig, &run),
                StopStep::Skipped {
                    why: "no-stop-requested"
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn wins_over_an_interruption_owed_to_the_run() {
            let (rig, run) = requested();
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: None,
                    branch: Some(BRANCH.into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_person_closing_the_issue_abandons_the_run_before_the_stop() {
            let (rig, run) = requested();
            rig.fake.set_closed(REPO, ISSUE, true);
            assert_eq!(pass(&rig, &run), StopStep::Abandoned);
            assert!(rig.finished(&run));
            assert!(rig.fake.writes().is_empty());
            assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
        }

        #[test]
        fn a_person_closing_the_issue_the_snapshot_still_holds_abandons_the_run_before_the_stop() {
            let (mut rig, run) = requested();
            rig.fake.set_closed(REPO, ISSUE, true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), StopStep::Abandoned);
            assert!(rig.finished(&run));
            assert!(rig.fake.writes().is_empty());
            assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
        }

        #[test]
        fn a_person_closing_the_issue_abandons_a_run_whose_workspace_is_archived_in_one_pass() {
            let (mut rig, run) = requested();
            rig.fake.set_closed(REPO, ISSUE, true);
            let mut archived = workspace_record(rig.machine, ws(), BRANCH);
            archived.deleted = true;
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(archived)
                .build();
            rig.worker
                .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                    "no workspace here".into(),
                )));
            assert_eq!(pass(&rig, &run), StopStep::Abandoned);
            assert!(rig.finished(&run));
            assert!(calls(&rig).is_empty(), "nothing asked of the owner");
        }

        #[test]
        fn the_runs_own_merged_pull_request_that_closed_the_issue_ends_it() {
            let (rig, run) = requested();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
            );
            rig.fake.set_closed(REPO, ISSUE, true);
            let mut merged = pull(PullState::Merged);
            merged.is_draft = false;
            rig.fake.set_pull(REPO, merged);
            assert_eq!(pass(&rig, &run), StopStep::Ended);
            assert!(rig.finished(&run));
            assert!(rig.fake.writes().is_empty());
        }

        #[test]
        fn asks_nothing_of_a_machine_unreachable_for_fifteen_minutes() {
            let (mut rig, run) = requested();
            rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
            assert_eq!(
                pass(&rig, &run),
                StopStep::Stuck {
                    reason: STOPPED_BY_HAND.into()
                }
            );
            assert!(calls(&rig).is_empty());
            assert!(rig.finished(&run));
        }

        #[test]
        fn asks_a_machine_unreachable_for_less_and_is_cut_short_when_it_cannot_be_reached() {
            let (mut rig, run) = requested();
            rig.view = cut_off(&rig, Duration::from_secs(60));
            rig.worker
                .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                    "timed out".into(),
                )));
            let events = rig.events(&run).len();
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.events(&run).len(), events);
            assert!(rig.fake.writes().is_empty());
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert_eq!(calls(&rig).len(), 2);
        }

        #[test]
        fn does_nothing_when_the_lease_is_lost() {
            let (mut rig, run) = requested();
            rig.guard = Box::new(Lost);
            let events = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
            assert_eq!(rig.events(&run).len(), events);
            assert!(calls(&rig).is_empty());
        }
    }

    // ----- the runner's `watch`, and what a person's move and the end of a run mean -----

    mod reconcile_a_run {
        use super::*;
        use crate::factory::github::read::ApprovalIssue;
        use crate::factory::messages::{
            CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD,
        };

        const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
        const FEEDBACK_WS: &str = "00000000-0000-0000-0000-000000000f11";

        fn pass(rig: &Rig, run: &RunId) -> ReconcileStep {
            reconcile(&rig.ctx(), run).unwrap()
        }

        fn building_run() -> (Rig, RunId) {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            built(&mut rig, &run);
            (rig, run)
        }

        fn pr_opened() -> Event {
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            }
        }

        fn fws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xf11))
        }

        fn pr_open_run() -> (Rig, RunId) {
            let (mut rig, run) = building_run();
            rig.write(&run, pr_opened());
            rig.moved(&run, State::Building, State::PrOpen);
            rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
            rig.fake.set_assignees(REPO, ISSUE, &[]);
            rig.fake.set_pull(REPO, pull(PullState::Open));
            rig.view = StoreView::builder().online(rig.machine).build();
            (rig, run)
        }

        fn pr_open_run_without_its_pull_request() -> (Rig, RunId) {
            let (mut rig, run) = (Rig::on_fake(), run_id(1));
            built(&mut rig, &run);
            rig.write(&run, pr_opened());
            rig.moved(&run, State::Building, State::PrOpen);
            rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
            rig.fake.set_assignees(REPO, ISSUE, &[]);
            rig.view = StoreView::builder().online(rig.machine).build();
            (rig, run)
        }

        /// The fleet shows a feedback round's workspace, which that round's session is in.
        fn with_feedback_workspace(rig: &mut Rig, span: Option<Duration>) {
            let builder =
                StoreView::builder().workspace(workspace_record(rig.machine, fws(), "fac/8-1-f1"));
            rig.view = match span {
                Some(span) => builder.unreachable(rig.machine, span).build(),
                None => builder.online(rig.machine).build(),
            };
        }

        const ROUND_SESSION: &str = "00000000-0000-0000-0000-0000000005e9";

        /// A feedback round's decision, as `feedback` records it.
        fn round_decision() -> Event {
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["review:11".into()],
                left: vec![],
                message: "Please rename it.".into(),
            }
        }

        /// The round's session, launched in the round's workspace.
        fn round_session_launched(run: &RunId) -> Event {
            Event::SessionLaunched {
                thread_id: ROUND_SESSION.into(),
                worktree: Some(FEEDBACK_WS.into()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: Some(crate::factory::ledger::events::ResumedFrom {
                    run: run.to_string(),
                    branch: BRANCH.into(),
                }),
                base: Some("main".into()),
                title: None,
            }
        }

        fn round_moved() -> (Rig, RunId) {
            let (mut rig, run) = pr_open_run();
            rig.write(&run, round_decision());
            rig.moved(&run, State::PrOpen, State::Building);
            rig.write(&run, round_decision());
            rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
            rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
            with_feedback_workspace(&mut rig, None);
            (rig, run)
        }

        /// [`round_moved`] with the round's session launched and working.
        fn round_launched() -> (Rig, RunId) {
            let (rig, run) = round_moved();
            rig.write(&run, round_session_launched(&run));
            (rig, run)
        }

        fn stranger_edited() -> ApprovalIssue {
            approval_history(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", "mallory")],
            )
        }

        fn history_that_cannot_be_judged() -> ApprovalIssue {
            let mut history = approval_history(LABELED_AT, "tom", &[]);
            history.timeline_items.total_count = 2;
            history
        }

        fn steps_starting(rig: &Rig, run: &RunId, prefix: &str) -> Vec<String> {
            rig.steps(run)
                .into_iter()
                .filter(|step| step.starts_with(prefix))
                .collect()
        }

        fn nothing_asked(rig: &Rig) {
            assert!(calls(rig).is_empty(), "{:?}", calls(rig));
            assert!(rig.fake.writes().is_empty(), "{:?}", rig.fake.writes());
        }

        // ----- the runner's `watch` -----

        mod watch {
            use super::*;

            #[test]
            fn leaves_a_run_alone_when_the_text_is_unchanged_since_the_approval() {
                let (rig, run) = building_run();
                let events = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(approval_reads(&rig.fake, ISSUE), 1);
                nothing_asked(&rig);
                assert_eq!(rig.events(&run).len(), events);
                // And again: the same read each pass, never a step that says it passed.
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(approval_reads(&rig.fake, ISSUE), 2);
                assert_eq!(rig.events(&run).len(), events);
            }

            #[test]
            fn checks_since_the_approval_the_ledger_records() {
                let (rig, run) = building_run_approved_at("2026-10-04T12:34:56Z");
                rig.fake.set_history(
                    REPO,
                    ISSUE,
                    approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "mallory")]),
                );
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                rig.fake.set_history(
                    REPO,
                    ISSUE,
                    approval_history(LABELED_AT, "tom", &[("2026-10-04T13:00:00Z", "mallory")]),
                );
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Stopped {
                        reason: CHANGED_DURING_BUILD.into()
                    }
                );
            }

            fn building_run_approved_at(at: &str) -> (Rig, RunId) {
                let (mut rig, run) = (Rig::on_fake(), run_id(1));
                rig.step(&run, &format!("approved {at}"));
                rig.write(
                    &run,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.moved(&run, State::Ready, State::Triage);
                rig.step(&run, &format!("workspace-created {WS}"));
                rig.step(&run, "approval-rechecked");
                rig.write(&run, launched());
                rig.moved(&run, State::Triage, State::Building);
                rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                rig.view = fleet(&rig);
                (rig, run)
            }

            fn launched() -> Event {
                Event::SessionLaunched {
                    thread_id: SESSION.into(),
                    worktree: Some(WS.into()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Make it faster".into()),
                }
            }

            fn assert_stopped_for(rig: &Rig, run: &RunId, code: &str, reason: &str) {
                assert_eq!(
                    pass(rig, run),
                    ReconcileStep::Stopped {
                        reason: reason.into()
                    }
                );
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert_eq!(rig.fake.assignees(REPO, ISSUE), Vec::<String>::new());
                assert_eq!(stuck_comments(rig), 1);
                assert!(
                    rig.fake
                        .comments(REPO, ISSUE)
                        .iter()
                        .any(|c| c.contains(reason))
                );
                assert_eq!(calls(rig), vec![Call::EndSessions { workspace: ws() }]);
                assert!(rig.finished(run));
                let causes: Vec<_> = rig
                    .events(run)
                    .into_iter()
                    .filter(|e| ["stuck", "state_changed", "finished"].contains(&e.event.as_str()))
                    .skip(2)
                    .map(|e| e.cause.unwrap())
                    .collect();
                assert_eq!(causes.len(), 3);
                assert!(causes.iter().all(
                    |cause| cause == &serde_json::json!({"step": "watch", "reason": code})
                ));
            }

            #[test]
            fn stops_a_run_whose_text_someone_else_changed() {
                let (rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                assert_stopped_for(
                    &rig,
                    &run,
                    "text-changed-during-build",
                    CHANGED_DURING_BUILD,
                );
            }

            #[test]
            fn stops_a_run_whose_history_cannot_be_judged_without_blaming_anyone() {
                let (rig, run) = building_run();
                rig.fake
                    .set_history(REPO, ISSUE, history_that_cannot_be_judged());
                assert_stopped_for(&rig, &run, "edits-unverifiable", CANNOT_VERIFY_DURING_BUILD);
                assert!(
                    !rig.fake
                        .comments(REPO, ISSUE)
                        .iter()
                        .any(|c| c.contains("mallory"))
                );
            }

            #[test]
            fn finishes_a_stopped_run_and_nothing_polls_it_again() {
                let (rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                pass(&rig, &run);
                let reads = approval_reads(&rig.fake, ISSUE);
                let asked = calls(&rig).len();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(approval_reads(&rig.fake, ISSUE), reads);
                assert_eq!(calls(&rig).len(), asked);
                assert_eq!(
                    advance(&rig.ctx(), &run).unwrap(),
                    StopStep::Skipped { why: "finished" }
                );
            }

            #[test]
            fn leaves_the_draft_pull_request_open_and_does_not_mark_it_ready() {
                let (rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_pull(REPO, pull(PullState::Open));
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
                assert_eq!(counted(&rig.fake, Op::MarkPrReady, 12), 0);
            }

            #[test]
            fn does_nothing_for_a_run_that_has_no_session_or_is_not_building() {
                let questions = Event::QuestionsPosted {
                    questions: "1. Which?".into(),
                };
                let stuck = Event::Stuck {
                    reason: "gave up".into(),
                    branch: None,
                    commits_ahead: None,
                };
                let cases = [
                    ("no session", "no-session"),
                    ("triage", "not-building"),
                    ("needs-info", "not-building"),
                    ("stuck", "not-building"),
                    ("half stuck", "not-building"),
                    ("half needs-info", "not-building"),
                ];
                for (name, why) in cases {
                    let rig = Rig::on_fake();
                    let run = run_id(1);
                    let claim = Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    };
                    rig.step(&run, &format!("approved {LABELED_AT}"));
                    rig.write(&run, claim);
                    rig.moved(&run, State::Ready, State::Triage);
                    match name {
                        "no session" => rig.moved(&run, State::Triage, State::Building),
                        "triage" => {}
                        _ => {
                            rig.write(&run, launched());
                            rig.moved(&run, State::Triage, State::Building);
                            match name {
                                "needs-info" => {
                                    rig.write(&run, questions.clone());
                                    rig.moved(&run, State::Building, State::NeedsInfo);
                                }
                                "stuck" => {
                                    rig.write(&run, stuck.clone());
                                    rig.moved(&run, State::Building, State::Stuck);
                                }
                                "half stuck" => rig.write(&run, stuck.clone()),
                                _ => rig.write(&run, questions.clone()),
                            }
                        }
                    }
                    rig.fake.set_history(REPO, ISSUE, stranger_edited());
                    let events = rig.events(&run).len();
                    assert_eq!(pass(&rig, &run), ReconcileStep::Skipped { why }, "{name}");
                    assert!(rig.fake.calls().is_empty(), "{name}");
                    assert!(calls(&rig).is_empty(), "{name}");
                    assert_eq!(rig.events(&run).len(), events, "{name}");
                }
            }

            #[test]
            fn does_nothing_for_a_run_that_is_finished_and_holds_no_workspace() {
                let (mut rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                finish(&rig, &run);
                rig.view = StoreView::builder().online(rig.machine).build();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(rig.fake.calls().is_empty());
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn is_an_error_never_a_stop_or_a_pass_when_the_text_cannot_be_read() {
                let (rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.fail(Op::TextCheck, 1);
                let events = rig.events(&run).len();
                let error = reconcile(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::Tracker(_)), "{error}");
                assert!(calls(&rig).is_empty(), "nothing ended");
                assert_eq!(rig.events(&run).len(), events, "nothing written");
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
            }

            #[test]
            fn is_an_error_with_nothing_written_when_the_archive_fails_and_the_next_pass_retries() {
                let (rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                for _ in 0..2 {
                    rig.worker
                        .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                            "refused".into(),
                        )));
                }
                let events = rig.events(&run).len();
                for pass_number in 1..=2 {
                    let error = reconcile(&rig.ctx(), &run).unwrap_err();
                    assert!(matches!(error, RunError::Worker(_)), "{error}");
                    assert_eq!(rig.events(&run).len(), events, "pass {pass_number}");
                    assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
                    assert!(rig.fake.writes().is_empty());
                }
                assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
                assert_eq!(stuck_comments(&rig), 1);
            }

            #[test]
            fn fails_closed_for_a_run_with_no_approval_step() {
                let (mut rig, run) = (Rig::on_fake(), run_id(1));
                rig.write(
                    &run,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.moved(&run, State::Ready, State::Triage);
                rig.step(&run, &format!("workspace-created {WS}"));
                rig.write(&run, launched());
                rig.moved(&run, State::Triage, State::Building);
                rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                rig.view = fleet(&rig);
                assert_stopped_for(&rig, &run, "approval-unconfirmed", CANNOT_CONFIRM);
                assert_eq!(approval_reads(&rig.fake, ISSUE), 0);
            }

            #[test]
            fn is_an_error_with_nothing_written_for_a_run_with_no_approval_step_and_a_failing_archive()
             {
                let (mut rig, run) = (Rig::on_fake(), run_id(1));
                rig.write(
                    &run,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.moved(&run, State::Ready, State::Triage);
                rig.write(&run, launched());
                rig.moved(&run, State::Triage, State::Building);
                rig.view = fleet(&rig);
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                        "refused".into(),
                    )));
                let events = rig.events(&run).len();
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(rig.events(&run).len(), events);
                assert!(rig.fake.calls().is_empty());
            }

            #[test]
            fn leaves_a_stopped_run_to_advance() {
                let (rig, run) = building_run();
                rig.write(&run, stop_line());
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped {
                        why: "not-building"
                    }
                );
                assert!(rig.fake.calls().is_empty());
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn skips_a_run_whose_own_merged_pull_request_closed_the_issue() {
                let (rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                let events = rig.events(&run).len();
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped { why: "pr-merged" }
                );
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn skips_a_run_whose_own_merge_closed_the_issue_the_snapshot_still_holds() {
                let (mut rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
                let events = rig.events(&run).len();
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped { why: "pr-merged" }
                );
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                assert!(rig.fake.writes().is_empty());
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn goes_on_to_stop_a_run_whose_issue_a_person_closed() {
                let (rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.fake.set_pull(REPO, pull(PullState::Closed));
                assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
            }

            #[test]
            fn abandons_a_run_whose_issue_a_person_closed_the_snapshot_still_holds() {
                let (mut rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.fake.set_pull(REPO, pull(PullState::Closed));
                rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(rig.finished(&run));
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn abandons_a_run_with_a_stuck_decision_begun_whose_issue_a_person_closed() {
                let (mut rig, run) = building_run();
                rig.step(
                    &run,
                    "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
                );
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(rig.finished(&run));
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn asks_about_the_issue_only_for_a_run_that_reported_a_pull_request() {
                let (rig, run) = building_run();
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                rig.fake.set_closed(REPO, ISSUE, true);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 0);
            }
        }

        // ----- a merged or closed pull request, a closed issue -----

        mod merge_blocked {
            use super::*;
            use crate::factory::github::{MergeState, Mergeable};
            use crate::workspaces::{Checks, Review};

            const EVERY: Duration = Duration::from_secs(5 * 60);
            const SOON: Duration = Duration::from_secs(60);
            const SECOND: Duration = Duration::from_secs(1);

            fn github_says(rig: &Rig, change: impl FnOnce(&mut FakePull)) {
                let mut fake = FakePull::new(12, BRANCH, SHA);
                fake.pull = pull(PullState::Open);
                fake.pull.is_draft = false;
                change(&mut fake);
                rig.fake.put_pull(REPO, fake);
            }

            fn gated_run() -> (Rig, RunId) {
                let (mut rig, run) = pr_open_run();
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
                rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
                github_says(&rig, |_| {});
                (rig, run)
            }

            fn blocked(rig: &Rig, run: &RunId) -> Option<String> {
                let ctx = rig.ctx();
                ctx.reads().merge_blocked(run)
            }

            fn conflicts(rig: &Rig, run: &RunId) -> bool {
                let ctx = rig.ctx();
                ctx.reads().conflicting(run)
            }

            fn reads(rig: &Rig) -> usize {
                counted(&rig.fake, Op::PullRequest, 12)
            }

            fn second_reads(rig: &Rig) -> usize {
                counted(&rig.fake, Op::PullRequestSummary, 12)
            }

            #[test]
            fn a_conflict_covers_every_other_reason() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.mergeable = Mergeable::Conflicting;
                    fake.pull.merge_state = MergeState::Dirty;
                    fake.pull.head_sha = "b".repeat(40);
                    fake.pull.is_draft = true;
                });
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(blocked(&rig, &run), None);
                assert!(conflicts(&rig, &run));
                assert_eq!(second_reads(&rig), 0);
            }

            #[test]
            fn new_commits_since_the_gate_passed_block_it_before_a_draft_does() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.head_sha = "b".repeat(40);
                    fake.pull.is_draft = true;
                    fake.pull.merge_state = MergeState::Blocked;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("New commits since the gate passed")
                );
            }

            #[test]
            fn a_draft_blocks_it_before_a_base_that_moved_does() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.is_draft = true;
                    fake.pull.merge_state = MergeState::Behind;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("The pull request is a draft")
                );
            }

            #[test]
            fn a_branch_behind_its_base_blocks_it() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Behind;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Behind its base branch")
                );
            }

            #[test]
            fn pending_checks_block_it() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Pending;
                    fake.review = Review::Required;
                });
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks still running"));
            }

            #[test]
            fn failing_checks_block_it() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Failing;
                    fake.review = Review::ChangesRequested;
                });
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks failing"));
            }

            #[test]
            fn a_check_still_running_beside_a_failed_one_is_waited_for() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Failing;
                    fake.checks_running = true;
                });
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks still running"));
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unstable);
                rig.clock.advance(SOON - SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 1);
                rig.clock.advance(SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert_eq!(blocked(&rig, &run), None);
            }

            #[test]
            fn a_review_that_asked_for_changes_blocks_it() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Passing;
                    fake.review = Review::ChangesRequested;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("A reviewer asked for changes")
                );
            }

            #[test]
            fn a_review_it_still_needs_blocks_it() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Passing;
                    fake.review = Review::Required;
                });
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run).as_deref(), Some("Needs a review"));
            }

            #[test]
            fn any_other_block_names_the_branchs_rules() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Passing;
                    fake.review = Review::Approved;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Blocked by the branch's rules on GitHub")
                );
            }

            #[test]
            fn an_unknown_state_on_the_first_read_says_github_is_working_it_out() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Unknown;
                });
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("GitHub is working out whether it can merge")
                );
            }

            #[test]
            fn every_other_state_blocks_nothing_and_makes_no_second_read() {
                for state in [
                    MergeState::Clean,
                    MergeState::Unstable,
                    MergeState::HasHooks,
                    MergeState::Dirty,
                    MergeState::Draft,
                ] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.merge_state = state;
                        fake.checks = Checks::Failing;
                        fake.review = Review::Required;
                    });
                    pass(&rig, &run);
                    assert_eq!(blocked(&rig, &run), None, "{state:?}");
                    assert_eq!(reads(&rig), 1, "{state:?}");
                    assert_eq!(second_reads(&rig), 0, "{state:?}");
                }
            }

            #[test]
            fn a_run_whose_gate_never_passed_is_not_offered_its_head() {
                let (mut rig, run) = pr_open_run();
                rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
                github_says(&rig, |_| {});
                pass(&rig, &run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("New commits since the gate passed")
                );
            }

            #[test]
            fn a_second_read_that_fails_names_the_branchs_rules_and_the_pass_goes_on() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Pending;
                });
                rig.fake.fail(Op::PullRequestSummary, 1);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(second_reads(&rig), 1);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Blocked by the branch's rules on GitHub")
                );
                rig.clock.advance(EVERY - SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 1);
            }

            #[test]
            fn an_unknown_state_keeps_the_last_answer() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Behind);
                pass(&rig, &run);
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                rig.clock.advance(EVERY);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Behind its base branch")
                );
            }

            #[test]
            fn an_unknown_state_after_a_clean_one_still_blocks_nothing() {
                let (rig, run) = gated_run();
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run), None);
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                rig.clock.advance(EVERY);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert_eq!(blocked(&rig, &run), None);
            }

            #[test]
            fn a_conflict_stays_while_github_works_it_out_again() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.mergeable = Mergeable::Conflicting;
                    fake.pull.merge_state = MergeState::Dirty;
                });
                pass(&rig, &run);
                github_says(&rig, |fake| {
                    fake.pull.mergeable = Mergeable::Unknown;
                    fake.pull.merge_state = MergeState::Unknown;
                });
                rig.clock.advance(EVERY);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert!(conflicts(&rig, &run));
                assert_eq!(blocked(&rig, &run), None);
                github_says(&rig, |_| {});
                rig.clock.advance(SOON);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 3);
                assert!(!conflicts(&rig, &run));
                assert_eq!(blocked(&rig, &run), None);
            }

            #[test]
            fn an_unknown_state_drops_a_reason_the_same_read_disproved() {
                let new_commits: fn(&mut FakePull) = |fake| fake.pull.head_sha = "b".repeat(40);
                let draft: fn(&mut FakePull) = |fake| fake.pull.is_draft = true;
                for (change, reason) in [
                    (new_commits, "New commits since the gate passed"),
                    (draft, "The pull request is a draft"),
                ] {
                    let (rig, run) = gated_run();
                    github_says(&rig, change);
                    pass(&rig, &run);
                    assert_eq!(blocked(&rig, &run).as_deref(), Some(reason));
                    github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                    rig.clock.advance(EVERY);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 2, "{reason}");
                    assert_eq!(
                        blocked(&rig, &run).as_deref(),
                        Some("GitHub is working out whether it can merge"),
                        "{reason}"
                    );
                }
            }

            #[test]
            fn a_conflict_that_is_gone_offers_no_merge_until_github_has_worked_it_out() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.mergeable = Mergeable::Conflicting;
                    fake.pull.merge_state = MergeState::Dirty;
                });
                pass(&rig, &run);
                assert!(conflicts(&rig, &run));
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                rig.clock.advance(EVERY);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert!(!conflicts(&rig, &run));
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("GitHub is working out whether it can merge")
                );
            }

            #[test]
            fn a_pull_request_not_read_yet_is_being_read() {
                let (rig, run) = gated_run();
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Reading the pull request…")
                );
                rig.fake.fail(Op::PullRequest, 1);
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Reading the pull request…")
                );
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run), None);
            }

            #[test]
            fn a_later_read_that_fails_leaves_the_last_answer() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Behind);
                pass(&rig, &run);
                github_says(&rig, |_| {});
                rig.clock.advance(EVERY);
                rig.fake.fail(Op::PullRequest, 1);
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(reads(&rig), 2);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Behind its base branch")
                );
            }

            #[test]
            fn a_run_sent_back_by_a_round_forgets_its_answer() {
                let (rig, run) = gated_run();
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run), None);
                rig.ctx().reads().forget_pull_request(&run);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Reading the pull request…")
                );
            }

            #[test]
            fn a_run_back_at_pr_open_after_a_round_is_not_shown_the_answer_from_before_it() {
                let (mut rig, run) = gated_run();
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run), None);
                rig.write(&run, round_decision());
                rig.moved(&run, State::PrOpen, State::Building);
                rig.write(&run, round_decision());
                rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                with_feedback_workspace(&mut rig, None);
                pass(&rig, &run);
                rig.moved(&run, State::Building, State::PrOpen);
                assert_eq!(
                    blocked(&rig, &run).as_deref(),
                    Some("Reading the pull request…")
                );
            }

            #[test]
            fn pending_checks_and_an_unknown_state_are_read_again_after_a_minute() {
                for (state, wait) in [
                    (MergeState::Blocked, SOON),
                    (MergeState::Unknown, PR_UNKNOWN_EVERY),
                ] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.merge_state = state;
                        fake.checks = Checks::Pending;
                    });
                    pass(&rig, &run);
                    rig.clock.advance(wait - SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 1, "{state:?}");
                    github_says(&rig, |_| {});
                    rig.clock.advance(SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 2, "{state:?}");
                    assert_eq!(blocked(&rig, &run), None, "{state:?}");
                    rig.clock.advance(EVERY - SECOND);
                    pass(&rig, &run);
                    assert_eq!(
                        reads(&rig),
                        2,
                        "{state:?}: a clean answer keeps the interval"
                    );
                }
            }

            #[test]
            fn an_unknown_state_is_read_again_after_a_minute_whatever_answer_it_keeps() {
                let (rig, run) = gated_run();
                pass(&rig, &run);
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                rig.clock.advance(EVERY);
                pass(&rig, &run);
                assert_eq!(blocked(&rig, &run), None);
                rig.clock.advance(PR_UNKNOWN_EVERY - SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                rig.clock.advance(SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 3);
            }

            #[test]
            fn a_kept_checks_still_running_is_read_again_after_ten_seconds() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.merge_state = MergeState::Blocked;
                    fake.checks = Checks::Pending;
                });
                pass(&rig, &run);
                github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
                rig.clock.advance(SOON);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                assert_eq!(blocked(&rig, &run).as_deref(), Some(CHECKS_RUNNING));
                rig.clock.advance(PR_UNKNOWN_EVERY - SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
                rig.clock.advance(SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 3);
            }

            #[test]
            fn an_unknown_mergeability_is_read_again_after_ten_seconds_in_every_state() {
                assert_eq!(PR_UNKNOWN_EVERY, Duration::from_secs(10));
                for (state, checks, wait) in [
                    (MergeState::Behind, Checks::Passing, PR_UNKNOWN_EVERY),
                    (MergeState::Blocked, Checks::Passing, PR_UNKNOWN_EVERY),
                    (MergeState::Clean, Checks::Passing, PR_UNKNOWN_EVERY),
                    (MergeState::Unknown, Checks::Passing, PR_UNKNOWN_EVERY),
                    (MergeState::Blocked, Checks::Pending, SOON),
                ] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.mergeable = Mergeable::Unknown;
                        fake.pull.merge_state = state;
                        fake.checks = checks;
                    });
                    pass(&rig, &run);
                    rig.clock.advance(wait - SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 1, "{state:?} {checks:?}");
                    rig.clock.advance(SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 2, "{state:?} {checks:?}");
                }
            }

            #[test]
            fn a_conflict_keeps_the_usual_interval_while_its_state_is_unknown() {
                let (rig, run) = gated_run();
                github_says(&rig, |fake| {
                    fake.pull.mergeable = Mergeable::Conflicting;
                    fake.pull.merge_state = MergeState::Unknown;
                });
                pass(&rig, &run);
                assert!(conflicts(&rig, &run));
                rig.clock.advance(EVERY - SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 1);
                rig.clock.advance(SECOND);
                pass(&rig, &run);
                assert_eq!(reads(&rig), 2);
            }

            #[test]
            fn a_draft_or_new_commits_keep_the_usual_interval_while_mergeability_is_unknown() {
                type Change = fn(&mut PullRequest);
                let draft: Change = |pull| pull.is_draft = true;
                let pushed: Change = |pull| pull.head_sha = "f".repeat(40);
                for change in [draft, pushed] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.mergeable = Mergeable::Unknown;
                        change(&mut fake.pull);
                    });
                    pass(&rig, &run);
                    rig.clock.advance(EVERY - SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 1);
                }
            }

            #[test]
            fn only_a_conflict_on_the_gated_head_of_a_ready_pull_request_is_resolved_unasked() {
                type Change = fn(&mut PullRequest);
                let gated: Change = |_| {};
                let shouted: Change = |pull| pull.head_sha = pull.head_sha.to_uppercase();
                let draft: Change = |pull| pull.is_draft = true;
                let pushed: Change = |pull| pull.head_sha = "f".repeat(40);
                let clean: Change = |pull| pull.mergeable = Mergeable::Mergeable;
                for (what, change, conflict, unasked) in [
                    ("gated", gated, true, true),
                    ("another case", shouted, true, true),
                    ("draft", draft, true, false),
                    ("new commits", pushed, true, false),
                    ("mergeable", clean, false, false),
                ] {
                    let (rig, run) = gated_run();
                    assert!(!rig.ctx().reads().should_auto_resolve(&run), "{what}");
                    github_says(&rig, |fake| {
                        fake.pull.mergeable = Mergeable::Conflicting;
                        change(&mut fake.pull);
                    });
                    pass(&rig, &run);
                    assert_eq!(conflicts(&rig, &run), conflict, "{what}");
                    assert_eq!(
                        rig.ctx().reads().should_auto_resolve(&run),
                        unasked,
                        "{what}"
                    );
                }
            }

            #[test]
            fn a_kept_conflict_keeps_whether_it_is_resolved_unasked() {
                for draft in [false, true] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.mergeable = Mergeable::Conflicting;
                        fake.pull.is_draft = draft;
                    });
                    pass(&rig, &run);
                    github_says(&rig, |fake| {
                        fake.pull.mergeable = Mergeable::Unknown;
                        fake.pull.merge_state = MergeState::Unknown;
                    });
                    rig.clock.advance(EVERY);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 2);
                    assert!(conflicts(&rig, &run));
                    assert_eq!(rig.ctx().reads().should_auto_resolve(&run), !draft);
                }
            }

            #[test]
            fn a_run_whose_pull_request_ended_has_every_other_one_read_again() {
                let (rig, run) = gated_run();
                pass(&rig, &run);
                let other = RunId::new(REPO, ISSUE + 1, 1).unwrap();
                let kept = rig.ctx().reads().merge_answer(&run).unwrap();
                let now = rig.ctx().clock.now();
                rig.ctx().reads().keep_pull_request(&other, now, kept);
                assert!(rig.ctx().reads().pull_request_holds(&other, now));
                github_says(&rig, |fake| fake.pull.open = false);
                rig.clock.advance(EVERY);
                let now = rig.ctx().clock.now();
                rig.ctx().reads().keep_pull_request(&other, now, kept);
                assert_eq!(reconcile(&rig.ctx(), &run).unwrap(), ReconcileStep::Ended);
                assert!(!rig.ctx().reads().pull_request_holds(&other, now));
                assert_eq!(rig.ctx().reads().merge_answer(&other), Some(kept));
            }

            #[test]
            fn every_other_answer_is_read_again_only_after_the_usual_interval() {
                for (state, checks) in [
                    (MergeState::Behind, Checks::Pending),
                    (MergeState::Blocked, Checks::Failing),
                    (MergeState::Blocked, Checks::Passing),
                    (MergeState::Clean, Checks::Pending),
                ] {
                    let (rig, run) = gated_run();
                    github_says(&rig, |fake| {
                        fake.pull.merge_state = state;
                        fake.checks = checks;
                    });
                    pass(&rig, &run);
                    rig.clock.advance(EVERY - SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 1, "{state:?} {checks:?}");
                    rig.clock.advance(SECOND);
                    pass(&rig, &run);
                    assert_eq!(reads(&rig), 2, "{state:?} {checks:?}");
                }
            }
        }

        mod the_end_of_a_run {
            use super::*;

            fn archive_calls(rig: &Rig) -> Vec<WorkspaceId> {
                calls(rig)
                    .into_iter()
                    .filter_map(|call| match call {
                        Call::Archive { workspace } => Some(workspace),
                        _ => None,
                    })
                    .collect()
            }

            fn outcome(rig: &Rig, run: &RunId) -> serde_json::Value {
                rig.events(run)
                    .into_iter()
                    .find(|e| e.event == "finished")
                    .unwrap()
                    .data
            }

            #[test]
            fn an_open_pull_request_and_an_open_issue_leave_a_pr_open_run_alone() {
                let (rig, run) = pr_open_run();
                let events = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
                rig.fake.set_history(REPO, ISSUE, stranger_edited());
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(approval_reads(&rig.fake, ISSUE), 0);
            }

            #[test]
            fn a_merged_pull_request_ends_a_pr_open_run_with_a_round_decided_without_ending_the_old_session()
             {
                let (mut rig, run) = pr_open_run();
                rig.write(&run, round_decision());
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .build();
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(rig.finished(&run));
                assert!(
                    !calls(&rig)
                        .iter()
                        .any(|call| matches!(call, Call::EndSessions { .. })),
                    "{:?}",
                    calls(&rig)
                );
            }

            #[test]
            fn a_merged_pull_request_ends_a_pr_open_run_and_archives_a_feedback_workspace() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(calls(&rig), vec![Call::Archive { workspace: fws() }]);
                assert!(rig.finished(&run));
                let finished = outcome(&rig, &run);
                assert_eq!(finished["outcome"], "pr-open");
                assert_eq!(finished["pr_end"], "merged");
                assert_eq!(finished["pr_url"], URL12);
                assert_eq!(
                    steps_starting(&rig, &run, "reconcile-"),
                    vec![
                        "reconcile-session-ended".to_owned(),
                        format!("reconcile-archiving {FEEDBACK_WS}"),
                        format!("reconcile-archived {FEEDBACK_WS}"),
                    ]
                );
                assert!(rig.fake.writes().is_empty());
                rig.view = StoreView::builder().online(rig.machine).build();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archive_calls(&rig), vec![fws()]);
            }

            #[test]
            fn a_closed_pull_request_ends_a_pr_open_run_as_closed() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Closed));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(outcome(&rig, &run)["pr_end"], "closed");
                assert_eq!(archive_calls(&rig), vec![fws()]);
            }

            #[test]
            fn a_pull_request_that_is_gone_ends_a_pr_open_run_as_closed() {
                let (rig, run) = pr_open_run_without_its_pull_request();
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(outcome(&rig, &run)["pr_end"], "closed");
            }

            #[test]
            fn a_closed_issue_ends_a_pr_open_run_that_nobody_merged() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_closed(REPO, ISSUE, true);
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert_eq!(archive_calls(&rig), vec![fws()]);
                assert!(rig.finished(&run));
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn a_closed_issue_abandons_a_building_run_and_archives_every_workspace_of_it() {
                let (mut rig, run) = building_run();
                let gate = WorkspaceId(uuid::Uuid::from_u128(0x911));
                let resume = WorkspaceId(uuid::Uuid::from_u128(0x5a1));
                rig.step(
                    &run,
                    &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
                );
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .workspace(workspace_record(rig.machine, gate, "fac/8-1-g1"))
                    .workspace(workspace_record(rig.machine, resume, "fac/8-1-r1"))
                    .build();
                rig.fake.set_closed(REPO, ISSUE, true);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped {
                        why: "gate-running"
                    }
                );
                rig.step(&run, "gate-archived 1");
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                let mut archived = archive_calls(&rig);
                archived.sort_by_key(|id| id.0);
                let mut expected = vec![ws(), gate, resume];
                expected.sort_by_key(|id| id.0);
                assert_eq!(archived, expected);
                assert!(rig.finished(&run));
                assert!(rig.fake.writes().is_empty());
                assert_eq!(
                    calls(&rig).first(),
                    Some(&Call::EndSessions { workspace: ws() })
                );
            }

            #[test]
            fn a_closed_issue_archives_the_gate_workspace_one_past_the_highest_gate_requested() {
                let (mut rig, run) = building_run();
                let gate = WorkspaceId(uuid::Uuid::from_u128(0x913));
                rig.step(
                    &run,
                    &format!("gate-requested 1 2 {SHA} {SHA} {}", rig.machine),
                );
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .workspace(workspace_record(rig.machine, gate, "fac/8-1-g3"))
                    .build();
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.step(&run, "gate-archived 2");
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(archive_calls(&rig).contains(&gate));
            }

            #[test]
            fn the_runs_own_merged_pull_request_that_closed_its_issue_ends_a_building_run() {
                let (rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(outcome(&rig, &run)["pr_end"], "merged");
                assert_eq!(archive_calls(&rig), vec![ws()]);
            }

            #[test]
            fn a_workspace_already_archived_is_not_asked_for_again() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.step(&run, &format!("reconcile-archiving {FEEDBACK_WS}"));
                rig.step(&run, &format!("reconcile-archived {FEEDBACK_WS}"));
                rig.step(&run, "reconcile-session-ended");
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(archive_calls(&rig).is_empty());
            }

            #[test]
            fn an_archive_the_worker_calls_not_live_counts_as_done() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.worker
                    .on_archive(Err(crate::factory::worker::WorkerError::Gone(
                        "workspace is not a live workspace of this machine".into(),
                    )));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 1);
            }

            #[test]
            fn a_machine_unreachable_for_fifteen_minutes_is_left_with_no_call() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(
                    &mut rig,
                    Some(crate::factory::runs::progress::UNREACHABLE_FOR),
                );
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(calls(&rig).is_empty());
                assert_eq!(
                    steps_starting(&rig, &run, "reconcile-left"),
                    vec![format!("reconcile-left {FEEDBACK_WS} its machine is gone")]
                );
            }

            #[test]
            fn a_merged_pull_request_of_a_host_run_whose_build_workspace_the_host_let_go_ends_with_no_end_call()
             {
                let (mut rig, run) = (Rig::on_fake(), run_id(1));
                rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
                built_at(&mut rig, &run, "vims");
                rig.write(&run, pr_opened());
                rig.moved(&run, State::Building, State::PrOpen);
                rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
                rig.fake.set_assignees(REPO, ISSUE, &[]);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.view = StoreView::builder().online(rig.machine).build();
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                        "refused".into(),
                    )));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
                assert!(rig.finished(&run));
            }

            #[test]
            fn a_merged_pull_request_ends_a_live_session_whose_workspace_the_fleet_does_not_list_yet()
             {
                let (mut rig, run) = pr_open_run();
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .session(session_record(
                        rig.machine,
                        foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                        ws(),
                        foundry_proto::state::SessionState::Idle,
                    ))
                    .build();
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
                assert!(rig.finished(&run));
            }

            fn unlisted_with_live_session_long_after_its_workspace() -> (Rig, RunId, Arc<AtomicU64>)
            {
                let (mut rig, run) = pr_open_run();
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .session(session_record(
                        rig.machine,
                        foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                        ws(),
                        foundry_proto::state::SessionState::Idle,
                    ))
                    .build();
                let latest = rig
                    .ledger
                    .read(&run)
                    .unwrap()
                    .iter()
                    .map(|e| e.ms)
                    .max()
                    .unwrap();
                let now = Arc::new(AtomicU64::new(latest + 3 * refused_for()));
                let read = now.clone();
                rig.ledger = rig
                    .ledger
                    .clone()
                    .with_wall(Arc::new(move || read.load(AtomicOrdering::SeqCst)));
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                (rig, run, now)
            }

            #[test]
            fn an_unknown_workspace_refused_by_the_fleet_router_records_a_refusal() {
                use crate::api::Api;
                use crate::factory::fleet::FleetWorker;
                use crate::factory::ledger::testing::open_store;
                use crate::sessions::{Config, Sessions};
                use crate::sync::{Peers, ws::WsDialer};
                use crate::terminals::Terminals;
                use crate::workspaces::Workspaces;

                let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
                let (dir, store) = open_store();
                let data = dir.path();
                let me = rig.machine;
                let peers = Peers::new(me, store.clone(), Arc::new(WsDialer { port: 0 }));
                let terminals = Arc::new(Terminals::new(
                    me,
                    store.clone(),
                    data,
                    data.join("no-holder"),
                ));
                let workspaces =
                    Arc::new(Workspaces::new(me, store.clone(), data, terminals.clone()));
                let sessions = Arc::new(Sessions::new(
                    me,
                    store.clone(),
                    terminals.clone(),
                    data,
                    Config {
                        codex: vec!["codex".into()],
                        agy: vec!["agy".into()],
                        grok: vec!["grok".into()],
                        foundryd: "foundryd".into(),
                        claude: Vec::new(),
                        claude_json: data.join(".claude.json"),
                        hook_port: 0,
                        gateway_url: None,
                        sandbox: None,
                    },
                ));
                let api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                let worker =
                    FleetWorker::new(crate::api::factory::reach(&api), runtime.handle().clone());
                let ctx = RunContext {
                    calls: Calls::new(&rig.tracker, &worker, rig.guard.as_ref()),
                    ..rig.ctx()
                };

                assert!(matches!(
                    reconcile(&ctx, &run).unwrap(),
                    ReconcileStep::Waiting { .. }
                ));
                assert_eq!(refusals(&rig, &run), vec![now.load(AtomicOrdering::SeqCst)]);
            }

            #[test]
            fn a_live_session_in_a_workspace_made_long_ago_that_the_fleet_does_not_list_is_asked_until_refused_for_unreachable_for()
             {
                let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
                refuse_the_end(&rig);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }));
                assert!(!rig.finished(&run));
                let first = refusals(&rig, &run)[0];
                now.store(first + refused_for() - 1, AtomicOrdering::SeqCst);
                refuse_the_end(&rig);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }));
                assert!(!rig.finished(&run));
                now.store(first + refused_for(), AtomicOrdering::SeqCst);
                refuse_the_end(&rig);
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }; 3]);
                assert_eq!(refusals(&rig, &run), vec![first]);
                assert!(rig.finished(&run));
            }

            #[test]
            fn an_end_call_that_is_not_answered_on_an_online_machine_is_waited_for_with_no_refusal_recorded()
             {
                for said in [
                    "the link to m went down before it answered; the call may have run there",
                    "the link to m is down",
                ] {
                    let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
                    let start = now.load(AtomicOrdering::SeqCst);
                    for later in [0, 2 * refused_for()] {
                        now.store(start + later, AtomicOrdering::SeqCst);
                        rig.worker.on_end_sessions(Err(
                            crate::factory::worker::WorkerError::Unreachable(said.into()),
                        ));
                        assert!(
                            matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }),
                            "{said}"
                        );
                    }
                    assert!(refusals(&rig, &run).is_empty(), "{said}");
                    assert!(!rig.finished(&run), "{said}");
                }
            }

            #[test]
            fn a_session_whose_machine_is_gone_is_counted_ended_with_no_call() {
                let (mut rig, run) = pr_open_run();
                rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(calls(&rig).is_empty());
                assert_eq!(
                    steps_starting(&rig, &run, "reconcile-session-ended").len(),
                    1
                );
                assert_eq!(
                    steps_starting(&rig, &run, "reconcile-left"),
                    vec![format!("reconcile-left {WS} its machine is gone")]
                );
            }

            #[test]
            fn a_wind_up_that_waits_reads_the_pull_request_again_at_the_next_pass_with_a_snapshot()
            {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
                rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.worker
                    .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                        "timed out".into(),
                    )));
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Waiting {
                        workspaces: vec![fws()]
                    }
                );
                rig.clock.advance(Duration::from_secs(30));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(counted(&rig.fake, Op::PullRequest, 12), 2);
                assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
            }

            #[test]
            fn a_closed_issue_between_pull_request_reads_abandons_a_pr_open_run() {
                let (mut rig, run) = pr_open_run();
                rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.snapshot = Some(snapshot_without_the_issue());
                rig.clock.advance(Duration::from_secs(30));
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(rig.finished(&run));
                assert_eq!(counted(&rig.fake, Op::PullRequest, 12), 2);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn a_machine_that_does_not_answer_yet_is_waited_for_and_asked_again() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.worker
                    .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                        "timed out".into(),
                    )));
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Waiting {
                        workspaces: vec![fws()]
                    }
                );
                assert!(!rig.finished(&run));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
                assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 1);
            }

            mod gone_and_not_routed {
                use super::*;

                #[test]
                fn a_machine_whose_record_has_not_come_yet_is_waited_for_and_asked_again() {
                    let (mut rig, run) = pr_open_run();
                    with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
                    rig.fake.set_pull(REPO, pull(PullState::Merged));
                    rig.worker
                        .on_archive(Err(crate::factory::worker::WorkerError::NotRouted(
                            "its owner has not reached this machine yet".into(),
                        )));
                    assert_eq!(
                        pass(&rig, &run),
                        ReconcileStep::Waiting {
                            workspaces: vec![fws()]
                        }
                    );
                    assert!(!rig.finished(&run));
                    assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                    assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
                    assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 1);
                }
            }

            mod how_long_a_machine_is_waited_for {
                use super::*;
                use crate::factory::gate::MACHINE_GONE_AFTER;

                const GATE_WS: &str = "00000000-0000-0000-0000-000000000911";

                fn gate_ws() -> WorkspaceId {
                    WorkspaceId(uuid::Uuid::from_u128(0x911))
                }

                fn closed_with_a_gate_workspace_cut_off_for(span: Duration) -> (Rig, RunId) {
                    let (mut rig, run) = pr_open_run();
                    rig.step(
                        &run,
                        &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
                    );
                    rig.step(&run, "reconcile-session-ended");
                    rig.step(&run, &format!("reconcile-archived {WS}"));
                    rig.view = StoreView::builder()
                        .workspace(workspace_record(rig.machine, gate_ws(), "fac/8-1-g1"))
                        .unreachable(rig.machine, span)
                        .build();
                    rig.fake.set_closed(REPO, ISSUE, true);
                    (rig, run)
                }

                #[test]
                fn a_gate_workspace_is_left_with_no_call_at_the_gates_limit() {
                    let (rig, run) = closed_with_a_gate_workspace_cut_off_for(MACHINE_GONE_AFTER);
                    assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                    assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
                    assert_eq!(
                        steps_starting(&rig, &run, "reconcile-left"),
                        vec![format!("reconcile-left {GATE_WS} its machine is gone")]
                    );
                }

                #[test]
                fn a_gate_workspace_is_still_asked_to_archive_a_second_before_the_gates_limit() {
                    let (rig, run) = closed_with_a_gate_workspace_cut_off_for(
                        MACHINE_GONE_AFTER - Duration::from_secs(1),
                    );
                    assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                    assert_eq!(archive_calls(&rig), vec![gate_ws()]);
                    assert!(steps_starting(&rig, &run, "reconcile-left").is_empty());
                }

                #[test]
                fn a_feedback_workspace_is_still_asked_to_archive_at_the_gates_limit() {
                    let (mut rig, run) = pr_open_run();
                    with_feedback_workspace(&mut rig, Some(MACHINE_GONE_AFTER));
                    rig.fake.set_closed(REPO, ISSUE, true);
                    assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                    assert_eq!(archive_calls(&rig), vec![fws()]);
                    assert!(steps_starting(&rig, &run, "reconcile-left").is_empty());
                }
            }

            #[test]
            fn a_lost_lease_ends_nothing_and_archives_nothing() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.guard = Box::new(Lost);
                let error = reconcile(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
                assert!(!rig.finished(&run));
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn a_tracker_failure_leaves_nothing_half_done_and_the_next_pass_ends_the_run_once() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.fake.fail(Op::PullRequest, 1);
                let events = rig.events(&run).len();
                let error = reconcile(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::Tracker(_)), "{error}");
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(
                    rig.events(&run)
                        .iter()
                        .filter(|e| e.event == "finished")
                        .count(),
                    1
                );
            }

            #[test]
            fn an_archive_that_fails_in_the_middle_is_carried_on_and_each_is_asked_once() {
                let (mut rig, run) = pr_open_run();
                let resume = WorkspaceId(uuid::Uuid::from_u128(0x5a1));
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, resume, "fac/8-1-r1"))
                    .workspace(workspace_record(rig.machine, fws(), "fac/8-1-f1"))
                    .build();
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.worker.on_archive(Ok(()));
                rig.worker
                    .on_archive(Err(crate::factory::worker::WorkerError::Failed(
                        "busy".into(),
                    )));
                let error = reconcile(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::Worker(_)), "{error}");
                assert!(!rig.finished(&run));
                assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 1);
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert_eq!(archive_calls(&rig), vec![resume, fws(), fws()]);
                assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 2);
                assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 2);
            }
        }

        // ----- a person's edit, a removed label, an assignee -----

        mod a_persons_move {
            use super::*;

            fn stopped(rig: &Rig, run: &RunId, reason: &str) {
                assert_eq!(
                    pass(rig, run),
                    ReconcileStep::Stopped {
                        reason: reason.into()
                    }
                );
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert!(rig.finished(run));
                assert_eq!(calls(rig), vec![Call::EndSessions { workspace: ws() }]);
                assert_eq!(stuck_comments(rig), 1);
                assert!(
                    rig.fake
                        .comments(REPO, ISSUE)
                        .iter()
                        .any(|c| c.contains(reason))
                );
            }

            #[test]
            fn a_removed_label_stops_a_building_run() {
                let (rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &[]);
                stopped(&rig, &run, LABEL_REMOVED);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn an_assignee_other_than_the_login_stops_a_building_run() {
                let (rig, run) = building_run();
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
                stopped(&rig, &run, ASSIGNEE_CHANGED);
                assert!(
                    !rig.fake
                        .comments(REPO, ISSUE)
                        .iter()
                        .any(|c| c.contains("mallory"))
                );
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn an_assignee_that_is_another_login_of_the_project_stops_nothing() {
                let (mut rig, run) = building_run();
                rig.project.fleet_login = "second".into();
                rig.project.logins = vec![LOGIN.into(), "second".into()];
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(!rig.finished(&run));
                assert!(rig.project.identity().is_own_login("SECOND"));
                assert!(rig.project.identity().is_own_login(LOGIN));
                assert!(!rig.project.identity().is_own_login("mallory"));
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
                stopped(&rig, &run, ASSIGNEE_CHANGED);
            }

            #[test]
            fn a_release_takes_every_login_of_the_project_off_the_issue() {
                let (mut rig, run) = building_run();
                rig.project.fleet_login = "second".into();
                rig.project.logins = vec![LOGIN.into(), "second".into()];
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                rig.fake.set_labels(REPO, ISSUE, &[]);
                stopped(&rig, &run, LABEL_REMOVED);
                assert_eq!(
                    rig.fake
                        .calls()
                        .iter()
                        .filter(|call| **call == (Op::Unassign, format!("{ISSUE} {LOGIN}")))
                        .count(),
                    1,
                    "{:?}",
                    rig.fake.writes()
                );
                assert!(
                    rig.fake.assignees(REPO, ISSUE).is_empty(),
                    "{:?}",
                    rig.fake.assignees(REPO, ISSUE)
                );
            }

            #[test]
            fn a_release_asks_no_login_off_the_issue_that_is_not_on_it() {
                let (mut rig, run) = building_run();
                rig.project.logins = vec![LOGIN.into(), "second".into()];
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                rig.fake.set_labels(REPO, ISSUE, &[]);
                stopped(&rig, &run, LABEL_REMOVED);
                assert!(
                    rig.fake.assignees(REPO, ISSUE).is_empty(),
                    "{:?}",
                    rig.fake.assignees(REPO, ISSUE)
                );
                assert!(
                    !rig.fake
                        .calls()
                        .contains(&(Op::Unassign, format!("{ISSUE} second"))),
                    "{:?}",
                    rig.fake.writes()
                );
            }

            #[test]
            fn a_snapshot_whose_labels_trail_the_factorys_own_move_stops_nothing() {
                let (mut rig, run) = building_run();
                rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(!rig.finished(&run));
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn a_snapshot_whose_assignees_trail_github_stops_nothing() {
                let (mut rig, run) = building_run();
                rig.snapshot = Some(snapshot_holding(
                    &["factory:building"],
                    &[LOGIN, "mallory"],
                    UPDATED,
                ));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(!rig.finished(&run));
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn a_label_removed_in_the_snapshot_and_on_github_stops_the_run() {
                let (mut rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.snapshot = Some(snapshot_holding(&["bug"], &[LOGIN], UPDATED));
                stopped(&rig, &run, LABEL_REMOVED);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 2);
            }

            #[test]
            fn an_assignee_in_the_snapshot_and_on_github_stops_the_run() {
                let (mut rig, run) = building_run();
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
                rig.snapshot = Some(snapshot_holding(
                    &["factory:building"],
                    &[LOGIN, "mallory"],
                    UPDATED,
                ));
                stopped(&rig, &run, ASSIGNEE_CHANGED);
            }

            #[test]
            fn a_live_read_made_to_judge_a_stop_that_finds_the_issue_closed_abandons_the_run() {
                let (mut rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(rig.finished(&run));
                assert_eq!(stuck_comments(&rig), 0);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            #[test]
            fn a_live_read_made_to_judge_a_stop_that_finds_the_runs_own_merge_ends_the_run() {
                let (mut rig, run) = building_run();
                rig.write(&run, pr_opened());
                rig.fake.set_pull(REPO, pull(PullState::Merged));
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.fake.set_closed(REPO, ISSUE, true);
                rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
                assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
                assert!(rig.finished(&run));
                assert_eq!(stuck_comments(&rig), 0);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
            }

            fn stopped_in_the_round(rig: &Rig, run: &RunId, reason: &str) {
                assert_eq!(
                    pass(rig, run),
                    ReconcileStep::Stopped {
                        reason: reason.into()
                    }
                );
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert!(rig.finished(run));
                assert_eq!(calls(rig), vec![Call::EndSessions { workspace: fws() }]);
                assert_eq!(stuck_comments(rig), 1);
            }

            #[test]
            fn a_removed_label_stops_a_run_whose_feedback_round_has_launched() {
                let (rig, run) = round_launched();
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                rig.fake.set_labels(REPO, ISSUE, &[]);
                stopped_in_the_round(&rig, &run, LABEL_REMOVED);
            }

            #[test]
            fn an_assignee_other_than_the_login_stops_a_run_whose_feedback_round_has_launched() {
                let (rig, run) = round_launched();
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
                stopped_in_the_round(&rig, &run, ASSIGNEE_CHANGED);
            }

            #[test]
            fn a_text_stop_begun_while_a_round_is_set_up_is_left_to_feedback() {
                let (rig, run) = round_moved();
                rig.step(
                    &run,
                    "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
                );
                let events = rig.events(&run).len();
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped { why: "relaunching" }
                );
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                assert!(rig.fake.writes().is_empty());
            }

            const TEXT_STOP: &str = "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}";

            fn text_stop_finished(rig: &Rig, run: &RunId, workspace: WorkspaceId) {
                assert_eq!(
                    pass(rig, run),
                    ReconcileStep::Stopped {
                        reason: "said so".into()
                    }
                );
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert!(rig.finished(run));
                assert_eq!(calls(rig), vec![Call::EndSessions { workspace }]);
                assert_eq!(stuck_comments(rig), 1);
            }

            /// Pins the mutant that skips a begun shared stuck path whether or not a round is
            /// pending: with no round at all, the stop is this step's to finish.
            #[test]
            fn a_text_stop_begun_with_no_feedback_round_is_finished() {
                let (rig, run) = building_run();
                rig.step(&run, TEXT_STOP);
                text_stop_finished(&rig, &run, ws());
            }

            /// The same pin: a round whose session is launched is not pending.
            #[test]
            fn a_text_stop_begun_after_a_feedback_rounds_session_launched_is_finished() {
                let (rig, run) = round_launched();
                rig.step(&run, TEXT_STOP);
                text_stop_finished(&rig, &run, fws());
            }

            #[test]
            fn a_stuck_path_of_a_round_cut_after_its_move_to_stuck_is_left_to_feedback() {
                for (code, skipped) in [
                    ("text-changed-during-build", "relaunching"),
                    ("feedback-setup-failed", "not-building"),
                    ("feedback-launch-failed", "not-building"),
                ] {
                    let (rig, run) = round_moved();
                    rig.step(
                        &run,
                        &format!(
                            "stuck-stop {{\"code\":\"{code}\",\"stop\":{{\"reason\":\"said so\"}}}}"
                        ),
                    );
                    rig.write(
                        &run,
                        Event::Stuck {
                            reason: "said so".into(),
                            branch: None,
                            commits_ahead: None,
                        },
                    );
                    rig.moved(&run, State::Building, State::Stuck);
                    let events = rig.events(&run).len();
                    assert_eq!(
                        pass(&rig, &run),
                        ReconcileStep::Skipped { why: skipped },
                        "{code}"
                    );
                    assert_eq!(rig.events(&run).len(), events, "{code}");
                    assert!(calls(&rig).is_empty(), "{code}");
                    assert!(rig.fake.writes().is_empty(), "{code}");
                }
            }

            #[test]
            fn the_projects_own_login_assigned_is_what_a_claim_leaves() {
                let (rig, run) = building_run();
                rig.fake.set_assignees(REPO, ISSUE, &["Softfac-Bot"]);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                rig.fake.set_assignees(REPO, ISSUE, &[]);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn a_transition_in_flight_is_not_judged() {
                type Arrange = fn(&Rig, &RunId);
                let cases: Vec<(&str, Arrange)> = vec![
                    ("questions being posted", |rig, run| {
                        rig.step(run, "questions-commenting 0")
                    }),
                    ("questions posted", |rig, run| {
                        rig.write(
                            run,
                            Event::QuestionsPosted {
                                questions: "1. Which?".into(),
                            },
                        )
                    }),
                    ("stuck decided by another step", |rig, run| {
                        rig.step(
                            run,
                            "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
                        )
                    }),
                    ("approval withdrawn", |rig, run| {
                        rig.step(run, "approval-withdrawn")
                    }),
                    ("stop requested", |rig, run| rig.write(run, stop_line())),
                    ("a resume owed", |rig, run| {
                        rig.write(
                            run,
                            Event::SessionInterrupted {
                                resumes: 1,
                                relaunch: false,
                                run_ordinal: None,
                                branch: Some(BRANCH.into()),
                                t3_error: None,
                                ended_in_pass: 1,
                            },
                        )
                    }),
                    ("a feedback round decided and not launched", |rig, run| {
                        rig.write(run, pr_opened());
                        rig.moved(run, State::Building, State::PrOpen);
                        rig.write(run, round_decision());
                        rig.moved(run, State::PrOpen, State::Building);
                        rig.write(run, round_decision());
                    }),
                    (
                        "a feedback round whose move to building was written and whose decision was not written again",
                        |rig, run| {
                            rig.write(run, pr_opened());
                            rig.moved(run, State::Building, State::PrOpen);
                            rig.write(run, round_decision());
                            rig.moved(run, State::PrOpen, State::Building);
                        },
                    ),
                    ("a re-gate relaunch decided and not launched", |rig, run| {
                        rig.write(run, pr_opened());
                        rig.write(
                            run,
                            Event::RegateRelaunching {
                                attempt: 1,
                                branch: BRANCH.into(),
                                message: "The gate failed.".into(),
                            },
                        );
                    }),
                    ("a gate pass recorded", |rig, run| {
                        rig.ledger
                            .write(
                                run,
                                &Event::StepChanged {
                                    step: format!("gate-passed {SHA} 1"),
                                },
                                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
                            )
                            .unwrap();
                    }),
                ];
                for (name, arrange) in cases {
                    let (rig, run) = building_run();
                    arrange(&rig, &run);
                    rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
                    rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
                    let events = rig.events(&run).len();
                    let step = pass(&rig, &run);
                    assert!(
                        matches!(
                            step,
                            ReconcileStep::Skipped { .. } | ReconcileStep::Unchanged
                        ),
                        "{name}: {step:?}"
                    );
                    assert!(!rig.finished(&run), "{name}");
                    assert_eq!(rig.events(&run).len(), events, "{name}");
                    assert!(calls(&rig).is_empty(), "{name}");
                    assert!(rig.fake.writes().is_empty(), "{name}");
                }
            }

            #[test]
            fn a_run_in_triage_is_not_judged_for_its_label_or_assignee() {
                let rig = Rig::on_fake();
                let run = run_id(1);
                rig.step(&run, &format!("approved {LABELED_AT}"));
                rig.write(
                    &run,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.moved(&run, State::Ready, State::Triage);
                rig.fake.set_labels(REPO, ISSUE, &["factory:triage"]);
                rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Skipped {
                        why: "not-building"
                    }
                );
                assert!(rig.fake.calls().is_empty());
            }

            #[test]
            fn a_closed_issue_is_a_closing_and_not_a_removed_label() {
                let (rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.fake.set_closed(REPO, ISSUE, true);
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn a_stop_cut_short_is_finished_once_from_the_ledger() {
                let (rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &[]);
                rig.fake.fail(Op::CreateIssueComment, 1);
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert!(
                    rig.steps(&run)
                        .iter()
                        .any(|step| step.starts_with("stuck-commenting"))
                );
                assert_eq!(stuck_comments(&rig), 0);
                assert!(!rig.finished(&run));
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Stopped {
                        reason: LABEL_REMOVED.into()
                    }
                );
                assert_eq!(stuck_comments(&rig), 1);
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert_eq!(
                    rig.events(&run)
                        .iter()
                        .filter(|e| e.event == "finished")
                        .count(),
                    1
                );
            }

            #[test]
            fn a_failed_read_of_the_issue_is_an_error_with_nothing_written() {
                let (rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &["bug"]);
                rig.fake.fail(Op::Issue, 1);
                let events = rig.events(&run).len();
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(rig.events(&run).len(), events);
                assert!(calls(&rig).is_empty());
                assert!(rig.fake.writes().is_empty());
            }

            #[test]
            fn a_lost_lease_stops_nothing() {
                let (mut rig, run) = building_run();
                rig.fake.set_labels(REPO, ISSUE, &["bug"]);
                rig.guard = Box::new(Lost);
                let error = reconcile(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
                assert!(!rig.finished(&run));
                assert!(calls(&rig).is_empty());
            }
        }

        mod sweeping_a_resumed_run {
            use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeState};
            use foundry_proto::ids::SessionId;

            use super::*;
            use crate::factory::ledger::events::ResumedFrom;
            use crate::factory::ledger::testing::put_resume_ask;

            fn stuck_run() -> (Rig, RunId) {
                let (rig, run) = building_run();
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                (rig, run)
            }

            fn archives(rig: &Rig) -> usize {
                calls(rig)
                    .iter()
                    .filter(|call| matches!(call, Call::Archive { .. }))
                    .count()
            }

            fn ask_for(rig: &Rig, run: &RunId, state: ResumeState) {
                put_resume_ask(
                    &rig.ledger,
                    rig.machine,
                    1,
                    ResumeAsk {
                        run: run.clone(),
                        generation: 1,
                        session: SessionId::random(),
                        asked_by: ResumeAsker::Card {
                            machine: rig.machine,
                        },
                        message: None,
                        state,
                        used: Vec::new(),
                        public_reason: false,
                    },
                );
            }

            fn resume_in_place(rig: &Rig, from: &RunId, next: &RunId) {
                rig.write(
                    next,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.write(
                    next,
                    Event::SessionLaunched {
                        thread_id: SESSION.into(),
                        worktree: Some(WS.into()),
                        branch: Some(BRANCH.into()),
                        model_instance: None,
                        model: Some("opus".into()),
                        model_options: None,
                        resumed_from: Some(ResumedFrom {
                            run: from.to_string(),
                            branch: BRANCH.into(),
                        }),
                        base: None,
                        title: None,
                    },
                );
            }

            #[test]
            fn sweep_keeps_n_workspace_while_ask_starting() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                ask_for(&rig, &run, ResumeState::Starting);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn sweep_archives_once_the_ask_is_deleted() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                ask_for(&rig, &run, ResumeState::Deleted);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
            }

            #[test]
            fn sweep_keeps_n_workspace_while_n_plus_one_unfinished() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                resume_in_place(&rig, &run, &run_id(2));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn sweep_keeps_the_workspace_a_later_attempt_of_the_chain_runs_in() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                resume_in_place(&rig, &run, &run_id(2));
                finish(&rig, &run_id(2));
                resume_in_place(&rig, &run_id(2), &run_id(3));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(pass(&rig, &run_id(2)), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
                finish(&rig, &run_id(3));
                assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
            }

            #[test]
            fn sweep_keeps_the_workspace_a_later_attempt_is_being_resumed_in() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                resume_in_place(&rig, &run, &run_id(2));
                finish(&rig, &run_id(2));
                ask_for(&rig, &run_id(2), ResumeState::Starting);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(pass(&rig, &run_id(2)), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn sweep_archives_once_n_plus_one_has_finished() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                let next = run_id(2);
                resume_in_place(&rig, &run, &next);
                finish(&rig, &next);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
            }

            #[test]
            fn sweep_archives_a_replacement_left_behind_when_a_retry_won_first() {
                let (mut rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
                ask_for(
                    &rig,
                    &run,
                    ResumeState::Failed {
                        cause: foundry_proto::factory::ResumeFailure::Unreachable,
                        reason: None,
                    },
                );
                let next = run_id(2);
                rig.write(
                    &next,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.write(
                    &next,
                    Event::SessionLaunched {
                        thread_id: SessionId::random().to_string(),
                        worktree: Some(foundry_proto::ids::WorkspaceId::random().to_string()),
                        branch: Some("fac/7-2".into()),
                        model_instance: None,
                        model: Some("opus".into()),
                        model_options: None,
                        resumed_from: None,
                        base: None,
                        title: None,
                    },
                );
                let mut left = session_record(
                    rig.machine,
                    SessionId(uuid::Uuid::from_u128(0xc1)),
                    ws(),
                    foundry_proto::state::SessionState::Idle,
                );
                left.body.resumed_from = Some(SessionId(uuid::Uuid::parse_str(SESSION).unwrap()));
                left.body.run = Some(next);
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .session(left)
                    .build();
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
                assert_eq!(archives(&rig), 1);
            }

            #[test]
            fn end_kept_session_spares_resumed_session() {
                let (mut rig, run) = building_run();
                rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(calls(&rig).is_empty());
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .session(session_record(
                        rig.machine,
                        foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                        ws(),
                        foundry_proto::state::SessionState::Working,
                    ))
                    .build();
                ask_for(&rig, &run, ResumeState::Starting);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(calls(&rig).is_empty());
            }
        }

        // ----- a stuck run's workspace is kept until the issue leaves `stuck` -----

        mod a_stuck_runs_workspace {
            use super::*;

            fn stuck_run() -> (Rig, RunId) {
                let (rig, run) = building_run();
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                (rig, run)
            }

            fn archives(rig: &Rig) -> usize {
                calls(rig)
                    .iter()
                    .filter(|call| matches!(call, Call::Archive { .. }))
                    .count()
            }

            #[test]
            fn is_kept_while_the_issue_is_labelled_stuck() {
                let (rig, run) = stuck_run();
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                for _ in 0..3 {
                    assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                }
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn is_archived_by_force_once_the_label_leaves() {
                let (mut rig, run) = stuck_run();
                let events = rig.events(&run).len();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
                assert_eq!(archives(&rig), 1);
                assert_eq!(rig.events(&run).len(), events);
                rig.view = StoreView::builder().online(rig.machine).build();
                let reads = counted(&rig.fake, Op::Issue, ISSUE);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 1);
                assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), reads);
            }

            #[test]
            fn is_archived_once_the_issue_is_closed() {
                let (rig, run) = stuck_run();
                rig.fake.set_closed(REPO, ISSUE, true);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
            }

            #[test]
            fn is_archived_when_the_issue_is_gone() {
                use crate::factory::github::{Answer, FakeTracker, Hiding};
                let (rig, run) = stuck_run();
                let gone = Hiding::new(
                    std::sync::Arc::new(FakeTracker::answering([Answer::fail(
                        1,
                        "HTTP 404: Not Found",
                    )])),
                    std::sync::Arc::new(|text: &str| text.to_owned()),
                );
                let ctx = RunContext {
                    calls: Calls::new(&gone, &rig.worker, rig.guard.as_ref()),
                    ..rig.ctx()
                };
                assert_eq!(
                    reconcile(&ctx, &run).unwrap(),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
            }

            #[test]
            fn a_refused_read_of_the_issue_is_an_error_and_keeps_it() {
                let (rig, run) = stuck_run();
                rig.fake.fail(Op::Issue, 1);
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn a_failed_read_of_the_issue_keeps_it() {
                let (rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                rig.fake.fail(Op::Issue, 1);
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(archives(&rig), 0);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
            }

            #[test]
            fn is_not_asked_of_a_machine_given_up_on_and_waits_for_one_that_does_not_answer() {
                let (mut rig, run) = stuck_run();
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
                rig.view = cut_off(&rig, Duration::from_secs(60));
                rig.worker
                    .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                        "timed out".into(),
                    )));
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Waiting {
                        workspaces: vec![ws()]
                    }
                );
            }

            fn stuck_vims_run() -> (Rig, RunId) {
                let mut rig = Rig::on_fake();
                rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
                let run = run_id(1);
                built_at(&mut rig, &run, "vims");
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                (rig, run)
            }

            /// The stuck run's `finished` time, and a ledger whose wall clock reads `now`.
            fn on_host_at(rig: &mut Rig, run: &RunId) -> (u64, Arc<AtomicU64>) {
                let stopped = rig
                    .events(run)
                    .iter()
                    .rev()
                    .find(|e| e.event == "finished")
                    .expect("a finished stuck run")
                    .ms;
                let now = Arc::new(AtomicU64::new(stopped));
                let read = now.clone();
                rig.ledger = rig
                    .ledger
                    .clone()
                    .with_wall(Arc::new(move || read.load(AtomicOrdering::SeqCst)));
                (stopped, now)
            }

            const DAYS_14: u64 = 14 * 24 * 60 * 60 * 1000;

            #[test]
            fn on_a_host_is_removed_14_days_after_the_stop_though_the_issue_is_still_stuck() {
                let (mut rig, run) = stuck_vims_run();
                let (stopped, now) = on_host_at(&mut rig, &run);
                now.store(stopped + DAYS_14 - 1, AtomicOrdering::SeqCst);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
                now.store(stopped + DAYS_14, AtomicOrdering::SeqCst);
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
                assert_eq!(archives(&rig), 1);
            }

            #[test]
            fn on_a_host_is_removed_before_14_days_once_the_issue_leaves_stuck() {
                let (mut rig, run) = stuck_vims_run();
                on_host_at(&mut rig, &run);
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
            }

            #[test]
            fn on_the_fleet_is_kept_past_14_days_while_the_issue_is_stuck_though_the_project_is_now_on_vims()
             {
                let (mut rig, run) = stuck_run();
                let (stopped, now) = on_host_at(&mut rig, &run);
                rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
                now.store(stopped + 30 * DAYS_14, AtomicOrdering::SeqCst);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn a_run_ended_by_closing_its_issue_is_not_a_kept_stuck_run() {
                let (rig, run) = building_run();
                rig.fake.set_closed(REPO, ISSUE, true);
                assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
                assert_eq!(archives(&rig), 1);
            }

            #[test]
            fn a_finished_run_that_did_not_go_stuck_has_its_leftovers_archived() {
                let (mut rig, run) = pr_open_run();
                with_feedback_workspace(&mut rig, None);
                finish(&rig, &run);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![fws()]
                    }
                );
                assert_eq!(rig.fake.calls().len(), 0, "no read of GitHub for it");
            }
        }

        mod a_stuck_run_whose_machine_returns {
            use super::*;
            use foundry_proto::ids::SessionId;
            use foundry_proto::state::SessionState;

            fn session() -> SessionId {
                SessionId(uuid::Uuid::parse_str(SESSION).unwrap())
            }

            fn stuck_while_gone() -> (Rig, RunId) {
                let (mut rig, run) = building_run();
                rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                assert!(calls(&rig).is_empty());
                (rig, run)
            }

            fn back_with(rig: &Rig, state: SessionState) -> StoreView {
                StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .session(session_record(rig.machine, session(), ws(), state))
                    .build()
            }

            fn still_gone(rig: &Rig, span: Duration) -> StoreView {
                StoreView::builder()
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .session(session_record(
                        rig.machine,
                        session(),
                        ws(),
                        SessionState::Working,
                    ))
                    .unreachable(rig.machine, span)
                    .build()
            }

            fn ended(rig: &Rig) -> Vec<WorkspaceId> {
                calls(rig)
                    .iter()
                    .filter_map(|call| match call {
                        Call::EndSessions { workspace } => Some(*workspace),
                        _ => None,
                    })
                    .collect()
            }

            fn archives(rig: &Rig) -> usize {
                calls(rig)
                    .iter()
                    .filter(|call| matches!(call, Call::Archive { .. }))
                    .count()
            }

            #[test]
            fn has_its_session_ended_once_and_its_workspace_kept() {
                let (mut rig, run) = stuck_while_gone();
                let events = rig.events(&run).len();
                rig.view = back_with(&rig, SessionState::Working);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig), vec![ws()]);
                rig.view = back_with(&rig, SessionState::Finished);
                for _ in 0..3 {
                    assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                }
                assert_eq!(ended(&rig), vec![ws()]);
                assert_eq!(archives(&rig), 0);
                assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
                assert_eq!(rig.events(&run).len(), events);
            }

            #[test]
            fn asks_nothing_of_a_machine_still_unreachable() {
                let (mut rig, run) = stuck_while_gone();
                for span in [
                    crate::factory::runs::progress::UNREACHABLE_FOR,
                    Duration::from_secs(60),
                ] {
                    rig.view = still_gone(&rig, span);
                    assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                }
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn waits_for_a_machine_that_does_not_answer_and_asks_again() {
                let (mut rig, run) = stuck_while_gone();
                rig.view = back_with(&rig, SessionState::Idle);
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                        "timed out".into(),
                    )));
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Waiting {
                        workspaces: vec![ws()]
                    }
                );
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig), vec![ws(), ws()]);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn asks_nothing_when_the_stop_ended_the_session() {
                let (mut rig, run) = building_run();
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert_eq!(ended(&rig), vec![ws()]);
                rig.view = back_with(&rig, SessionState::Finished);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig), vec![ws()]);
            }

            #[test]
            fn is_archived_with_no_session_call_once_the_issue_leaves_stuck() {
                let (mut rig, run) = stuck_while_gone();
                rig.view = back_with(&rig, SessionState::Working);
                rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
                assert_eq!(
                    pass(&rig, &run),
                    ReconcileStep::Archived {
                        workspaces: vec![ws()]
                    }
                );
                assert!(ended(&rig).is_empty());
            }

            #[test]
            fn counts_a_workspace_the_machine_no_longer_holds_as_done() {
                let (mut rig, run) = stuck_while_gone();
                rig.view = back_with(&rig, SessionState::Working);
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Gone(
                        "workspace is not a live workspace of this machine".into(),
                    )));
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig), vec![ws()]);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn is_an_error_when_the_machine_refuses_the_end_for_another_reason() {
                let (mut rig, run) = stuck_while_gone();
                rig.view = back_with(&rig, SessionState::Working);
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                        "the holder is gone".into(),
                    )));
                assert!(reconcile(&rig.ctx(), &run).is_err());
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn asks_nothing_when_the_returned_machine_holds_no_record_of_the_session() {
                let (mut rig, run) = stuck_while_gone();
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .build();
                for _ in 0..3 {
                    assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                }
                assert!(calls(&rig).is_empty());
            }

            fn sent_while_gone() -> (Rig, RunId) {
                let mut rig = Rig::on_fake();
                let run = run_id(1);
                rig.step(&run, &format!("approved {LABELED_AT}"));
                rig.write(
                    &run,
                    Event::Claimed {
                        machine: rig.machine.to_string(),
                        github_user: LOGIN.into(),
                    },
                );
                rig.moved(&run, State::Ready, State::Triage);
                rig.step(&run, &format!("workspace-created {WS}"));
                rig.step(&run, "approval-rechecked");
                rig.step(&run, "launch-sending");
                rig.moved(&run, State::Triage, State::Building);
                rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
                rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
                rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                assert!(calls(&rig).is_empty());
                (rig, run)
            }

            fn back_with_turn(rig: &Rig, turn: bool) -> StoreView {
                let builder = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws(), BRANCH))
                    .session(session_record(
                        rig.machine,
                        session(),
                        ws(),
                        SessionState::Working,
                    ));
                if turn {
                    builder
                        .turn(foundry_proto::factory::SessionTurn {
                            session: session(),
                            workspace: ws(),
                            project: project_id(),
                            turn: 1,
                            prompts: 1,
                            question: false,
                        })
                        .build()
                } else {
                    builder.build()
                }
            }

            #[test]
            fn ends_the_workspaces_factory_session_of_a_launch_sent_with_no_session_recorded() {
                let (mut rig, run) = sent_while_gone();
                rig.view = back_with_turn(&rig, true);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig), vec![ws()]);
                assert_eq!(archives(&rig), 0);
            }

            #[test]
            fn asks_nothing_for_a_persons_session_in_the_workspace_of_a_launch_with_no_session_recorded()
             {
                let (mut rig, run) = sent_while_gone();
                rig.view = back_with_turn(&rig, false);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert!(calls(&rig).is_empty());
            }

            #[test]
            fn asks_nothing_of_a_host_for_a_run_claimed_at_it() {
                let mut rig = Rig::on_fake();
                rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
                let run = run_id(1);
                built_at(&mut rig, &run, "vims");
                rig.write(&run, stop_line());
                advance(&rig.ctx(), &run).unwrap();
                assert!(rig.finished(&run));
                let before = ended(&rig).len();
                rig.view = back_with(&rig, SessionState::Working);
                assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
                assert_eq!(ended(&rig).len(), before);
                assert_eq!(archives(&rig), 0);
            }
        }
    }

    // ----- a run of another repo -----

    mod a_run_of_another_repo {
        use super::*;

        #[test]
        fn is_skipped_before_anything_is_read_or_touched() {
            let mut rig = Rig::on_fake();
            let own = run_id(1);
            built(&mut rig, &own);
            rig.write(&own, stop_line());
            let other = RunId::new("rawphp/other", 8, 1).unwrap();
            let reads = rig.fake.calls().len();
            assert_eq!(
                advance(&rig.ctx(), &other).unwrap(),
                StopStep::Skipped { why: "other-repo" }
            );
            assert_eq!(
                reconcile(&rig.ctx(), &other).unwrap(),
                ReconcileStep::Skipped { why: "other-repo" }
            );
            assert_eq!(rig.fake.calls().len(), reads);
            assert!(calls(&rig).is_empty());
            assert!(rig.events(&other).is_empty());
        }

        #[test]
        fn is_judged_by_its_repo_whatever_the_case_of_the_name() {
            let mut rig = Rig::on_fake();
            let run = RunId::new("RawPHP/SoftFac", 8, 1).unwrap();
            built(&mut rig, &run);
            rig.write(&run, stop_line());
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap(),
                StopStep::Stuck { .. }
            ));
        }
    }

    mod typed_reconcile_step {
        use foundry_proto::factory::RunEvent;
        use serde_json::json;

        use super::super::{Recorded, step_text};
        use crate::factory::ledger::steps::end_forms::{ACCEPTED, LENIENT, REJECTED};
        use crate::factory::ledger::testing::run;

        fn event_of(text: &str) -> RunEvent {
            let event = RunEvent {
                run: run(8),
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

        fn recorded(text: &str) -> Recorded {
            Recorded::read(&[event_of(text)])
        }

        fn by_reconcile(variant: &str) -> bool {
            variant.starts_with("Reconcile")
        }

        fn id_of(text: &str) -> &str {
            let rest = text.split_once(' ').map_or("", |(_, rest)| rest);
            rest.split(' ').next().unwrap_or(rest)
        }

        #[test]
        fn every_accepted_and_lenient_form_is_read() {
            let mut read_rows = 0;
            for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
                if !by_reconcile(variant) {
                    continue;
                }
                read_rows += 1;
                let recorded = recorded(text);
                match *variant {
                    "ReconcileSessionEnded" => {
                        assert!(recorded.session_ended, "{text:?}");
                        assert!(recorded.archiving.is_empty() && recorded.done.is_empty());
                    }
                    "ReconcileEndRefused" => {
                        let id = text.strip_prefix("reconcile-end-refused ").unwrap();
                        assert_eq!(recorded.end_refused.keys().collect::<Vec<_>>(), [id]);
                        assert!(!recorded.session_ended && recorded.done.is_empty());
                    }
                    "ReconcileArchiving" => {
                        let id = text.strip_prefix("reconcile-archiving ").unwrap();
                        assert_eq!(recorded.archiving.iter().collect::<Vec<_>>(), [id]);
                        assert!(!recorded.session_ended && recorded.done.is_empty());
                    }
                    "ReconcileArchived" => {
                        let id = text.strip_prefix("reconcile-archived ").unwrap();
                        assert_eq!(recorded.done.iter().collect::<Vec<_>>(), [id]);
                        assert!(!recorded.session_ended && recorded.archiving.is_empty());
                    }
                    "ReconcileLeft" => {
                        assert_eq!(recorded.done.iter().collect::<Vec<_>>(), [id_of(text)]);
                        assert!(!recorded.session_ended && recorded.archiving.is_empty());
                    }
                    other => unreachable!("{other}"),
                }
            }
            assert!(read_rows > 0);
        }

        #[test]
        fn every_gate_and_build_form_leaves_nothing_recorded() {
            let mut passed_rows = 0;
            for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
                if by_reconcile(variant) {
                    continue;
                }
                passed_rows += 1;
                let recorded = recorded(text);
                assert!(
                    !recorded.session_ended
                        && recorded.archiving.is_empty()
                        && recorded.done.is_empty()
                        && recorded.end_refused.is_empty(),
                    "{variant}: {text:?}"
                );
            }
            assert!(passed_rows > 0);
        }

        #[test]
        fn every_rejected_form_leaves_nothing_recorded() {
            let mut passed_rows = 0;
            for (variant, text) in REJECTED {
                if by_reconcile(variant) {
                    passed_rows += 1;
                    let recorded = recorded(text);
                    assert!(
                        !recorded.session_ended
                            && recorded.archiving.is_empty()
                            && recorded.done.is_empty()
                            && recorded.end_refused.is_empty(),
                        "{text:?}"
                    );
                }
            }
            assert!(passed_rows > 0);
        }
    }
}
