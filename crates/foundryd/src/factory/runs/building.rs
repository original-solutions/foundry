//! A run while its session builds.
//!
//! Ported from the result, reminder, questions and time-limit parts of the runner's
//! `src/runner/building.ts`. [`advance`] is one pass over a run whose session builds: it reads
//! the session's newest turn once, and acts on its result line. `Done` binds the session's pull
//! request to the run and hands it to the gate, `NeedsInfo` posts the questions, ends the
//! session, archives the build workspace by force and ends the run, and any other stop is
//! stuck. A turn with no result line is sent the one reminder first. [`time_limit`] ends a run
//! in `triage` or `building` that has worked longer than `limits.minutes`.
//!
//! A turn is acted on once. The last line written for a turn that leaves the run going is the
//! step `turn-read <n>` ([`steps::Step::TurnRead`]); every write before it carries its own marker, so a
//! pass cut short repeats nothing. A session that idles through a gate has its newest turn
//! read already and is sent nothing. A session idle with no turn ended may not have taken its
//! launch: when that launch is `start`'s (no interruption, and no feedback round owns the run),
//! `start`'s check of a launched session runs then ([`BuildStep::Launch`]), which asks for the
//! launch again by count, since the label moved to `building` with the start and the pass no
//! longer routes the run to `start`. Once the worker has taken it, or refused it as the count rose
//! ([`crate::factory::ledger::steps::Step::LaunchResent`], `LaunchTaken`), it is not asked for again.
//!
//! Where it differs from the runner:
//!
//! - A session is read by its turn, not by a thread's run status. The fleet's session state
//!   and newest turn say what the runner's `status.run` did: `starting` and `working` are the
//!   runner's active runs, `idle` is a run that ended, `finished` and `failed` are a session
//!   whose process ended (an interruption, which `resume` decides: nothing is written, and only
//!   a `Done` result in the newest unread turn is acted on, as the runner's `endedBadlyNow`
//!   lets a done message win). A turn number stands where the runner's run ordinal did: the
//!   reminder is owed for the turn that ended without a result line (`result-line-reminding
//!   <n>`), and a run whose reminder was begun reads a newer turn as the reminder having
//!   arrived. The runner's `paused` run (a person stopped it in T3), its `agent died` resume,
//!   rate limits and the rolled-back status have no counterpart: P1 marks a session `stuck`
//!   after 10 minutes of silence, and the factory leaves it alone (`limits.minutes` ends it).
//! - A session that waits for a person is stuck at once, with its question as the session text
//!   ([`SESSION_WAITING`]). Permissions are skipped and the session's `PermissionRequest` hook
//!   refuses what bypass mode still asks about, so nothing should ask; when a permission dialog
//!   shows after all, the question names the tool and its command (#624).
//! - A run with no session recorded is `start`'s while it is in `triage` ([`BuildStep::Running`]);
//!   in any later state the ledger is broken and the pass is a [`RunError::Invalid`], where the
//!   runner's `NoSessionError` stood.
//! - A run in a state another step owns is [`BuildStep::Skipped`], where the runner returned a
//!   `NotBuildingError`: a finished run, a stop asked for (`stop` owns it), an interruption or
//!   a relaunch decided (`resume` owns it), and `pr-open` (gating and feedback own it).
//! - A pull request is bound to the run by its branch: the launch line's, the one it resumed
//!   from, and any `branch_bound` line. Not ported: `madeBySession` (a pull request found on a
//!   worktree's HEAD), the launch-branch of a worktree path, a Paradev Cloud launch branch,
//!   `earlierAttempts` and `otherRunHas`. A Foundry workspace is made on its branch, so a
//!   session has no other.
//! - The reminder is sent with the turn's prompt count, so a reminder whose line was typed is
//!   refused with the count risen instead of typed twice (the runner's command id). A refusal
//!   that typed nothing and will be refused again (`BodyWithoutPath`, `SecretsUnreadable`) is
//!   final and stuck; a send that failed may have typed and is an error, sent again next pass
//!   under the same count.
//! - `limits.minutes` counts a run that has reported its pull request: the runner's
//!   `pr-reported` skip is dropped (the spec), and [`Seen::worked_ms`] leaves out the gate and
//!   the checks. The time is taken from the timestamps the events carry, as the spec says:
//!   the running stint ends at the system's wall clock, the base the ledger stamps with
//!   ([`time_limit`] reads it; [`time_limit_at`] is given it), and `ctx.clock`, the
//!   sleep-counting clock, is not read at all, since its readings are never compared with a
//!   stored record. [`elapsed_ms`](crate::factory::text::elapsed_ms) never counts a negative
//!   span. A begun stuck path or questions comment is `advance`'s to finish while it can (an
//!   idle session with its newest turn unread since the launch), not taken over with the
//!   time-limit words. Questions already posted it finishes from the ledger alone, whatever
//!   the session shows.
//!   The runner asked the thread for how recently the session was active and said so in the
//!   reason; Foundry has no such read, so the reason is the plain [`messages::TIME_LIMIT`] and
//!   the runner's cases about a busy or an idle session, a thread archived or unreadable, and
//!   a run of another repo (`WrongRepoError`) have no counterpart. The branch in the stop is
//!   the launch line's, `Stop::branch` prepared as the stuck path's other texts are.
//! - A reminder is a keyed send (`result-line-reminder <n>`) through the shared `send_once`, so a
//!   forward and a reminder each wait while the other may have typed (one message at a time
//!   per session). `result-line-reminding <n>`, `turn-read <n>` and `result-line-reminded` are
//!   the decision's record. The turn is recorded read before the reminder is recorded sent, so
//!   a pass cut between the two neither hangs nor goes stuck on the turn it reminded. A reminder
//!   the worker refused as `NotIdle` is sent again while the session's turn is the same; a
//!   newer turn answers a begun reminder whichever message started it, as in the runner, and
//!   one that ends with no line is stuck with the run's own reason.
//! - Putting the session's pull request back to draft: the runner decides what GitHub refusing
//!   means, Foundry what GitHub being unreachable means. A rate limit, a timeout, a refused
//!   login, `gh` not starting, an answer that cannot be read, and a `gh` failure that got no
//!   answer from GitHub (a 5xx, a signal kill, an oversized answer, a failed connection) are
//!   an error with nothing more written, and the next pass asks again; for the last, the pull
//!   request is read again first, and a draft now goes on. `NotFound` and any other `gh`
//!   failure (status 1 and a reason) read the pull request again: that read failing is the
//!   error, a draft now goes on, one open and not a draft is stuck in the runner's words
//!   ("it is not a draft"), and one gone is stuck as one that does not exist. A call that
//!   succeeds reads it again too, since the tracker's `Ok` also means "no longer open", and a
//!   failed read is that read's error. Whatever the call did, one merged or closed meanwhile
//!   ends the run as a first read that found it so does. A pull request
//!   GitHub never answers about is ended by `limits.minutes`.
//! - The runner's case of a run with no ordinal and no result line, stuck at once, has no
//!   counterpart: a turn always has a number. Its cases about a run a person stopped
//!   (`stop-run.sh`), a run whose agent process died, `refused before anything is read`, the
//!   pull request a session leaves, a branch an earlier attempt's session made and a Paradev
//!   Cloud launch branch are the `stop` and `resume` steps', or T3's (tasks 24 and 28); the
//!   runner's `watch` is the text check, which another task owns. A merged or closed pull
//!   request and a closed issue (`advance: a closed issue`) are carried out by the shared
//!   [`end_run`], [`abandon`] and [`end_own_merge`]; the cases
//!   here are Foundry's own.

use std::time::Duration;

use foundry_proto::factory::{RunEvent, RunId, SessionTurn};
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;

use super::activity::{MachineWaits, read_machine_waits};
use super::binding::{self, Unbound};
use super::progress::{self, Seen, SendTries, pending_relaunch, read_progress};
use super::resumed::{self, Carried};
use super::round::stuck_step;
use super::ruling::{self, Dispute};
use super::start::{self, StartStep};
use super::stuck::StuckCode;
use super::{
    ActionPayload, Closing, Issue, Progress, RunContext, RunError, Stop, abandon, apply_actions,
    closed_issue, closed_issue_live, end_own_merge, end_run, finish_building, finish_decision,
    finish_reason, go_stuck, machine_gone, orphaned, pending_send, progress_from,
    record_send_typed, recorded_decision, recorded_reason, send_once, session_id,
    settle_pending_sends, stop_session, wind_up_orphaned, workspace_id,
};
use super::{feedback, gating};
use crate::factory::arbiter;
use crate::factory::github::read::is_safe_branch_name;
use crate::factory::github::{OtherKind, TrackerError};
use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome, names};
use crate::factory::ledger::steps;
use crate::factory::lifecycle::{Event as LifecycleEvent, State, transition};
use crate::factory::messages::{
    self, SESSION_GONE, WRONG_ACCOUNT, WRONG_ACCOUNT_PREFIX, prepare_session_text, prepared,
    time_limit_reason,
};
use crate::factory::placing;
use crate::sessions::factory::SendRefused;
use crate::sessions::result_line::{self, NO_MESSAGE, NO_RESULT_LINE, SAID_STUCK, SessionResult};
use crate::sessions::turns::TurnText;

/// The public reason of a session that stopped to wait for a person.
pub const SESSION_WAITING: &str = "the session stopped to wait for a person";

/// What one pass of [`advance`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildStep {
    /// The session works, waits for a person to act on nothing, or its newest turn was read
    /// already. Nothing decided.
    Running,
    /// The newest turn ended with no result line and the one reminder was sent.
    Reminded,
    /// The session's pull request is bound to the run and waits for the gate (also when a
    /// recorded gate pass is not finished: the gate finishes it).
    ReadyForGate {
        pr: u64,
        url: String,
    },
    /// Questions on the issue, session ended, workspace archived by force, run ended
    /// `needs-info`.
    NeedsInfo,
    /// The run went stuck; `reason` is what the ledger records.
    Stuck {
        reason: String,
    },
    /// The session's process ended, or the session is gone, before a result line was read: an
    /// interruption, which `resume` decides. Nothing written.
    Interrupted,
    /// Not this step's run: nothing written.
    Skipped {
        reason: String,
    },
    /// A person closed the issue: the run is ended.
    Abandoned,
    /// The run's pull request was merged or closed (or its own merge closed the issue): the run
    /// is ended.
    Ended,
    /// No turn ended and the session's launch is `start`'s: what `start`'s check of a launched
    /// session did, which asks for the launch again by count when the session has not taken it
    /// (the spec's step 3).
    Launch(StartStep),
    Ruling(super::ruling::Ruling),
}

/// What [`time_limit`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitStep {
    /// The run has not worked longer than its limit.
    Within,
    /// The run passed its limit and went stuck.
    Stopped { reason: String },
    /// The run passed its limit, and a person had closed its issue: the run was abandoned.
    Abandoned,
    /// The run passed its limit, and its own merged pull request had closed the issue: the run
    /// ended as merged.
    Ended,
    /// Not a run the limit applies to: nothing was written.
    Skipped { reason: String },
}

/// One pass over `run`, whose session builds. See the module's words.
pub fn advance(ctx: &RunContext<'_>, run: &RunId) -> Result<BuildStep, RunError> {
    let issue = run.issue();
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if let Some(reason) = not_this_steps(run, &seen) {
        return Ok(BuildStep::Skipped { reason });
    }
    // A closed issue is a person's move, or the run's own merged pull request, which ends the
    // run here unless a recorded pass has the gate finish it.
    let (closing, detail) = closed_issue(ctx, run, &seen)?;
    match closing {
        Closing::PersonsMove => {
            abandon(ctx, run, &seen, CauseStep::Advance)?;
            return Ok(BuildStep::Abandoned);
        }
        Closing::OwnMerge(pull) if seen.pass.is_none() => {
            end_own_merge(ctx, run, &seen, CauseStep::Advance, &pull)?;
            return Ok(BuildStep::Ended);
        }
        Closing::OwnMerge(_) | Closing::Open => {}
    }
    let mut at = progress_from(run, CauseStep::Advance, &seen, State::Triage);
    // A stuck decision an older version recorded for a run it left in `needs-info` is not
    // carried out: that run is ended below and the issue stays `needs-info`.
    if at.state != State::NeedsInfo && (seen.stuck.is_some() || seen.stuck_stop.is_some()) {
        return finish_begun_stuck(ctx, run, &seen, &mut at);
    }
    // `state_changed` is the commit marker: a run in `needs-info` has had every write done, and
    // a person may have changed the issue since, so it is ended and nothing is written on GitHub.
    if at.state == State::NeedsInfo {
        release_old_claim(ctx, issue, detail)?;
        end_needs_info(ctx, &at)?;
        return Ok(BuildStep::NeedsInfo);
    }
    // The questions are on the issue and the move to `needs-info` was cut short after them: the
    // ledger alone finishes it, whatever the session shows, as `finish_begun_stuck` finishes a
    // begun stuck path. `time_limit` leaves such a run to this.
    if at.state == State::Building && seen.questions_posted {
        return finish_posted_questions(ctx, run, &mut at);
    }
    let Some(thread) = seen.thread_id.clone() else {
        // The launch is `start`'s while the run is in `triage`; a building run with no session
        // is a ledger that cannot be right.
        return if at.state == State::Triage {
            Ok(BuildStep::Running)
        } else {
            Err(RunError::Invalid(format!(
                "run {run} is {} with no session recorded",
                at.state
            )))
        };
    };
    let waits_on_owed = seen.owed_send().is_some()
        && session_id(&thread)
            .ok()
            .and_then(|session| ctx.view.session_state(session))
            == Some(SessionState::WaitingForYou);
    if seen.pass.is_some()
        && !waits_on_owed
        && let Some(last) = &seen.last_pr
    {
        return Ok(BuildStep::ReadyForGate {
            pr: last.pr,
            url: last.url.clone(),
        });
    }
    if at.state == State::Triage {
        // `start` looks at the issue text again before the launch is sent. A launch it has not done that
        // for is left to it, so this cannot give the run its `building` label around the check.
        if !seen.rechecked {
            return Ok(BuildStep::Running);
        }
        finish_building(ctx, issue, &mut at)?;
    }
    let session = session_id(&thread)?;
    if at.state == State::Building && super::ruling::owns(&events) {
        return Ok(BuildStep::Ruling(super::ruling::Ruling::InFlight));
    }
    // A host that launched nothing, because the script that launches a turn ran, failed and
    // left no trace, or that cannot start again the workspace a turn sleeps in, is a result and
    // never run again: the run is stuck with its output, and no resume is spent (the session
    // reads as working, so `resume` never sees an end). This
    // covers every turn: a failed gate records no pass and a send-back clears one, so the
    // session a gate sent a failure into is followed here, not by the gate.
    if let Some(output) = ctx.view.session_refused(session) {
        let reason = messages::output_reason(messages::TURN_REFUSED, &output);
        let stop = Stop {
            reason,
            session_text: Some(messages::prepare_output_tail(&output)),
            recorded_text: Some(crate::factory::text::sanitize(&output, true)),
            ..Stop::default()
        };
        let reason = recorded_reason(&stop);
        return Ok(stuck_step(
            go_stuck(ctx, issue, &mut at, StuckCode::TurnRefused, stop, None)?,
            BuildStep::Stuck { reason },
            BuildStep::Abandoned,
            BuildStep::Ended,
        ));
    }
    let Some(state) = ctx.view.session_state(session) else {
        return interrupted(ctx, run, &seen);
    };
    let turn = ctx.view.session_turn(session).cloned();
    let read = seen.turn_read;
    let waiting = |turn: &Option<SessionTurn>| turn.as_ref().is_some_and(|turn| turn.question);
    let owed = seen.owed_send();
    let taken_while_owed =
        |turn: &SessionTurn| owed.is_some_and(|owed| turn.turn > u64::from(owed.run_ordinal));
    let step = Step {
        ctx,
        run,
        seen: &seen,
        session,
        resumed_unread: super::resume::resumed_unread(&events),
    };
    match state {
        // P1 marks a session stuck after 10 minutes of silence, and a long build is silent for
        // longer: the factory does nothing, and `limits.minutes` ends the run.
        SessionState::Stuck | SessionState::Starting | SessionState::Working => step.at_work(),
        // A machine that cannot be reached is `resume`'s to measure until a pull request is
        // reported. Then the pull request stays with the gate, which reads a gate in flight on
        // that machine when the session was at rest there. A session that may be at work keeps
        // the run running, and `limits.minutes` ends it: `resume`'s 15-minute rule does not run
        // once a pull request is reported (#367).
        SessionState::Unreachable if gating::at_rest(&seen, turn.as_ref()) => {
            Ok(step.read_already())
        }
        SessionState::Unreachable => step.at_work(),
        SessionState::WaitingForYou => step.waiting(&mut at, turn.as_ref()),
        SessionState::Idle => {
            if waiting(&turn) {
                return step.waiting(&mut at, turn.as_ref());
            }
            match turn_to_act_on(ctx, read, session) {
                Some(turn) if taken_while_owed(&turn) => Ok(step.read_already()),
                Some(turn) => step.act(&mut at, &turn),
                // The newest turn was read already.
                None if turn.as_ref().is_some_and(|turn| turn.turn > 0) => Ok(step.read_already()),
                // No turn ended yet. The label moved to `building` with the start, so the
                // launch the session may not have taken is asked for again here with `start`'s
                // check (the spec's step 3), which decides by the session's count. Only
                // `start`'s own launch: a run that has had an interruption is `resume`'s, and a
                // session a feedback round launched is the round's, each with its own words.
                // `start`'s check asks no more once the worker has taken the launch or refused it
                // because the count rose. This pass's guards and reads stand: `start`'s own pass
                // is not run again. Each ask comes a full pass after the send before it and the
                // worker decides, as the spec's step 3 says; P1 documents that a line typed and
                // not yet counted can still be typed twice (`SendRefused::Failed`).
                None if seen.interruption.is_none() && !feedback::round_owns(&events) => Ok(
                    BuildStep::Launch(start::launched(ctx, run, &seen, &events, &mut at)?),
                ),
                None => Ok(BuildStep::Running),
            }
        }
        SessionState::Finished | SessionState::Failed => {
            let Some(turn) = turn.filter(|turn| unread(turn, read)) else {
                return Ok(step.read_already_or(BuildStep::Interrupted));
            };
            if taken_while_owed(&turn) {
                return Ok(step.read_already());
            }
            // The session's process ended, which `resume` decides, unless its last words are
            // the result: a done message wins over the way the session ended.
            let message = read_turn(ctx, session, turn.turn)?.message;
            match result_line::read(Some(&message), ctx.repo()) {
                SessionResult::Done { pr, url } if !step.carried(&turn)?.holds_the_turn() => {
                    step.done(&mut at, &turn, pr, &url, &message)
                }
                _ => interrupted(ctx, run, &seen),
            }
        }
    }
}

/// Why a run is not this step's, or `None` for one that is.
fn not_this_steps(run: &RunId, seen: &Seen) -> Option<String> {
    let reason = if seen.finished {
        "is finished"
    } else if seen.stop_requested {
        "was asked to stop, which the stop step carries out"
    } else if seen
        .interruption
        .as_ref()
        .is_some_and(|interruption| interruption.relaunch || !interruption.sent)
        || pending_relaunch(seen).is_some()
    {
        "has an interruption or a relaunch decided, which the resume step carries out"
    } else {
        return match seen.state {
            Some(State::Triage | State::Building | State::NeedsInfo) => None,
            Some(State::Stuck) if seen.stuck.is_some() || seen.stuck_stop.is_some() => None,
            state => Some(format!(
                "run {run} is in state {}, which another step owns",
                state.map_or("none", State::name)
            )),
        };
    };
    Some(format!("run {run} {reason}"))
}

/// The final message and the question of turn `n` of `session`.
fn read_turn(ctx: &RunContext<'_>, session: SessionId, n: u64) -> Result<TurnText, RunError> {
    Ok(ctx.worker()?.turn(session, n)?)
}

/// Whether the first non-empty line of what a stuck session said is the one the launch message
/// asks for when `gh` acts as another account.
fn says_wrong_account(session_text: Option<&str>) -> bool {
    session_text
        .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
        .is_some_and(|line| line.starts_with(WRONG_ACCOUNT_PREFIX))
}

/// Whether the session ended without any result line: no message, or a last line that is none
/// of the three. A malformed `FACTORY-DONE`, or questions with no questions, is not this.
fn lacks_result_line(reason: &str) -> bool {
    reason == NO_MESSAGE || reason == NO_RESULT_LINE
}

/// The key of the reminder for turn `n` in the sends of a session, as `send_once` keeps them.
fn reminder_key(n: u64) -> String {
    format!("result-line-reminder {n}")
}

const SERVER_ERROR: &str = "server_error";

const RETRY_WAIT_MINUTES: [u64; steps::SERVER_ERROR_RETRIES as usize] =
    [0, 1, 2, 5, 10, 20, 40, 60, 60, 60, 60, 60];

fn server_error_retry_key(n: u64) -> String {
    format!("server-error-retry {n}")
}

#[derive(Clone, Copy)]
struct ServerErrorRetry {
    k: u32,
    turn: u64,
    failed_ms: u64,
}

impl ServerErrorRetry {
    fn due_ms(self) -> u64 {
        let wait = usize::try_from(self.k)
            .ok()
            .and_then(|k| RETRY_WAIT_MINUTES.get(k.checked_sub(1)?))
            .copied()
            .unwrap_or(0);
        self.failed_ms.saturating_add(wait.saturating_mul(60_000))
    }
}

fn server_error_streak(events: &[RunEvent]) -> Option<ServerErrorRetry> {
    let mut last: Option<ServerErrorRetry> = None;
    for event in events {
        if event.event == names::SESSION_LAUNCHED {
            last = None;
            continue;
        }
        let Some(text) = progress::step_text(event) else {
            continue;
        };
        match steps::Step::parse(&text) {
            steps::Step::ServerErrorRetry { k, n, .. }
                if last.is_none_or(|last| last.turn != n) =>
            {
                last = Some(ServerErrorRetry {
                    k,
                    turn: n,
                    failed_ms: event.ms,
                });
            }
            steps::Step::TurnRead { n } if last.is_some_and(|last| last.turn != n) => last = None,
            _ => {}
        }
    }
    last
}

pub(crate) fn server_error_waits(events: &[RunEvent], now_ms: u64) -> Vec<(u64, u64)> {
    let mut waits = Vec::new();
    let mut open: Option<(u64, u64)> = None;
    for event in events {
        let ended = if event.event == names::SESSION_LAUNCHED {
            true
        } else {
            match progress::step_text(event).map(|text| steps::Step::parse(&text)) {
                Some(steps::Step::ServerErrorRetry { n, .. }) => {
                    if let Some((from, _)) = open {
                        waits.push((from, event.ms));
                    }
                    open = Some((event.ms, n));
                    false
                }
                Some(steps::Step::SendIntent { key, .. }) => {
                    open.is_some_and(|(_, n)| key == server_error_retry_key(n))
                }
                Some(steps::Step::TurnRead { .. }) => true,
                _ => false,
            }
        };
        if ended && let Some((from, _)) = open.take() {
            waits.push((from, event.ms));
        }
    }
    if let Some((from, _)) = open {
        waits.push((from, now_ms));
    }
    waits
}

pub(crate) const SANDBOX_WAIT: Duration = Duration::from_secs(15 * 60);

struct SandboxWaits {
    ended: Vec<(u64, u64)>,
    open: Option<u64>,
}

fn read_sandbox_waits(events: &[RunEvent]) -> SandboxWaits {
    let mut waits = SandboxWaits {
        ended: Vec::new(),
        open: None,
    };
    for event in events {
        let step = progress::step_text(event).map(|text| steps::Step::parse(&text));
        if step == Some(steps::Step::SandboxWaiting) {
            waits.open.get_or_insert(event.ms);
            continue;
        }
        let ended = event.event == names::SESSION_LAUNCHED
            || matches!(
                step,
                Some(
                    steps::Step::WorkspaceRequested { .. }
                        | steps::Step::WorkspaceCreated { .. }
                        | steps::Step::RoundArchiving { .. }
                        | steps::Step::RoundRequested { .. }
                        | steps::Step::RoundWorkspace { .. }
                )
            );
        if ended && let Some(from) = waits.open.take() {
            waits.ended.push((from, event.ms));
        }
    }
    waits
}

pub(crate) fn sandbox_waits(events: &[RunEvent], now_ms: u64) -> Vec<(u64, u64)> {
    let SandboxWaits { mut ended, open } = read_sandbox_waits(events);
    ended.extend(open.map(|from| (from, now_ms)));
    let longest = SANDBOX_WAIT.as_millis() as u64;
    ended
        .into_iter()
        .map(|(from, to)| (from, to.min(from.saturating_add(longest))))
        .collect()
}

pub(crate) fn waits_for_a_machine(events: &[RunEvent]) -> bool {
    read_machine_waits(events).open.is_some()
}

fn machine_waits(events: &[RunEvent], now_ms: u64) -> Vec<(u64, u64)> {
    let MachineWaits { mut ended, open } = read_machine_waits(events);
    ended.extend(open.map(|from| (from, now_ms)));
    ended
}

pub(crate) fn note_machine_wait(
    ctx: &RunContext<'_>,
    run: &RunId,
    cause: CauseStep,
    refused: &placing::Refused,
) -> Result<(), RunError> {
    if refused.allowed == placing::Allowed::Any && !refused.unheard {
        return end_machine_wait(ctx, run, cause);
    }
    open_machine_wait(ctx, run, cause)
}

pub(crate) fn open_machine_wait(
    ctx: &RunContext<'_>,
    run: &RunId,
    cause: CauseStep,
) -> Result<(), RunError> {
    if waits_for_a_machine(&ctx.ledger.read(run)?) {
        return Ok(());
    }
    write_machine_wait(ctx, run, &Cause::new(cause, "machine-waiting"))
}

pub(super) fn write_machine_wait(
    ctx: &RunContext<'_>,
    run: &RunId,
    cause: &Cause,
) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, &steps::Step::MachineWaiting, cause)
}

pub(crate) fn end_machine_wait(
    ctx: &RunContext<'_>,
    run: &RunId,
    cause: CauseStep,
) -> Result<(), RunError> {
    if !waits_for_a_machine(&ctx.ledger.read(run)?) {
        return Ok(());
    }
    write_machine_wait_over(ctx, run, &Cause::new(cause, "machine-wait-over"))
}

fn interrupted(ctx: &RunContext<'_>, run: &RunId, seen: &Seen) -> Result<BuildStep, RunError> {
    end_waits(ctx, run, seen, CauseStep::Advance, progress::SESSION_ENDED)?;
    Ok(BuildStep::Interrupted)
}

pub(super) fn end_waits(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    step: CauseStep,
    reason: &str,
) -> Result<(), RunError> {
    if seen.gate_queue_holds {
        return write_machine_wait_over(ctx, run, &Cause::new(step, reason));
    }
    end_machine_wait(ctx, run, step)
}

pub(super) fn write_machine_wait_over(
    ctx: &RunContext<'_>,
    run: &RunId,
    cause: &Cause,
) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, &steps::Step::MachineWaitOver, cause)
}

pub(crate) fn excused_waits(events: &[RunEvent], now_ms: u64) -> Vec<(u64, u64)> {
    let mut waits = server_error_waits(events, now_ms);
    waits.extend(sandbox_waits(events, now_ms));
    waits.extend(machine_waits(events, now_ms));
    waits
}

pub(super) fn sandbox_waiting_since(events: &[RunEvent]) -> Option<u64> {
    read_sandbox_waits(events).open
}

/// Gives back an issue that an older version's claim left `factory:building` and assigned to
/// the login for a run now left in `needs-info`. Only that exact shape is touched; anything else
/// is a person's. The writes are judged on a live read ([`Issue::live`]), and a closed issue is
/// written nothing.
fn release_old_claim(
    ctx: &RunContext<'_>,
    issue: u64,
    read: Option<Issue>,
) -> Result<(), RunError> {
    let detail = match read {
        Some(read) => read.live(ctx)?,
        None => ctx.tracker()?.issue(ctx.repo(), issue)?,
    };
    let ours =
        detail.assignees.len() == 1 && ctx.project.identity().is_own_login(&detail.assignees[0]);
    if detail.state == Some(State::Building) && ours && !detail.closed {
        ctx.set_state(issue, State::NeedsInfo)?;
        ctx.unassign(issue)?;
    }
    Ok(())
}

/// Ends a run whose questions are on the issue: the session is ended, its workspace archived by
/// force, and the ledger finished as `needs-info`. Nothing is written on GitHub: the questions,
/// the label and the release were done before `state_changed`, which is what says so. An archive
/// that fails is an error with nothing written, so the next call ends the run.
fn end_needs_info(ctx: &RunContext<'_>, at: &Progress) -> Result<(), RunError> {
    stop_session(ctx, at)?;
    if let Some(workspace) = &at.worktree {
        let workspace = workspace_id(workspace)?;
        if !machine_gone(ctx, workspace, at.machine.as_deref()) {
            ctx.archive(workspace)?;
        }
    }
    ctx.ledger.finish(
        &at.run,
        Outcome::NeedsInfo,
        None,
        None,
        &Cause::new(CauseStep::Advance, "questions-asked"),
        None,
    )?;
    Ok(())
}

/// Finishes the move to `needs-info` of a run whose questions are on the issue: the label, the
/// release and the status comment, then the end. The session is not read, and the transition is
/// given no questions: `apply_actions` skips posting them once `questions_posted` is in the
/// ledger, so their text is never used.
pub(super) fn finish_posted_questions(
    ctx: &RunContext<'_>,
    run: &RunId,
    at: &mut Progress,
) -> Result<BuildStep, RunError> {
    let questions = String::new();
    let (_, actions) = transition(at.state, &LifecycleEvent::QuestionsRaised { questions })?;
    apply_actions(
        ctx,
        run.issue(),
        at,
        &actions,
        &Cause::new(CauseStep::Advance, "questions-asked"),
        &ActionPayload::default(),
    )?;
    end_needs_info(ctx, at)?;
    Ok(BuildStep::NeedsInfo)
}

/// Carries out the stuck path the ledger shows begun, with the words it recorded. The session's
/// text is not in the decision (its turn's, read again here); a read that fails posts the reason
/// alone.
fn finish_begun_stuck(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    at: &mut Progress,
) -> Result<BuildStep, RunError> {
    let issue = run.issue();
    if let Some(reason) = &seen.stuck {
        let end = finish_reason(ctx, issue, at, reason)?;
        return Ok(stuck_step(
            end,
            BuildStep::Stuck {
                reason: reason.clone(),
            },
            BuildStep::Abandoned,
            BuildStep::Ended,
        ));
    }
    let Some(decision) = recorded_decision(run, seen)? else {
        return Err(RunError::Invalid(format!("run {run} has no stuck path")));
    };
    let session_text = session_text_again(ctx, seen, &decision.code)?;
    let (reason, end) = finish_decision(
        ctx,
        issue,
        at,
        decision,
        seen.stuck_detail.clone(),
        session_text,
    )?;
    Ok(stuck_step(
        end,
        BuildStep::Stuck { reason },
        BuildStep::Abandoned,
        BuildStep::Ended,
    ))
}

/// What the session said that a stuck path with `code` quotes, read again from the session's
/// newest turn and prepared. `None` when the code quotes none, or the turn cannot be read.
fn session_text_again(
    ctx: &RunContext<'_>,
    seen: &Seen,
    code: &StuckCode,
) -> Result<Option<String>, RunError> {
    if !matches!(
        code,
        StuckCode::SessionWaiting
            | StuckCode::PrNotBound
            | StuckCode::SessionStuck
            | StuckCode::SessionWrongAccount
            | StuckCode::SessionApiError
    ) {
        return Ok(None);
    }
    let Some(thread) = &seen.thread_id else {
        return Ok(None);
    };
    let session = session_id(thread)?;
    let Some(turn) = ctx.view.session_turn(session) else {
        return Ok(None);
    };
    let text = match read_turn(ctx, session, turn.turn) {
        Ok(text) => text,
        Err(error @ RunError::LeaseLost(_)) => return Err(error),
        Err(_) => return Ok(None),
    };
    let said = if *code == StuckCode::SessionWaiting {
        text.question
    } else if matches!(code, StuckCode::PrNotBound | StuckCode::SessionApiError) {
        Some(text.message)
    } else {
        match result_line::read(Some(&text.message), ctx.repo()) {
            SessionResult::Stuck { session_text, .. } => session_text,
            _ => Some(text.message),
        }
    };
    Ok(said.as_deref().and_then(prepared))
}

/// The stop of a pull request that is not the run's: the factory's words, the detail the
/// public must not read, and what the session said.
fn unbound_stop(unbound: Unbound, message: &str) -> Stop {
    Stop {
        session_text: prepared(message),
        ..unbound.stop()
    }
}

/// What a pass over one session knows.
struct Step<'a, 'b> {
    ctx: &'a RunContext<'b>,
    run: &'a RunId,
    seen: &'a Seen,
    session: SessionId,
    resumed_unread: bool,
}

impl Step<'_, '_> {
    fn cause(&self, reason: &str) -> Cause {
        Cause::new(CauseStep::Advance, reason)
    }

    /// The turn acted on, recorded as the last line of acting on it.
    fn mark_read(&self, n: u64) -> Result<(), RunError> {
        self.ctx.write_step(
            self.run,
            &steps::Step::TurnRead { n },
            &self.cause("turn-read"),
        )
    }

    /// The step of a session whose newest turn was read already: a pull request waiting for
    /// its gate stays so, and nothing is sent to a session that idles through it.
    fn read_already(&self) -> BuildStep {
        self.read_already_or(BuildStep::Running)
    }

    fn read_already_or(&self, otherwise: BuildStep) -> BuildStep {
        match &self.seen.last_pr {
            Some(last) if self.seen.pr_reported && !self.resumed_unread => {
                BuildStep::ReadyForGate {
                    pr: last.pr,
                    url: last.url.clone(),
                }
            }
            _ => otherwise,
        }
    }

    /// The run goes stuck under `code`, with `stop`.
    fn stuck(&self, at: &mut Progress, code: StuckCode, stop: Stop) -> Result<BuildStep, RunError> {
        let reason = recorded_reason(&stop);
        Ok(stuck_step(
            go_stuck(self.ctx, self.run.issue(), at, code, stop, None)?,
            BuildStep::Stuck { reason },
            BuildStep::Abandoned,
            BuildStep::Ended,
        ))
    }

    fn at_work(&self) -> Result<BuildStep, RunError> {
        let step = CauseStep::Advance;
        end_waits(
            self.ctx,
            self.run,
            self.seen,
            step,
            progress::SESSION_AT_WORK,
        )?;
        Ok(BuildStep::Running)
    }

    /// A session that waits for a person is stuck at once, with its question.
    fn waiting(
        &self,
        at: &mut Progress,
        turn: Option<&SessionTurn>,
    ) -> Result<BuildStep, RunError> {
        let question = match turn {
            Some(turn) => read_turn(self.ctx, self.session, turn.turn)?.question,
            None => None,
        };
        let stop = Stop {
            reason: SESSION_WAITING.into(),
            session_text: question.as_deref().and_then(prepared),
            ..Stop::default()
        };
        self.stuck(at, StuckCode::SessionWaiting, stop)
    }

    /// Reads the turn that ended and acts on its result line.
    fn act(&self, at: &mut Progress, turn: &SessionTurn) -> Result<BuildStep, RunError> {
        let seen = self.seen;
        // A reminder begun and not recorded sent: a newer turn means it arrived, and the step is
        // made good; the same turn means it may not have, and it is sent again under the count.
        let mut reminded = seen.reminded;
        if let Some(k) = seen.reminding
            && !reminded
        {
            if turn.turn > u64::from(k) {
                // The reminder's send may have typed and is answered: it is settled, so that
                // no later send to the session is refused for it.
                let key = reminder_key(u64::from(k));
                if seen.sends.get(&key).is_some_and(SendTries::pending) {
                    record_send_typed(self.ctx, self.run, CauseStep::Advance, &key)?;
                }
                self.ctx.write_step(
                    self.run,
                    &steps::Step::ResultLineReminded,
                    &self.cause("result-line-reminded"),
                )?;
                reminded = true;
            } else {
                return self.send_reminder(at, turn, None);
            }
        }
        let streak = server_error_streak(&self.ctx.ledger.read(self.run)?);
        if let Some(retry) = streak.filter(|retry| retry.turn == turn.turn) {
            return self.send_server_error_retry(at, retry);
        }
        let text = read_turn(self.ctx, self.session, turn.turn)?;
        let message = text.message;
        if text.api_error.as_deref() == Some(SERVER_ERROR) {
            return self.retry_server_error(at, turn, streak, &message);
        }
        if let Some(kind) = text.api_error {
            let stop = Stop {
                reason: messages::output_reason(messages::MODEL_REQUEST_FAILED, &message),
                session_text: prepared(&message),
                api_error: Some(kind),
                ..Stop::default()
            };
            return self.stuck(at, StuckCode::SessionApiError, stop);
        }
        if let Some(step) = self.send_carried_failure(at, turn, &message)? {
            return Ok(step);
        }
        match result_line::read(Some(&message), self.ctx.repo()) {
            SessionResult::Done { pr, url } => self.done(at, turn, pr, &url, &message),
            SessionResult::NeedsInfo { questions } => {
                self.record_left_pull(&at.seen)?;
                let questions = prepare_session_text(&questions);
                let (_, actions) =
                    transition(at.state, &LifecycleEvent::QuestionsRaised { questions })?;
                apply_actions(
                    self.ctx,
                    self.run.issue(),
                    at,
                    &actions,
                    &self.cause("questions-asked"),
                    &ActionPayload::default(),
                )?;
                end_needs_info(self.ctx, at)?;
                Ok(BuildStep::NeedsInfo)
            }
            SessionResult::Stuck {
                reason,
                session_text,
            } => {
                if reason == SAID_STUCK {
                    self.record_left_pull(&at.seen)?;
                }
                if reason == SAID_STUCK && says_wrong_account(session_text.as_deref()) {
                    let stop = Stop {
                        reason: WRONG_ACCOUNT.into(),
                        session_text: session_text.as_deref().and_then(prepared),
                        ..Stop::default()
                    };
                    return self.stuck(at, StuckCode::SessionWrongAccount, stop);
                }
                if lacks_result_line(reason) && !reminded {
                    let key = reminder_key(turn.turn);
                    if pending_send(&at.seen, &key).is_some() {
                        let pending = settle_pending_sends(
                            self.ctx,
                            self.run,
                            CauseStep::Advance,
                            &at.seen,
                            self.session,
                            &key,
                        )?;
                        if pending.is_some() {
                            return Ok(BuildStep::Running);
                        }
                        at.seen = self.ctx.seen(self.run)?;
                    }
                    self.ctx.write_step(
                        self.run,
                        &steps::Step::ResultLineReminding { k: turn.turn },
                        &self.cause("result-line-reminding"),
                    )?;
                    return self.send_reminder(at, turn, Some(&message));
                }
                if reason == SAID_STUCK {
                    let events = self.ctx.ledger.read(self.run)?;
                    match ruling::dispute(self.ctx, &events, turn.turn, &message)? {
                        Dispute::Ask(ids) => {
                            return Ok(BuildStep::Ruling(ruling::Ruling::Ask(ruling::Asked {
                                turn: turn.turn,
                                ids,
                            })));
                        }
                        Dispute::RuledAgain(rulings) => {
                            let stop = ruling::ruled_again_stop(&rulings, session_text.as_deref());
                            return self.stuck(at, arbiter::Stuck::RuledAgain.into(), stop);
                        }
                        Dispute::Refused(why) => {
                            let stop = ruling::refused_stop(reason, &why, session_text.as_deref());
                            return self.stuck(at, StuckCode::SessionStuck, stop);
                        }
                        Dispute::Ended(why) => {
                            let stop = ruling::ended_stop(reason, why, session_text.as_deref());
                            return self.stuck(at, StuckCode::SessionStuck, stop);
                        }
                        Dispute::None => {}
                    }
                }
                let stop = Stop {
                    reason: reason.into(),
                    session_text: session_text.as_deref().and_then(prepared),
                    ..Stop::default()
                };
                self.stuck(at, StuckCode::SessionStuck, stop)
            }
        }
    }

    fn record_left_pull(&self, seen: &Seen) -> Result<(), RunError> {
        if seen.last_pr.is_some() || !seen.left.is_empty() {
            return Ok(());
        }
        let Some(branch) = seen
            .last_branch
            .as_deref()
            .or_else(|| progress::regate_branch(seen, self.run))
            .filter(|branch| is_safe_branch_name(branch))
        else {
            return Ok(());
        };
        let base = seen.base.as_deref().unwrap_or(&self.ctx.config.base);
        let identity = self.ctx.project.identity();
        let left = self
            .ctx
            .tracker()?
            .open_pull_requests_on_head(self.ctx.repo(), branch)?
            .into_iter()
            .filter(|pull| {
                start::is_own_pull(pull.author.as_deref(), &identity)
                    && start::is_resumable_pull(
                        pull.cross_repository,
                        &pull.base_ref,
                        &pull.head_ref,
                        base,
                    )
            })
            .max_by_key(|pull| pull.number);
        if let Some(pull) = left {
            self.ctx.record(
                self.run,
                Event::PrLeft {
                    pr: pull.number,
                    url: pull.url,
                },
                &self.cause("pr-left"),
            )?;
        }
        Ok(())
    }

    /// Sends the session its one reminder to end with a result line, under the turn's count of
    /// prompts, and records it. `message` is the turn's, when it was read already.
    fn send_reminder(
        &self,
        at: &mut Progress,
        turn: &SessionTurn,
        message: Option<&str>,
    ) -> Result<BuildStep, RunError> {
        // A keyed send like a forward's, so that each waits for the other when its send may have
        // typed (`send_once`'s rule: one message at a time per session).
        let key = reminder_key(turn.turn);
        let sent = send_once(self.ctx, at, self.session, messages::reminder(), &key);
        match sent {
            // The turn is recorded read first: a pass cut between the two lines finds the turn
            // read (the session is given time to answer, and is not reminded twice), and its
            // newer turn is the answer, which records `result-line-reminded` first. Reminded
            // first would read the same turn again as ended with no line and go stuck at once.
            Ok(()) => {
                self.mark_read(turn.turn)?;
                self.ctx.write_step(
                    self.run,
                    &steps::Step::ResultLineReminded,
                    &self.cause("result-line-reminded"),
                )?;
                Ok(BuildStep::Reminded)
            }
            // Another send to the session may have typed and is settled first, or the worker
            // found the session busy, or a count rose that `send_once` recorded and the next
            // pass sends under: the next pass looks again.
            Err(RunError::SendPending { .. }) => Ok(BuildStep::Running),
            Err(RunError::Send(SendRefused::CountRose { .. })) => Ok(BuildStep::Running),
            // The next pass looks again.
            Err(RunError::Send(SendRefused::NotIdle)) => Ok(BuildStep::Running),
            Err(RunError::Send(SendRefused::NoSuchSession)) => {
                self.stuck(at, StuckCode::SessionGone, Stop::new(SESSION_GONE))
            }
            // The same message is refused again: the run is stuck at once.
            Err(RunError::Send(
                refused @ (SendRefused::BodyWithoutPath | SendRefused::SecretsUnreadable),
            )) => {
                let message = match message {
                    Some(message) => message.to_owned(),
                    None => read_turn(self.ctx, self.session, turn.turn)?.message,
                };
                let reason = match result_line::read(Some(&message), self.ctx.repo()) {
                    SessionResult::Stuck { reason, .. } if lacks_result_line(reason) => reason,
                    _ => NO_RESULT_LINE,
                };
                let stop = Stop {
                    reason: reason.into(),
                    detail: Some(format!("{reason}; Foundry refused the reminder: {refused}")),
                    session_text: prepared(&message),
                    ..Stop::default()
                };
                self.stuck(at, StuckCode::SessionStuck, stop)
            }
            // A send that may have typed (the key stays pending under its count), no prompt count
            // to send under, or a lost lease: an error, and the next pass sends again.
            Err(error) => Err(error),
        }
    }

    fn carried(&self, turn: &SessionTurn) -> Result<Carried, RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        let carried = resumed::carried(self.ctx, self.run, &events, self.seen, turn.turn)?;
        if let Carried::Taken { key } = &carried {
            record_send_typed(self.ctx, self.run, CauseStep::Advance, key)?;
        }
        Ok(carried)
    }

    fn send_carried_failure(
        &self,
        at: &mut Progress,
        turn: &SessionTurn,
        message: &str,
    ) -> Result<Option<BuildStep>, RunError> {
        let (from, events) = match self.carried(turn)? {
            Carried::Nothing => return Ok(None),
            Carried::Taken { .. } => {
                at.seen = self.ctx.seen(self.run)?;
                return Ok(None);
            }
            Carried::Sent => {
                self.mark_read(turn.turn)?;
                return Ok(Some(BuildStep::Running));
            }
            Carried::Owed { from, events } => (from, events),
        };
        let Some(failure) = gating::unsent_failure(self.ctx, &from, &events)? else {
            return Ok(None);
        };
        let key = resumed::owed_failure_key(turn.turn);
        match send_once(self.ctx, at, self.session, failure, &key) {
            Ok(()) => {
                self.mark_read(turn.turn)?;
                Ok(Some(BuildStep::Running))
            }
            Err(
                RunError::SendPending { .. }
                | RunError::Send(SendRefused::CountRose { .. } | SendRefused::NotIdle),
            ) => Ok(Some(BuildStep::Running)),
            Err(RunError::Send(SendRefused::NoSuchSession)) => self
                .stuck(at, StuckCode::SessionGone, Stop::new(SESSION_GONE))
                .map(Some),
            Err(RunError::Send(
                refused @ (SendRefused::BodyWithoutPath | SendRefused::SecretsUnreadable),
            )) => {
                let reason = format!("the gate failure run {from} owed its session was not sent");
                let stop = Stop {
                    detail: Some(format!("{reason}; Foundry refused it: {refused}")),
                    reason,
                    session_text: prepared(message),
                    ..Stop::default()
                };
                self.stuck(at, StuckCode::GateFailureUnsent, stop).map(Some)
            }
            Err(error) => Err(error),
        }
    }

    fn retry_server_error(
        &self,
        at: &mut Progress,
        turn: &SessionTurn,
        streak: Option<ServerErrorRetry>,
        message: &str,
    ) -> Result<BuildStep, RunError> {
        let k = streak.map_or(1, |last| last.k.saturating_add(1));
        if k > steps::SERVER_ERROR_RETRIES {
            let stop = Stop {
                reason: messages::output_reason(
                    &messages::model_request_failed_after_retries(),
                    message,
                ),
                session_text: prepared(message),
                api_error: Some(SERVER_ERROR.into()),
                ..Stop::default()
            };
            return self.stuck(at, StuckCode::SessionApiError, stop);
        }
        let failed_ms = self.ctx.ledger.now_ms();
        self.ctx.write_step(
            self.run,
            &steps::Step::ServerErrorRetry {
                k,
                of: steps::SERVER_ERROR_RETRIES,
                n: turn.turn,
            },
            &self.cause("server-error-retry"),
        )?;
        self.send_server_error_retry(
            at,
            ServerErrorRetry {
                k,
                turn: turn.turn,
                failed_ms,
            },
        )
    }

    fn send_server_error_retry(
        &self,
        at: &mut Progress,
        retry: ServerErrorRetry,
    ) -> Result<BuildStep, RunError> {
        if self.ctx.ledger.now_ms() < retry.due_ms() {
            return Ok(BuildStep::Running);
        }
        let key = server_error_retry_key(retry.turn);
        match send_once(
            self.ctx,
            at,
            self.session,
            messages::server_error_retry(),
            &key,
        ) {
            Ok(()) => {
                self.mark_read(retry.turn)?;
                Ok(BuildStep::Running)
            }
            Err(
                RunError::SendPending { .. }
                | RunError::Send(SendRefused::CountRose { .. } | SendRefused::NotIdle),
            ) => Ok(BuildStep::Running),
            Err(RunError::Send(SendRefused::NoSuchSession)) => {
                self.stuck(at, StuckCode::SessionGone, Stop::new(SESSION_GONE))
            }
            Err(RunError::Send(
                refused @ (SendRefused::BodyWithoutPath | SendRefused::SecretsUnreadable),
            )) => {
                let text = read_turn(self.ctx, self.session, retry.turn)?;
                let message = text.message;
                let reason = messages::output_reason(messages::MODEL_REQUEST_FAILED, &message);
                let stop = Stop {
                    detail: Some(format!("{reason}; Foundry refused the retry: {refused}")),
                    reason,
                    session_text: prepared(&message),
                    api_error: Some(text.api_error.unwrap_or_else(|| SERVER_ERROR.into())),
                    ..Stop::default()
                };
                self.stuck(at, StuckCode::SessionApiError, stop)
            }
            Err(error) => Err(error),
        }
    }

    /// The session reported pull request `pr`: bound to the run, set to draft, recorded once
    /// and handed to the gate, or the run ends with it.
    fn done(
        &self,
        at: &mut Progress,
        turn: &SessionTurn,
        pr: u64,
        url: &str,
        message: &str,
    ) -> Result<BuildStep, RunError> {
        let ctx = self.ctx;
        let seen = self.seen;
        let pull = ctx.tracker()?.pull_request(ctx.repo(), pr)?;
        let base = seen.base.as_deref().unwrap_or(&ctx.config.base);
        if let Some(unbound) = binding::check(pull.as_ref(), pr, base, seen) {
            return self.stuck(at, StuckCode::PrNotBound, unbound_stop(unbound, message));
        }
        let mut pull =
            pull.ok_or_else(|| RunError::Invalid("a bound pull request is gone".into()))?;
        // The session's pull request that is open and ready for review goes back to draft:
        // only the gate marks it ready. The runner decides what GitHub refusing means; Foundry
        // what GitHub being unreachable means.
        // - A rate limit, a timeout, a refused login, `gh` not starting and an answer that
        //   cannot be read are an error with nothing more written, asked again next pass.
        // - Otherwise the pull request is read again, since the call's `Ok` means drafted or
        //   no longer open (`github::write::mark_pr_draft`), and `NotFound` or any other `gh`
        //   failure ("exited with status 1: boom") says nothing of which. A failed read is the
        //   call's error, or its own after an `Ok` (GitHub is down). One merged or closed
        //   meanwhile ends the run as below. After an `Ok`, or as a draft now, it goes on.
        //   After a `gh` failure that got no answer from GitHub (`OtherKind::NoAnswer`, which
        //   `github::gh::finish` tells from a refusal) it is that error (a pull request that
        //   never drafts is ended by `limits.minutes`). One open and not a draft is stuck in the
        //   runner's words (GitHub answered and the call was refused), and one gone is stuck as
        //   one that does not exist.
        if pull.open && !pull.is_draft {
            let failed = match ctx.mark_pr_draft(pr) {
                Ok(()) => None,
                Err(
                    error @ RunError::Tracker(
                        TrackerError::NotFound { .. }
                        | TrackerError::Other {
                            kind: OtherKind::Failed | OtherKind::NoAnswer,
                            ..
                        },
                    ),
                ) => Some(error),
                Err(error) => return Err(error),
            };
            match ctx.tracker()?.pull_request(ctx.repo(), pr) {
                Err(read) => return Err(failed.unwrap_or_else(|| read.into())),
                Ok(Some(now)) if !now.open => pull = now,
                Ok(Some(now)) if failed.is_none() || now.is_draft => ctx.record(
                    self.run,
                    Event::PrSetDraft { pr },
                    &self.cause("pr-set-draft"),
                )?,
                Ok(found) => {
                    let no_answer = |error: &RunError| {
                        matches!(
                            error,
                            RunError::Tracker(TrackerError::Other {
                                kind: OtherKind::NoAnswer,
                                ..
                            })
                        )
                    };
                    if let Some(error) = failed.filter(no_answer) {
                        return Err(error);
                    }
                    let unbound = match found {
                        Some(_) => binding::not_a_draft(pr),
                        None => binding::does_not_exist(pr),
                    };
                    return self.stuck(at, StuckCode::PrNotBound, unbound_stop(unbound, message));
                }
            }
        }
        // Once per hand-off to the gate: the first report, and the report after each send-back.
        if !seen.opened.contains(&pr) || !seen.pr_reported {
            ctx.record(
                self.run,
                Event::PrOpened {
                    pr,
                    url: url.to_owned(),
                },
                &self.cause("pr-opened"),
            )?;
        }
        // A pull request a person merged or closed before the gate looked at it ends the run:
        // nothing is left to gate.
        if !pull.open {
            end_run(ctx, at, url, Some(&pull), CauseStep::Advance)?;
            return Ok(BuildStep::Ended);
        }
        self.mark_read(turn.turn)?;
        Ok(BuildStep::ReadyForGate {
            pr,
            url: url.to_owned(),
        })
    }
}

/// Stops `run` when it has worked longer than `limits.minutes`, with "now" the system's wall
/// clock on the ledger's stamping base ([`system_ms`](crate::wall::system_ms)).
/// Called by the pass before any step. The time is taken from the timestamps the events carry
/// (spec, `limits.minutes`), so the running stint ends at the wall clock, not at the
/// sleep-counting clock of [`RunContext::clock`], whose readings are never compared with a
/// stored record. See [`time_limit_at`].
///
/// The part of `excused` that falls in the periods the run counts is left out of the time
/// worked ([`progress::worked_ms_at`]). Each span is (start, end) in milliseconds on the
/// ledger's stamping base: a time a run on a host waited on a refusal for quota, credit or a
/// member's limit, or for room (P2c, "Claiming"), which does not count toward `limits.minutes`.
/// A wait before the run's last return to building, or in `pr-open`, excuses nothing. A fleet
/// run gives none.
pub fn time_limit(
    ctx: &RunContext<'_>,
    run: &RunId,
    excused: &[(u64, u64)],
) -> Result<LimitStep, RunError> {
    time_limit_at(ctx, run, crate::wall::system_ms(), excused)
}

/// Whether `turn` ended and was not read yet, `read` being the newest turn read since the last
/// launch ([`Seen::turn_read`]): the one rule for it.
fn unread(turn: &SessionTurn, read: Option<u64>) -> bool {
    turn.turn > 0 && read.is_none_or(|read| turn.turn > read)
}

/// The turn `advance` acts on for the recorded `session`: it is idle, no question waits, and
/// its newest turn is [`unread`].
fn turn_to_act_on(
    ctx: &RunContext<'_>,
    read: Option<u64>,
    session: SessionId,
) -> Option<SessionTurn> {
    if ctx.view.session_state(session) != Some(SessionState::Idle) {
        return None;
    }
    let turn = ctx.view.session_turn(session)?;
    (!turn.question && unread(turn, read)).then(|| turn.clone())
}

/// Whether the time limit waits for `advance` to finish a questions comment that was begun: it
/// acts on a turn ([`turn_to_act_on`]), and the session was not launched again after the
/// intent. The policy: a session launched after the intent has work of its own, so the limit
/// does not wait for it, even though `advance` could still finish the old comment with the
/// new session's questions (`progress.rs` keeps `questions_commenting` across a launch, and
/// reads the order of the intent and the launch as `questions_intent_since_launch`).
fn advance_can_finish_questions(ctx: &RunContext<'_>, seen: &Seen) -> bool {
    let Some(session) = seen.thread_id.as_deref().and_then(|t| session_id(t).ok()) else {
        return false;
    };
    if turn_to_act_on(ctx, seen.turn_read, session).is_none() {
        return false;
    }
    seen.questions_intent_since_launch
}

/// [`time_limit`] with "now" given, in Unix epoch milliseconds on the ledger's stamping base:
/// what the running stint's start (`working_since`) is on. A "now" before the start adds no
/// time ([`progress::worked_ms_at`]), as a wall clock that stepped back would give. Skips a
/// finished run, a relaunch decided, a run that is not working, one stuck or asked to stop, one
/// whose stuck path the advance step began, one whose questions comment it began while it can
/// still finish it (an idle session with its newest turn unread since the launch; it finishes
/// them with the words it decided on). A pull request that was reported does not skip the run
/// (spec, `limits.minutes`): the time a gate ran, the run waited in the gate queue and the checks
/// were waited for are already left out of [`Seen::worked_ms`].
fn time_limit_at(
    ctx: &RunContext<'_>,
    run: &RunId,
    now_ms: u64,
    excused: &[(u64, u64)],
) -> Result<LimitStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    let skipped = |why: &str| {
        Ok(LimitStep::Skipped {
            reason: format!("run {run} {why}"),
        })
    };
    if seen.finished {
        return skipped("is finished");
    }
    if seen
        .interruption
        .as_ref()
        .is_some_and(|interruption| interruption.relaunch)
    {
        return skipped("has a relaunch decided, which the resume step carries out");
    }
    let working = matches!(
        seen.state,
        None | Some(State::Ready | State::Triage | State::Building)
    );
    if !working || seen.stuck.is_some() || seen.stop_requested || seen.questions_posted {
        return skipped("is not running");
    }
    // A decision to go stuck that the advance step recorded: `finish_begun_stuck` finishes it
    // in any shape the session is in (it needs the ledger only, and reads the session's text
    // again when it can), with the reason it decided on.
    if seen.stuck_stop.is_some() {
        return skipped("has a stuck path begun, which advance finishes");
    }
    // The questions' comment begun: `advance` finishes it only by reading that turn again, so
    // while it can. Otherwise the run is not held for it.
    if seen.questions_commenting.is_some() && advance_can_finish_questions(ctx, &seen) {
        return skipped("has a questions comment begun, which advance finishes");
    }
    if gating::review_running(&events) {
        return skipped("has a review round running, which the gate step finishes");
    }
    let mut excused = excused.to_vec();
    excused.extend(excused_waits(&events, now_ms));
    let worked = progress::worked_ms_at(&seen, now_ms, &excused);
    if worked <= ctx.config.limits.minutes.saturating_mul(60_000) {
        return Ok(LimitStep::Within);
    }
    // Only a run that has reported a pull request can have been closed by its own merge: no read
    // for any other, and a live one for it, since the stop must not rest on the snapshot.
    if !seen.opened.is_empty()
        && let Closing::OwnMerge(_) = closed_issue_live(ctx, run, &seen)?
    {
        return skipped("was ended by its own merged pull request");
    }
    if matches!(seen.state, None | Some(State::Triage))
        && let Ok(detail) = ctx.tracker()?.issue(ctx.repo(), run.issue())
        && !detail.closed
        && let Some(code) = orphaned(ctx, &detail)
    {
        wind_up_orphaned(ctx, run, &seen, CauseStep::Pass, &code, &detail)?;
        return Ok(LimitStep::Abandoned);
    }
    gating::end_gate_sessions(ctx, &events)?;
    let stop = Stop {
        reason: time_limit_reason(worked, None),
        branch: seen.last_branch.as_deref().and_then(prepared),
        commits_ahead: None,
        ..Stop::default()
    };
    let reason = recorded_reason(&stop);
    // Called by the pass before any step, so the pass is what decided.
    let mut at = progress_from(run, CauseStep::Pass, &seen, State::Triage);
    Ok(stuck_step(
        go_stuck(ctx, run.issue(), &mut at, StuckCode::TimeLimit, stop, None)?,
        LimitStep::Stopped { reason },
        LimitStep::Abandoned,
        LimitStep::Ended,
    ))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use foundry_proto::factory::SessionTurn;
    use foundry_proto::ids::{SessionId, WorkspaceId};

    use foundry_proto::state::SessionState;

    use super::super::progress::excused_in;
    use super::super::testing::*;
    use super::*;
    use crate::factory::github::{Hiding, TrackerError};
    use crate::factory::ledger::events::{Event, ResumedFrom};
    use crate::factory::ledger::testing::T0;
    use crate::factory::lifecycle::State;
    use crate::factory::messages::{
        self, SESSION_GONE, TIME_LIMIT, WRONG_ACCOUNT, WorkLeft, reminder,
    };
    use crate::factory::worker::{Call, StoreView, WorkerError};
    use crate::sessions::factory::{BODY_PATH, FactoryStart, SendRefused};
    use crate::sessions::result_line::{
        MALFORMED_URL, NO_MESSAGE, NO_QUESTIONS, NO_RESULT_LINE, NOT_ON_REPO, SAID_STUCK,
    };
    use crate::sessions::turns::TurnText;

    const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
    const WORKSPACE: &str = "00000000-0000-0000-0000-000000000a11";
    const BRANCH: &str = "fac/8-1";
    const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
    const DONE_MESSAGE: &str =
        "Opened it.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/12";
    const WORKING_MESSAGE: &str = "I am still working on it.";
    const QUESTIONS: &str = "1. Which database?\n2. Which port?";
    const MINUTE: u64 = 60_000;
    const LIMIT_MS: u64 = 90 * MINUTE;

    fn session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x5e5))
    }

    fn workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa11))
    }

    fn machine() -> foundry_proto::ids::MachineId {
        foundry_proto::ids::MachineId(uuid::Uuid::from_u128(0x2))
    }

    /// The session's launch line, on `branch`.
    fn launch(branch: Option<&str>, resumed: Option<&str>, base: Option<&str>) -> Event {
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WORKSPACE.into()),
            branch: branch.map(str::to_owned),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: resumed.map(|branch| ResumedFrom {
                run: "rawphp__softfac__7__1".into(),
                branch: branch.into(),
            }),
            base: base.map(str::to_owned),
            title: Some("Make it faster".into()),
        }
    }

    /// A run that was claimed and launched, in `triage`; its issue text was checked again when
    /// `rechecked`.
    fn claimed_and_launched(rig: &Rig, run: &RunId, launch: Event, rechecked: bool) {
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
        if rechecked {
            rig.step(run, "approval-rechecked");
        }
        rig.write(run, launch);
        rig.sim.set_labels(&["factory:triage"]);
        rig.sim.set_assignees(&[LOGIN]);
    }

    /// `claimed_and_launched`, rechecked: what start leaves before it moves the label.
    fn started_with(rig: &Rig, run: &RunId, launch: Event) {
        claimed_and_launched(rig, run, launch, true);
    }

    /// A run that is building: `started_with`, moved to `building`.
    fn building_with(rig: &Rig, run: &RunId, launch: Event) {
        started_with(rig, run, launch);
        rig.moved(run, State::Triage, State::Building);
        rig.sim.set_labels(&["factory:building"]);
    }

    fn building(rig: &Rig, run: &RunId) {
        building_with(rig, run, launch(Some(BRANCH), None, Some("main")));
    }

    fn draft_on(head: &str) -> SimPull {
        SimPull {
            state: "OPEN",
            draft: true,
            head: head.into(),
            base: "main".into(),
            cross: false,
        }
    }

    /// The worker's session started, as the start step did, so that it takes a send as a live
    /// session does.
    fn start_the_session(rig: &Rig) {
        rig.worker.on_start_session(Ok(session()));
        rig.ctx()
            .start_session(
                workspace(),
                FactoryStart {
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                    suite_elsewhere: false,
                    provider: foundry_proto::factory::Provider::Claude,
                },
                reminder(),
            )
            .unwrap();
    }

    /// A building run whose pull request #12 is an open draft on the session's branch.
    fn built() -> (Rig, RunId) {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_pull(12, draft_on(BRANCH));
        start_the_session(&rig);
        (rig, run)
    }

    /// The fleet shows the session in `state`, with the newest turn `turn` after `prompts`
    /// prompts (and a question waiting when `question`). `turn` 0 shows no turn record.
    fn show_with(rig: &mut Rig, state: SessionState, turn: u64, prompts: u64, question: bool) {
        let mut view = StoreView::builder()
            .online(rig.machine)
            .session(session_record(machine(), session(), workspace(), state));
        if turn > 0 {
            view = view.turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn,
                prompts,
                question,
            });
        }
        rig.view = view.build();
    }

    fn show(rig: &mut Rig, state: SessionState, turn: u64, prompts: u64) {
        show_with(rig, state, turn, prompts, false);
    }

    /// What the worker will say the next turn read ended with.
    fn say(rig: &Rig, message: &str) {
        rig.worker.on_turn(Ok(TurnText {
            message: message.into(),
            question: None,
            api_error: None,
        }));
    }

    /// The session is idle after turn `turn` (and as many prompts), which ended with `message`.
    fn end_turn(rig: &mut Rig, turn: u64, message: &str) {
        show(rig, SessionState::Idle, turn, turn);
        say(rig, message);
    }

    fn pass(rig: &Rig, run: &RunId) -> BuildStep {
        advance(&rig.ctx(), run).unwrap()
    }

    /// The calls the run made to the worker, not counting the test's own start of the session.
    fn calls(rig: &Rig) -> Vec<Call> {
        rig.worker
            .calls()
            .into_iter()
            .filter(|call| !matches!(call, Call::StartSession { .. }))
            .collect()
    }

    fn turn_reads(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(|call| matches!(call, Call::Turn { .. }))
            .count()
    }

    fn sends(rig: &Rig) -> Vec<Call> {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::Send { .. }))
            .collect()
    }

    fn reminder_sent(prompts: u64) -> Call {
        Call::Send {
            session: session(),
            message: reminder(),
            only_if_prompts: Some(prompts),
        }
    }

    fn ended_workspace() -> Call {
        Call::EndSessions {
            workspace: workspace(),
        }
    }

    fn archived() -> Call {
        Call::Archive {
            workspace: workspace(),
        }
    }

    /// The names of the events after the first `from`.
    fn names_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
        rig.names(run).split_off(from)
    }

    /// The `step_changed` texts after the first `from` events, without the lines of the
    /// protocol a send to the session keeps (`send-intent`, `send-refused`, `send-typed`): the
    /// decision's own steps.
    fn steps_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
        all_steps_after(rig, run, from)
            .into_iter()
            .filter(|step| !step.starts_with("send-"))
            .collect()
    }

    /// Every `step_changed` text after the first `from` events.
    fn all_steps_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
        rig.events(run)
            .into_iter()
            .skip(from)
            .filter(|e| e.event == "step_changed")
            .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn cause_of_last(rig: &Rig, run: &RunId) -> (String, String) {
        let events = rig.events(run);
        let cause = events.last().and_then(|e| e.cause.clone()).unwrap();
        (
            cause["step"].as_str().unwrap().to_owned(),
            cause["reason"].as_str().unwrap().to_owned(),
        )
    }

    fn last_event(rig: &Rig, run: &RunId) -> foundry_proto::factory::RunEvent {
        rig.events(run).pop().unwrap()
    }

    /// No write on GitHub was made.
    fn no_writes(rig: &Rig) {
        assert_eq!(rig.sim.writes(), Vec::<String>::new());
    }

    /// The machine a stuck comment of `run` names (`progress::stuck_machine`), as the settings
    /// name it.
    fn stuck_machine(rig: &Rig, run: &RunId) -> Option<String> {
        let seen = rig.ctx().seen(run).unwrap();
        crate::factory::runs::progress::stuck_machine(&seen)
            .map(|machine| rig.ctx().target_name(machine))
    }

    /// The run went stuck under `code`, as the stuck path of every step records it.
    #[track_caller]
    fn assert_stuck(
        rig: &Rig,
        run: &RunId,
        step: &BuildStep,
        code: &str,
        public: &str,
        detail: Option<&str>,
        text: Option<&str>,
    ) {
        let prepared = text.map(messages::prepare_session_text);
        let words = detail.unwrap_or(public);
        let recorded = match &prepared {
            Some(text) => format!("{words}\n\n{text}"),
            None => words.to_owned(),
        };
        assert_eq!(
            step,
            &BuildStep::Stuck {
                reason: recorded.clone()
            }
        );
        let comment = rig
            .sim
            .comments()
            .into_iter()
            .find(|comment| comment.contains("could not finish"))
            .expect("a stuck comment");
        assert!(
            comment.starts_with(&messages::stuck(
                public,
                prepared.as_deref(),
                None,
                stuck_machine(rig, run).as_deref()
            )),
            "{comment}"
        );
        let events = rig.events(run);
        let stuck = events
            .iter()
            .find(|e| e.event == "stuck")
            .expect("a stuck line");
        assert_eq!(stuck.data["reason"], recorded);
        let last = events.last().unwrap();
        assert_eq!(last.event, "finished");
        assert_eq!(last.data["outcome"], "stuck");
        assert_eq!(last.cause.as_ref().unwrap()["reason"], code);
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        assert!(rig.sim.assignees().is_empty());
        assert!(calls(rig).contains(&ended_workspace()));
        assert!(!calls(rig).contains(&archived()));
    }

    /// A run whose reminder was sent for turn 1: the turn was read, and the session is idle
    /// after turn 2 (and two prompts), which ended with `message`.
    fn reminded_run(message: &str) -> (Rig, RunId) {
        let (mut rig, run) = built();
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "result-line-reminded");
        rig.step(&run, "turn-read 1");
        end_turn(&mut rig, 2, message);
        (rig, run)
    }

    fn waiting_in_needs_info() -> (Rig, RunId) {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::QuestionsPosted {
                questions: "Which one?".into(),
            },
        );
        rig.moved(&run, State::Building, State::NeedsInfo);
        rig.sim.set_labels(&["factory:needs-info"]);
        rig.sim.set_assignees(&[]);
        (rig, run)
    }

    // ----- the runner's `advance: while the session works` -----

    mod advance_while_the_session_works {
        use super::*;

        /// The runner's run statuses `preparing`, `queued`, `starting`, `running`, `waiting`
        /// are the fleet's `starting` and `working`; a session the fleet does not show at all
        /// is an interruption (`resume` decides), not a run in progress.
        #[test]
        fn does_nothing_while_the_run_is_active_even_for_a_message_that_looks_final() {
            for state in [
                SessionState::Starting,
                SessionState::Working,
                SessionState::Unreachable,
            ] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, DONE_MESSAGE);
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
                no_writes(&rig);
                assert_eq!(calls(&rig), vec![], "{state:?}");
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
            }
        }

        #[test]
        fn leaves_a_run_in_triage_to_start_until_the_text_was_checked_again() {
            let mut rig = Rig::new();
            let run = run_id(1);
            claimed_and_launched(&rig, &run, launch(Some(BRANCH), None, Some("main")), false);
            show(&mut rig, SessionState::Working, 1, 1);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), before);
        }

        #[test]
        fn moves_a_rechecked_run_in_triage_to_building_then_reads_the_session() {
            let mut rig = Rig::new();
            let run = run_id(1);
            started_with(&rig, &run, launch(Some(BRANCH), None, Some("main")));
            show(&mut rig, SessionState::Working, 1, 1);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            assert_eq!(names_after(&rig, &run, before), ["state_changed"]);
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "session-started".into())
            );
        }
    }

    // ----- the runner's `advance: done` -----

    /// A pull request GitHub shows as `state`, on `head` into `base`.
    fn pull(state: &'static str, draft: bool, head: &str, base: &str, cross: bool) -> SimPull {
        SimPull {
            state,
            draft,
            head: head.into(),
            base: base.into(),
            cross,
        }
    }

    /// What the run records of an unbound pull request: the factory's words with the pull
    /// request's own detail, then the session's text.
    fn joined(words: &str, text: &str) -> String {
        format!("{words}\n\n{}", messages::prepare_session_text(text))
    }

    mod advance_done {
        use super::*;
        use crate::factory::github::Answer;
        use crate::factory::github::gh::finish;

        /// The error `github::gh::finish` gives `gh <command>` ending with `answer`, so a
        /// scripted failure is read as the real `gh`'s is.
        fn gh_failed(command: &str, answer: Answer) -> TrackerError {
            let args: Vec<String> = command.split(' ').map(str::to_string).collect();
            finish(&args, answer).unwrap_err()
        }

        #[test]
        fn with_an_open_draft_pull_request_on_the_sessions_branch_is_ready_for_the_gate() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
            // Only reads: the label stays building and the gate moves it on.
            no_writes(&rig);
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_opened", "step_changed"]
            );
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
            let opened = &rig.events(&run)[before];
            assert_eq!(opened.data["pr"], 12);
            assert_eq!(opened.data["url"], URL12);
            assert_eq!(opened.cause.as_ref().unwrap()["reason"], "pr-opened");
            assert_eq!(rig.sim.labels(), ["factory:building"]);
        }

        #[test]
        fn again_does_not_record_the_pull_request_twice() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            pass(&rig, &run);
            let after_first = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
            assert_eq!(rig.events(&run).len(), after_first);
            assert_eq!(rig.ctx().seen(&run).unwrap().opened, [12]);
        }

        /// The runner's failed run status is a session that ended: the fleet's `failed` and
        /// `finished`, where a done message in the newest turn still wins.
        #[test]
        fn counts_with_a_failed_status_when_the_pull_request_is_open() {
            for state in [SessionState::Failed, SessionState::Finished] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, DONE_MESSAGE);
                assert!(
                    matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
                    "{state:?}"
                );
            }
        }

        #[test]
        fn with_a_pull_request_that_is_not_a_draft_puts_it_back_to_draft_and_goes_on() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(writes[0].starts_with("pr ready 12") && writes[0].ends_with("--undo"));
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_set_draft", "pr_opened", "step_changed"]
            );
            let reasons: Vec<String> = rig
                .events(&run)
                .iter()
                .skip(before)
                .map(|e| {
                    e.cause.as_ref().unwrap()["reason"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect();
            assert_eq!(reasons, ["pr-set-draft", "pr-opened", "turn-read"]);
        }

        #[test]
        fn with_a_pull_request_that_is_not_a_draft_and_cannot_be_drafted_is_stuck() {
            // The runner's case: `gh` fails with status 1 and "boom", and the pull request
            // reads open and not a draft on the second look: GitHub answered, the call was
            // refused. The runner's words, "it is not a draft".
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            let sim = rig.sim.clone();
            rig.tracker = Hiding::new(
                Arc::new(Failing(sim, || {
                    gh_failed("pr ready 12 --undo", Answer::fail(1, "boom"))
                })),
                Arc::new(|t: &str| t.into()),
            );
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it is not a draft",
                None,
                Some(DONE_MESSAGE),
            );
        }

        /// `NotFound` from the call reads the pull request again, as `Failed` does.
        #[test]
        fn with_a_not_found_on_putting_it_back_to_draft_and_the_pull_request_still_not_a_draft_is_stuck()
         {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            let sim = rig.sim.clone();
            rig.tracker = Hiding::new(
                Arc::new(Failing(sim, || TrackerError::NotFound {
                    command: "gh pr ready".into(),
                    status: 1,
                    stderr: "HTTP 404: Not Found".into(),
                })),
                Arc::new(|t: &str| t.into()),
            );
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it is not a draft",
                None,
                Some(DONE_MESSAGE),
            );
        }

        /// A tracker whose call to put the pull request back to draft fails (refused, or a
        /// 502, by `refused`), after which a read of the pull request fails: as gone (`gone`),
        /// or as a 502.
        struct AfterFailure {
            sim: Arc<Sim>,
            failed: std::sync::atomic::AtomicBool,
            /// The call was refused (status 1 and a reason), not a 502.
            refused: bool,
            gone: bool,
        }

        impl crate::factory::github::Gh for AfterFailure {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                use std::sync::atomic::Ordering;
                if args.iter().any(|arg| arg == "--undo") {
                    self.failed.store(true, Ordering::SeqCst);
                    // `refused`: `gh` was refused (status 1 and a reason); else a 502.
                    let stderr = if self.refused {
                        "boom"
                    } else {
                        "HTTP 502: Bad Gateway"
                    };
                    return Err(gh_failed("pr ready 12 --undo", Answer::fail(1, stderr)));
                }
                if self.failed.load(Ordering::SeqCst)
                    && args.first().map(String::as_str) == Some("pr")
                    && args.iter().any(|arg| arg == "view")
                {
                    return Err(if self.gone {
                        TrackerError::Other {
                            kind: crate::factory::github::OtherKind::Failed,
                            message: "`gh pr view` failed: Could not resolve to a PullRequest"
                                .into(),
                        }
                    } else {
                        gh_failed("pr view 12", Answer::fail(1, "HTTP 502: Bad Gateway"))
                    });
                }
                self.sim.gh(args)
            }
        }

        fn after_failure(rig: &mut Rig, refused: bool, gone: bool) {
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            rig.tracker = Hiding::new(
                Arc::new(AfterFailure {
                    sim: rig.sim.clone(),
                    failed: std::sync::atomic::AtomicBool::new(false),
                    refused,
                    gone,
                }),
                Arc::new(|t: &str| t.into()),
            );
        }

        /// GitHub is down for the second look too: an error with nothing more written, and the
        /// next pass, with GitHub back, goes on.
        #[test]
        fn with_a_failure_on_putting_it_back_to_draft_whose_second_look_fails_is_an_error_not_stuck()
         {
            let (mut rig, run) = built();
            after_failure(&mut rig, false, false);
            let sim = rig.sim.clone();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(matches!(error, RunError::Tracker(_)), "{error}");
            // The error is the draft call's, not the second look's.
            assert!(error.to_string().contains("gh pr ready"), "{error}");
            assert_eq!(rig.events(&run).len(), before);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
            say(&rig, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        /// A 502 whose second look reads the pull request gone is still no answer: an error with
        /// nothing written.
        #[test]
        fn with_a_502_on_putting_it_back_to_draft_and_the_pull_request_gone_is_an_error_not_stuck()
        {
            let (mut rig, run) = built();
            after_failure(&mut rig, false, true);
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(error.to_string().contains("gh pr ready"), "{error}");
            assert_eq!(rig.events(&run).len(), before);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
        }

        /// The second look finds the pull request gone: stuck with the words `binding::check`
        /// has for a pull request that does not exist.
        #[test]
        fn with_a_failure_on_putting_it_back_to_draft_and_the_pull_request_gone_is_stuck() {
            let (mut rig, run) = built();
            after_failure(&mut rig, true, true);
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it does not exist",
                None,
                Some(DONE_MESSAGE),
            );
        }

        /// `gh` got no answer from GitHub about the pull request: an error with nothing
        /// written, whatever the second look reads, and the next pass asks again.
        #[test]
        fn with_gh_getting_no_answer_on_putting_it_back_to_draft_is_an_error_not_stuck() {
            let shapes: [fn() -> TrackerError; 4] = [
                || {
                    gh_failed(
                        "pr ready 12 --undo",
                        Answer::fail(1, "HTTP 502: Bad Gateway"),
                    )
                },
                // The mutation's own 5xx, as `gh pr ready --undo` prints it.
                || {
                    gh_failed(
                        "pr ready 12 --undo",
                        Answer::fail(
                            1,
                            "API call failed: non-200 OK status code: 502 Bad Gateway body: \"\"",
                        ),
                    )
                },
                || gh_failed("pr ready 12 --undo", Answer::signal_killed()),
                || gh_failed("pr ready 12 --undo", Answer::TooLarge),
            ];
            for make in shapes {
                let (mut rig, run) = built();
                // The second look reads an open pull request that is not a draft.
                rig.sim
                    .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
                let sim = rig.sim.clone();
                rig.tracker = Hiding::new(
                    Arc::new(Failing(sim.clone(), make)),
                    Arc::new(|t: &str| t.into()),
                );
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let before = rig.events(&run).len();
                let error = advance(&rig.ctx(), &run).unwrap_err();
                assert!(error.to_string().contains("gh pr ready"), "{error}");
                assert_eq!(rig.events(&run).len(), before, "{error}");
                rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
                say(&rig, DONE_MESSAGE);
                assert!(matches!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate { pr: 12, .. }
                ));
            }
        }

        /// A tracker whose answer to putting a pull request back to draft is `error`, whatever
        /// the pull request says: a transient failure, which is an error and writes nothing.
        struct Failing(Arc<Sim>, fn() -> TrackerError);

        impl crate::factory::github::Gh for Failing {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                if args.iter().any(|arg| arg == "--undo") {
                    return Err((self.1)());
                }
                self.0.gh(args)
            }
        }

        /// A tracker whose call to put pull request #12 back to draft finds it ended meanwhile: a
        /// person merged or closed it (`state`, `draft`), and `gh` failed saying `stderr`.
        /// The tracker's own read of the pull request after the failure finds it ended, so the
        /// call is `Ok`, or with `read_fails` fails, so the error reaches `advance`.
        struct EndedFirst {
            sim: Arc<Sim>,
            state: &'static str,
            draft: bool,
            stderr: &'static str,
            read_fails: bool,
            failed: std::sync::atomic::AtomicBool,
            read_failed: std::sync::atomic::AtomicBool,
        }

        impl crate::factory::github::Gh for EndedFirst {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                use std::sync::atomic::Ordering;
                if args.iter().any(|arg| arg == "--undo") {
                    self.sim
                        .set_pull(12, pull(self.state, self.draft, BRANCH, "main", false));
                    self.failed.store(true, Ordering::SeqCst);
                    return Err(gh_failed(
                        "pr ready 12 --undo",
                        Answer::fail(1, self.stderr),
                    ));
                }
                if self.failed.load(Ordering::SeqCst)
                    && args.first().map(String::as_str) == Some("pr")
                    && args.iter().any(|arg| arg == "view")
                    && self.read_fails
                    && !self.read_failed.swap(true, Ordering::SeqCst)
                {
                    return Err(gh_failed(
                        "pr view 12",
                        Answer::fail(1, "HTTP 502: Bad Gateway"),
                    ));
                }
                self.sim.gh(args)
            }
        }

        /// A pull request merged or closed before the draft call ends the run as one the first
        /// read found ended does, whether the call reports `Ok` or fails: never stuck as "not a
        /// draft", never handed to the gate, and not recorded drafted.
        #[test]
        fn a_pull_request_ended_before_the_draft_call_ends_the_run() {
            let cases = [
                (
                    "MERGED",
                    false,
                    "API call failed: GraphQL: Pull request is already merged",
                    "merged",
                ),
                ("CLOSED", false, "boom", "closed"),
                ("CLOSED", true, "HTTP 502: Bad Gateway", "closed"),
            ];
            for ((state, draft, stderr, end), read_fails) in cases
                .into_iter()
                .flat_map(|case| [(case, false), (case, true)])
            {
                let (mut rig, run) = built();
                rig.sim
                    .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
                let before = rig.events(&run).len();
                rig.tracker = Hiding::new(
                    Arc::new(EndedFirst {
                        sim: rig.sim.clone(),
                        state,
                        draft,
                        stderr,
                        read_fails,
                        failed: std::sync::atomic::AtomicBool::new(false),
                        read_failed: std::sync::atomic::AtomicBool::new(false),
                    }),
                    Arc::new(|t: &str| t.into()),
                );
                end_turn(&mut rig, 1, DONE_MESSAGE);
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::Ended,
                    "{state} {draft} {read_fails}"
                );
                assert_eq!(
                    names_after(&rig, &run, before),
                    ["pr_opened", "finished"],
                    "{state} {draft} {read_fails}"
                );
                let finished = last_event(&rig, &run);
                assert_eq!(finished.data["outcome"], "pr-open");
                assert_eq!(finished.data["pr_end"], end);
                assert_eq!(rig.sim.labels(), ["factory:building"]);
                assert!(
                    !rig.sim
                        .comments()
                        .iter()
                        .any(|comment| comment.contains("could not finish")),
                    "{state} {draft} {read_fails}"
                );
            }
        }

        /// A tracker whose call to put pull request #12 back to draft is `Ok`: with `drafts` the
        /// pull request is a draft after it, else a read still shows it ready for review (a
        /// read that lags the change); with `read_fails` the next read of it fails once.
        struct OkThen {
            sim: Arc<Sim>,
            drafts: bool,
            read_fails: bool,
            called: std::sync::atomic::AtomicBool,
            read_failed: std::sync::atomic::AtomicBool,
        }

        impl crate::factory::github::Gh for OkThen {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                use std::sync::atomic::Ordering;
                if args.iter().any(|arg| arg == "--undo") {
                    if self.drafts {
                        self.sim.set_pull(12, draft_on(BRANCH));
                    }
                    self.called.store(true, Ordering::SeqCst);
                    return Ok(String::new());
                }
                if self.read_fails
                    && self.called.load(Ordering::SeqCst)
                    && args.first().map(String::as_str) == Some("pr")
                    && args.iter().any(|arg| arg == "view")
                    && !self.read_failed.swap(true, Ordering::SeqCst)
                {
                    return Err(gh_failed(
                        "pr view 12",
                        Answer::fail(1, "HTTP 502: Bad Gateway"),
                    ));
                }
                self.sim.gh(args)
            }
        }

        fn ok_then(rig: &mut Rig, drafts: bool, read_fails: bool) {
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            rig.tracker = Hiding::new(
                Arc::new(OkThen {
                    sim: rig.sim.clone(),
                    drafts,
                    read_fails,
                    called: std::sync::atomic::AtomicBool::new(false),
                    read_failed: std::sync::atomic::AtomicBool::new(false),
                }),
                Arc::new(|t: &str| t.into()),
            );
        }

        /// The call reported `Ok` and the read after it still shows the pull request ready for
        /// review: the call is taken at its word, as drafted.
        #[test]
        fn an_ok_draft_call_whose_read_lags_goes_on_as_drafted() {
            let (mut rig, run) = built();
            ok_then(&mut rig, false, false);
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_set_draft", "pr_opened", "step_changed"]
            );
        }

        /// The call reported `Ok` and the read after it failed: that read's error, with nothing
        /// written, and the next pass, reading a draft, goes on.
        #[test]
        fn an_ok_draft_call_whose_read_fails_is_an_error_not_stuck() {
            let (mut rig, run) = built();
            ok_then(&mut rig, true, true);
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(error.to_string().contains("gh pr view"), "{error}");
            assert_eq!(rig.events(&run).len(), before);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            say(&rig, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        /// The rule: a rate limit, a timeout, an authentication refusal, `gh` not starting and an
        /// answer that cannot be read say nothing about the pull request: an error with nothing
        /// written, and the next pass asks again. (`gh` failing, and `NotFound`, read the pull
        /// request again: the tests of those are above.)
        #[test]
        fn with_a_transient_failure_on_putting_it_back_to_draft_is_an_error_not_stuck() {
            let transient: [fn() -> TrackerError; 5] = [
                || TrackerError::RateLimited {
                    command: "gh pr ready".into(),
                    stderr: "slow down".into(),
                },
                || TrackerError::Timeout {
                    command: "gh pr ready".into(),
                    seconds: 30,
                },
                || TrackerError::Auth {
                    command: "gh pr ready".into(),
                    stderr: "bad credentials".into(),
                },
                || TrackerError::Other {
                    kind: crate::factory::github::OtherKind::NotStarted,
                    message: "gh could not be started".into(),
                },
                || TrackerError::Other {
                    kind: crate::factory::github::OtherKind::Parse,
                    message: "gh answered with nonsense".into(),
                },
            ];
            for make in transient {
                let (mut rig, run) = built();
                rig.sim
                    .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
                let sim = rig.sim.clone();
                rig.tracker = Hiding::new(
                    Arc::new(Failing(sim.clone(), make)),
                    Arc::new(|t: &str| t.into()),
                );
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let before = rig.events(&run).len();
                let error = advance(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::Tracker(_)), "{error}");
                // Nothing final was written: the run is still building and the next pass asks
                // again.
                assert_eq!(rig.events(&run).len(), before, "{error}");
                assert_eq!(rig.sim.labels(), ["factory:building"]);
                rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
                say(&rig, DONE_MESSAGE);
                assert!(matches!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate { pr: 12, .. }
                ));
                assert_eq!(names_after(&rig, &run, before)[0], "pr_set_draft");
            }
        }

        #[test]
        fn with_a_rate_limit_on_putting_it_back_to_draft_is_an_error_not_stuck() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            let sim = rig.sim.clone();
            rig.tracker = Hiding::new(
                Arc::new(Failing(sim.clone(), || TrackerError::RateLimited {
                    command: "gh pr ready".into(),
                    stderr: "slow down".into(),
                })),
                Arc::new(|t: &str| t.into()),
            );
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Tracker(TrackerError::RateLimited { .. })
            ));
            assert_eq!(rig.events(&run).len(), before);
            rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
            say(&rig, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        /// A tracker whose put-back-to-draft lands and whose answer is lost (a 502 after the
        /// change was made).
        struct Lands(Arc<Sim>);

        impl crate::factory::github::Gh for Lands {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                if args.iter().any(|arg| arg == "--undo") {
                    self.0.set_pull(12, draft_on(BRANCH));
                    return Err(gh_failed(
                        "pr ready 12 --undo",
                        Answer::fail(1, "HTTP 502: Bad Gateway"),
                    ));
                }
                self.0.gh(args)
            }
        }

        #[test]
        fn a_failed_put_back_to_draft_after_which_the_pull_request_reads_as_a_draft_goes_on() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
            let sim = rig.sim.clone();
            rig.tracker = Hiding::new(Arc::new(Lands(sim)), Arc::new(|t: &str| t.into()));
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_set_draft", "pr_opened", "step_changed"]
            );
        }

        #[test]
        fn with_someone_elses_pull_request_that_is_not_a_draft_does_not_draft_it() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", false, "someone/else", "main", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                panic!("expected a stuck run");
            };
            assert!(
                reason.starts_with(
                    "the session reported PR #12 but its branch someone/else is not this session's branch"
                ),
                "{reason}"
            );
            assert!(
                !rig.sim
                    .writes()
                    .iter()
                    .any(|write| write.contains("--undo"))
            );
        }

        #[test]
        fn with_a_merged_pull_request_on_someone_elses_branch_is_still_stuck() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("MERGED", false, "someone/else", "main", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Stuck {
                    reason: joined(
                        "the session reported PR #12 but its branch someone/else is not this session's branch",
                        DONE_MESSAGE
                    )
                }
            );
            assert_eq!(last_event(&rig, &run).event, "finished");
            assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
        }

        #[test]
        fn with_a_pull_request_that_does_not_exist_is_stuck() {
            let (mut rig, run) = built();
            // The simulator has no pull request 13.
            let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
            end_turn(&mut rig, 1, message);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #13 but it does not exist",
                None,
                Some(message),
            );
        }

        #[test]
        fn with_someone_elses_pull_request_is_stuck_and_the_branch_stays_out_of_the_comment() {
            for head in ["someone/else", "main", "T3CODE/ABC", "t3code/abc2", ""] {
                let (mut rig, run) = built();
                rig.sim
                    .set_pull(12, pull("OPEN", true, head, "main", false));
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let step = pass(&rig, &run);
                let detail = format!(
                    "the session reported PR #12 but its branch {head} is not this session's branch"
                );
                assert_stuck(
                    &rig,
                    &run,
                    &step,
                    "pr-not-bound",
                    "the session reported PR #12 but its branch is not this session's branch",
                    Some(&detail),
                    Some(DONE_MESSAGE),
                );
                assert!(!rig.names(&run).contains(&"pr_opened".to_owned()), "{head}");
            }
        }

        #[test]
        fn with_a_pull_request_from_a_fork_is_stuck() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", true, BRANCH, "main", true));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it comes from a fork",
                None,
                Some(DONE_MESSAGE),
            );
        }

        #[test]
        fn with_a_pull_request_into_another_base_is_stuck_and_the_base_stays_out_of_the_comment() {
            for base in [
                "release/1.0",
                "develop",
                "MAIN",
                "main2",
                "release/main",
                "@octocat",
            ] {
                let (mut rig, run) = built();
                rig.sim
                    .set_pull(12, pull("OPEN", true, BRANCH, base, false));
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let step = pass(&rig, &run);
                let shown = base.replace('@', "@\u{200b}");
                let detail = format!(
                    "the session reported PR #12 but its base {shown} is not the base branch main"
                );
                assert_stuck(
                    &rig,
                    &run,
                    &step,
                    "pr-not-bound",
                    "the session reported PR #12 but its base is not the base branch main",
                    Some(&detail),
                    Some(DONE_MESSAGE),
                );
            }
        }

        #[test]
        fn compares_the_base_with_the_configured_base_not_with_main() {
            let rig = Rig::new();
            let run = run_id(1);
            building_with(&rig, &run, launch(Some(BRANCH), None, None));
            let mut rig = rig;
            rig.config.base = "develop".into();
            rig.sim
                .set_pull(12, pull("OPEN", true, BRANCH, "develop", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        #[test]
        fn binds_to_the_base_the_runs_launch_recorded_not_the_projects() {
            let rig = Rig::new();
            let run = run_id(1);
            building_with(&rig, &run, launch(Some(BRANCH), None, Some("feature/x")));
            let mut rig = rig;
            rig.sim
                .set_pull(12, pull("OPEN", true, BRANCH, "feature/x", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));

            let other = Rig::new();
            let run = run_id(1);
            building_with(&other, &run, launch(Some(BRANCH), None, Some("feature/x")));
            let mut other = other;
            other
                .sim
                .set_pull(12, pull("OPEN", true, BRANCH, "main", false));
            end_turn(&mut other, 1, DONE_MESSAGE);
            assert_eq!(
                pass(&other, &run),
                BuildStep::Stuck {
                    reason: joined(
                        "the session reported PR #12 but its base main is not the base branch feature/x",
                        DONE_MESSAGE
                    )
                }
            );
            let comment = other
                .sim
                .comments()
                .into_iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            assert!(comment.contains(
                "Reason: the session reported PR #12 but its base is not the base branch feature/x\n"
            ));
        }

        #[test]
        fn reports_a_fork_before_a_wrong_base_or_branch() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("OPEN", true, "other", "release", true));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it comes from a fork",
                None,
                Some(DONE_MESSAGE),
            );
        }

        #[test]
        fn when_the_session_has_no_branch_fails_closed() {
            let rig = Rig::new();
            let run = run_id(1);
            building_with(&rig, &run, launch(None, None, Some("main")));
            let mut rig = rig;
            rig.sim.set_pull(12, draft_on(BRANCH));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but the session has no branch",
                None,
                Some(DONE_MESSAGE),
            );
        }

        #[test]
        fn is_accepted_when_open_a_draft_and_on_the_sessions_branch() {
            let rig = Rig::new();
            let run = run_id(1);
            building_with(&rig, &run, launch(Some("fac/xyz"), None, Some("main")));
            let mut rig = rig;
            rig.sim.set_pull(12, draft_on("fac/xyz"));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        #[test]
        fn with_an_unusable_pull_request_url_is_stuck_without_asking_github() {
            let cases = [
                ("https://github.com/rawphp/other/pull/12", NOT_ON_REPO),
                (
                    "https://github.com/rawphp/softfac/pull/12?x=1",
                    MALFORMED_URL,
                ),
                (
                    "https://github.com/rawphp/softfac/pull/12 and more",
                    MALFORMED_URL,
                ),
                ("https://gitlab.com/rawphp/softfac/pull/12", MALFORMED_URL),
                ("https://github.com/rawphp/softfac/pull/0", MALFORMED_URL),
                (
                    "https://github.com/rawphp/softfac/pull/twelve",
                    MALFORMED_URL,
                ),
            ];
            for (url, reason) in cases {
                let (mut rig, run) = built();
                let message = format!("Done.\nFACTORY-DONE: {url}");
                end_turn(&mut rig, 1, &message);
                let step = pass(&rig, &run);
                assert_stuck(
                    &rig,
                    &run,
                    &step,
                    "session-stuck",
                    reason,
                    None,
                    Some(&message),
                );
                assert!(
                    !rig.sim
                        .calls()
                        .iter()
                        .any(|call| call.first().map(String::as_str) == Some("pr")),
                    "{url}"
                );
            }
        }

        #[test]
        fn is_a_runner_error_that_writes_nothing_when_the_pull_request_cannot_be_read() {
            let (mut rig, run) = built();
            rig.sim.fail("pr view", 1);
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(matches!(error, RunError::Tracker(_)), "{error}");
            assert_eq!(rig.events(&run).len(), before);
            // The next pass reads the turn again and goes on.
            say(&rig, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }
    }

    mod advance_while_a_gate_failure_is_owed_to_the_session {
        use super::*;

        fn sent_back_unrecorded() -> (Rig, RunId) {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            pass(&rig, &run);
            rig.step(&run, "gate-failing 1 command");
            rig.step(&run, "gate-sending 1 1");
            (rig, run)
        }

        fn ready() -> BuildStep {
            BuildStep::ReadyForGate {
                pr: 12,
                url: URL12.into(),
            }
        }

        #[test]
        fn an_idle_sessions_newer_turn_is_left_unread_for_the_gate() {
            let (mut rig, run) = sent_back_unrecorded();
            end_turn(&mut rig, 2, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let reads = turn_reads(&rig);
            assert_eq!(pass(&rig, &run), ready());
            assert_eq!(rig.events(&run).len(), before);
            assert_eq!(turn_reads(&rig), reads);
            no_writes(&rig);
        }

        #[test]
        fn an_ended_sessions_newer_turn_is_left_unread_for_the_gate() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let (mut rig, run) = sent_back_unrecorded();
                show(&mut rig, state, 2, 2);
                say(&rig, DONE_MESSAGE);
                let before = rig.events(&run).len();
                let reads = turn_reads(&rig);
                assert_eq!(pass(&rig, &run), ready(), "{state:?}");
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
                assert_eq!(turn_reads(&rig), reads, "{state:?}");
                no_writes(&rig);
            }
        }

        #[test]
        fn an_ended_sessions_unfinished_turn_goes_to_resume_once_the_send_back_is_recorded() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let (mut rig, run) = sent_back_unrecorded();
                show(&mut rig, state, 2, 2);
                say(&rig, "Still working on the failing test.");
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), ready(), "{state:?}");
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
                rig.write(
                    &run,
                    Event::GateSentBack {
                        attempt: 1,
                        run_ordinal: 1,
                    },
                );
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
                no_writes(&rig);
            }
        }

        #[test]
        fn an_idle_session_asking_a_question_still_goes_stuck() {
            let (mut rig, run) = sent_back_unrecorded();
            show_with(&mut rig, SessionState::Idle, 2, 2, true);
            rig.worker.on_turn(Ok(TurnText {
                message: String::new(),
                question: Some("Which one?".into()),
                api_error: None,
            }));
            let step = pass(&rig, &run);
            assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
        }

        #[test]
        fn the_turn_is_read_once_the_send_back_is_recorded() {
            let (mut rig, run) = sent_back_unrecorded();
            end_turn(&mut rig, 2, DONE_MESSAGE);
            pass(&rig, &run);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), ready());
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_opened", "step_changed"]
            );
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
        }

        #[test]
        fn a_session_at_work_is_still_running() {
            let (mut rig, run) = sent_back_unrecorded();
            show(&mut rig, SessionState::Working, 2, 2);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(rig.events(&run).len(), before);
        }
    }

    // ----- the runner's `advance: a resumed run's pull request` -----

    mod advance_a_resumed_runs_pull_request {
        use super::*;

        fn resumed() -> (Rig, RunId) {
            let rig = Rig::new();
            let run = run_id(1);
            building_with(
                &rig,
                &run,
                launch(Some(BRANCH), Some("fac/7-1"), Some("main")),
            );
            (rig, run)
        }

        #[test]
        fn is_accepted_from_the_branch_the_run_resumed_from() {
            let (mut rig, run) = resumed();
            rig.sim.set_pull(12, draft_on("fac/7-1"));
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_opened", "step_changed"]
            );
        }

        #[test]
        fn is_still_accepted_from_the_runs_own_branch() {
            let (mut rig, run) = resumed();
            rig.sim.set_pull(12, draft_on(BRANCH));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        #[test]
        fn is_refused_from_a_third_branch() {
            let (mut rig, run) = resumed();
            rig.sim.set_pull(12, draft_on("someone/else"));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                panic!("expected a stuck run");
            };
            assert!(
                reason.starts_with(
                    "the session reported PR #12 but its branch someone/else is not this session's branch"
                ),
                "{reason}"
            );
        }
    }

    // ----- the runner's `advance: questions` -----

    /// What the run's calls to the worker are once it ended `needs-info`: the session read,
    /// the workspace's sessions ended, the workspace archived by force.
    fn needs_info_calls() -> Vec<Call> {
        vec![
            Call::Turn {
                session: session(),
                n: 1,
            },
            ended_workspace(),
            archived(),
        ]
    }

    fn questions_comments(rig: &Rig) -> usize {
        rig.sim
            .comments()
            .iter()
            .filter(|comment| comment.contains("The factory needs answers"))
            .count()
    }

    mod advance_questions {
        use super::*;

        #[test]
        fn posts_them_releases_the_issue_and_ends_the_run() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(
                &mut rig,
                1,
                &format!("{QUESTIONS}\nFACTORY-STOP: needs-info"),
            );
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            let comments = rig.sim.comments();
            assert!(
                comments[0].starts_with(&messages::questions(&messages::prepare_session_text(
                    QUESTIONS
                ))),
                "{}",
                comments[0]
            );
            assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
            assert!(rig.sim.assignees().is_empty());
            // The session is read, then ended, then its workspace archived by force.
            assert_eq!(calls(&rig), needs_info_calls());
            assert_eq!(
                names_after(&rig, &run, before),
                [
                    "step_changed",
                    "questions_posted",
                    "state_changed",
                    "finished"
                ]
            );
            let finished = last_event(&rig, &run);
            assert_eq!(finished.data["outcome"], "needs-info");
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "questions-asked".into())
            );
        }

        #[test]
        fn with_no_questions_is_stuck() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, "FACTORY-STOP: needs-info");
            let step = pass(&rig, &run);
            assert_stuck(&rig, &run, &step, "session-stuck", NO_QUESTIONS, None, None);
        }

        #[test]
        fn are_not_asked_by_a_run_that_ended_badly() {
            for state in [SessionState::Failed, SessionState::Finished] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, "Why?\nFACTORY-STOP: needs-info");
                let before = rig.events(&run).len();
                // `resume` decides about a session that ended: nothing is written.
                assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
                no_writes(&rig);
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
                assert!(sends(&rig).is_empty());
            }
        }

        #[test]
        fn fail_with_the_comment_as_a_runner_error_that_a_retry_can_finish() {
            let (mut rig, run) = built();
            let message = "Which one?\nFACTORY-STOP: needs-info";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("issue comment", 1);
            let before = rig.events(&run).len();
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Tracker(_)
            ));
            // Only the intent to comment was written: no questions, no end.
            assert_eq!(names_after(&rig, &run, before), ["step_changed"]);
            assert_eq!(questions_comments(&rig), 0);
            say(&rig, message);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(questions_comments(&rig), 1);
        }

        #[test]
        fn already_posted_are_not_posted_again_by_the_next_call() {
            let (mut rig, run) = built();
            let message = "Which one?\nFACTORY-STOP: needs-info";
            end_turn(&mut rig, 1, message);
            // The label call fails after the comment was posted and recorded.
            rig.sim.fail("--add-label", 1);
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Tracker(_)
            ));
            assert_eq!(questions_comments(&rig), 1);
            say(&rig, message);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(questions_comments(&rig), 1);
        }

        /// The move cut short after `questions_posted` (the label call fails), and the session
        /// ends, works, waits or is gone before the next pass: the ledger alone finishes the
        /// move, as a begun stuck path is finished, and the session is not read again.
        #[test]
        fn cut_short_after_they_are_posted_are_finished_from_the_ledger_whatever_the_session_shows()
        {
            /// A name, and what the fleet shows of the session that ended.
            type Shape = (&'static str, fn(&mut Rig));
            let shapes: [Shape; 6] = [
                ("finished", |rig| show(rig, SessionState::Finished, 1, 1)),
                ("failed", |rig| show(rig, SessionState::Failed, 1, 1)),
                ("working", |rig| show(rig, SessionState::Working, 2, 2)),
                ("waiting", |rig| {
                    show(rig, SessionState::WaitingForYou, 2, 2);
                }),
                ("asking", |rig| {
                    show_with(rig, SessionState::Idle, 2, 2, true);
                }),
                ("gone", |rig| {
                    rig.view = StoreView::builder().online(rig.machine).build();
                }),
            ];
            for (shape, session_ends) in shapes {
                let (mut rig, run) = built();
                let message = "Which one?\nFACTORY-STOP: needs-info";
                end_turn(&mut rig, 1, message);
                rig.sim.fail("--add-label", 1);
                assert!(
                    matches!(advance(&rig.ctx(), &run).unwrap_err(), RunError::Tracker(_)),
                    "{shape}"
                );
                assert!(
                    rig.names(&run).contains(&"questions_posted".to_string()),
                    "{shape}"
                );
                assert_eq!(rig.sim.labels(), ["factory:building"], "{shape}");
                session_ends(&mut rig);
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo, "{shape}");
                assert_eq!(questions_comments(&rig), 1, "{shape}");
                assert_eq!(rig.sim.labels(), ["factory:needs-info"], "{shape}");
                assert!(rig.sim.assignees().is_empty(), "{shape}");
                assert!(
                    rig.sim
                        .comments()
                        .iter()
                        .any(|comment| comment.contains("**Factory status:** needs-info")),
                    "{shape}"
                );
                // Read once, by the pass that was cut short; then ended and archived.
                assert_eq!(calls(&rig), needs_info_calls(), "{shape}");
                assert_eq!(
                    names_after(&rig, &run, before),
                    ["state_changed", "finished"],
                    "{shape}"
                );
                assert_eq!(
                    last_event(&rig, &run).data["outcome"],
                    "needs-info",
                    "{shape}"
                );
                assert_eq!(
                    cause_of_last(&rig, &run),
                    ("advance".into(), "questions-asked".into()),
                    "{shape}"
                );
            }
        }
    }

    mod the_pull_request_a_stop_leaves;

    // ----- the runner's `advance: a run left in needs-info` -----

    mod advance_a_run_left_in_needs_info {
        use super::*;

        #[test]
        fn is_ended_without_posting_the_questions_again() {
            let (rig, run) = waiting_in_needs_info();
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            // Nothing is written on GitHub: the label stays `factory:needs-info`.
            no_writes(&rig);
            assert_eq!(issue_reads(&rig.sim.calls()), 1);
            assert_eq!(calls(&rig), vec![ended_workspace(), archived()]);
            assert_eq!(names_after(&rig, &run, before), ["finished"]);
            assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "questions-asked".into())
            );
        }

        #[test]
        fn is_not_carried_out_as_stuck_by_a_decision_an_older_version_recorded() {
            let rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.write(
                &run,
                Event::QuestionsPosted {
                    questions: "Which one?".into(),
                },
            );
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the questions went unanswered".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.moved(&run, State::Building, State::NeedsInfo);
            rig.sim.set_labels(&["factory:needs-info"]);
            rig.sim.set_assignees(&[]);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            no_writes(&rig);
            assert_eq!(issue_reads(&rig.sim.calls()), 1);
            assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
        }

        #[test]
        fn whose_issue_a_person_changed_is_ended_and_the_issue_left_alone() {
            let cases: [(&[&str], &[&str]); 6] = [
                (&["factory:building"], &["someone"]),
                (&["factory:building"], &[LOGIN, "someone"]),
                (&["factory:building"], &[]),
                (&["factory:ready"], &[]),
                (&["factory:stuck"], &[LOGIN]),
                (&[], &[LOGIN]),
            ];
            for (labels, assignees) in cases {
                let (rig, run) = waiting_in_needs_info();
                rig.sim.set_labels(labels);
                rig.sim.set_assignees(assignees);
                assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo, "{labels:?}");
                no_writes(&rig);
                assert_eq!(issue_reads(&rig.sim.calls()), 1, "{labels:?} {assignees:?}");
                assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
            }
        }

        /// The issue is assigned to the project's first login while the second acts: still the
        /// factory's, so the old claim is released, every login of the project taken off.
        #[test]
        fn an_old_claim_assigned_to_another_login_of_the_project_is_released() {
            let (mut rig, run) = waiting_in_needs_info();
            rig.project.fleet_login = "second".into();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            rig.sim.set_labels(&["factory:building"]);
            rig.sim.set_assignees(&[LOGIN]);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
            assert!(rig.sim.assignees().is_empty(), "{:?}", rig.sim.assignees());
        }

        #[test]
        fn that_an_older_version_claimed_back_before_its_marker_is_given_the_issue_back() {
            let (rig, run) = waiting_in_needs_info();
            rig.sim.set_labels(&["factory:building"]);
            rig.sim.set_assignees(&["SoftFac-Bot"]);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
            // The login is matched without regard to case; the simulator's own assignee list is
            // exact, so what is checked is the call, which names the project's login.
            assert!(
                rig.sim
                    .writes()
                    .iter()
                    .any(|write| write.contains(&format!("--remove-assignee {LOGIN}"))),
                "{:?}",
                rig.sim.writes()
            );
            assert_eq!(calls(&rig), vec![ended_workspace(), archived()]);
            assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
        }

        /// The snapshot still shows the issue `factory:building` and the login's, which GitHub
        /// no longer does: the release writes only on a live read, which leaves it alone.
        #[test]
        fn whose_issue_the_snapshot_shows_as_left_by_an_older_version_is_released_only_on_a_live_read()
         {
            let (mut rig, run) = waiting_in_needs_info();
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            no_writes(&rig);
            assert_eq!(issue_reads(&rig.sim.calls()), 1);
            assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
        }

        /// The release's live read finds the issue closed, which the snapshot does not show
        /// yet: nothing is written on a closed issue.
        #[test]
        fn whose_issue_the_release_reads_closed_has_nothing_written() {
            let (mut rig, run) = waiting_in_needs_info();
            rig.sim.set_labels(&["factory:building"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            no_writes(&rig);
            assert_eq!(issue_reads(&rig.sim.calls()), 1);
        }

        #[test]
        fn that_is_ended_is_not_ended_again() {
            let (rig, run) = waiting_in_needs_info();
            pass(&rig, &run);
            let events = rig.events(&run).len();
            let worker = calls(&rig).len();
            let github = rig.sim.calls().len();
            assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
            assert_eq!(calls(&rig).len(), worker);
            assert_eq!(rig.sim.calls().len(), github);
            assert_eq!(rig.events(&run).len(), events);
        }

        #[test]
        fn stays_open_for_the_next_call_when_the_archive_fails() {
            let (rig, run) = waiting_in_needs_info();
            rig.worker
                .on_archive(Err(WorkerError::Failed("the machine said no".into())));
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Worker(_)
            ));
            assert!(!rig.finished(&run));
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert!(rig.finished(&run));
        }
    }

    // ----- the runner's `advance: stuck` -----

    mod advance_stuck {
        use super::*;

        /// The snapshot holds the issue open and the live read in the stuck path finds it
        /// closed by a person: the run is abandoned, and the step says so.
        #[test]
        fn a_session_that_said_stuck_on_an_issue_a_person_closed_abandons_the_run() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, "FACTORY-STOP: stuck");
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
            no_writes(&rig);
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "issue-closed".into())
            );
        }

        /// The same for a stuck decision the ledger holds already.
        #[test]
        fn a_stuck_decision_in_the_ledger_on_an_issue_a_person_closed_abandons_the_run() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "gave up".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
            no_writes(&rig);
        }

        /// The same for a stuck decision begun, its comment not posted, and no `stuck` line.
        #[test]
        fn a_stuck_decision_begun_on_an_issue_a_person_closed_abandons_the_run() {
            let (mut rig, run) = built();
            let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
            say(&rig, message);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
            assert_eq!(rig.sim.writes(), writes);
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "issue-closed".into())
            );
        }

        #[test]
        fn carries_out_a_decision_already_in_the_ledger_without_asking_the_worker_or_posting_again()
        {
            let (rig, run) = built();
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
                BuildStep::Stuck {
                    reason: "gave up".into()
                }
            );
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(rig.sim.assignees().is_empty());
            // The session is ended, never read, and nothing is posted again.
            assert_eq!(calls(&rig), vec![ended_workspace()]);
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .all(|c| !c.contains("could not finish"))
            );
            assert_eq!(
                names_after(&rig, &run, before),
                ["state_changed", "finished"]
            );
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "stuck-resumed".into())
            );
        }

        mod a_stuck_decision_replayed {
            use super::*;

            #[test]
            fn finishes_with_the_newest_detail_step_in_the_ledger_and_keeps_it_off_the_issue() {
                let (rig, run) = built();
                rig.step(&run, "stuck-detail the private words");
                rig.step(
                    &run,
                    "stuck-stop {\"code\":\"session-gone\",\"stop\":{\"reason\":\"said so\"}}",
                );
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::Stuck {
                        reason: "the private words".into()
                    }
                );
                let stuck = rig
                    .events(&run)
                    .into_iter()
                    .rfind(|e| e.event == "stuck")
                    .unwrap();
                assert_eq!(stuck.data["reason"], "the private words");
                let comments = rig.sim.comments();
                assert!(
                    comments.iter().any(|c| c.contains("Reason: said so")),
                    "{comments:?}"
                );
                assert!(
                    comments.iter().all(|c| !c.contains("the private words")),
                    "{comments:?}"
                );
            }
        }

        #[test]
        fn only_finishes_a_run_whose_label_a_person_changed_before_it_was_finished() {
            let (rig, run) = built();
            let reason = format!("{NO_RESULT_LINE}\n\nno marker");
            rig.write(
                &run,
                Event::Stuck {
                    reason: reason.clone(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.moved(&run, State::Building, State::Stuck);
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Stuck { reason });
            no_writes(&rig);
            assert_eq!(rig.sim.labels(), ["factory:ready"]);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(names_after(&rig, &run, before), ["finished"]);
            assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
        }

        #[test]
        fn puts_the_session_text_in_the_code_block_not_in_the_reason_line() {
            let (mut rig, run) = built();
            let text = "The gate cannot run here.\nIt needs a database.";
            end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: stuck"));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-stuck",
                SAID_STUCK,
                None,
                Some(text),
            );
        }

        #[test]
        fn prepares_the_session_text_once_for_the_comment_the_ledger_and_the_outcome() {
            let (mut rig, run) = built();
            let message = format!(
                "ping @octocat <!-- softfac -->\u{202e}\n```\n{}\nFACTORY-STOP: stuck",
                "x".repeat(6100)
            );
            end_turn(&mut rig, 1, &message);
            let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                panic!("expected a stuck run");
            };
            // The mention and the marker are disarmed, the bidi mark is a space, the text is cut.
            assert!(
                reason.starts_with(&format!(
                    "{SAID_STUCK}\n\nping @\u{200b}octocat <\u{200b}!-- softfac --> \n"
                )),
                "{reason}"
            );
            assert!(reason.ends_with("x\n[cut]"));
            let comment = rig
                .sim
                .comments()
                .into_iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            assert!(
                comment.contains("\n\n````text\nping @\u{200b}octocat"),
                "{comment}"
            );
            assert!(
                comment.contains("x\n[cut]\n````\n\nFix the cause"),
                "{comment}"
            );
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            assert_eq!(stuck.data["reason"], reason);
        }

        #[test]
        fn without_a_reason() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, "FACTORY-STOP: stuck");
            let step = pass(&rig, &run);
            assert_stuck(&rig, &run, &step, "session-stuck", SAID_STUCK, None, None);
        }

        #[test]
        fn ends_as_session_wrong_account_when_the_first_line_names_another_gh_account() {
            let (mut rig, run) = built();
            let text = "the session's gh account is tomkaczocha, not rawphp\nIt cannot see rawphp/softfac.";
            end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: stuck"));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-wrong-account",
                WRONG_ACCOUNT,
                None,
                Some(text),
            );
        }

        #[test]
        fn counts_the_wrong_account_line_after_blank_lines_and_alone() {
            for message in [
                "\n  \nthe session's gh account is x, not rawphp\nmore\nFACTORY-STOP: stuck",
                "the session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
            ] {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, message);
                let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                    panic!("expected a stuck run: {message}");
                };
                assert!(reason.starts_with(WRONG_ACCOUNT), "{message}");
                assert_eq!(
                    last_event(&rig, &run).cause.unwrap()["reason"],
                    "session-wrong-account"
                );
            }
        }

        #[test]
        fn stays_session_stuck_when_the_wrong_account_words_are_anywhere_but_the_first_line() {
            for message in [
                "The gate cannot run.\nthe session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
                "I think the session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
                "FACTORY-STOP: stuck",
            ] {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, message);
                let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                    panic!("expected a stuck run: {message}");
                };
                assert!(reason.starts_with(SAID_STUCK), "{message}");
                assert_eq!(
                    last_event(&rig, &run).cause.unwrap()["reason"],
                    "session-stuck"
                );
            }
        }

        #[test]
        fn counts_the_wrong_account_words_only_with_the_stuck_line() {
            let (mut rig, run) = built();
            end_turn(
                &mut rig,
                1,
                "the session's gh account is x, not rawphp\nFACTORY-DONE: not a url",
            );
            let BuildStep::Stuck { reason } = pass(&rig, &run) else {
                panic!("expected a stuck run");
            };
            assert!(reason.starts_with(MALFORMED_URL), "{reason}");
            assert_eq!(
                last_event(&rig, &run).cause.unwrap()["reason"],
                "session-stuck"
            );
        }

        #[test]
        fn when_the_message_has_no_usable_marker_after_the_one_reminder() {
            for message in [
                "I changed some files.",
                "FACTORY-STOP: stuck\nThanks for waiting.",
                "FACTORY-STOP: stuck, sorry",
                "FACTORY-STOP: needs-info\n1. Why?",
                &format!("FACTORY-DONE: {URL12}\nbye"),
            ] {
                // The first ended turn got the reminder, the second goes stuck.
                let (rig, run) = reminded_run(message);
                let step = pass(&rig, &run);
                assert_stuck(
                    &rig,
                    &run,
                    &step,
                    "session-stuck",
                    NO_RESULT_LINE,
                    None,
                    Some(message),
                );
                assert!(steps_after(&rig, &run, 0).contains(&"result-line-reminded".to_owned()));
            }
        }

        #[test]
        fn when_there_is_no_final_message_after_the_one_reminder() {
            for message in ["", "  \n"] {
                let (rig, run) = reminded_run(message);
                let step = pass(&rig, &run);
                assert_stuck(&rig, &run, &step, "session-stuck", NO_MESSAGE, None, None);
            }
        }

        /// The runner's run statuses: a run that ended on its own with no result line is
        /// reminded, and one that ended badly is the pass's to decide. Foundry's states: `idle`,
        /// and `finished` and `failed` (the session's process ended: `resume` decides).
        #[test]
        fn counts_only_the_known_terminal_statuses_as_ended() {
            for state in [
                SessionState::Idle,
                SessionState::Finished,
                SessionState::Failed,
                SessionState::Working,
            ] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, "no marker");
                let step = pass(&rig, &run);
                match state {
                    SessionState::Idle => assert_eq!(step, BuildStep::Reminded),
                    SessionState::Working => assert_eq!(step, BuildStep::Running),
                    _ => assert_eq!(step, BuildStep::Interrupted, "{state:?}"),
                }
            }
        }

        #[test]
        fn when_the_run_ended_badly_with_its_status_and_no_reminder() {
            for state in [SessionState::Failed, SessionState::Finished] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, "it crashed");
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
                no_writes(&rig);
                assert!(sends(&rig).is_empty());
                assert_eq!(rig.events(&run).len(), before);
            }
        }

        /// The runner's thread that T3 no longer has: a session the fleet does not show.
        #[test]
        fn when_the_thread_no_longer_exists() {
            let (mut rig, run) = built();
            rig.view = StoreView::builder().online(rig.machine).build();
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), before);
        }

        #[test]
        fn is_never_decided_by_a_transient_t3_error_which_writes_nothing() {
            for (state, question) in [
                (SessionState::Idle, false),
                (SessionState::Finished, false),
                (SessionState::WaitingForYou, true),
            ] {
                let (mut rig, run) = built();
                show_with(&mut rig, state, 1, 1, question);
                rig.worker
                    .on_turn(Err(WorkerError::Unreachable("the machine is away".into())));
                let before = rig.events(&run).len();
                let error = advance(&rig.ctx(), &run).unwrap_err();
                assert!(matches!(error, RunError::Worker(_)), "{state:?}: {error}");
                no_writes(&rig);
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
                assert!(sends(&rig).is_empty(), "{state:?}");
                if state == SessionState::Idle {
                    say(&rig, DONE_MESSAGE);
                    assert!(matches!(
                        pass(&rig, &run),
                        BuildStep::ReadyForGate { pr: 12, .. }
                    ));
                }
            }
        }
    }

    // ----- the runner's `advance: the result-line reminder` -----

    mod advance_the_result_line_reminder {
        use super::*;

        #[test]
        fn is_sent_once_as_one_fixed_message_to_a_run_that_ended_with_no_result_line() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            // Nothing on GitHub: the issue is still building and still ours.
            no_writes(&rig);
            assert_eq!(
                steps_after(&rig, &run, before),
                [
                    "result-line-reminding 1",
                    "turn-read 1",
                    "result-line-reminded"
                ]
            );
            let reasons: Vec<String> = rig
                .events(&run)
                .iter()
                .skip(before)
                .map(|e| {
                    e.cause.as_ref().unwrap()["reason"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect();
            assert_eq!(
                reasons,
                [
                    "result-line-reminding",
                    "send-intent",
                    "send-typed",
                    "turn-read",
                    "result-line-reminded"
                ]
            );
        }

        #[test]
        fn writes_the_wait_marker_before_the_send_and_the_step_after_it() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "the terminal did not answer".into(),
                prompts: Some(1),
            }));
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Send(SendRefused::Failed { .. })
            ));
            assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
        }

        #[test]
        fn is_not_sent_again_while_the_session_works_on_it() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            let events = rig.events(&run).len();
            // The fleet has not shown the session working yet: its turn is still the one read.
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            show(&mut rig, SessionState::Working, 1, 2);
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            assert_eq!(rig.events(&run).len(), events);
        }

        #[test]
        fn is_not_sent_for_a_run_that_is_still_active() {
            for state in [
                SessionState::Starting,
                SessionState::Working,
                SessionState::Unreachable,
            ] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, WORKING_MESSAGE);
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
                assert!(sends(&rig).is_empty(), "{state:?}");
                assert_eq!(rig.events(&run).len(), before, "{state:?}");
            }
        }

        #[test]
        fn is_followed_by_a_newer_run_that_ends_with_done_which_goes_to_the_gate() {
            let (rig, run) = reminded_run(DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(sends(&rig).is_empty());
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            assert_eq!(rig.names(&run).last().unwrap(), "step_changed");
            assert!(!calls(&rig).contains(&archived()));
        }

        #[test]
        fn is_followed_by_a_newer_run_that_ends_with_questions_which_posts_them() {
            let (rig, run) = reminded_run(&format!("{QUESTIONS}\nFACTORY-STOP: needs-info"));
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
            assert_eq!(questions_comments(&rig), 1);
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn is_followed_by_a_second_run_with_no_result_line_which_goes_stuck_with_no_second_reminder()
         {
            let (rig, run) = reminded_run("Still working.");
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-stuck",
                NO_RESULT_LINE,
                None,
                Some("Still working."),
            );
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn waits_for_the_second_run_in_the_exact_live_sequence_and_releases_nothing() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            // The session wakes up and finishes: working, then idle with the result line.
            show(&mut rig, SessionState::Working, 1, 2);
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            show(&mut rig, SessionState::Idle, 2, 2);
            say(&rig, &format!("Opened it.\nFACTORY-DONE: {URL12}"));
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            assert_eq!(rig.sim.assignees(), [LOGIN]);
            assert!(rig.sim.comments().is_empty());
            assert!(!calls(&rig).contains(&archived()));
            assert!(!rig.names(&run).contains(&"stuck".to_owned()));
        }

        #[test]
        fn treats_a_missing_message_like_one_with_no_result_line() {
            for message in ["", "   \n"] {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, message);
                assert_eq!(pass(&rig, &run), BuildStep::Reminded);
                assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            }
        }

        #[test]
        fn is_not_sent_for_a_result_line_that_is_present_but_unusable() {
            for message in [
                "FACTORY-DONE: nonsense",
                "FACTORY-DONE: https://github.com/someone/else/pull/3",
                "FACTORY-STOP: needs-info",
            ] {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, message);
                assert!(
                    matches!(pass(&rig, &run), BuildStep::Stuck { .. }),
                    "{message}"
                );
                assert!(sends(&rig).is_empty(), "{message}");
            }
        }

        #[test]
        fn is_not_sent_for_a_run_that_ended_badly() {
            for state in [SessionState::Failed, SessionState::Finished] {
                let (mut rig, run) = built();
                show(&mut rig, state, 1, 1);
                say(&rig, WORKING_MESSAGE);
                assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
                assert!(sends(&rig).is_empty(), "{state:?}");
            }
        }

        #[test]
        fn cut_short_before_its_send_is_sent_on_the_next_call_under_one_reminding_step() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            assert_eq!(
                steps_after(&rig, &run, before),
                ["turn-read 1", "result-line-reminded"]
            );
        }

        #[test]
        fn whose_step_is_missing_is_not_sent_again_when_the_session_answered_it() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            rig.step(&run, "turn-read 1");
            let before = rig.events(&run).len();
            end_turn(&mut rig, 2, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(sends(&rig).is_empty());
            // The send is taken to have arrived, and the step is made good.
            assert_eq!(
                steps_after(&rig, &run, before),
                ["result-line-reminded", "turn-read 2"]
            );
            assert_eq!(rig.names(&run)[before + 1], "pr_opened");
        }

        #[test]
        fn sent_again_after_a_crash_between_the_send_and_its_step_uses_the_same_count() {
            for delivered in [false, true] {
                let (mut rig, run) = built();
                let before = rig.events(&run).len();
                end_turn(&mut rig, 1, WORKING_MESSAGE);
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "no answer".into(),
                    prompts: Some(1),
                }));
                assert!(advance(&rig.ctx(), &run).is_err());
                // The second try: the message went in, or it did not.
                rig.worker.on_send(if delivered {
                    Err(SendRefused::CountRose { now: 2 })
                } else {
                    Ok(1)
                });
                say(&rig, WORKING_MESSAGE);
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::Reminded,
                    "delivered {delivered}"
                );
                assert_eq!(
                    sends(&rig),
                    vec![reminder_sent(1), reminder_sent(1)],
                    "delivered {delivered}"
                );
                assert_eq!(
                    steps_after(&rig, &run, before),
                    [
                        "result-line-reminding 1",
                        "turn-read 1",
                        "result-line-reminded"
                    ],
                    "delivered {delivered}"
                );
            }
        }

        #[test]
        fn with_a_lost_step_and_a_newer_run_that_has_no_line_goes_stuck_and_does_not_hang() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            rig.step(&run, "turn-read 1");
            end_turn(&mut rig, 2, "Nothing yet.");
            assert!(matches!(pass(&rig, &run), BuildStep::Stuck { .. }));
            assert!(sends(&rig).is_empty());
        }

        /// What a reminder the session refused records and says: the run's own reason, with the
        /// refusal in the ledger only. A refusal is final: it is refused again.
        #[track_caller]
        fn assert_refused_reminder_is_stuck(rig: &Rig, run: &RunId, step: &BuildStep) {
            let error = SendRefused::BodyWithoutPath.to_string();
            let detail = format!("{NO_RESULT_LINE}; Foundry refused the reminder: {error}");
            assert_stuck(
                rig,
                run,
                step,
                "session-stuck",
                NO_RESULT_LINE,
                Some(&detail),
                Some(WORKING_MESSAGE),
            );
            assert!(
                rig.steps(run)
                    .contains(&"result-line-reminding 1".to_owned())
            );
            assert!(!rig.steps(run).contains(&"result-line-reminded".to_owned()));
            // The run is finished: another pass sends nothing.
            let sent = sends(rig).len();
            assert!(matches!(pass(rig, run), BuildStep::Skipped { .. }));
            assert_eq!(sends(rig).len(), sent);
        }

        #[test]
        fn goes_stuck_at_once_with_the_marker_written_when_the_worker_refuses_the_message() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            let step = pass(&rig, &run);
            assert_refused_reminder_is_stuck(&rig, &run, &step);
        }

        #[test]
        fn goes_stuck_at_once_when_the_worker_refuses_the_message_of_a_reminder_cut_short() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
            let step = pass(&rig, &run);
            assert_refused_reminder_is_stuck(&rig, &run, &step);
        }

        /// The runner's `thread-gone`: the session is gone at the send.
        #[test]
        fn goes_stuck_as_thread_gone_when_the_worker_no_longer_has_the_session_at_the_send() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::NoSuchSession));
            let step = pass(&rig, &run);
            assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE, None, None);
        }

        /// A send is one at a time per session (`send_once`'s rule): a forward whose try may have
        /// typed holds every other send, the reminder's included, and the pass writes nothing.
        #[test]
        fn is_not_sent_while_another_send_to_the_session_may_have_typed() {
            for begun in [false, true] {
                let (mut rig, run) = built();
                rig.step(&run, "send-intent forward-comment 77 1");
                if begun {
                    rig.step(&run, "result-line-reminding 1");
                }
                end_turn(&mut rig, 1, WORKING_MESSAGE);
                let before = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Running, "begun {begun}");
                assert!(sends(&rig).is_empty(), "begun {begun}");
                assert_eq!(rig.events(&run).len(), before, "begun {begun}");
                no_writes(&rig);
            }
        }

        /// The turn is recorded read before the reminder is recorded sent: a pass cut between
        /// the two reads the turn as read (it is not reminded twice), and a newer turn is the
        /// answer to the reminder, which the step then records. Cut the other way (reminded
        /// first) the same turn is read again as ended with no line and goes stuck at once,
        /// with the session never given the time to answer.
        #[test]
        fn cut_between_its_turn_read_and_its_reminded_step_neither_hangs_nor_sticks_at_once() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            rig.step(&run, "turn-read 1");
            // The turn is read: its text is not asked for again.
            show(&mut rig, SessionState::Idle, 1, 1);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(turn_reads(&rig), 0);
            assert!(sends(&rig).is_empty());
            assert_eq!(rig.events(&run).len(), before);
            // The session answers with a result: no hang.
            end_turn(&mut rig, 2, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(steps_after(&rig, &run, before).contains(&"result-line-reminded".to_owned()));
            // Or without one: stuck, once, with no second reminder.
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            rig.step(&run, "turn-read 1");
            end_turn(&mut rig, 2, "Still nothing.");
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-stuck",
                NO_RESULT_LINE,
                None,
                Some("Still nothing."),
            );
            assert!(sends(&rig).is_empty());
        }

        /// The worker found the session not idle at the send, so nothing was typed. The step
        /// that says the reminder was begun is already written, and the pass says nothing more.
        #[test]
        fn that_finds_the_session_not_idle_is_sent_again_when_the_turn_is_still_the_same() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
            no_writes(&rig);
            // The reminder is still owed: the next pass sends it under the same count.
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig), vec![reminder_sent(1), reminder_sent(1)]);
            assert_eq!(
                steps_after(&rig, &run, before),
                [
                    "result-line-reminding 1",
                    "turn-read 1",
                    "result-line-reminded"
                ]
            );
        }

        /// The runner's rule is kept: a newer turn answers a begun reminder, whichever message
        /// started it (a person typing into the session is as good as the reminder). A turn that
        /// ends with no line after a reminder that was refused as `NotIdle` is stuck with the
        /// run's own reason, which claims no reminder was typed, and nothing more is sent.
        #[test]
        fn that_finds_the_session_not_idle_and_a_newer_turn_with_no_line_is_stuck_with_the_runs_own_reason()
         {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            end_turn(&mut rig, 2, "Still nothing.");
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-stuck",
                NO_RESULT_LINE,
                None,
                Some("Still nothing."),
            );
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
        }

        /// A forward goes through `send_once` too: a reminder whose send failed after the
        /// worker may have typed it is pending, and the forward waits for it.
        #[test]
        fn that_may_have_typed_holds_back_a_forward_to_the_session() {
            use crate::factory::runs::ForwardPayload;
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "no answer".into(),
                prompts: Some(1),
            }));
            assert!(advance(&rig.ctx(), &run).is_err());
            let sent = sends(&rig).len();
            let events = rig.events(&run).len();
            let mut at = progress_from(
                &run,
                CauseStep::Forward,
                &rig.ctx().seen(&run).unwrap(),
                State::Building,
            );
            let payload = ActionPayload {
                forward: Some(ForwardPayload {
                    message: messages::Message {
                        line: "A comment.".into(),
                        body: None,
                    },
                    step: None,
                }),
                ..ActionPayload::default()
            };
            let error = apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[crate::factory::lifecycle::Action::ForwardComment {
                    comment_id: "77".into(),
                }],
                &Cause::new(CauseStep::Forward, "forward"),
                &payload,
            )
            .unwrap_err();
            assert!(
                matches!(&error, RunError::SendPending { key } if key == "result-line-reminder 1"),
                "{error}"
            );
            assert_eq!(sends(&rig).len(), sent);
            assert_eq!(rig.events(&run).len(), events);
        }

        /// A forward that is settled (typed, or refused with nothing typed) holds back nothing.
        #[test]
        fn is_not_held_back_by_a_settled_forward() {
            for settled in [
                "send-typed forward-comment 77",
                "send-refused forward-comment 77",
            ] {
                let (mut rig, run) = built();
                rig.step(&run, "send-intent forward-comment 77 1");
                rig.step(&run, settled);
                end_turn(&mut rig, 1, WORKING_MESSAGE);
                assert_eq!(pass(&rig, &run), BuildStep::Reminded, "{settled}");
                assert_eq!(sends(&rig), vec![reminder_sent(1)], "{settled}");
            }
        }

        /// The reminder is a keyed send like the rest: its own intent and typed lines.
        #[test]
        fn is_a_keyed_send_with_its_intent_and_its_typed_line() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(
                all_steps_after(&rig, &run, before),
                [
                    "result-line-reminding 1",
                    "send-intent result-line-reminder 1 1",
                    "send-typed result-line-reminder 1",
                    "turn-read 1",
                    "result-line-reminded"
                ]
            );
        }

        /// A reminder whose send may have typed (it failed) and that a newer turn answered is
        /// settled: a later send to the session is not refused for it.
        #[test]
        fn that_may_have_typed_and_was_answered_by_a_newer_turn_holds_back_nothing_after() {
            use crate::factory::runs::{ForwardPayload, SendPayload};
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "no answer".into(),
                prompts: Some(1),
            }));
            assert!(advance(&rig.ctx(), &run).is_err());
            end_turn(&mut rig, 2, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(
                rig.steps(&run)
                    .contains(&"send-typed result-line-reminder 1".to_owned())
            );
            assert!(!rig.ctx().seen(&run).unwrap().sends["result-line-reminder 1"].pending());
            // The gate sends its failure back, and a comment is forwarded: neither is refused.
            let sent = sends(&rig).len();
            let mut at = progress_from(
                &run,
                CauseStep::Gate,
                &rig.ctx().seen(&run).unwrap(),
                State::Building,
            );
            let payload = ActionPayload {
                send: Some(SendPayload {
                    message: messages::Message {
                        line: "The gate failed.".into(),
                        body: None,
                    },
                    attempt: 1,
                    run_ordinal: 1,
                }),
                forward: Some(ForwardPayload {
                    message: messages::Message {
                        line: "A comment.".into(),
                        body: None,
                    },
                    step: None,
                }),
                ..ActionPayload::default()
            };
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[crate::factory::lifecycle::Action::SendGateFailure { output: "x".into() }],
                &Cause::new(CauseStep::Gate, "gate-failed"),
                &payload,
            )
            .unwrap();
            assert_eq!(sends(&rig).len(), sent + 1);
            let mut at = progress_from(
                &run,
                CauseStep::Forward,
                &rig.ctx().seen(&run).unwrap(),
                State::Building,
            );
            apply_actions(
                &rig.ctx(),
                ISSUE,
                &mut at,
                &[crate::factory::lifecycle::Action::ForwardComment {
                    comment_id: "77".into(),
                }],
                &Cause::new(CauseStep::Forward, "forward"),
                &payload,
            )
            .unwrap();
            assert_eq!(sends(&rig).len(), sent + 2);
        }

        /// The count rose between the view and the send (a person typed): nothing was typed,
        /// the risen count is recorded, and the next pass sends under it.
        #[test]
        fn whose_first_try_finds_the_count_risen_is_sent_under_the_risen_count() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
            // Turn 1 is idle again: the reminder is still owed, under the risen count.
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig), vec![reminder_sent(1), reminder_sent(2)]);
        }

        /// Or the turn the person's prompt led to ends with a result: the begun reminder is
        /// answered, recorded, and no second send is made.
        #[test]
        fn whose_first_try_finds_the_count_risen_and_a_newer_turn_with_a_result_is_not_sent_again()
        {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            end_turn(&mut rig, 2, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(rig.steps(&run).contains(&"result-line-reminded".to_owned()));
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            // The refused try typed nothing: the key was never recorded typed.
            assert!(
                !all_steps_after(&rig, &run, 0)
                    .contains(&"send-typed result-line-reminder 1".to_owned())
            );
        }
    }

    mod session_api_error {
        use super::*;
        use crate::factory::ledger::list::holds_slot;

        const FAILED: &str = "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down (last error: rate_limit_error: ...) (reset after 12h28m52s)";

        fn failed_turn() -> TurnText {
            TurnText {
                message: FAILED.into(),
                question: None,
                api_error: Some("rate_limit".into()),
            }
        }

        fn public() -> String {
            messages::output_reason(messages::MODEL_REQUEST_FAILED, FAILED)
        }

        #[test]
        fn an_idle_session_whose_turn_ended_on_an_api_error_goes_stuck_at_once_with_no_reminder() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            rig.worker.on_turn(Ok(failed_turn()));
            let holding = |rig: &Rig| {
                rig.ctx()
                    .ledger
                    .runs(REPO)
                    .unwrap()
                    .iter()
                    .any(|info| info.id == run && holds_slot(info))
            };
            assert!(holding(&rig));
            let step = pass(&rig, &run);
            assert!(
                public().starts_with(&format!(
                    "{}: `API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down",
                    messages::MODEL_REQUEST_FAILED
                )),
                "{}",
                public()
            );
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &public(),
                None,
                Some(FAILED),
            );
            assert!(sends(&rig).is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("result-line-reminding"))
            );
            assert!(!holding(&rig));
        }

        #[test]
        fn a_failed_model_request_wins_over_a_result_line_in_the_same_turn() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            let message = format!("{FAILED}\nFACTORY-DONE: https://github.com/{REPO}/pull/12");
            rig.worker.on_turn(Ok(TurnText {
                message: message.clone(),
                question: None,
                api_error: Some("rate_limit".into()),
            }));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &messages::output_reason(messages::MODEL_REQUEST_FAILED, &message),
                None,
                Some(&message),
            );
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn the_answer_to_a_reminder_that_ended_on_an_api_error_says_so() {
            let (mut rig, run) = built();
            rig.step(&run, "result-line-reminding 1");
            rig.step(&run, "result-line-reminded");
            rig.step(&run, "turn-read 1");
            show(&mut rig, SessionState::Idle, 2, 2);
            rig.worker.on_turn(Ok(failed_turn()));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &public(),
                None,
                Some(FAILED),
            );
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_stuck_path_begun_on_an_api_error_quotes_the_turn_again_when_finished() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            rig.worker.on_turn(Ok(failed_turn()));
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
            rig.worker.on_turn(Ok(failed_turn()));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &public(),
                None,
                Some(FAILED),
            );
        }
    }

    mod server_error_retry {
        use super::*;
        use crate::factory::ledger::list::holds_slot;

        const CUT: &str =
            "API Error: The response stopped arriving. The response above may be incomplete.";
        const WORDS: &str = "The last turn was cut off by an API error, so its response may be incomplete. Carry on from where it stopped, and end with a result line.";
        const WAITS: [u64; 12] = [0, 1, 2, 5, 10, 20, 40, 60, 60, 60, 60, 60];

        fn failed_turn() -> TurnText {
            TurnText {
                message: CUT.into(),
                question: None,
                api_error: Some("server_error".into()),
            }
        }

        fn retry_sent(prompts: u64) -> Call {
            Call::Send {
                session: session(),
                message: messages::server_error_retry(),
                only_if_prompts: Some(prompts),
            }
        }

        fn holding(rig: &Rig, run: &RunId) -> bool {
            rig.ctx()
                .ledger
                .runs(REPO)
                .unwrap()
                .iter()
                .any(|info| &info.id == run && holds_slot(info))
        }

        fn read_failed(rig: &Rig, run: &RunId) -> BuildStep {
            rig.worker.on_turn(Ok(failed_turn()));
            advance(&rig.ctx(), run).unwrap()
        }

        fn fail(rig: &mut Rig, run: &RunId, n: u64) -> BuildStep {
            show(rig, SessionState::Idle, n, n);
            read_failed(rig, run)
        }

        fn retry_steps(rig: &Rig, run: &RunId) -> Vec<String> {
            rig.steps(run)
                .into_iter()
                .filter(|step| step.starts_with("server-error-retry "))
                .collect()
        }

        fn went_on(rig: &Rig, run: &RunId) {
            assert!(
                !rig.names(run)
                    .iter()
                    .any(|name| name == "stuck" || name == "finished"),
                "{:?}",
                rig.names(run)
            );
            assert!(rig.sim.comments().is_empty());
            assert!(holding(rig, run));
        }

        fn retried(rig: &mut Rig, run: &RunId, cell: &AtomicU64, t: &mut u64, k: u64) {
            clock_to(cell, *t);
            assert_eq!(fail(rig, run, k), BuildStep::Running);
            let wait = WAITS[usize::try_from(k - 1).unwrap()] * MINUTE;
            if wait > 0 {
                *t += wait;
                clock_to(cell, *t);
                assert_eq!(read_failed(rig, run), BuildStep::Running);
            }
            assert_eq!(
                sends(rig),
                (1..=k).map(retry_sent).collect::<Vec<_>>(),
                "retry {k}"
            );
        }

        #[test]
        fn an_idle_session_whose_turn_ended_on_a_server_error_is_asked_once_to_carry_on() {
            let (mut rig, run) = built();
            assert!(holding(&rig, &run));
            let before = rig.events(&run).len();
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
            let Call::Send { message, .. } = &sends(&rig)[0] else {
                unreachable!()
            };
            assert_eq!(message.line, WORDS);
            assert_eq!(message.body, None);
            assert_eq!(
                steps_after(&rig, &run, before),
                ["server-error-retry 1 of 12 turn 1", "turn-read 1"]
            );
            went_on(&rig, &run);
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
        }

        #[test]
        fn the_second_retry_in_a_row_waits_one_minute_from_the_line_that_recorded_its_failure() {
            let (mut rig, run, cell) = timed_built();
            clock_to(&cell, 0);
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            let failed = 7 * MINUTE;
            clock_to(&cell, failed);
            assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
            clock_to(&cell, failed + 59_000);
            assert_eq!(read_failed(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
            went_on(&rig, &run);
            clock_to(&cell, failed + 60_000);
            assert_eq!(read_failed(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1), retry_sent(2)]);
            assert_eq!(
                retry_steps(&rig, &run),
                [
                    "server-error-retry 1 of 12 turn 1",
                    "server-error-retry 2 of 12 turn 2"
                ]
            );
            went_on(&rig, &run);
        }

        #[test]
        fn a_context_built_again_mid_wait_sends_the_retry_once_at_its_time() {
            let (mut rig, run, cell) = timed_built();
            let mut t = 0;
            retried(&mut rig, &run, &cell, &mut t, 1);
            retried(&mut rig, &run, &cell, &mut t, 2);
            clock_to(&cell, t);
            assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
            assert_eq!(sends(&rig).len(), 2);
            for at in [t + 1, t + MINUTE, t + 2 * MINUTE - 1] {
                clock_to(&cell, at);
                let ctx = rig.ctx();
                rig.worker.on_turn(Ok(failed_turn()));
                assert_eq!(advance(&ctx, &run).unwrap(), BuildStep::Running);
                assert_eq!(sends(&rig).len(), 2);
            }
            clock_to(&cell, t + 2 * MINUTE);
            let ctx = rig.ctx();
            rig.worker.on_turn(Ok(failed_turn()));
            assert_eq!(advance(&ctx, &run).unwrap(), BuildStep::Running);
            clock_to(&cell, t + 3 * MINUTE);
            assert_eq!(advance(&rig.ctx(), &run).unwrap(), BuildStep::Running);
            assert_eq!(
                sends(&rig),
                vec![retry_sent(1), retry_sent(2), retry_sent(3)]
            );
            assert_eq!(retry_steps(&rig, &run).len(), 3);
        }

        #[test]
        fn a_send_cut_short_before_its_ledger_line_is_not_typed_twice() {
            for delivered in [false, true] {
                let (mut rig, run) = built();
                show(&mut rig, SessionState::Idle, 1, 1);
                rig.worker.on_turn(Ok(failed_turn()));
                rig.worker.on_send(Err(SendRefused::Failed {
                    reason: "no answer".into(),
                    prompts: Some(1),
                }));
                assert!(advance(&rig.ctx(), &run).is_err());
                rig.worker.on_send(if delivered {
                    Err(SendRefused::CountRose { now: 2 })
                } else {
                    Ok(1)
                });
                assert_eq!(read_failed(&rig, &run), BuildStep::Running);
                assert_eq!(
                    sends(&rig),
                    vec![retry_sent(1), retry_sent(1)],
                    "delivered {delivered}"
                );
                assert_eq!(
                    retry_steps(&rig, &run),
                    ["server-error-retry 1 of 12 turn 1"]
                );
                assert_eq!(rig.ctx().seen(&run).unwrap().turn_read, Some(1));
                went_on(&rig, &run);
            }
        }

        #[test]
        fn a_retry_typed_and_not_yet_read_is_not_sent_again() {
            let (mut rig, run) = built();
            rig.step(&run, "server-error-retry 1 of 12 turn 1");
            rig.step(&run, "send-intent server-error-retry 1 1");
            rig.step(&run, "send-typed server-error-retry 1");
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            assert!(sends(&rig).is_empty());
            assert_eq!(
                retry_steps(&rig, &run),
                ["server-error-retry 1 of 12 turn 1"]
            );
            assert_eq!(rig.ctx().seen(&run).unwrap().turn_read, Some(1));
            went_on(&rig, &run);
        }

        #[test]
        fn a_turn_with_no_api_error_ends_the_streak() {
            let (mut rig, run, cell) = timed_built();
            clock_to(&cell, 0);
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            end_turn(&mut rig, 2, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
            assert_eq!(
                sends(&rig),
                vec![retry_sent(1), reminder_sent(2), retry_sent(3)]
            );
            assert_eq!(
                retry_steps(&rig, &run),
                [
                    "server-error-retry 1 of 12 turn 1",
                    "server-error-retry 1 of 12 turn 3"
                ]
            );
            went_on(&rig, &run);
        }

        #[test]
        fn the_thirteenth_server_error_in_a_row_goes_stuck_after_twelve_retries() {
            let (mut rig, run, cell) = timed_built();
            let mut t = 0;
            for k in 1..=12 {
                retried(&mut rig, &run, &cell, &mut t, k);
                went_on(&rig, &run);
            }
            assert_eq!(t, (6 * 60 + 18) * MINUTE);
            clock_to(&cell, t);
            let step = fail(&mut rig, &run, 13);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &messages::output_reason(
                    "the build session's model request failed after 12 retries",
                    CUT,
                ),
                None,
                Some(CUT),
            );
            assert_eq!(sends(&rig), (1..=12).map(retry_sent).collect::<Vec<_>>());
            assert_eq!(
                retry_steps(&rig, &run),
                (1..=12)
                    .map(|k| format!("server-error-retry {k} of 12 turn {k}"))
                    .collect::<Vec<_>>()
            );
            assert!(!holding(&rig, &run));
        }

        #[test]
        fn another_kind_of_api_error_after_a_retry_still_goes_stuck_at_once() {
            let (mut rig, run) = built();
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            show(&mut rig, SessionState::Idle, 2, 2);
            rig.worker.on_turn(Ok(TurnText {
                message: CUT.into(),
                question: None,
                api_error: Some("unknown".into()),
            }));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-api-error",
                &messages::output_reason(messages::MODEL_REQUEST_FAILED, CUT),
                None,
                Some(CUT),
            );
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
        }

        #[test]
        fn the_waits_do_not_count_toward_the_time_limit() {
            let (mut rig, run, cell) = timed_built();
            rig.config.limits.minutes = 30;
            let mut t = 0;
            for k in 1..=7 {
                retried(&mut rig, &run, &cell, &mut t, k);
            }
            clock_to(&cell, t);
            assert_eq!(fail(&mut rig, &run, 8), BuildStep::Running);
            clock_to(&cell, t + 60 * MINUTE - 1);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            assert_eq!(read_failed(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig).len(), 7);
            t += 60 * MINUTE;
            clock_to(&cell, t);
            assert_eq!(read_failed(&rig, &run), BuildStep::Running);
            assert_eq!(sends(&rig).len(), 8);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, t + 30 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, t + 31 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn a_new_session_launched_mid_streak_starts_without_it() {
            let (mut rig, run) = built();
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
            rig.write(&run, launch(Some(BRANCH), None, Some("main")));
            end_turn(&mut rig, 2, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig), vec![retry_sent(1), reminder_sent(2)]);
            assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
            assert_eq!(
                sends(&rig),
                vec![retry_sent(1), reminder_sent(2), retry_sent(3)]
            );
            assert_eq!(
                retry_steps(&rig, &run),
                [
                    "server-error-retry 1 of 12 turn 1",
                    "server-error-retry 2 of 12 turn 2",
                    "server-error-retry 1 of 12 turn 3"
                ]
            );
            went_on(&rig, &run);
        }

        #[test]
        fn a_wait_ends_when_a_new_session_launches() {
            let (mut rig, run, cell) = timed_built();
            rig.config.limits.minutes = 30;
            clock_to(&cell, 0);
            assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
            assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
            assert_eq!(sends(&rig), vec![retry_sent(1)]);
            rig.write(&run, launch(Some(BRANCH), None, Some("main")));
            clock_to(&cell, 30 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, 31 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn a_retry_to_a_session_that_is_gone_goes_stuck_as_gone() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            rig.worker.on_turn(Ok(failed_turn()));
            rig.worker.on_send(Err(SendRefused::NoSuchSession));
            let step = advance(&rig.ctx(), &run).unwrap();
            assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE, None, None);
            assert!(!holding(&rig, &run));
        }

        #[test]
        fn a_retry_the_worker_refuses_goes_stuck_with_the_refusal_in_its_detail() {
            for refused in [SendRefused::SecretsUnreadable, SendRefused::BodyWithoutPath] {
                let (mut rig, run) = built();
                show(&mut rig, SessionState::Idle, 1, 1);
                rig.worker.on_turn(Ok(failed_turn()));
                rig.worker.on_turn(Ok(failed_turn()));
                let error = refused.to_string();
                rig.worker.on_send(Err(refused));
                let step = advance(&rig.ctx(), &run).unwrap();
                let reason = messages::output_reason(messages::MODEL_REQUEST_FAILED, CUT);
                let detail = format!("{reason}; Foundry refused the retry: {error}");
                assert_stuck(
                    &rig,
                    &run,
                    &step,
                    "session-api-error",
                    &reason,
                    Some(&detail),
                    Some(CUT),
                );
                assert!(!holding(&rig, &run), "{error}");
            }
        }
    }

    mod codex_builds;

    mod director {
        use super::*;
        use crate::factory::runs::recorded_decision;

        const FAILED: &str = "API Error: the model request failed";

        fn failed_turn(kind: &str) -> TurnText {
            TurnText {
                message: FAILED.into(),
                question: None,
                api_error: Some(kind.into()),
            }
        }

        fn recorded(rig: &Rig, run: &RunId, step: &BuildStep) -> (String, Option<String>) {
            assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
            let seen = rig.ctx().seen(run).unwrap();
            let decision = recorded_decision(run, &seen)
                .unwrap()
                .expect("a stuck-stop decision");
            (decision.code.as_str().to_owned(), decision.stop.api_error)
        }

        #[test]
        fn a_model_error_that_is_not_a_server_error_records_its_kind_on_the_stuck_stop() {
            for kind in ["rate_limit", "unknown"] {
                let (mut rig, run) = built();
                show(&mut rig, SessionState::Idle, 1, 1);
                rig.worker.on_turn(Ok(failed_turn(kind)));
                let step = pass(&rig, &run);
                assert_eq!(
                    recorded(&rig, &run, &step),
                    ("session-api-error".to_owned(), Some(kind.to_owned()))
                );
            }
        }

        #[test]
        fn a_server_error_after_the_retries_were_used_up_records_its_kind_on_the_stuck_stop() {
            let (mut rig, run) = built();
            rig.step(&run, "server-error-retry 12 of 12 turn 1");
            rig.step(&run, "turn-read 1");
            show(&mut rig, SessionState::Idle, 2, 2);
            rig.worker.on_turn(Ok(failed_turn("server_error")));
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                BuildStep::Stuck {
                    reason: format!(
                        "{}\n\n{}",
                        messages::output_reason(
                            &messages::model_request_failed_after_retries(),
                            FAILED
                        ),
                        messages::prepare_session_text(FAILED)
                    )
                }
            );
            assert_eq!(
                recorded(&rig, &run, &step),
                (
                    "session-api-error".to_owned(),
                    Some("server_error".to_owned())
                )
            );
        }

        #[test]
        fn a_server_error_whose_retry_send_was_refused_records_its_kind_on_the_stuck_stop() {
            for refused in [SendRefused::SecretsUnreadable, SendRefused::BodyWithoutPath] {
                let (mut rig, run) = built();
                show(&mut rig, SessionState::Idle, 1, 1);
                rig.worker.on_turn(Ok(failed_turn("server_error")));
                rig.worker.on_turn(Ok(failed_turn("server_error")));
                rig.worker.on_send(Err(refused));
                let step = advance(&rig.ctx(), &run).unwrap();
                assert_eq!(
                    recorded(&rig, &run, &step),
                    (
                        "session-api-error".to_owned(),
                        Some("server_error".to_owned())
                    )
                );
            }
        }

        #[test]
        fn a_stop_that_is_not_a_model_error_records_no_kind() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, "I could not do it\nFACTORY-STOP: stuck");
            let step = pass(&rig, &run);
            assert_eq!(
                recorded(&rig, &run, &step),
                ("session-stuck".to_owned(), None)
            );
        }
    }

    // ----- the runner's `timeLimit` -----

    /// The run's own clock: the ledger stamps each line with what the returned cell holds, so a
    /// test says when a line was written, in milliseconds after [`T0`]. [`clock_to`] moves the
    /// same cell, and [`limit`] reads "now" from it.
    fn timed() -> (Rig, Arc<AtomicU64>) {
        let mut rig = Rig::new();
        let (dir, store) = crate::factory::ledger::testing::open_store();
        let cell = Arc::new(AtomicU64::new(T0));
        let wall = cell.clone();
        rig.ledger = crate::factory::ledger::testing::ledger(
            &store,
            foundry_proto::ids::MachineId(uuid::Uuid::from_u128(0x1)),
            1,
            Arc::new(move || wall.load(Ordering::SeqCst)),
        );
        rig._dir = dir;
        (rig, cell)
    }

    /// The next lines are stamped `ms` after [`T0`].
    fn stamp(cell: &AtomicU64, ms: u64) {
        cell.store(T0 + ms, Ordering::SeqCst);
    }

    /// The wall clock reads `ms` after [`T0`]: the ledger's stamps and the "now" of [`limit`].
    /// It may step back. The context's sleep-counting clock is not touched.
    fn clock_to(cell: &AtomicU64, ms: u64) {
        cell.store(T0 + ms, Ordering::SeqCst);
    }

    fn try_limit(rig: &Rig, run: &RunId, cell: &AtomicU64) -> Result<LimitStep, RunError> {
        time_limit_at(&rig.ctx(), run, cell.load(Ordering::SeqCst), &[])
    }

    /// A run building since [`T0`], with its pull request #12 an open draft and its session
    /// started.
    fn timed_built() -> (Rig, RunId, Arc<AtomicU64>) {
        let (rig, cell) = timed();
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_pull(12, draft_on(BRANCH));
        start_the_session(&rig);
        (rig, run, cell)
    }

    fn limit(rig: &Rig, run: &RunId, cell: &AtomicU64) -> LimitStep {
        try_limit(rig, run, cell).unwrap()
    }

    fn stopped(reason: &str) -> LimitStep {
        LimitStep::Stopped {
            reason: reason.into(),
        }
    }

    mod machine_wait {
        use super::*;

        fn waits(steps: &[(u64, &str)], now: u64) -> Vec<(u64, u64)> {
            let (rig, cell) = timed();
            let run = run_id(1);
            building(&rig, &run);
            for (at, step) in steps {
                stamp(&cell, at * MINUTE);
                rig.step(&run, step);
            }
            machine_waits(&rig.events(&run), T0 + now * MINUTE)
                .into_iter()
                .map(|(from, to)| ((from - T0) / MINUTE, (to - T0) / MINUTE))
                .collect()
        }

        #[test]
        fn a_wait_runs_until_the_run_does_something_else() {
            assert_eq!(waits(&[], 9), vec![]);
            assert_eq!(waits(&[(2, "machine-waiting")], 9), vec![(2, 9)]);
            assert_eq!(
                waits(
                    &[
                        (2, "machine-waiting"),
                        (5, "resume-requested 1 fac/8-1-r1"),
                        (7, "machine-waiting"),
                    ],
                    9
                ),
                vec![(2, 5), (7, 9)]
            );
        }

        #[test]
        fn a_wait_that_is_over_excuses_no_more_time_until_the_next_one() {
            assert_eq!(
                waits(
                    &[
                        (2, "machine-waiting"),
                        (4, "machine-wait-over"),
                        (6, "machine-waiting"),
                    ],
                    9
                ),
                vec![(2, 4), (6, 9)]
            );
            assert_eq!(
                waits(&[(2, "machine-waiting"), (4, "machine-wait-over")], 9),
                vec![(2, 4)]
            );
        }

        #[test]
        fn a_wait_for_a_machine_that_has_not_heard_from_the_coordinator_excuses_its_time() {
            let (rig, run, cell) = timed_built();
            let minutes = rig.config.limits.minutes;
            stamp(&cell, MINUTE);
            let refused = placing::Refused {
                unheard: true,
                ..placing::Refused::default()
            };
            for _ in 0..2 {
                note_machine_wait(&rig.ctx(), &run, CauseStep::Advance, &refused).unwrap();
            }
            clock_to(&cell, 50 * 60 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            let other = placing::Refused::default();
            note_machine_wait(&rig.ctx(), &run, CauseStep::Advance, &other).unwrap();
            assert_eq!(times_over(&rig, &run), 1);
            clock_to(&cell, (50 * 60 + minutes) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn the_minutes_after_a_wait_still_count() {
            let (rig, run, cell) = timed_built();
            let minutes = rig.config.limits.minutes;
            stamp(&cell, MINUTE);
            rig.step(&run, "machine-waiting");
            clock_to(&cell, 50 * 60 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            rig.step(&run, "resume-requested 1 fac/8-1-r1");
            clock_to(&cell, (50 * 60 + minutes - 2) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, (50 * 60 + minutes) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        fn a_gate_waits_for_a_machine() -> (Rig, RunId, Arc<AtomicU64>) {
            let (rig, run, cell) = timed_built();
            rig.step(&run, "turn-read 1");
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
            );
            stamp(&cell, MINUTE);
            rig.step(&run, "machine-waiting");
            (rig, run, cell)
        }

        fn times_over(rig: &Rig, run: &RunId) -> usize {
            rig.events(run)
                .iter()
                .filter(|event| event.data["step"] == "machine-wait-over")
                .count()
        }

        fn followed(rig: &Rig, run: &RunId) -> BuildStep {
            advance(&rig.ctx(), run).unwrap()
        }

        #[test]
        fn a_session_back_at_work_while_its_gate_waits_brings_the_time_limit_back() {
            for (state, prompts) in [
                (SessionState::Working, 2),
                (SessionState::Starting, 2),
                (SessionState::Stuck, 2),
                (SessionState::Unreachable, 2),
            ] {
                let (mut rig, run, cell) = a_gate_waits_for_a_machine();
                let minutes = rig.config.limits.minutes;
                clock_to(&cell, 50 * 60 * MINUTE);
                show(&mut rig, state, 1, prompts);
                for _ in 0..2 {
                    assert_eq!(followed(&rig, &run), BuildStep::Running, "{state:?}");
                    assert_eq!(times_over(&rig, &run), 1, "{state:?}");
                }
                clock_to(&cell, (50 * 60 + minutes - 2) * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
                clock_to(&cell, (50 * 60 + minutes) * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{state:?}");
            }
        }

        #[test]
        fn a_session_at_rest_leaves_its_gate_waiting() {
            for state in [SessionState::Idle, SessionState::Unreachable] {
                let (mut rig, run, cell) = a_gate_waits_for_a_machine();
                clock_to(&cell, 50 * 60 * MINUTE);
                show(&mut rig, state, 1, 1);
                assert!(
                    matches!(followed(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
                    "{state:?}"
                );
                assert_eq!(times_over(&rig, &run), 0, "{state:?}");
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
            }
        }
    }

    mod gate_queued_time_limit {
        use super::*;
        use crate::factory::ledger::steps::{QueuedKind, Step};

        const KINDS: [QueuedKind; 3] = [QueuedKind::Gate, QueuedKind::Review, QueuedKind::Council];
        const WORKED: u64 = 10;

        fn queued(kind: QueuedKind) -> (Rig, RunId, Arc<AtomicU64>) {
            let (rig, run, cell) = timed_built();
            rig.step(&run, "turn-read 1");
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: "https://github.com/rawphp/softfac/pull/12".into(),
                },
            );
            stamp(&cell, WORKED * MINUTE);
            let ms = T0 + WORKED * MINUTE;
            let step = Step::GateQueued {
                attempt: 1,
                kind,
                ms,
            };
            rig.step(&run, &step.to_string());
            (rig, run, cell)
        }

        fn times_over(rig: &Rig, run: &RunId) -> usize {
            rig.events(run)
                .iter()
                .filter(|event| event.data["step"] == "machine-wait-over")
                .count()
        }

        #[test]
        fn a_run_that_waits_for_a_gate_slot_is_not_stuck() {
            for kind in KINDS {
                let (rig, run, cell) = queued(kind);
                let minutes = rig.config.limits.minutes;
                clock_to(&cell, 10 * minutes * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{kind:?}");
                let seen = rig.ctx().seen(&run).unwrap();
                assert_eq!(seen.state, Some(State::Building), "{kind:?}");
                assert!(
                    seen.stuck.is_none() && seen.stuck_stop.is_none(),
                    "{kind:?}"
                );
            }
        }

        #[test]
        fn a_gate_sent_back_after_the_queue_counts_on_from_the_time_worked_before_it() {
            let (rig, run, cell) = queued(QueuedKind::Gate);
            let minutes = rig.config.limits.minutes;
            let back = 10 * minutes;
            stamp(&cell, back * MINUTE);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            clock_to(&cell, (back + minutes - WORKED - 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, (back + minutes - WORKED + 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn a_session_back_at_work_in_the_queue_brings_the_time_limit_back() {
            for machine_wait in [false, true] {
                for state in [
                    SessionState::Working,
                    SessionState::Starting,
                    SessionState::Stuck,
                    SessionState::Unreachable,
                ] {
                    let at = format!("{state:?}, machine wait {machine_wait}");
                    let (mut rig, run, cell) = queued(QueuedKind::Gate);
                    let minutes = rig.config.limits.minutes;
                    if machine_wait {
                        rig.step(&run, "machine-waiting");
                    }
                    let back = 10 * minutes;
                    clock_to(&cell, back * MINUTE);
                    show(&mut rig, state, 1, 2);
                    for _ in 0..2 {
                        let step = advance(&rig.ctx(), &run).unwrap();
                        assert_eq!(step, BuildStep::Running, "{at}");
                        assert_eq!(times_over(&rig, &run), 1, "{at}");
                    }
                    clock_to(&cell, (back + minutes - WORKED - 1) * MINUTE);
                    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{at}");
                    clock_to(&cell, (back + minutes - WORKED + 1) * MINUTE);
                    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{at}");
                }
            }
        }

        #[test]
        fn a_session_that_ended_in_the_queue_brings_the_time_limit_back() {
            for state in [
                None,
                Some(SessionState::Failed),
                Some(SessionState::Finished),
            ] {
                let (mut rig, run, cell) = queued(QueuedKind::Gate);
                let minutes = rig.config.limits.minutes;
                let ended = 10 * minutes;
                clock_to(&cell, ended * MINUTE);
                match state {
                    None => rig.view = StoreView::builder().online(rig.machine).build(),
                    Some(state) => {
                        show(&mut rig, state, 2, 2);
                        say(&rig, "I stopped halfway.");
                        say(&rig, "I stopped halfway.");
                    }
                }
                for _ in 0..2 {
                    let step = advance(&rig.ctx(), &run).unwrap();
                    assert_eq!(step, BuildStep::Interrupted, "{state:?}");
                    assert_eq!(times_over(&rig, &run), 1, "{state:?}");
                }
                clock_to(&cell, (ended + minutes - WORKED - 1) * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
                clock_to(&cell, (ended + minutes - WORKED + 1) * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{state:?}");
            }
        }

        #[test]
        fn a_session_that_ended_after_it_came_back_ends_a_newer_wait_for_a_machine() {
            let (mut rig, run, cell) = queued(QueuedKind::Gate);
            let minutes = rig.config.limits.minutes;
            let back = 10 * minutes;
            clock_to(&cell, back * MINUTE);
            show(&mut rig, SessionState::Working, 1, 2);
            assert_eq!(advance(&rig.ctx(), &run).unwrap(), BuildStep::Running);
            rig.step(&run, "machine-waiting");
            clock_to(&cell, (back + 2) * MINUTE);
            rig.view = StoreView::builder().online(rig.machine).build();
            for _ in 0..2 {
                let step = advance(&rig.ctx(), &run).unwrap();
                assert_eq!(step, BuildStep::Interrupted);
                assert_eq!(times_over(&rig, &run), 2);
            }
            clock_to(&cell, (back + 2 + minutes - WORKED - 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, (back + 2 + minutes - WORKED + 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn a_session_that_ended_with_its_turn_read_leaves_the_time_limit_held() {
            for state in [SessionState::Failed, SessionState::Finished] {
                let (mut rig, run, cell) = queued(QueuedKind::Gate);
                clock_to(&cell, 10 * rig.config.limits.minutes * MINUTE);
                show(&mut rig, state, 1, 1);
                let step = advance(&rig.ctx(), &run).unwrap();
                assert!(
                    matches!(step, BuildStep::ReadyForGate { pr: 12, .. }),
                    "{state:?}"
                );
                assert_eq!(times_over(&rig, &run), 0, "{state:?}");
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
            }
        }

        #[test]
        fn a_session_at_rest_in_the_queue_leaves_the_time_limit_held() {
            for state in [SessionState::Idle, SessionState::Unreachable] {
                let (mut rig, run, cell) = queued(QueuedKind::Gate);
                clock_to(&cell, 10 * rig.config.limits.minutes * MINUTE);
                show(&mut rig, state, 1, 1);
                let step = advance(&rig.ctx(), &run).unwrap();
                assert!(
                    matches!(step, BuildStep::ReadyForGate { pr: 12, .. }),
                    "{state:?}"
                );
                assert_eq!(times_over(&rig, &run), 0, "{state:?}");
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
            }
        }
    }

    mod sandbox_wait {
        use super::*;

        const WAIT_MS: u64 = 15 * MINUTE;

        fn waits(steps: &[(u64, &str)], now: u64) -> Vec<(u64, u64)> {
            let (rig, cell) = timed();
            let run = run_id(1);
            building(&rig, &run);
            for (at, step) in steps {
                stamp(&cell, at * MINUTE);
                rig.step(&run, step);
            }
            sandbox_waits(&rig.events(&run), T0 + now * MINUTE)
                .into_iter()
                .map(|(from, to)| ((from - T0) / MINUTE, (to - T0) / MINUTE))
                .collect()
        }

        #[test]
        fn a_wait_runs_from_the_first_refusal_to_now_and_a_new_try_does_not_end_it() {
            assert_eq!(waits(&[], 9), vec![]);
            assert_eq!(waits(&[(2, "sandbox-waiting")], 9), vec![(2, 9)]);
            for again in [
                "launch-ending-sessions",
                "resume-ending-sessions 1",
                "feedback-ending-sessions 1",
                "sandbox-waiting",
            ] {
                assert_eq!(
                    waits(&[(2, "sandbox-waiting"), (4, again)], 9),
                    vec![(2, 9)],
                    "{again}"
                );
            }
        }

        #[test]
        fn a_wait_is_never_longer_than_the_time_a_start_is_tried_for() {
            assert_eq!(waits(&[(2, "sandbox-waiting")], 17), vec![(2, 17)]);
            assert_eq!(waits(&[(2, "sandbox-waiting")], 60), vec![(2, 17)]);
            assert_eq!(
                waits(
                    &[
                        (2, "sandbox-waiting"),
                        (40, "resume-requested 1 fac/8-1-r1")
                    ],
                    60
                ),
                vec![(2, 17)]
            );
        }

        #[test]
        fn a_new_workspace_ends_a_wait_and_a_later_refusal_opens_another() {
            for step in [
                "workspace-requested o-r-8-1",
                "workspace-created 00000000-0000-0000-0000-000000000b11",
                "resume-archiving 2 00000000-0000-0000-0000-000000000b11",
                "resume-requested 2 fac/8-1-r2",
                "resume-workspace 2 00000000-0000-0000-0000-000000000b11",
                "feedback-requested 1 fac/8-1-f1",
            ] {
                assert_eq!(
                    waits(
                        &[(2, "sandbox-waiting"), (5, step), (7, "sandbox-waiting")],
                        9
                    ),
                    vec![(2, 5), (7, 9)],
                    "{step}"
                );
            }
        }

        #[test]
        fn a_launched_session_ends_a_wait() {
            let (rig, cell) = timed();
            let run = run_id(1);
            rig.step(&run, "sandbox-waiting");
            stamp(&cell, 3 * MINUTE);
            building(&rig, &run);
            assert_eq!(
                sandbox_waits(&rig.events(&run), T0 + 9 * MINUTE),
                vec![(T0, T0 + 3 * MINUTE)]
            );
        }

        #[test]
        fn the_time_a_start_waited_for_the_sandbox_does_not_count_toward_the_limit() {
            let (rig, run, cell) = timed_built();
            stamp(&cell, MINUTE);
            rig.step(&run, "resume-sending 1");
            rig.step(&run, "sandbox-waiting");
            clock_to(&cell, LIMIT_MS + WAIT_MS);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, LIMIT_MS + WAIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }
    }

    mod the_live_location {
        use super::*;

        const RESUME_WS: &str = "00000000-0000-0000-0000-000000000b11";

        fn resume_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xb11))
        }

        fn stopped_while_a_resume_is_set_up(steps: &[String]) -> Rig {
            let (rig, run, cell) = timed_built();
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
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            rig
        }

        fn kept(rig: &Rig) -> Vec<crate::factory::worker::HostCall> {
            rig.worker
                .host_calls()
                .into_iter()
                .map(|(_, call)| call)
                .collect()
        }

        fn kept_one(workspace: WorkspaceId) -> Vec<crate::factory::worker::HostCall> {
            vec![crate::factory::worker::HostCall::Keep { workspace }]
        }

        fn stuck_comment(rig: &Rig) -> String {
            rig.sim
                .comments()
                .into_iter()
                .find(|body| body.contains("could not finish this issue"))
                .expect("a stuck comment")
        }

        #[test]
        fn the_time_limit_before_a_resumes_start_ends_nothing_and_keeps_the_resumes_workspace() {
            let rig = stopped_while_a_resume_is_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
            ]);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(kept(&rig), kept_one(resume_ws()));
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Machine:"), "{comment}");
        }

        #[test]
        fn the_time_limit_after_a_resumes_start_was_sent_ends_the_resumes_sessions() {
            let rig = stopped_while_a_resume_is_set_up(&[
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".into(),
            ]);
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: resume_ws()
                }]
            );
            assert_eq!(kept(&rig), kept_one(resume_ws()));
        }

        #[test]
        fn the_time_limit_before_a_resume_has_a_workspace_ends_and_keeps_the_builds() {
            let rig = stopped_while_a_resume_is_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
            assert_eq!(calls(&rig), vec![ended_workspace()]);
            assert_eq!(kept(&rig), kept_one(workspace()));
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Machine:"), "{comment}");
        }

        const ROUND_WS: &str = "00000000-0000-0000-0000-000000000f11";

        fn round_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xf11))
        }

        fn stopped_while_a_round_is_set_up(steps: &[String]) -> Rig {
            let (rig, run, cell) = timed_built();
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
                message: "Please rename it.".into(),
            };
            rig.write(&run, decision.clone());
            rig.moved(&run, State::PrOpen, State::Building);
            rig.write(&run, decision);
            for step in steps {
                rig.step(&run, step);
            }
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            rig
        }

        #[test]
        fn the_time_limit_before_a_round_has_a_workspace_ends_and_keeps_nothing() {
            let rig = stopped_while_a_round_is_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(kept(&rig), vec![]);
        }

        #[test]
        fn the_time_limit_once_a_round_has_a_workspace_ends_and_keeps_the_rounds() {
            let rig = stopped_while_a_round_is_set_up(&[
                "feedback-requested 1 fac/8-1-f1".into(),
                format!("feedback-workspace 1 {ROUND_WS}"),
            ]);
            assert_eq!(
                calls(&rig),
                vec![Call::EndSessions {
                    workspace: round_ws()
                }]
            );
            assert_eq!(kept(&rig), kept_one(round_ws()));
        }
    }

    mod building_recovery_gaps {
        use super::*;
        use crate::factory::runs::progress::UNREACHABLE_FOR;
        use crate::factory::worker::Lost;

        fn gone_for(span: std::time::Duration) -> StoreView {
            StoreView::builder()
                .unreachable(machine(), span)
                .workspace(workspace_record(machine(), workspace(), BRANCH))
                .session(session_record(
                    machine(),
                    session(),
                    workspace(),
                    SessionState::Unreachable,
                ))
                .build()
        }

        fn gone() -> StoreView {
            gone_for(UNREACHABLE_FOR)
        }

        fn shown_live() -> StoreView {
            StoreView::builder()
                .online(machine())
                .workspace(workspace_record(machine(), workspace(), BRANCH))
                .session(session_record(
                    machine(),
                    session(),
                    workspace(),
                    SessionState::Idle,
                ))
                .build()
        }

        fn launch_sent_unrecorded() -> (Rig, RunId, Arc<AtomicU64>) {
            let (rig, cell) = timed();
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
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "approval-rechecked");
            rig.step(&run, "launch-sending");
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            (rig, run, cell)
        }

        #[test]
        fn a_launch_sent_and_not_recorded_is_stopped_at_the_time_limit_and_its_sessions_ended() {
            let (rig, run, cell) = launch_sent_unrecorded();
            clock_to(&cell, 10 * LIMIT_MS);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Stopped { .. }
            ));
            assert!(calls(&rig).contains(&ended_workspace()));
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_launch_sent_and_not_recorded_within_the_time_limit_is_left_running() {
            let (rig, run, cell) = launch_sent_unrecorded();
            clock_to(&cell, LIMIT_MS / 2);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            assert_eq!(calls(&rig), vec![]);
        }

        #[test]
        fn the_time_limit_on_a_machine_gone_past_the_wait_ends_no_session_and_finishes() {
            let (mut rig, run, cell) = timed_built();
            rig.view = gone();
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(calls(&rig), vec![]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn the_time_limit_on_a_machine_away_less_than_the_wait_still_ends_the_session() {
            let (mut rig, run, cell) = timed_built();
            rig.view = gone_for(UNREACHABLE_FOR - std::time::Duration::from_secs(1));
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(calls(&rig), vec![ended_workspace()]);
        }

        #[test]
        fn a_run_abandoned_on_a_machine_gone_past_the_wait_ends_no_session_and_finishes() {
            let (mut rig, run) = built();
            rig.view = gone();
            let seen = rig.ctx().seen(&run).unwrap();
            abandon(&rig.ctx(), &run, &seen, CauseStep::Advance).unwrap();
            assert_eq!(calls(&rig), vec![]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_run_ended_by_its_own_merge_on_a_machine_gone_past_the_wait_ends_no_session() {
            let (mut rig, run) = built();
            rig.view = gone();
            let seen = rig.ctx().seen(&run).unwrap();
            let pull = crate::factory::github::PullRequest {
                number: 12,
                is_draft: false,
                open: false,
                merged: true,
                head_ref: BRANCH.into(),
                cross_repository: false,
                base_ref: "main".into(),
                head_sha: SHA.into(),
                mergeable: crate::factory::github::Mergeable::Mergeable,
                merge_state: crate::factory::github::MergeState::Clean,
                created_at: "2026-12-01T00:00:00Z".into(),
            };
            end_own_merge(&rig.ctx(), &run, &seen, CauseStep::Advance, &pull).unwrap();
            assert_eq!(calls(&rig), vec![]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn needs_info_on_a_machine_gone_past_the_wait_ends_and_archives_nothing_and_finishes() {
            let (mut rig, run) = built();
            rig.view = gone();
            let seen = rig.ctx().seen(&run).unwrap();
            let at = progress_from(&run, CauseStep::Advance, &seen, State::Building);
            end_needs_info(&rig.ctx(), &at).unwrap();
            assert_eq!(calls(&rig), vec![]);
            assert!(rig.finished(&run));
        }

        fn triage_past_the_limit(
            labels: &[&str],
            assignees: &[&str],
        ) -> (Rig, RunId, Arc<AtomicU64>) {
            let (mut rig, cell) = timed();
            let run = in_triage(&mut rig, labels, assignees);
            clock_to(&cell, LIMIT_MS + 1);
            (rig, run, cell)
        }

        fn in_triage(rig: &mut Rig, labels: &[&str], assignees: &[&str]) -> RunId {
            let run = run_id(1);
            started_with(rig, &run, launch(Some(BRANCH), None, Some("main")));
            start_the_session(rig);
            rig.view = shown_live();
            rig.sim.set_labels(labels);
            rig.sim.set_assignees(assignees);
            run
        }

        fn wound_up_with_nothing_written(rig: &Rig, run: &RunId, cell: &AtomicU64) {
            assert_eq!(limit(rig, run, cell), LimitStep::Abandoned);
            no_writes(rig);
            wound_up_leaving_the_issue(rig, run);
        }

        fn wound_up_with_only_its_own_assignment_taken_off(
            rig: &Rig,
            run: &RunId,
            cell: &AtomicU64,
        ) {
            assert_eq!(limit(rig, run, cell), LimitStep::Abandoned);
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("--remove-assignee {LOGIN}")),
                "{writes:?}"
            );
            assert!(!rig.sim.assignees().iter().any(|login| login == LOGIN));
            wound_up_leaving_the_issue(rig, run);
        }

        fn wound_up_leaving_the_issue(rig: &Rig, run: &RunId) {
            assert!(rig.sim.comments().is_empty());
            assert_eq!(calls(rig), vec![ended_workspace(), archived()]);
            assert!(rig.finished(run));
            assert!(!rig.names(run).contains(&"stuck".to_string()));
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_lost_its_claim_label_is_wound_up() {
            for labels in [&[][..], &["factory:proposed"][..], &["factory:stuck"][..]] {
                let (rig, run, cell) = triage_past_the_limit(labels, &[LOGIN]);
                wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
                assert_eq!(rig.sim.labels(), labels);
            }
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_was_given_to_someone_else_is_wound_up() {
            let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &["someone"]);
            wound_up_with_nothing_written(&rig, &run, &cell);
            assert_eq!(rig.sim.labels(), ["factory:triage"]);
            let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[LOGIN, "someone"]);
            wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
            assert_eq!(rig.sim.assignees(), vec!["someone"]);
            assert_eq!(rig.sim.labels(), ["factory:triage"]);
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_lost_its_label_on_a_gone_machine_ends_nothing() {
            let (mut rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
            rig.view = gone();
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("--remove-assignee {LOGIN}")),
                "{writes:?}"
            );
            assert_eq!(calls(&rig), vec![]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_triage_run_past_the_limit_that_still_holds_its_claim_goes_stuck() {
            let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[LOGIN]);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_cannot_be_read_still_goes_stuck() {
            let (rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
            rig.sim
                .fail("number,title,body,labels,assignees", usize::MAX);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert!(rig.finished(&run));
            assert!(rig.names(&run).contains(&"stuck".to_string()));
        }

        #[test]
        fn a_lost_lease_stops_a_triage_run_past_the_limit_whose_issue_cannot_be_read() {
            let (mut rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
            rig.sim
                .fail("number,title,body,labels,assignees", usize::MAX);
            let before = rig.names(&run);
            rig.guard = Box::new(Lost);
            assert!(matches!(
                try_limit(&rig, &run, &cell),
                Err(RunError::LeaseLost(_))
            ));
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.names(&run), before);
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_a_person_closed_is_abandoned_not_wound_up() {
            for labels in [&[][..], &["factory:triage"][..]] {
                let (mut rig, run, cell) = triage_past_the_limit(labels, &[LOGIN, "someone"]);
                rig.sim.set_closed(true);
                rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned, "{labels:?}");
                no_writes(&rig);
                assert!(rig.finished(&run));
                let reason = last_event(&rig, &run)
                    .cause
                    .and_then(|cause| cause.get("reason").cloned());
                assert!(
                    !matches!(
                        reason.as_ref().and_then(|r| r.as_str()),
                        Some("label-removed" | "assignee-changed")
                    ),
                    "{labels:?} {reason:?}"
                );
            }
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_claim_label_sits_beside_another_goes_stuck() {
            for labels in [
                &["factory:triage", "factory:proposed"][..],
                &["factory:triage", "factory:building"][..],
            ] {
                let (rig, run, cell) = triage_past_the_limit(labels, &[LOGIN]);
                assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{labels:?}");
                assert!(rig.names(&run).contains(&"stuck".to_string()), "{labels:?}");
            }
        }

        #[test]
        fn a_reported_pull_request_resumed_and_unread_is_not_handed_to_the_gate() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.step(&run, "turn-read 1");
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            rig.step(&run, "interruption-sent 1");
            rig.step(&run, "result-line-reminding 2");
            rig.step(&run, "turn-read 2");
            show(&mut rig, SessionState::Idle, 2, 2);
            let before = rig.events(&run).len();
            let step = pass(&rig, &run);
            assert_eq!(step, BuildStep::Running);
            assert_eq!(rig.events(&run).len(), before);
        }

        #[test]
        fn a_passed_run_whose_owed_send_left_the_session_waiting_is_not_handed_to_the_gate() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.step(&run, "turn-read 1");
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
            rig.step(&run, "gate-sending 1 1");
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.pass.is_some() && seen.owed_send().is_some());
            show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
            say(&rig, "Which one?");
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Stuck {
                    reason: SESSION_WAITING.into()
                }
            );
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_passed_run_whose_owed_send_finds_the_session_not_waiting_is_still_the_gates() {
            for state in [Some(SessionState::Idle), Some(SessionState::Working), None] {
                let (mut rig, run) = built();
                rig.write(
                    &run,
                    Event::PrOpened {
                        pr: 12,
                        url: URL12.into(),
                    },
                );
                rig.step(&run, "turn-read 1");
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
                rig.step(&run, "gate-sending 1 1");
                let seen = rig.ctx().seen(&run).unwrap();
                assert!(seen.pass.is_some() && seen.owed_send().is_some());
                match state {
                    Some(state) => show_with(&mut rig, state, 1, 1, false),
                    None => rig.view = StoreView::builder().online(rig.machine).build(),
                }
                let before = rig.events(&run);
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate {
                        pr: 12,
                        url: URL12.into()
                    },
                    "{state:?}"
                );
                assert_eq!(rig.events(&run), before, "{state:?}");
                no_writes(&rig);
            }
        }

        #[test]
        fn a_passed_run_with_no_owed_send_is_still_the_gates_while_the_session_waits() {
            let (mut rig, run) = built();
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
                    duration_ms: 5,
                },
            );
            rig.step(&run, &format!("gate-passed {SHA} 1"));
            show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_was_put_back_to_ready_is_wound_up() {
            let (rig, run, cell) = triage_past_the_limit(&["factory:ready"], &[]);
            wound_up_with_nothing_written(&rig, &run, &cell);
            assert_eq!(rig.sim.labels(), ["factory:ready"]);
        }

        #[test]
        fn a_triage_run_past_the_limit_put_back_to_ready_still_assigned_to_the_factory_is_unassigned()
         {
            let (rig, run, cell) = triage_past_the_limit(&["factory:ready"], &[LOGIN]);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("--remove-assignee {LOGIN}")),
                "{writes:?}"
            );
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(rig.sim.labels(), ["factory:ready"]);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_triage_run_past_the_limit_whose_issue_moved_to_building_goes_stuck() {
            let (rig, run, cell) = triage_past_the_limit(&["factory:building"], &[LOGIN]);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        #[test]
        fn a_triage_run_past_the_limit_with_its_claim_label_and_no_assignee_goes_stuck() {
            let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[]);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        #[test]
        fn a_triage_run_past_the_limit_assigned_to_two_logins_of_the_project_goes_stuck() {
            let (mut rig, run, cell) =
                triage_past_the_limit(&["factory:triage"], &[LOGIN, "second"]);
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        fn claimed_past_the_limit(labels: &[&str]) -> (Rig, RunId, Arc<AtomicU64>) {
            let (mut rig, cell) = timed();
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(
                &run,
                Event::Claimed {
                    machine: machine().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.step(&run, &format!("workspace-created {WORKSPACE}"));
            rig.step(&run, "launch-sending");
            rig.view = shown_live();
            rig.sim.set_labels(labels);
            rig.sim.set_assignees(&[LOGIN]);
            clock_to(&cell, 10 * LIMIT_MS);
            (rig, run, cell)
        }

        #[test]
        fn a_run_with_no_state_past_the_limit_whose_issue_lost_its_claim_label_is_wound_up() {
            let (rig, run, cell) = claimed_past_the_limit(&[]);
            assert_eq!(rig.ctx().seen(&run).unwrap().state, None);
            wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
        }

        #[test]
        fn a_run_with_no_state_past_the_limit_whose_issue_is_at_ready_is_wound_up_and_stays_ready()
        {
            let (rig, run, cell) = claimed_past_the_limit(&["factory:ready"]);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 1, "{writes:?}");
            assert!(
                writes[0].contains(&format!("--remove-assignee {LOGIN}")),
                "{writes:?}"
            );
            assert!(rig.sim.comments().is_empty());
            assert_eq!(rig.sim.labels(), ["factory:ready"]);
            assert!(rig.finished(&run));
            assert!(!rig.names(&run).contains(&"stuck".to_string()));
        }

        #[test]
        fn a_run_with_no_state_past_the_limit_that_still_holds_its_claim_goes_stuck() {
            let (rig, run, cell) = claimed_past_the_limit(&["factory:triage"]);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Stopped { .. }
            ));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        #[test]
        fn a_lost_lease_on_a_machine_gone_past_the_wait_finishes_nothing() {
            let (mut rig, run) = built();
            rig.view = gone();
            rig.guard = Box::new(Lost);
            let before = rig.names(&run);
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(matches!(
                abandon(&rig.ctx(), &run, &seen, CauseStep::Advance),
                Err(RunError::LeaseLost(_))
            ));
            let at = progress_from(&run, CauseStep::Advance, &seen, State::Building);
            assert!(matches!(
                end_needs_info(&rig.ctx(), &at),
                Err(RunError::LeaseLost(_))
            ));
            assert_eq!(rig.names(&run), before);
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_lost_lease_stops_an_orphaned_triage_run_from_being_wound_up() {
            let mut rig = Rig::new();
            let run = in_triage(&mut rig, &[], &[LOGIN]);
            let before = rig.names(&run);
            let seen = rig.ctx().seen(&run).unwrap();
            let detail = issue_detail(&rig);
            rig.guard = Box::new(Lost);
            assert!(matches!(
                wind_up_orphaned(
                    &rig.ctx(),
                    &run,
                    &seen,
                    CauseStep::Pass,
                    &StuckCode::LabelRemoved,
                    &detail
                ),
                Err(RunError::LeaseLost(_))
            ));
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.names(&run), before);
        }

        fn issue_detail(rig: &Rig) -> crate::factory::github::IssueDetail {
            rig.ctx()
                .tracker()
                .unwrap()
                .issue(rig.ctx().repo(), ISSUE)
                .unwrap()
        }

        #[test]
        fn a_lost_lease_stops_an_orphaned_run_with_no_session_from_being_finished() {
            let mut rig = Rig::new();
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(
                &run,
                Event::Claimed {
                    machine: machine().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.sim.set_labels(&[]);
            let before = rig.names(&run);
            let seen = rig.ctx().seen(&run).unwrap();
            let detail = issue_detail(&rig);
            rig.guard = Box::new(Lost);
            assert!(matches!(
                wind_up_orphaned(
                    &rig.ctx(),
                    &run,
                    &seen,
                    CauseStep::Start,
                    &StuckCode::LabelRemoved,
                    &detail
                ),
                Err(RunError::LeaseLost(_))
            ));
            assert!(!rig.finished(&run));
            assert_eq!(rig.names(&run), before);
        }

        #[test]
        fn a_reminder_is_not_held_back_by_a_forward_the_prompt_count_has_passed() {
            let (mut rig, run) = built();
            rig.step(&run, "send-intent forward-comment 77 1");
            show(&mut rig, SessionState::Idle, 1, 2);
            say(&rig, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            assert_eq!(sends(&rig).len(), 1);
            let typed = rig
                .steps(&run)
                .iter()
                .filter(|step| *step == "send-typed forward-comment 77")
                .count();
            assert_eq!(typed, 1, "{:?}", rig.steps(&run));
        }
    }

    mod time_limit {
        use super::*;

        /// A wait on a host that overlaps the running stint is kept out of the worked time; one
        /// that ended before the stint began is not.
        /// A wait in a stint that has closed stays excused, and a wait outside every counted
        /// period (in `pr-open`, or before the last return to building) excuses nothing.
        #[test]
        fn leaves_out_a_wait_of_a_stint_that_has_closed_and_none_outside_the_counted_periods() {
            let seen = Seen {
                worked_periods: vec![(1_000, 4_000), (5_000, 8_000)],
                worked_ms: 6_000,
                working_since: Some(10_000),
                ..Seen::default()
            };
            // Inside the first closed period, across both, and in the open stint.
            assert_eq!(excused_in(&seen, &[(2_000, 3_000)], 12_000), 1_000);
            assert_eq!(excused_in(&seen, &[(3_000, 6_000)], 12_000), 2_000);
            assert_eq!(excused_in(&seen, &[(11_000, 20_000)], 12_000), 1_000);
            // In the gap (a gate ran), before everything, and overlapping spans count once.
            assert_eq!(excused_in(&seen, &[(4_000, 5_000), (0, 900)], 12_000), 0);
            assert_eq!(
                excused_in(&seen, &[(1_000, 3_000), (2_000, 4_000)], 12_000),
                3_000
            );
        }

        #[test]
        fn leaves_out_only_the_waits_that_overlap_the_open_stint() {
            // Each case is a run of its own: a run stopped is finished.
            let cases: [(&[(u64, u64)], bool); 5] = [
                // A span of 5 s inside the stint is excused.
                (&[(T0 + 1_000, T0 + 6_000)], true),
                // One that ended before the stint began is not.
                (&[(T0 - 9_000, T0 - 1_000)], false),
                // One that overlaps it in part is excused for the overlap.
                (&[(T0 - 9_000, T0 + 5_000)], true),
                // A shorter wait no longer covers the overrun.
                (&[(T0 + 1_000, T0 + 4_000)], false),
                // Spans that overlap each other are excused once.
                (&[(T0 + 1_000, T0 + 4_000), (T0 + 2_000, T0 + 5_000)], false),
            ];
            for (spans, within) in cases {
                let (rig, run, cell) = timed_built();
                clock_to(&cell, LIMIT_MS + 5_000);
                let step =
                    time_limit_at(&rig.ctx(), &run, cell.load(Ordering::SeqCst), spans).unwrap();
                let want = if within {
                    LimitStep::Within
                } else {
                    stopped(TIME_LIMIT)
                };
                assert_eq!(step, want, "{spans:?}");
            }
        }

        #[test]
        fn is_within_the_limit_up_to_and_including_the_last_millisecond_of_it() {
            let (rig, run, cell) = timed_built();
            let before = rig.events(&run).len();
            clock_to(&cell, 1);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), before);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        /// P2c, "Turns": a host's turn whose folder holds no process id reads as working, and is
        /// waited on, with no interruption and no resend, until the limit stops the run. The
        /// fleet harness's clock is not the ledger's, so this is the run's own limit.
        #[test]
        fn a_session_a_host_reads_as_working_is_waited_on_until_the_limit_with_no_interruption() {
            let (mut rig, run, cell) = timed_built();
            show_with(&mut rig, SessionState::Working, 0, 1, false);
            for minutes in [1, 30, 89] {
                clock_to(&cell, minutes * MINUTE);
                assert_eq!(pass(&rig, &run), BuildStep::Running);
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            }
            assert_eq!(calls(&rig), vec![]);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert!(
                rig.events(&run)
                    .iter()
                    .all(|event| event.event != "session_interrupted")
            );
        }

        #[test]
        fn stops_a_run_past_its_limit_and_names_the_branch_without_a_count_of_commits() {
            let (rig, run, cell) = timed_built();
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            let comments = rig.sim.comments();
            let comment = comments
                .iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            assert!(
                comment.starts_with(&messages::stuck(
                    TIME_LIMIT,
                    None,
                    Some(&WorkLeft {
                        branch: BRANCH.into(),
                        commits_ahead: None,
                        base: "main".into()
                    }),
                    stuck_machine(&rig, &run).as_deref()
                )),
                "{comment}"
            );
            assert!(comment.contains("The work so far is on branch `fac/8-1`."));
            let events = rig.events(&run);
            let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
            assert_eq!(stuck.data["reason"], TIME_LIMIT);
            assert_eq!(stuck.data["branch"], BRANCH);
            assert!(stuck.data.get("commits_ahead").is_none());
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(rig.sim.assignees().is_empty());
            // The session ends, and its workspace stays for the next attempt.
            assert_eq!(calls(&rig), vec![ended_workspace()]);
            let last = events.last().unwrap();
            assert_eq!(last.data["outcome"], "stuck");
            let cause = last.cause.as_ref().unwrap();
            assert_eq!(
                (cause["step"].as_str(), cause["reason"].as_str()),
                (Some("pass"), Some("time-limit"))
            );
        }

        #[test]
        fn stops_a_run_with_no_session_thread_with_the_plain_reason() {
            let (rig, cell) = timed();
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
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            stamp(&cell, 0);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            let events = rig.events(&run);
            let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
            assert_eq!(stuck.data["reason"], TIME_LIMIT);
            assert!(stuck.data.get("branch").is_none());
            assert_eq!(calls(&rig), vec![]);
        }

        /// The runner's run that "never launched anything" is the same case.
        #[test]
        fn stops_a_run_that_never_launched_anything_with_the_plain_reason() {
            let (rig, cell) = timed();
            let run = run_id(1);
            rig.write(
                &run,
                Event::Claimed {
                    machine: machine().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(calls(&rig), vec![]);
        }

        #[test]
        fn is_an_error_with_nothing_written_when_the_archive_fails_and_the_next_call_decides_again()
        {
            let (rig, run, cell) = timed_built();
            clock_to(&cell, LIMIT_MS + 1);
            // The session is ended before anything is written: the workspace's sessions are
            // what a stop ends.
            rig.worker
                .on_end_sessions(Err(WorkerError::Failed("the machine said no".into())));
            let before = rig.events(&run).len();
            assert!(matches!(
                try_limit(&rig, &run, &cell).unwrap_err(),
                RunError::Worker(_)
            ));
            assert_eq!(rig.events(&run).len(), before);
            no_writes(&rig);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn skips_a_finished_run_and_a_run_that_is_waiting_stuck_or_in_the_middle_of_either() {
            let stuck = Event::Stuck {
                reason: "gave up".into(),
                branch: None,
                commits_ahead: None,
            };
            let questions = Event::QuestionsPosted {
                questions: "1. Which?".into(),
            };
            let cases: Vec<(&str, Vec<Event>)> = vec![
                ("finished", vec![]),
                (
                    "needs-info",
                    vec![
                        questions.clone(),
                        Event::StateChanged {
                            from: State::Building,
                            to: State::NeedsInfo,
                        },
                    ],
                ),
                (
                    "stuck",
                    vec![
                        stuck.clone(),
                        Event::StateChanged {
                            from: State::Building,
                            to: State::Stuck,
                        },
                    ],
                ),
                (
                    "pr-open",
                    vec![Event::StateChanged {
                        from: State::Building,
                        to: State::PrOpen,
                    }],
                ),
                ("half stuck", vec![stuck]),
                ("half needs-info", vec![questions]),
            ];
            for (name, more) in cases {
                let (rig, run, cell) = timed_built();
                for event in more {
                    rig.write(&run, event);
                }
                if name == "finished" {
                    rig.ledger
                        .finish(
                            &run,
                            crate::factory::ledger::events::Outcome::Stuck,
                            None,
                            None,
                            &crate::factory::ledger::events::Cause::new(
                                crate::factory::ledger::events::CauseStep::Start,
                                "test",
                            ),
                            None,
                        )
                        .unwrap();
                }
                clock_to(&cell, 10 * LIMIT_MS);
                let events = rig.events(&run).len();
                assert!(
                    matches!(limit(&rig, &run, &cell), LimitStep::Skipped { .. }),
                    "{name}"
                );
                no_writes(&rig);
                assert_eq!(calls(&rig), vec![], "{name}");
                assert_eq!(rig.events(&run).len(), events, "{name}");
            }
        }

        /// The runner's case, kept under its name, with its expectation inverted on purpose: the
        /// runner skips a run that reported its pull request (`pr-reported`) and so charges
        /// nothing for the wait between the report and the send-back, and this test says the wait
        /// is not charged. Foundry charges it (docs/specs/P2-factory.md, `limits.minutes`: "this
        /// spec does not copy that"): a reported pull request stops no count, and only a gate that
        /// runs or checks that are waited for are left out. So the run is `Stopped` here.
        #[test]
        fn does_not_charge_the_wait_for_the_gate_once_the_session_reported_its_pull_request() {
            let (rig, run, cell) = timed_built();
            stamp(&cell, 20 * MINUTE);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            // No gate has begun: the wait is the factory's, but it is counted.
            clock_to(&cell, 10 * LIMIT_MS);
            assert_eq!(
                limit(&rig, &run, &cell),
                stopped(TIME_LIMIT),
                "Foundry charges the wait for the gate; the runner's name says it does not"
            );
        }

        /// A gate asked for at a host that waits for the build workspace's pause, which may
        /// never finish, is no gate that runs: the clock goes on until the gate's checkout, so
        /// `limits.minutes` ends the wait (P2c, "Claiming": a gate is made only once the pause
        /// is seen to finish).
        #[test]
        fn charges_a_gate_asked_for_at_a_host_until_its_checkout() {
            let (rig, run, cell) = timed_built();
            stamp(&cell, 20 * MINUTE);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            let requested = "gate-requested ";
            rig.step(&run, &format!("{requested}1 1 {SHA} {SHA} vims"));
            clock_to(&cell, LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn does_not_charge_the_factorys_gate_to_a_run_it_sent_back() {
            let (rig, run, cell) = timed_built();
            stamp(&cell, 20 * MINUTE);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.write(
                &run,
                Event::GateCheckout {
                    attempt: 1,
                    dir: "/d".into(),
                    sha: SHA.into(),
                    base_sha: String::new(),
                },
            );
            stamp(&cell, 90 * MINUTE);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            let before = rig.events(&run).len();
            // 20 minutes built, the gate ran for 70, and the session has had 10 since.
            clock_to(&cell, 100 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), before);
            // 70 minutes since the send-back is 90 minutes worked, and one more is past it.
            clock_to(&cell, 160 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, 161 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn limits_a_run_again_once_it_comes_back_to_building_from_pr_open() {
            let (rig, run, cell) = timed_built();
            rig.moved(&run, State::Building, State::PrOpen);
            stamp(&cell, 2 * MINUTE);
            rig.moved(&run, State::PrOpen, State::Building);
            clock_to(&cell, 2 * MINUTE + LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn names_a_hostile_branch_in_the_comment_and_the_ledger_only_as_prepared_text() {
            let (rig, cell) = timed();
            let run = run_id(1);
            stamp(&cell, 0);
            building_with(
                &rig,
                &run,
                launch(Some("x@octocat<!-- softfac -->"), None, Some("main")),
            );
            start_the_session(&rig);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            let prepared = "x@\u{200b}octocat<\u{200b}!-- softfac -->";
            let events = rig.events(&run);
            let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
            assert_eq!(stuck.data["branch"], prepared);
            let comments = rig.sim.comments();
            let comment = comments
                .iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            // `messages::stuck` cleans and escapes the branch it is given once more, so the
            // prepared text (whose zero-width space is an invisible character) shows with a space
            // where the runner's comment showed the prepared text as it was. The comment is
            // exactly what `messages::stuck` renders for it.
            let expected = messages::stuck(
                TIME_LIMIT,
                None,
                Some(&WorkLeft {
                    branch: prepared.into(),
                    commits_ahead: None,
                    base: "main".into(),
                }),
                stuck_machine(&rig, &run).as_deref(),
            );
            assert!(comment.starts_with(&expected), "{comment}\n{expected}");
            assert!(!comment.contains("x@octocat"), "{comment}");
            assert!(!comment.contains("@octocat"), "{comment}");
            assert!(!comment.contains("octocat<!--"), "{comment}");
        }

        #[test]
        fn reads_the_wall_clock_on_the_ledgers_base_not_the_sleep_counting_clock() {
            use crate::clock::Clock;
            let (rig, run, cell) = timed_built();
            // The context's clock reads near zero, as a daemon that booted a moment ago does,
            // while the ledger's stamps are epoch milliseconds.
            assert!(rig.clock.now() < std::time::Duration::from_secs(1));
            clock_to(&cell, LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn takes_its_now_from_the_system_wall_clock_the_ledger_stamps_with() {
            let now = crate::wall::system_ms();
            for (ago, stops) in [(LIMIT_MS + 10 * MINUTE, true), (10 * MINUTE, false)] {
                let (rig, cell) = timed();
                cell.store(now - ago, Ordering::SeqCst);
                let run = run_id(1);
                building(&rig, &run);
                start_the_session(&rig);
                let step = time_limit(&rig.ctx(), &run, &[]).unwrap();
                if stops {
                    assert_eq!(step, stopped(TIME_LIMIT));
                } else {
                    assert_eq!(step, LimitStep::Within);
                }
            }
        }

        #[test]
        fn does_not_take_over_a_stuck_path_or_a_questions_post_the_advance_step_began() {
            // A stuck decision recorded, its comment not yet posted.
            let (mut rig, run, cell) = timed_built();
            let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.ctx().seen(&run).unwrap().stuck_stop.is_some());
            let events = rig.events(&run).len();
            let writes = rig.sim.writes();
            clock_to(&cell, 10 * LIMIT_MS);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(rig.sim.writes(), writes);
            // The next advance finishes it with the reason it decided on.
            say(&rig, message);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Stuck {
                    reason: joined("the session reported PR #13 but it does not exist", message)
                }
            );
            assert_eq!(
                last_event(&rig, &run).cause.unwrap()["reason"],
                "pr-not-bound"
            );

            // The questions' comment begun and not posted.
            let (mut rig, run, cell) = timed_built();
            let message = "Which one?\nFACTORY-STOP: needs-info";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.ctx().seen(&run).unwrap().questions_commenting.is_some());
            let events = rig.events(&run).len();
            let writes = rig.sim.writes();
            clock_to(&cell, 10 * LIMIT_MS);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(rig.sim.writes(), writes);
            say(&rig, message);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            assert_eq!(questions_comments(&rig), 1);
        }

        /// A questions comment begun is `advance`'s to finish only while it can: the recorded
        /// session is idle with its newest turn unread, since the same launch. Otherwise the
        /// run is not held for it, and the limit takes it. (A begun stuck path is finished by
        /// `advance` in any session shape: it needs no turn and no state, only the ledger.)
        #[test]
        fn takes_a_run_whose_begun_questions_post_advance_can_no_longer_finish() {
            fn begun() -> (Rig, RunId, Arc<AtomicU64>) {
                let (mut rig, run, cell) = timed_built();
                end_turn(&mut rig, 1, "Which one?\nFACTORY-STOP: needs-info");
                rig.sim.fail("issue comment", 1);
                assert!(advance(&rig.ctx(), &run).is_err());
                assert!(rig.ctx().seen(&run).unwrap().questions_commenting.is_some());
                (rig, run, cell)
            }
            // Still finishable: idle, the turn unread, the same launch.
            let (rig, run, cell) = begun();
            clock_to(&cell, 10 * LIMIT_MS);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            // (i) The session ended.
            let (mut rig, run, cell) = begun();
            show(&mut rig, SessionState::Finished, 1, 1);
            clock_to(&cell, 10 * LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            // (ii) A newer turn ended and was read.
            let (mut rig, run, cell) = begun();
            rig.step(&run, "turn-read 2");
            show(&mut rig, SessionState::Idle, 2, 2);
            clock_to(&cell, 10 * LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            // (iii) A new session was launched after the intent.
            let (mut rig, run, cell) = begun();
            rig.write(&run, launch(Some(BRANCH), None, Some("main")));
            show(&mut rig, SessionState::Idle, 1, 1);
            clock_to(&cell, 10 * LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            // A question waiting is the stuck path's, not the questions'.
            let (mut rig, run, cell) = begun();
            show_with(&mut rig, SessionState::Idle, 1, 1, true);
            clock_to(&cell, 10 * LIMIT_MS);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn leaves_a_run_that_resume_has_decided_to_relaunch_to_it() {
            let (rig, run, cell) = timed_built();
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: true,
                    run_ordinal: Some(1),
                    branch: Some(BRANCH.into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            clock_to(&cell, 10 * LIMIT_MS);
            let events = rig.events(&run).len();
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            assert_eq!(rig.events(&run).len(), events);
            no_writes(&rig);
        }

        /// The gate passes, the required checks are waited for, a failed check is sent back to
        /// the session, and the session then hangs: neither the gate nor the wait for the checks
        /// is charged, and the run is ended once the session's own time passes the limit.
        #[test]
        fn ends_a_session_that_hangs_on_a_check_failure_sent_back() {
            let (rig, run, cell) = timed_built();
            stamp(&cell, 10 * MINUTE);
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            stamp(&cell, 12 * MINUTE);
            rig.write(
                &run,
                Event::GateCheckout {
                    attempt: 1,
                    dir: "/d".into(),
                    sha: SHA.into(),
                    base_sha: String::new(),
                },
            );
            stamp(&cell, 20 * MINUTE);
            rig.write(
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 5,
                },
            );
            stamp(&cell, 25 * MINUTE);
            rig.step(&run, &format!("gate-passed {SHA} 1"));
            // The checks are waited for until 40 minutes, when one failed and was sent back.
            stamp(&cell, 40 * MINUTE);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(T0 + 40 * MINUTE));
            clock_to(&cell, 40 * MINUTE + 78 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, 40 * MINUTE + 78 * MINUTE + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }
    }

    // ----- the runner's `watch and timeLimit: the end of a run` -----

    mod watch_and_time_limit_the_end_of_a_run {
        use super::*;

        #[test]
        fn the_time_limit_leaves_a_stopped_run_to_advance() {
            let (rig, run, cell) = timed_built();
            rig.write(
                &run,
                Event::StopRequested {
                    by: "operator".into(),
                },
            );
            clock_to(&cell, LIMIT_MS + 1);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
        }

        fn sent_back_after_a_pull_request(rig: &Rig, run: &RunId) {
            rig.write(
                run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.write(
                run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
        }

        #[test]
        fn the_time_limit_skips_a_run_past_its_limit_whose_own_merge_closed_the_issue() {
            let (rig, run, cell) = timed_built();
            sent_back_after_a_pull_request(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            clock_to(&cell, LIMIT_MS + 1);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
        }

        /// The snapshot still holds the issue the run's own merge closed: the own-merge check
        /// before the time limit's stop reads the issue live, and nothing is stopped.
        #[test]
        fn the_time_limit_skips_a_run_whose_own_merge_closed_the_issue_the_snapshot_still_holds() {
            let (mut rig, run, cell) = timed_built();
            sent_back_after_a_pull_request(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            clock_to(&cell, LIMIT_MS + 1);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Skipped { .. }
            ));
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        #[test]
        fn the_time_limit_goes_on_to_stop_a_run_past_its_limit_whose_issue_a_person_closed() {
            let (rig, run, cell) = timed_built();
            sent_back_after_a_pull_request(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
            clock_to(&cell, LIMIT_MS + 1);
            assert!(matches!(
                limit(&rig, &run, &cell),
                LimitStep::Stopped { .. }
            ));
        }

        /// The pre-check reads a person's close as no own merge, and the stuck path's live read
        /// ends the run as abandoned, which the step says.
        #[test]
        fn the_time_limit_abandons_a_run_past_its_limit_whose_issue_a_person_closed() {
            let (mut rig, run, cell) = timed_built();
            sent_back_after_a_pull_request(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
            no_writes(&rig);
        }

        /// The same where the run's own merged pull request closed the issue between the
        /// pre-check's read and the stuck path's: the step is the run's end, not a stop.
        #[test]
        fn the_time_limit_ends_a_run_past_its_limit_whose_own_merge_closed_the_issue() {
            let (mut rig, run, cell) = timed_built();
            sent_back_after_a_pull_request(&rig, &run);
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            clock_to(&cell, LIMIT_MS + 1);
            let seen = issue_views(&rig.sim.calls(), ISSUE);
            rig.sim.close_after("issue view", seen + 1);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Ended);
            no_writes(&rig);
            assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
        }

        #[test]
        fn the_time_limit_asks_about_the_issue_only_past_the_limit_and_with_a_pull_request() {
            let (within, run, within_cell) = timed_built();
            sent_back_after_a_pull_request(&within, &run);
            within.sim.set_closed(true);
            clock_to(&within_cell, 1);
            assert_eq!(limit(&within, &run, &within_cell), LimitStep::Within);
            assert_eq!(issue_reads(&within.sim.calls()), 0);

            let (no_pr, run, no_pr_cell) = timed_built();
            no_pr.sim.set_closed(true);
            clock_to(&no_pr_cell, LIMIT_MS + 1);
            assert!(matches!(
                limit(&no_pr, &run, &no_pr_cell),
                LimitStep::Stopped { .. }
            ));
            // The issue itself is not read: no pull request was reported.
            assert_eq!(issue_reads(&no_pr.sim.calls()), 0);
        }
    }

    // ----- the runner's `advance: a merged or closed pull request ends the run` -----

    mod advance_a_merged_or_closed_pull_request_ends_the_run {
        use super::*;

        /// The runner's `pr-open` cases of this describe are the gate's and the feedback step's:
        /// a run in `pr-open` is [`BuildStep::Skipped`] here.
        #[test]
        fn done_with_a_merged_pull_request_ends_the_run_as_merged() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Ended);
            // Nothing is posted and no label moves; the session is read, then ended.
            no_writes(&rig);
            assert_eq!(
                calls(&rig),
                vec![
                    Call::Turn {
                        session: session(),
                        n: 1
                    },
                    ended_workspace()
                ]
            );
            assert_eq!(names_after(&rig, &run, before), ["pr_opened", "finished"]);
            let finished = last_event(&rig, &run);
            assert_eq!(finished.data["outcome"], "pr-open");
            assert_eq!(finished.data["pr_end"], "merged");
            assert_eq!(finished.data["pr_url"], URL12);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "pull-request-ended".into())
            );
            // A run that is ended is not ended again.
            let worker = calls(&rig).len();
            assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
            assert_eq!(calls(&rig).len(), worker);
        }

        #[test]
        fn done_with_a_pull_request_closed_without_a_merge_ends_the_run_as_closed() {
            let (mut rig, run) = built();
            rig.sim
                .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Ended);
            no_writes(&rig);
            let finished = last_event(&rig, &run);
            assert_eq!(finished.data["pr_end"], "closed");
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "pull-request-ended".into())
            );
        }

        #[test]
        fn done_with_a_merged_pull_request_that_a_failed_archive_cannot_stop_writes_nothing() {
            let (mut rig, run) = built();
            let before = rig.events(&run).len();
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            // The session cannot be ended.
            rig.worker
                .on_end_sessions(Err(WorkerError::Failed("the machine said no".into())));
            assert!(matches!(
                advance(&rig.ctx(), &run).unwrap_err(),
                RunError::Worker(_)
            ));
            // The pull request is recorded; the end is not.
            assert_eq!(names_after(&rig, &run, before), ["pr_opened"]);
            say(&rig, DONE_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Ended);
            assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
            assert_eq!(
                rig.events(&run)
                    .iter()
                    .filter(|e| e.event == "pr_opened")
                    .count(),
                1
            );
        }
    }

    // ----- the runner's `advance: a closed issue`, the cases the runner's names are kept for -----

    mod advance_a_closed_issue {
        use super::*;

        /// The recorded pass of a gate that died before the move to `pr-open`.
        fn pass_recorded(rig: &Rig, run: &RunId) {
            rig.write(
                run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.write(
                run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 5,
                },
            );
            rig.step(run, &format!("gate-passed {SHA} 1"));
            assert!(rig.ctx().seen(run).unwrap().pass.is_some());
        }

        #[test]
        fn closed_by_a_merge_after_a_recorded_pass_leaves_the_end_to_the_gate() {
            let (rig, run) = built();
            pass_recorded(&rig, &run);
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            let before = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), before);
            assert!(!rig.finished(&run));
        }

        /// A recorded pass is the gate's: the session is not read, and a turn that ended with no
        /// result line is neither read nor sent a reminder.
        #[test]
        fn a_recorded_pass_with_an_unread_turn_that_has_no_result_line_is_the_gates() {
            let (mut rig, run) = built();
            pass_recorded(&rig, &run);
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            let before = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert!(sends(&rig).is_empty());
            assert_eq!(turn_reads(&rig), 0);
            assert_eq!(rig.events(&run).len(), before);
            no_writes(&rig);
        }
    }

    // ----- what Foundry decides where the runner did not -----

    mod foundry {
        use super::*;

        #[test]
        fn a_turn_number_already_recorded_is_not_acted_on_again_after_a_done() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(turn_reads(&rig), 1);
            let events = rig.events(&run).len();
            for _ in 0..3 {
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate {
                        pr: 12,
                        url: URL12.into()
                    }
                );
            }
            // No second read of the turn, nothing written, nothing sent.
            assert_eq!(turn_reads(&rig), 1);
            assert_eq!(rig.events(&run).len(), events);
            assert!(sends(&rig).is_empty());
            assert!(rig.sim.writes().is_empty());
        }

        #[test]
        fn a_turn_number_already_recorded_is_not_acted_on_again_after_a_reminder() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, WORKING_MESSAGE);
            assert_eq!(pass(&rig, &run), BuildStep::Reminded);
            let events = rig.events(&run).len();
            for _ in 0..3 {
                assert_eq!(pass(&rig, &run), BuildStep::Running);
            }
            assert_eq!(turn_reads(&rig), 1);
            assert_eq!(sends(&rig), vec![reminder_sent(1)]);
            assert_eq!(rig.events(&run).len(), events);
        }

        #[test]
        fn a_turn_read_is_recorded_last_so_a_pass_cut_short_acts_on_it_again_without_repeating_a_write()
         {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            // The pull request is recorded, and the pass dies before `turn-read 1`.
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            let before = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
            // No second `pr_opened`: the only line written is the step.
            assert_eq!(names_after(&rig, &run, before), ["step_changed"]);
            assert_eq!(rig.ctx().seen(&run).unwrap().opened, [12]);
        }

        #[test]
        fn a_build_session_idle_through_a_whole_gate_is_sent_nothing() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            let step = |rig: &Rig| {
                for _ in 0..4 {
                    assert_eq!(
                        pass(rig, &run),
                        BuildStep::ReadyForGate {
                            pr: 12,
                            url: URL12.into()
                        }
                    );
                }
            };
            // The gate is placed, its commands run, and it passes: the session idles all along.
            rig.write(
                &run,
                Event::GateCheckout {
                    attempt: 1,
                    dir: "/d".into(),
                    sha: SHA.into(),
                    base_sha: String::new(),
                },
            );
            step(&rig);
            rig.write(
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 5,
                },
            );
            step(&rig);
            let events = rig.events(&run).len();
            rig.step(&run, &format!("gate-passed {SHA} 1"));
            step(&rig);
            assert_eq!(rig.events(&run).len(), events + 1);
            assert!(sends(&rig).is_empty());
            assert_eq!(turn_reads(&rig), 1);
            no_writes(&rig);
        }

        /// The runner counts a run in `building` from its ledger too: it stops at the reported
        /// pull request (and skips the run while `pr-reported` holds) and starts again at the
        /// send-back, which also clears `pr-reported`. So at the instant tested here the runner
        /// has not ended the run either: it charges the 10 minutes before the report and the
        /// time since the send-back (88 minutes at the first instant below), and ends it two
        /// minutes later. What Foundry changes (spec, `limits.minutes`) is that the 2 minutes
        /// the pull request waited for its gate slot are charged, so the same ledger is ended
        /// at the first millisecond past 90 minutes worked, where the runner's rule is still
        /// within its limit. Where the runner never ends a session is a pull request reported
        /// again and then left with no gate (its `pr-reported` skip); Foundry counts that too
        /// ([`does_not_charge_the_wait_for_the_gate_once_the_session_reported_its_pull_request`]).
        #[test]
        fn a_session_that_hangs_on_a_gate_failure_sent_back_is_ended_by_limits_minutes() {
            let (mut rig, run, cell) = timed_built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            stamp(&cell, 10 * MINUTE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            // The gate waited for a slot for 2 minutes, then ran for 13 and failed.
            stamp(&cell, 12 * MINUTE);
            rig.write(
                &run,
                Event::GateCheckout {
                    attempt: 1,
                    dir: "/d".into(),
                    sha: SHA.into(),
                    base_sha: String::new(),
                },
            );
            stamp(&cell, 25 * MINUTE);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            // The session hangs: it never ends the turn it was sent back into.
            show(&mut rig, SessionState::Working, 1, 2);
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(!seen.pr_reported);
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(T0 + 25 * MINUTE));
            clock_to(&cell, 25 * MINUTE + 78 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            clock_to(&cell, 25 * MINUTE + 78 * MINUTE + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(calls(&rig).contains(&ended_workspace()));
        }

        #[test]
        fn a_session_p1_marks_stuck_is_left_alone_and_is_ended_by_limits_minutes() {
            let (mut rig, run, cell) = timed_built();
            show(&mut rig, SessionState::Stuck, 1, 1);
            say(&rig, DONE_MESSAGE);
            clock_to(&cell, LIMIT_MS);
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), events);
            clock_to(&cell, LIMIT_MS + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        }

        #[test]
        fn a_session_waiting_for_a_person_goes_stuck_at_once_with_its_question() {
            let (mut rig, run) = built();
            show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
            rig.worker.on_turn(Ok(TurnText {
                message: String::new(),
                question: Some("Which database should I use?\n@octocat".into()),
                api_error: None,
            }));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-waiting",
                SESSION_WAITING,
                None,
                Some("Which database should I use?\n@octocat"),
            );
            let comment = rig
                .sim
                .comments()
                .into_iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            assert!(comment.contains("Which database should I use?\n@\u{200b}octocat"));
        }

        /// A permission prompt is a wait like any other: stuck in the same pass, and the reason
        /// and the comment carry the tool and command the session's question names (#624).
        #[test]
        fn a_session_waiting_on_a_permission_prompt_goes_stuck_at_once_naming_the_tool_and_command()
        {
            let question = "Claude needs your permission\n\nTool: Bash\n\
                            Command: rm -rf \"$(cat .factory/warp-dir)\"";
            let (mut rig, run) = built();
            show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
            rig.worker.on_turn(Ok(TurnText {
                message: String::new(),
                question: Some(question.into()),
                api_error: None,
            }));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-waiting",
                SESSION_WAITING,
                None,
                Some(question),
            );
            let BuildStep::Stuck { reason } = &step else {
                unreachable!()
            };
            assert!(
                reason.contains("Tool: Bash\nCommand: rm -rf \"$(cat .factory/warp-dir)\""),
                "{reason}"
            );
            let comment = rig
                .sim
                .comments()
                .into_iter()
                .find(|comment| comment.contains("could not finish"))
                .unwrap();
            assert!(
                comment.contains("Command: rm -rf \"$(cat .factory/warp-dir)\""),
                "{comment}"
            );
        }

        use crate::factory::runs::RunContext;
        use crate::factory::worker::FleetView;
        use foundry_proto::ids::{ProjectId, TerminalId, WorkspaceId};
        use foundry_proto::record::Session;
        use std::time::Duration;

        /// A fleet view that shows `inner` and says the host refused the session's launch.
        struct Refusing<'a> {
            inner: &'a StoreView,
            reason: &'a str,
        }

        impl FleetView for Refusing<'_> {
            fn workspace(
                &self,
                id: WorkspaceId,
            ) -> Option<&foundry_proto::record::Record<foundry_proto::record::Workspace>>
            {
                self.inner.workspace(id)
            }
            fn workspaces_named(
                &self,
                project: ProjectId,
                name: &str,
            ) -> Vec<&foundry_proto::record::Record<foundry_proto::record::Workspace>> {
                self.inner.workspaces_named(project, name)
            }
            fn live_workspaces(
                &self,
                project: ProjectId,
            ) -> Vec<&foundry_proto::record::Record<foundry_proto::record::Workspace>> {
                self.inner.live_workspaces(project)
            }
            fn archived(&self, workspace: WorkspaceId) -> bool {
                self.inner.archived(workspace)
            }
            fn session_of(
                &self,
                workspace: WorkspaceId,
            ) -> Option<foundry_proto::record::Record<Session>> {
                self.inner.session_of(workspace)
            }
            fn session_state(&self, session: SessionId) -> Option<SessionState> {
                self.inner.session_state(session)
            }
            fn terminal(
                &self,
                terminal: TerminalId,
            ) -> Option<(foundry_proto::state::TerminalState, Option<i32>)> {
                self.inner.terminal(terminal)
            }
            fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
                self.inner.session_turn(session)
            }
            fn online(&self, target: crate::factory::worker::Target) -> bool {
                self.inner.online(target)
            }
            fn unreachable_for(&self, target: crate::factory::worker::Target) -> Duration {
                self.inner.unreachable_for(target)
            }
            fn samples(
                &self,
            ) -> &[foundry_proto::record::Record<foundry_proto::record::MachineSample>]
            {
                self.inner.samples()
            }
            fn held(
                &self,
                target: crate::factory::worker::Target,
            ) -> Option<&foundry_proto::factory::MachineHeld> {
                self.inner.held(target)
            }

            fn protocol(&self, target: crate::factory::worker::Target) -> Option<u16> {
                self.inner.protocol(target)
            }
            fn session_refused(&self, _: SessionId) -> Option<String> {
                Some(self.reason.to_owned())
            }
        }

        #[test]
        fn a_launch_the_host_refused_goes_stuck_at_once_with_its_reason_and_spends_no_resume() {
            let (mut rig, run) = built();
            // The session reads as working: the host launched nothing.
            show_with(&mut rig, SessionState::Working, 0, 1, false);
            let output =
                "@someone: turn 1 was not launched: no space left on device\nmkdir: cannot create";
            let refusing = Refusing {
                inner: &rig.view,
                reason: output,
            };
            let ctx = RunContext {
                view: &refusing,
                ..rig.ctx()
            };
            let step = advance(&ctx, &run).unwrap();
            // The public reason is the factory's own line, as a failed setup's is; the host's
            // output is quoted under it and recorded.
            let BuildStep::Stuck { reason } = &step else {
                panic!("{step:?}");
            };
            let first = messages::output_reason(messages::TURN_REFUSED, output);
            assert!(reason.starts_with(&first), "{reason}");
            let comment = rig
                .sim
                .comments()
                .into_iter()
                .find(|comment| comment.contains("could not finish"))
                .expect("a stuck comment");
            assert!(comment.contains(&format!("Reason: {first}")), "{comment}");
            // A mention in the output pings no one, in the reason or under it.
            assert!(!comment.contains("@someone"), "{comment}");
            // The whole output is quoted in the fenced text.
            assert!(comment.contains("mkdir: cannot create"), "{comment}");
            let events = rig.events(&run);
            let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
            assert!(
                stuck.data["reason"]
                    .as_str()
                    .unwrap()
                    .contains("no space left")
            );
            let last = events.last().unwrap();
            assert_eq!(last.event, "finished");
            assert_eq!(last.cause.as_ref().unwrap()["reason"], "turn-refused");
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            // No interruption, so no resume.
            assert!(
                events
                    .iter()
                    .all(|event| event.event != "session_interrupted")
            );
            assert_eq!(turn_reads(&rig), 0);
        }

        /// A failed gate records no pass, and one sent back clears it, so `advance` follows the
        /// session the gate sent the failure into: a later turn the host refused goes stuck as
        /// the first does, and the gate never waits on it.
        #[test]
        fn a_turn_the_host_refused_after_a_gate_sent_the_run_back_goes_stuck_at_once() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            // Turn 1 ended; turn 2, the gate's failure, was refused, so the session reads as
            // working on turn 1.
            show_with(&mut rig, SessionState::Working, 1, 2, false);
            let refusing = Refusing {
                inner: &rig.view,
                reason: "turn 2 was not launched: turn 1 still has a process",
            };
            let ctx = RunContext {
                view: &refusing,
                ..rig.ctx()
            };
            let step = advance(&ctx, &run).unwrap();
            let BuildStep::Stuck { reason } = &step else {
                panic!("{step:?}");
            };
            assert!(reason.contains("still has a process"), "{reason}");
            let events = rig.events(&run);
            assert_eq!(
                events.last().unwrap().cause.as_ref().unwrap()["reason"],
                "turn-refused"
            );
        }

        #[test]
        fn a_question_that_waits_on_an_idle_session_is_stuck_too() {
            let (mut rig, run) = built();
            show_with(&mut rig, SessionState::Idle, 1, 1, true);
            rig.worker.on_turn(Ok(TurnText {
                message: "Working.".into(),
                question: Some("May I delete the table?".into()),
                api_error: None,
            }));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "session-waiting",
                SESSION_WAITING,
                None,
                Some("May I delete the table?"),
            );
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_stuck_path_begun_is_finished_with_the_session_text_read_again() {
            let (mut rig, run) = built();
            let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
            end_turn(&mut rig, 1, message);
            // The comment fails after the decision was recorded.
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
            // The decision holds no session text: the next pass reads the turn again.
            say(&rig, message);
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #13 but it does not exist",
                None,
                Some(message),
            );
            assert_eq!(turn_reads(&rig), 2);
            assert_eq!(
                rig.sim
                    .comments()
                    .iter()
                    .filter(|comment| comment.contains("could not finish"))
                    .count(),
                1
            );
        }

        #[test]
        fn a_stuck_path_begun_whose_turn_cannot_be_read_posts_the_reason_alone() {
            let (mut rig, run) = built();
            let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.worker
                .on_turn(Err(WorkerError::Unreachable("the machine is away".into())));
            let step = pass(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #13 but it does not exist",
                None,
                None,
            );
        }

        /// A begun stuck path that quotes the session reads the turn again for the words its
        /// code quotes: the question for `session-waiting`, the text before the result line for
        /// `session-stuck` and `session-wrong-account`.
        #[test]
        fn a_stuck_path_begun_quotes_what_its_code_quotes_when_finished() {
            let question = "Which database should I use?";
            let stuck = "The gate cannot run here.\nIt needs a database.";
            let wrong = "the session's gh account is tomkaczocha, not rawphp\nIt cannot see rawphp/softfac.";
            let cases: [(&str, &str, TurnText, &str); 3] = [
                (
                    "session-waiting",
                    SESSION_WAITING,
                    TurnText {
                        message: "Working.".into(),
                        question: Some(question.into()),
                        api_error: None,
                    },
                    question,
                ),
                (
                    "session-stuck",
                    SAID_STUCK,
                    TurnText {
                        message: format!("{stuck}\nFACTORY-STOP: stuck"),
                        question: None,
                        api_error: None,
                    },
                    stuck,
                ),
                (
                    "session-wrong-account",
                    WRONG_ACCOUNT,
                    TurnText {
                        message: format!("{wrong}\nFACTORY-STOP: stuck"),
                        question: None,
                        api_error: None,
                    },
                    wrong,
                ),
            ];
            for (code, public, turn, quoted) in cases {
                let (mut rig, run) = built();
                let waiting = code == "session-waiting";
                let state = if waiting {
                    SessionState::WaitingForYou
                } else {
                    SessionState::Idle
                };
                show_with(&mut rig, state, 1, 1, waiting);
                rig.worker.on_turn(Ok(turn.clone()));
                // The comment fails after the decision was recorded.
                rig.sim.fail("issue comment", 1);
                assert!(advance(&rig.ctx(), &run).is_err(), "{code}");
                let seen = rig.ctx().seen(&run).unwrap();
                assert!(seen.stuck_stop.is_some() && seen.stuck.is_none(), "{code}");
                rig.worker.on_turn(Ok(turn));
                let step = pass(&rig, &run);
                assert_stuck(&rig, &run, &step, code, public, None, Some(quoted));
            }
        }

        /// A run whose resume was sent is this step's again: the turn the resumed session ends
        /// is acted on.
        #[test]
        fn a_run_whose_resume_was_sent_acts_on_the_next_turn() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            rig.step(&run, "interruption-sent 1");
            end_turn(&mut rig, 2, DONE_MESSAGE);
            let before = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
        }

        #[test]
        fn a_person_closing_the_issue_abandons_the_run() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            rig.sim.set_closed(true);
            assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![ended_workspace()]);
            assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "issue-closed".into())
            );
        }

        /// An issue the snapshot holds is open, as #413 has it: the close is not asked about,
        /// and the run goes on.
        #[test]
        fn an_issue_the_snapshot_holds_is_open_with_no_read() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_ne!(pass(&rig, &run), BuildStep::Abandoned);
            assert!(!rig.finished(&run));
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 0);
        }

        /// An issue that has left the snapshot is read live, and a person's close abandons the
        /// run as before.
        #[test]
        fn a_person_closing_an_issue_that_left_the_snapshot_abandons_the_run() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_without_the_issue());
            assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
            assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
        }

        #[test]
        fn the_runs_own_merge_closing_the_issue_ends_the_run() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
            rig.sim.set_closed(true);
            rig.sim
                .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
            show(&mut rig, SessionState::Idle, 1, 1);
            assert_eq!(pass(&rig, &run), BuildStep::Ended);
            assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
        }

        #[test]
        fn a_run_another_step_owns_is_skipped_and_nothing_is_written() {
            let cases: Vec<(&str, Vec<Event>)> = vec![
                (
                    "stop asked for",
                    vec![Event::StopRequested {
                        by: "operator".into(),
                    }],
                ),
                (
                    "interruption decided",
                    vec![Event::SessionInterrupted {
                        resumes: 1,
                        relaunch: false,
                        run_ordinal: Some(1),
                        branch: None,
                        t3_error: None,
                        ended_in_pass: 1,
                    }],
                ),
                (
                    "pr-open",
                    vec![Event::StateChanged {
                        from: State::Building,
                        to: State::PrOpen,
                    }],
                ),
            ];
            for (name, more) in cases {
                let (mut rig, run) = built();
                for event in more {
                    rig.write(&run, event);
                }
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let events = rig.events(&run).len();
                assert!(
                    matches!(pass(&rig, &run), BuildStep::Skipped { .. }),
                    "{name}"
                );
                no_writes(&rig);
                assert_eq!(calls(&rig), vec![], "{name}");
                assert_eq!(rig.events(&run).len(), events, "{name}");
            }
            let (rig, run) = built();
            rig.ledger
                .finish(
                    &run,
                    crate::factory::ledger::events::Outcome::Stuck,
                    None,
                    None,
                    &crate::factory::ledger::events::Cause::new(
                        crate::factory::ledger::events::CauseStep::Start,
                        "test",
                    ),
                    None,
                )
                .unwrap();
            assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
        }

        #[test]
        fn a_run_in_triage_with_no_session_recorded_is_starts_to_launch() {
            let rig = Rig::new();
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
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            no_writes(&rig);
            assert_eq!(rig.events(&run).len(), events);
        }

        #[test]
        fn a_building_run_with_no_session_recorded_is_an_error() {
            let rig = Rig::new();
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
            rig.moved(&run, State::Triage, State::Building);
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(matches!(error, RunError::Invalid(_)), "{error}");
        }

        /// The launch the session was started with, which `start` asks for again.
        fn launch_sent_again() -> Call {
            Call::Send {
                session: session(),
                message: messages::launch(REPO, ISSUE, LOGIN, None, BODY_PATH),
                only_if_prompts: Some(0),
            }
        }

        /// The spec's step 3: a building session idle with no turn ended has not taken its
        /// launch (a daemon restart lost it before it was typed), and `start` asks for it
        /// again by count, though the label moved to `building` with the start.
        #[test]
        fn a_session_that_has_not_taken_its_launch_is_asked_for_it_again_by_count() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Ok(0));
            rig.worker.on_send(Ok(0));
            let before = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Resent { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again()]);
            assert_eq!(
                steps_after(&rig, &run, before),
                [
                    "launch-resending 0".to_owned(),
                    "launch-resent 0".to_owned()
                ]
            );
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Started { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again()]);
            assert_eq!(
                steps_after(&rig, &run, before),
                [
                    "launch-resending 0".to_owned(),
                    "launch-resent 0".to_owned()
                ]
            );
        }

        /// The worker decides: a launch whose count rose was typed, and nothing more is sent.
        /// The spec's step 3 sends a message again only when it never became a prompt, so the
        /// refusal is recorded and no later pass asks again, though the turn's record is still
        /// late and the session still shows idle with no turn ended.
        #[test]
        fn a_launch_the_worker_refuses_with_its_count_risen_is_typed_once() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 1 }));
            let before = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Started { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again()]);
            assert_eq!(
                steps_after(&rig, &run, before),
                ["launch-resending 0".to_owned(), "launch-taken 1".to_owned()]
            );
            let events = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Started { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again()]);
            assert_eq!(rig.events(&run).len(), events);
        }

        /// The worker finds the session busy after all: nothing was typed, the run goes on, and
        /// the next pass looks again. Asks in a row that the worker refuses keep one
        /// `launch-resending` line, so a view that stays behind the worker's does not grow the
        /// ledger by a line a pass.
        #[test]
        fn a_launch_the_worker_refuses_as_not_idle_leaves_the_run_going() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            rig.worker.on_send(Err(SendRefused::NotIdle));
            let before = rig.events(&run).len();
            for _ in 0..2 {
                assert_eq!(
                    pass(&rig, &run),
                    BuildStep::Launch(StartStep::Started { session: session() })
                );
            }
            assert_eq!(sends(&rig), vec![launch_sent_again(), launch_sent_again()]);
            assert_eq!(
                steps_after(&rig, &run, before),
                ["launch-resending 0".to_owned()]
            );
            assert_eq!(rig.sim.labels(), ["factory:building"]);
        }

        mod typed_launch_step {
            use super::*;

            #[test]
            fn a_newest_launch_resending_step_of_another_count_is_not_this_ask() {
                for newest in ["launch-resending 1", "launch-resending 00"] {
                    let (mut rig, run) = built();
                    show(&mut rig, SessionState::Idle, 0, 0);
                    rig.worker.on_send(Err(SendRefused::NotIdle));
                    let before = rig.events(&run).len();
                    rig.step(&run, newest);
                    assert_eq!(
                        pass(&rig, &run),
                        BuildStep::Launch(StartStep::Started { session: session() })
                    );
                    assert_eq!(sends(&rig), vec![launch_sent_again()], "{newest}");
                    assert_eq!(
                        steps_after(&rig, &run, before),
                        [newest.to_owned(), "launch-resending 0".to_owned()],
                        "{newest}"
                    );
                }
            }
        }

        /// A send that fails otherwise is the pass's error, as a reminder's is: the step is
        /// written before the send, and the next pass asks again under the same count, with
        /// no second line for it.
        #[test]
        fn a_launch_whose_send_fails_is_the_passs_error_and_asked_again_next_pass() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "the terminal gave an error".into(),
                prompts: Some(0),
            }));
            let before = rig.events(&run).len();
            let error = advance(&rig.ctx(), &run).unwrap_err();
            assert!(
                matches!(error, RunError::Send(SendRefused::Failed { .. })),
                "{error}"
            );
            assert_eq!(
                steps_after(&rig, &run, before),
                ["launch-resending 0".to_owned()]
            );
            rig.worker.on_send(Ok(0));
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Resent { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again(), launch_sent_again()]);
            assert_eq!(
                steps_after(&rig, &run, before),
                [
                    "launch-resending 0".to_owned(),
                    "launch-resent 0".to_owned()
                ]
            );
        }

        /// The launch is asked for with this pass's own reads: `start`'s pass, with its second
        /// read of the issue and its own checks, is not run again from here.
        #[test]
        fn a_launch_asked_for_again_reads_github_no_more_than_a_pass_that_sends_nothing() {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Working, 0, 0);
            let from = rig.sim.calls().len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            let quiet = rig.sim.calls()[from..].to_vec();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Ok(0));
            let from = rig.sim.calls().len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Resent { session: session() })
            );
            assert_eq!(rig.sim.calls()[from..].to_vec(), quiet);
        }

        /// A session whose newest launch is a resume is `resume`'s to ask again, with the
        /// resume's words: the build's launch is not sent to it.
        #[test]
        fn a_resumed_session_that_has_not_taken_its_message_is_left_to_resume() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: Some(BRANCH.into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            rig.write(&run, launch(Some(BRANCH), Some(BRANCH), Some("main")));
            show(&mut rig, SessionState::Idle, 0, 0);
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), events);
        }

        /// A session a feedback round launched is the round's to ask again, with the round's
        /// first message: the build's launch typed into it would hide the feedback.
        #[test]
        fn a_feedback_rounds_session_that_has_not_taken_its_message_is_left_to_the_round() {
            let (mut rig, run) = built();
            let round = || Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["issue-comment:42".into()],
                message: "Feedback 1 of 1".into(),
            };
            rig.moved(&run, State::Building, State::PrOpen);
            rig.write(&run, round());
            rig.moved(&run, State::PrOpen, State::Building);
            rig.write(&run, round());
            rig.write(&run, launch(Some(BRANCH), Some(BRANCH), Some("main")));
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Ok(0));
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(calls(&rig), vec![]);
            assert_eq!(rig.events(&run).len(), events);
        }

        /// The wall clock steps back by minutes while a run builds (review focus 5): the stint
        /// began at 500 minutes by the ledger's stamps and "now" reads 0, so no negative span is
        /// counted, even against a limit of nothing.
        #[test]
        fn a_clock_that_reads_before_the_stint_began_adds_no_worked_time() {
            let (mut rig, cell) = timed();
            let run = run_id(1);
            stamp(&cell, 500 * MINUTE);
            building(&rig, &run);
            rig.config.limits.minutes = 0;
            clock_to(&cell, 500 * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            clock_to(&cell, 0);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
            assert_eq!(
                rig.ctx().seen(&run).unwrap().working_since,
                Some(T0 + 500 * MINUTE)
            );
            // One millisecond past the stint's start is past a limit of nothing.
            clock_to(&cell, 500 * MINUTE + 1);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        }

        #[test]
        fn a_second_report_after_a_gate_failure_sent_back_is_recorded_again() {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            assert!(!rig.ctx().seen(&run).unwrap().pr_reported);
            // The session fixes it and reports the same pull request again, on turn 2.
            end_turn(&mut rig, 2, DONE_MESSAGE);
            let before = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(
                names_after(&rig, &run, before),
                ["pr_opened", "step_changed"]
            );
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
            let seen = rig.ctx().seen(&run).unwrap();
            assert!(seen.pr_reported);
            assert_eq!(seen.opened, [12]);
            let after = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(rig.events(&run).len(), after);
        }

        #[test]
        fn questions_with_hostile_text_are_posted_and_recorded_as_prepared_text() {
            let (mut rig, run) = built();
            let text = format!(
                "ping @octocat <!-- softfac -->\u{202e}\n```\n{}",
                "x".repeat(6100)
            );
            end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: needs-info"));
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
            let prepared = messages::prepare_session_text(text.trim());
            assert!(prepared.ends_with("\n[cut]"));
            let comments = rig.sim.comments();
            assert!(
                comments[0].starts_with(&messages::questions(&prepared)),
                "{}",
                comments[0]
            );
            assert!(!comments[0].contains("@octocat"));
            assert!(!comments[0].contains("octocat <!--"));
            let posted = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "questions_posted")
                .unwrap();
            assert_eq!(posted.data["questions"], prepared);
        }

        #[test]
        fn a_turn_read_before_the_session_was_launched_again_is_not_a_turn_read_by_the_new_one() {
            let (mut rig, run) = built();
            rig.step(&run, "turn-read 3");
            rig.write(&run, launch(Some(BRANCH), None, Some("main")));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            let before = rig.events(&run).len();
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
        }

        #[test]
        fn a_pull_request_on_the_branch_a_launch_resumed_from_binds() {
            let (mut rig, run) = built();
            rig.step(&run, "launch-sending resumed-from fac/9-1");
            assert_eq!(
                rig.ctx().seen(&run).unwrap().launch_resumed_from.as_deref(),
                Some("fac/9-1")
            );
            rig.sim.set_pull(12, draft_on("fac/9-1"));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        #[test]
        fn a_pull_request_on_a_branch_the_run_bound_binds() {
            let (mut rig, run) = built();
            rig.write(
                &run,
                Event::BranchBound {
                    pr: 12,
                    branch: "fac/bound".into(),
                },
            );
            rig.sim.set_pull(12, draft_on("fac/bound"));
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        #[test]
        fn a_session_whose_process_ended_after_its_pull_request_was_reported_waits_for_the_gate() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, DONE_MESSAGE);
                assert!(matches!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate { pr: 12, .. }
                ));
                show(&mut rig, state, 1, 1);
                let events = rig.events(&run).len();
                assert!(
                    matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
                    "{state:?}"
                );
                assert_eq!(rig.events(&run).len(), events);
                assert_eq!(turn_reads(&rig), 1);
            }
            // With nothing reported, it is an interruption for `resume`.
            let (mut rig, run) = built();
            rig.step(&run, "turn-read 1");
            show(&mut rig, SessionState::Finished, 1, 1);
            assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
        }

        /// A build machine cut off after its session reported the pull request leaves that pull
        /// request with the gate, which can mark a gate in flight there could-not-run and place
        /// the next one. A session at work keeps the run running.
        #[test]
        fn a_session_that_cannot_be_reached_after_its_pull_request_was_reported_waits_for_the_gate()
        {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            show(&mut rig, SessionState::Unreachable, 1, 1);
            let events = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(turn_reads(&rig), 1);
            assert!(sends(&rig).is_empty());
            no_writes(&rig);
            for state in [
                SessionState::Stuck,
                SessionState::Starting,
                SessionState::Working,
            ] {
                show(&mut rig, state, 1, 1);
                assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
            }
        }

        /// A message sent after the report and shown in the prompt count, with the turn it began
        /// read, does not hold the pull request back from its gate.
        #[test]
        fn a_session_that_cannot_be_reached_after_an_earlier_message_was_shown_waits_for_the_gate()
        {
            let (mut rig, run) = built();
            end_turn(&mut rig, 1, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
            rig.step(&run, "send-intent forward-comment c1 1");
            rig.step(&run, "send-typed forward-comment c1");
            rig.step(&run, "turn-read 2");
            show(&mut rig, SessionState::Unreachable, 2, 2);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }

        /// The fleet shows a session on a machine it cannot reach as it last saw it. One that may
        /// be at work there after it reported its pull request keeps the run running.
        #[test]
        fn a_session_that_cannot_be_reached_and_may_be_at_work_keeps_the_run_running() {
            let cases: [(&str, u64, u64, bool, Option<&str>); 4] = [
                ("a prompt after its newest turn", 1, 2, false, None),
                ("a newer turn not read", 2, 2, false, None),
                ("a question waiting", 1, 1, true, None),
                (
                    "a message sent and not shown yet",
                    1,
                    1,
                    false,
                    Some("send-intent forward-comment c1 1"),
                ),
            ];
            for (case, turn, prompts, question, step) in cases {
                let (mut rig, run) = built();
                end_turn(&mut rig, 1, DONE_MESSAGE);
                assert!(matches!(
                    pass(&rig, &run),
                    BuildStep::ReadyForGate { pr: 12, .. }
                ));
                if let Some(step) = step {
                    rig.step(&run, step);
                }
                show_with(&mut rig, SessionState::Unreachable, turn, prompts, question);
                let events = rig.events(&run).len();
                assert_eq!(pass(&rig, &run), BuildStep::Running, "{case}");
                assert_eq!(rig.events(&run).len(), events, "{case}");
                assert_eq!(turn_reads(&rig), 1, "{case}");
                assert!(sends(&rig).is_empty(), "{case}");
            }
        }

        /// A session at rest when its machine was cut off, with no pull request reported, keeps
        /// the run running: nothing is read, sent or launched to a machine that cannot answer.
        #[test]
        fn a_session_that_cannot_be_reached_with_no_pull_request_reported_keeps_the_run_running() {
            let (mut rig, run) = built();
            rig.step(&run, "turn-read 1");
            show(&mut rig, SessionState::Unreachable, 1, 1);
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running);
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(turn_reads(&rig), 0);
            assert!(sends(&rig).is_empty());
            no_writes(&rig);
        }

        #[test]
        fn a_relaunch_decided_for_a_gate_failure_is_resumes() {
            let (rig, run) = built();
            rig.write(
                &run,
                Event::RegateRelaunching {
                    attempt: 1,
                    branch: BRANCH.into(),
                    message: "fix it".into(),
                },
            );
            let events = rig.events(&run).len();
            assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
            assert_eq!(rig.events(&run).len(), events);
            assert_eq!(calls(&rig), vec![]);
        }

        #[test]
        fn a_turn_read_step_that_is_not_canonical_is_not_a_turn_read() {
            for step in [
                "turn-read 01",
                "turn-read +1",
                "turn-read 1 ",
                "turn-read x",
            ] {
                let (mut rig, run) = built();
                rig.step(&run, step);
                end_turn(&mut rig, 1, DONE_MESSAGE);
                let before = rig.events(&run).len();
                assert!(
                    matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
                    "{step}"
                );
                assert_eq!(turn_reads(&rig), 1, "{step}");
                assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"], "{step}");
            }
        }
    }
}
