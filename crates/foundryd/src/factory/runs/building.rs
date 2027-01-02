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
//!   The reason says what the view's record of the session shows ([`last_activity`]): still
//!   working, or quiet and for how long. It is the plain [`messages::TIME_LIMIT`] when that is
//!   unknown: a hosted session that could not be read, or a quiet headless Vims one (no time is
//!   kept). A thread archived or unreadable, and a run of another repo (`WrongRepoError`), have
//!   no counterpart. The stop's branch is the launch line's, prepared as the stuck path's is.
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
//!   (`stop-run.sh`), a run whose agent process died, `refused before anything is read`, a
//!   branch an earlier attempt's session made and a Paradev Cloud launch branch are the `stop`
//!   and `resume` steps', or T3's (tasks 24 and 28); the runner's `watch` is the text check,
//!   which another task owns. A merged or closed pull request and a closed issue (`advance: a
//!   closed issue`) are carried out by the shared [`end_run`], [`abandon`] and
//!   [`end_own_merge`]; the cases here are Foundry's own.

use std::time::Duration;

use foundry_proto::factory::{IssueKey, RunEvent, RunId, SessionTurn};
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;

use super::activity::{MachineWaits, read_machine_waits};
use super::base_merge;
use super::binding::{self, Unbound};
use super::progress::{self, Seen, SendTries, pending_relaunch, read_progress};
use super::redraft::{Redrafted, redraft};
use super::resumed::{self, Carried};
use super::round::stuck_step;
use super::ruling::{self, Dispute};
use super::start::{self, StartStep};
use super::stuck::StuckCode;
use super::{
    ActionPayload, Closing, Issue, Progress, RunContext, RunError, Stop, abandon, apply_actions,
    closed_issue, closed_issue_live, end_own_merge, end_run, finish_building, finish_decision,
    finish_reason, go_stuck, machine_gone, orphaned, pending_send, progress_from,
    record_left_by_stop, record_send_typed, recorded_decision, recorded_reason, send_once,
    session_id, settle_pending_sends, stop_session, wind_up_orphaned, workspace_id,
};
use super::{feedback, gating};
use crate::factory::arbiter;
use crate::factory::github::read::is_safe_branch_name;
use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome, causes, names};
use crate::factory::ledger::steps;
use crate::factory::lifecycle::{Event as LifecycleEvent, State, transition};
use crate::factory::messages::{
    self, LastActivity, SESSION_GONE, WRONG_ACCOUNT, WRONG_ACCOUNT_PREFIX, prepare_session_text,
    prepared, time_limit_reason,
};
use crate::factory::placing;
use crate::factory::text::elapsed_ms;
use crate::sessions::STUCK_AFTER;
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
            state => Some(super::not_this_steps_state(run, state)),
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
    end_waits(ctx, run, seen, CauseStep::Advance, causes::SESSION_ENDED)?;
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
    issue: IssueKey,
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
/// the label and the release were done before `state_changed`, which is what says so. The pull
/// request it left is recorded first (`pr_left`). If that or the archive fails, it is retried.
fn end_needs_info(ctx: &RunContext<'_>, at: &Progress) -> Result<(), RunError> {
    stop_session(ctx, at)?;
    record_left_by_stop(ctx, &at.run, at.step)?;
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

pub(super) fn record_left_pull(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    step: CauseStep,
) -> Result<(), RunError> {
    if seen.last_pr.is_some() || !seen.left.is_empty() {
        return Ok(());
    }
    let Some(branch) = seen
        .last_branch
        .as_deref()
        .filter(|branch| is_safe_branch_name(branch))
    else {
        return Ok(());
    };
    let base = seen.base.as_deref().unwrap_or(&ctx.config.base);
    let pulls = ctx
        .tracker()?
        .open_pull_requests_on_head(ctx.repo(), branch)?;
    if let Some(pull) = start::newest_resumable_own_pull(ctx, pulls, base) {
        ctx.record(
            run,
            Event::PrLeft {
                pr: pull.number,
                url: pull.url,
            },
            &Cause::new(step, "pr-left"),
        )?;
    }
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
        end_waits(self.ctx, self.run, self.seen, step, causes::SESSION_AT_WORK)?;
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
        let owing = gating::Owing::unsent(self.ctx, &from, &events);
        let needed = owing.base_merge()?;
        let workspace = self
            .seen
            .worktree
            .as_deref()
            .or(self.seen.workspace.as_deref())
            .map(workspace_id)
            .transpose()?;
        let merged = match workspace {
            Some(workspace) => match base_merge::merge(self.ctx, workspace, needed.as_ref())? {
                Ok(merged) => merged,
                Err(stop) => {
                    let stop = Stop {
                        session_text: prepared(message),
                        ..stop
                    };
                    return self.stuck(at, StuckCode::SessionStuck, stop).map(Some);
                }
            },
            None => None,
        };
        let Some(failure) = owing.failure(None, merged.as_deref())? else {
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
        match redraft(ctx, self.run, pr, &pull, &self.cause("pr-set-draft"))? {
            Redrafted::Kept => {}
            Redrafted::Closed(now) => pull = now,
            Redrafted::Refused(unbound) => {
                return self.stuck(at, StuckCode::PrNotBound, unbound_stop(unbound, message));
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

fn last_activity(ctx: &RunContext<'_>, seen: &Seen, now_ms: u64) -> Option<LastActivity> {
    let session = session_id(seen.thread_id.as_deref()?).ok()?;
    let silent_before = match ctx.view.session_state(session)? {
        SessionState::Working if ctx.view.session_unread(session) => return None,
        SessionState::Working => return Some(LastActivity::Working),
        SessionState::Stuck => STUCK_AFTER,
        SessionState::Idle | SessionState::WaitingForYou => Duration::ZERO,
        SessionState::Starting
        | SessionState::Finished
        | SessionState::Failed
        | SessionState::Unreachable => return None,
    };
    let since = ctx.view.session_since(session)?;
    let silent_before = u64::try_from(silent_before.as_millis()).unwrap_or(u64::MAX);
    Some(LastActivity::Quiet {
        ms: elapsed_ms(since, now_ms).saturating_add(silent_before),
    })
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
        reason: time_limit_reason(worked, last_activity(ctx, &seen, now_ms)),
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
mod tests;
