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
mod tests;
