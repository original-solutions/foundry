use std::collections::BTreeSet;
use std::time::Duration;

use foundry_proto::state::SessionState;

use super::{
    Archive, CHECKS_TIMED_OUT, CI_UNREAD_CHECKS, CI_UNREAD_PULL, ChecksSay, Gate, GateStep, Kind,
    Log, Mode, Move, Req, ReqKind, check_command, checks_read, checks_say, checks_timed_out,
    end_live_in, end_session_in, exhausted, failed_names, gone,
};
use crate::factory::gate;
use crate::factory::github::{
    CheckState, CheckStatus, Mergeable, OtherKind, PullRequest, PullRun, Tracker, TrackerError,
    actions_job,
};
use crate::factory::ledger::cut_output;
use crate::factory::ledger::events::Event;
use crate::factory::ledger::steps::{SessionStuck, Step};
use crate::factory::messages::{self, GateRuns};
use crate::factory::placing::Slots;
use crate::factory::receipt::{self, Verdict};
use crate::factory::runs::progress::{CiWaiting, PassRecord, Seen, parse_machine};
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{RunError, Stop, issue_detail, session_id, workspace_id};
use crate::factory::worker::{FactoryFile, Target, WorkerError, fleet_machine};
use crate::sessions::factory::{BODY_PATH, GateStart};

pub(super) struct Gated {
    pub(super) attempt: u32,
    pub(super) sha: String,
    pub(super) base: String,
    pub(super) setup_output: Option<String>,
    pub(super) runs: GateRuns,
}

#[derive(Default)]
struct CancelledRuns {
    restart: Vec<(PullRun, bool)>,
    going: BTreeSet<u64>,
    stopping: BTreeSet<u64>,
    rerunning: BTreeSet<u64>,
    failed: BTreeSet<String>,
}

type PassRead = (Vec<CheckStatus>, Event);

pub(super) enum Held {
    No,
    Unread(TrackerError),
    AtLimit(PassRead),
    Now(PassRead),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Evidence {
    Hidden,
    StillGoing,
    Cancelled,
}

fn evidence_of(check: &CheckStatus, run: &PullRun, rerun_from: u32) -> Evidence {
    let ended = run.status == "completed";
    let ours_ended = ended && run.run_attempt > rerun_from;
    let unreported = check.state == CheckState::Missing && check.conclusion.is_empty();
    if ended && run.conclusion.as_deref() != Some("cancelled") {
        Evidence::Hidden
    } else if check.state == CheckState::Pending {
        Evidence::StillGoing
    } else if ours_ended {
        Evidence::Cancelled
    } else if ended || unreported {
        Evidence::StillGoing
    } else {
        Evidence::Hidden
    }
}

impl CancelledRuns {
    fn explains_every_failure(&self, repo: &str, checks: &[CheckStatus]) -> bool {
        checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .all(|check| self.explains(repo, check))
    }

    fn explains(&self, repo: &str, check: &CheckStatus) -> bool {
        let cancelled = check.conclusion == "cancelled";
        match run_of(repo, check) {
            Some(id) if cancelled => self.restarts(id) || self.going.contains(&id),
            Some(id) => {
                (self.restarts(id) || self.stopping.contains(&id)) && !self.had_failed(check)
            }
            None => cancelled && !(self.restart.is_empty() && self.going.is_empty()),
        }
    }

    fn had_failed(&self, check: &CheckStatus) -> bool {
        self.failed.contains(&check_command(&check.name))
    }

    fn restarts(&self, id: u64) -> bool {
        self.restart.iter().any(|(run, _)| run.id == id)
    }

    fn holds_a_pass(&self, repo: &str, checks: &[CheckStatus]) -> bool {
        !self.stopping.is_empty()
            || checks
                .iter()
                .filter_map(|check| run_of(repo, check))
                .any(|id| self.restarts(id) || self.rerunning.contains(&id))
    }
}

fn run_of(repo: &str, check: &CheckStatus) -> Option<u64> {
    let url = check.url.as_deref()?;
    actions_job(repo, url).map(|(run, _)| run)
}

pub(super) fn is_refusal(error: &TrackerError) -> bool {
    matches!(
        error,
        TrackerError::NotFound { .. }
            | TrackerError::Other {
                kind: OtherKind::Failed | OtherKind::InvalidArgument | OtherKind::Parse,
                ..
            }
    )
}

const REREAD_FLOOR: Duration = Duration::from_secs(5 * 60);
const GATE_VERDICT: &str = "the gate's verdict";
const SESSION_START: &str = "the gate session's start";
const CRITERIA_CHANGED: &str = "the issue's acceptance criteria changed since the gate was placed";

pub(super) struct Budget {
    since: Option<(u64, u64)>,
    limit: Duration,
    reread: bool,
}

impl Gated {
    fn in_ci(wait: &CiWaiting, checks: &[String]) -> Self {
        Gated {
            attempt: wait.attempt,
            sha: wait.sha.clone(),
            base: wait.base.clone(),
            setup_output: None,
            runs: GateRuns::Checks(checks.to_vec()),
        }
    }
}

impl Gate<'_, '_> {
    pub(super) fn begin_ci(
        &self,
        attempt: u32,
        pull: PullRequest,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        let head = pull.head_sha.to_lowercase();
        self.wait_in_ci(attempt, head, pull.base_ref.to_string())?;
        let (seen, log) = self.fresh()?;
        let wait = log
            .ci_wait()
            .cloned()
            .ok_or_else(|| RunError::Invalid("the CI wait is not on record".into()))?;
        self.wait_ci(&seen, &log, &wait, Some(pull), turn, slots)
    }

    pub(super) fn wait_ci(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
        pull: Option<PullRequest>,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        let attempt = wait.attempt;
        if let Some(step) = self.resume_session_stuck(log, attempt)? {
            return Ok(step);
        }
        let budget = self.checks_budget(log);
        let pull = match pull {
            Some(pull) => Some(pull),
            None => match self.read_pull(&budget, attempt)? {
                Ok(pull) => pull,
                Err(step) => return Ok(step),
            },
        };
        let Some(pull) = pull else {
            return match self.unbound(seen, None)? {
                Some(step) => Ok(step),
                None => Err(gone()),
            };
        };
        if !pull.open {
            return self.pr_ended(seen, &pull);
        }
        if let Some(step) = self.finish_exhausted_session_could_not_run(log, attempt)? {
            return Ok(step);
        }
        if let Some(step) = self.ci_moved(seen, log, &budget, wait, &pull)? {
            return Ok(step);
        }
        if let Some(step) = self.gate_session(
            log,
            &Gated::in_ci(wait, &self.ctx.config.required_checks),
            &pull,
            turn,
            slots,
        )? {
            return Ok(step);
        }
        let ci_decided = seen
            .checks_failed
            .as_ref()
            .is_some_and(|failed| failed.attempt == Some(attempt))
            || seen
                .checks_timed_out
                .as_ref()
                .is_some_and(|timed| timed.attempt == Some(attempt));
        if !ci_decided {
            if log.failing.get(&attempt).and_then(|kind| Kind::of(kind)) == Some(Kind::Review) {
                if let Some(step) = self.drop_session(attempt, log)? {
                    return Ok(step);
                }
                return self.send_back(attempt, Kind::Review, turn);
            }
            if self.ctx.config.review_gate
                && let Some(req) = log
                    .reviews
                    .reqs
                    .iter()
                    .rev()
                    .find(|req| {
                        req.attempt == attempt
                            && req.session
                            && !req.cnr
                            && !req.dropped
                            && req.ended.is_some()
                    })
                    .filter(|req| {
                        log.saved.iter().any(|round| {
                            round.k == req.k
                                && round.saved.status == "open"
                                && round.saved.head.eq_ignore_ascii_case(&wait.sha)
                        })
                    })
                    .cloned()
            {
                return self.settle_review(req, turn);
            }
            if self.council()
                && let Some(req) = log.council_with_findings(attempt, &wait.sha)
            {
                return self.settle_council(req.clone(), turn);
            }
        }
        let state = self.ctx.view.session_state(self.session);
        let required = &self.ctx.config.required_checks;
        let (checks, read) = match self
            .read_ci(seen, log, &budget, wait, required, &pull, state, turn)?
        {
            Err(GateStep::ChecksPending)
                if self.ctx.config.review_gate && !self.review_passed(log, attempt, &wait.sha) =>
            {
                return self.review_while_ci_pending(attempt, &wait.sha, turn);
            }
            Err(step) => return Ok(step),
            Ok(passed) => passed,
        };
        if !pull.is_draft && !seen.ready_outside {
            self.record(
                Event::PrReadyOutside {
                    pr: self.pr,
                    by: None,
                },
                "pr-ready-outside",
                attempt,
            )?;
        }
        let lines: Vec<(String, i32)> =
            checks.iter().map(|check| (check.name.clone(), 0)).collect();
        self.ci_lines(attempt, &lines)?;
        if !seen.passed_attempts.contains(&attempt) {
            if self.ctx.config.review_gate {
                let ms = self.wait_reading(log.checks_wait)?.map_or(0, |waited| {
                    u64::try_from(waited.as_millis()).unwrap_or(u64::MAX)
                });
                self.write(&Step::ChecksSpent { ms }, "checks-spent", Some(attempt))?;
            }
            self.write(
                &Step::GatePassed {
                    sha: wait.sha.clone(),
                    n: u32::try_from(lines.len()).unwrap_or(u32::MAX),
                },
                "gate-passed",
                Some(attempt),
            )?;
        }
        self.record(read, "required-checks-read", attempt)?;
        let (seen, log) = self.fresh()?;
        let pass = seen
            .pass
            .clone()
            .ok_or_else(|| RunError::Invalid("the pass is not on record".into()))?;
        self.after_pass(&seen, &log, &pass, state, turn)
    }

    pub(super) fn reread_after_review(
        &self,
        seen: &Seen,
        log: &Log,
        pass: &PassRecord,
        state: Option<SessionState>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let attempt = pass.attempt;
        let wait = log
            .ci_of(attempt)
            .ok_or_else(|| RunError::Invalid("the CI wait is not on record".into()))?;
        let since = match log.reread_since {
            Some(since) => since,
            None => {
                let (generation, ms) = self.reading()?;
                self.write(
                    &Step::ChecksRereading {
                        attempt,
                        generation,
                        ms,
                    },
                    "checks-rereading",
                    Some(attempt),
                )?;
                (generation, ms)
            }
        };
        let budget = self.reread_budget(log, since);
        let pull = match self.read_pull(&budget, attempt)? {
            Ok(pull) => pull,
            Err(step) => return Ok(step),
        };
        let Some(pull) = pull.filter(|pull| pull.open) else {
            return self.finish_pass(pass, false);
        };
        let head = pull.head_sha.to_lowercase();
        if head != pass.sha {
            if let Some(step) = self.drop_reviews(pass, log)? {
                return Ok(step);
            }
            return self.head_moved(attempt, &pull, log, Move::Spent);
        }
        let required = match &self.ctx.config.required_checks {
            names if names.is_empty() => &log.ci_passed_checks(attempt),
            names => names,
        };
        match self.read_ci(seen, log, &budget, wait, required, &pull, state, turn)? {
            Err(step) => Ok(step),
            Ok((_, read)) => {
                self.record(read, "required-checks-read", attempt)?;
                self.finish_pass(pass, true)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read_ci(
        &self,
        seen: &Seen,
        log: &Log,
        budget: &Budget,
        wait: &CiWaiting,
        required: &[String],
        pull: &PullRequest,
        state: Option<SessionState>,
        turn: Option<u64>,
    ) -> Result<Result<PassRead, GateStep>, RunError> {
        let attempt = wait.attempt;
        if let Some(failed) = seen
            .checks_failed
            .as_ref()
            .filter(|failed| failed.attempt == Some(attempt))
        {
            let names: Vec<String> = failed
                .failed
                .iter()
                .map(|check| check.name.clone())
                .collect();
            let step = self.checks_failed(attempt, pull.clone(), state, turn, None, &names)?;
            return Ok(Err(step));
        }
        if let Some(timed) = seen
            .checks_timed_out
            .as_ref()
            .filter(|timed| timed.attempt == Some(attempt))
        {
            return self.checks_ran_out(timed.missing).map(Err);
        }
        if pull.mergeable == Mergeable::Conflicting {
            return self.conflicted(seen, attempt, pull.clone(), turn).map(Err);
        }
        let checks = match self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), &wait.sha, required)
        {
            Ok(checks) => checks,
            Err(error) => {
                return self
                    .ci_unread(budget, attempt, CI_UNREAD_CHECKS, error)
                    .map(Err);
            }
        };
        let read = checks_read(&wait.sha, &checks, true);
        let step = match checks_say(&checks) {
            ChecksSay::Passed => {
                let unread = !budget.reread && passed_read(seen, wait).is_none();
                if !self.pass_can_change(log, wait, &checks, unread.then(|| read.clone()))?
                    || self.wait_ran_out(budget, attempt)?
                {
                    return Ok(Ok((checks, read)));
                }
                GateStep::ChecksPending
            }
            ChecksSay::Failed => {
                if let Some(step) = self.ci_reread(seen, log, budget, wait)? {
                    return Ok(Err(step));
                }
                let can_change = self.failures_can_change(log, wait, &checks)?;
                let held = self.held_pass(seen, wait, &checks)?;
                if !can_change && matches!(held, Held::No) {
                    let names = failed_names(&checks);
                    return self
                        .checks_failed(attempt, pull.clone(), state, turn, Some(read), &names)
                        .map(Err);
                }
                return self.pending_or_held(budget, attempt, &checks, read, held);
            }
            ChecksSay::Waiting => {
                if checks
                    .iter()
                    .any(|check| check.state == CheckState::Missing)
                {
                    self.pass_can_change(log, wait, &checks, None)?;
                }
                let held = self.held_pass(seen, wait, &checks)?;
                return self.pending_or_held(budget, attempt, &checks, read, held);
            }
        };
        Ok(Err(step))
    }

    pub(super) fn held_pass(
        &self,
        seen: &Seen,
        wait: &CiWaiting,
        checks: &[CheckStatus],
    ) -> Result<Held, RunError> {
        let Some(passed) = passed_read(seen, wait) else {
            return Ok(Held::No);
        };
        let (_, log) = self.fresh()?;
        let repo = self.ctx.repo();
        let mut reran = Vec::new();
        for check in checks.iter().filter(|c| c.state != CheckState::Passed) {
            if check.state == CheckState::Failed && check.conclusion != "cancelled" {
                return Ok(Held::No);
            }
            let recorded = || passed.iter().find(|read| read.name == check.name);
            let run = run_of(repo, check).or_else(|| run_of(repo, recorded()?));
            let Some((id, &from)) =
                run.and_then(|id| Some((id, log.reruns.get(&(wait.attempt, id))?)))
            else {
                return Ok(Held::No);
            };
            reran.push((check, id, from));
        }
        let runs = match self.ctx.tracker()?.newest_pull_runs(repo, &wait.sha) {
            Ok(runs) => runs,
            Err(error) => {
                self.warn_not_rerun(&wait.sha, &error);
                return Ok(if is_refusal(&error) {
                    Held::No
                } else {
                    Held::Unread(error)
                });
            }
        };
        let weakest = reran
            .into_iter()
            .map(|(check, id, from)| {
                runs.iter()
                    .find(|run| run.id == id)
                    .map_or(Evidence::Hidden, |run| evidence_of(check, run, from))
            })
            .min();
        let held = || (passed.clone(), checks_read(&wait.sha, passed, true));
        Ok(match weakest {
            Some(Evidence::Cancelled) => Held::Now(held()),
            Some(Evidence::StillGoing) => Held::AtLimit(held()),
            Some(Evidence::Hidden) | None => Held::No,
        })
    }

    fn pending_or_held(
        &self,
        budget: &Budget,
        attempt: u32,
        checks: &[CheckStatus],
        read: Event,
        held: Held,
    ) -> Result<Result<PassRead, GateStep>, RunError> {
        match held {
            Held::Now(held) => Ok(Ok(held)),
            Held::AtLimit(held) => Ok(if self.wait_ran_out(budget, attempt)? {
                Ok(held)
            } else {
                Err(GateStep::ChecksPending)
            }),
            Held::No | Held::Unread(_) => {
                self.checks_pending(budget, attempt, checks, read).map(Err)
            }
        }
    }

    fn failures_can_change(
        &self,
        log: &Log,
        wait: &CiWaiting,
        checks: &[CheckStatus],
    ) -> Result<bool, RunError> {
        let mut cancelled = match self.cancelled_runs(log, wait.attempt, &wait.sha)? {
            Ok(Some(cancelled)) => cancelled,
            Ok(None) => return Ok(false),
            Err(error) => {
                self.warn_not_rerun(&wait.sha, &error);
                return Ok(!is_refusal(&error));
            }
        };
        let repo = self.ctx.repo();
        if cancelled.explains_every_failure(repo, checks) {
            self.start_again(wait.attempt, &wait.sha, &mut cancelled)?;
        }
        Ok(cancelled.explains_every_failure(repo, checks))
    }

    pub(super) fn failures_were_cancelled(
        &self,
        log: &Log,
        attempt: u32,
        sha: &str,
        checks: &[CheckStatus],
    ) -> Result<bool, RunError> {
        match self.cancelled_runs(log, attempt, sha)? {
            Ok(cancelled) => Ok(cancelled.is_some_and(|cancelled| {
                cancelled.explains_every_failure(self.ctx.repo(), checks)
            })),
            Err(error) if is_refusal(&error) => {
                self.warn_not_rerun(sha, &error);
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn pass_can_change(
        &self,
        log: &Log,
        wait: &CiWaiting,
        checks: &[CheckStatus],
        unread: Option<Event>,
    ) -> Result<bool, RunError> {
        let mut cancelled = match self.cancelled_runs(log, wait.attempt, &wait.sha)? {
            Ok(Some(cancelled)) => cancelled,
            Ok(None) => return Ok(false),
            Err(error) => {
                self.warn_not_rerun(&wait.sha, &error);
                if is_refusal(&error) {
                    return Ok(false);
                }
                if let Some(read) = unread {
                    self.record(read, "required-checks-read", wait.attempt)?;
                }
                return Ok(true);
            }
        };
        if let Some(read) = unread
            && !cancelled.restart.is_empty()
        {
            self.record(read, "required-checks-read", wait.attempt)?;
        }
        let unanswered = self.start_again(wait.attempt, &wait.sha, &mut cancelled)?;
        Ok(unanswered.is_some() || cancelled.holds_a_pass(self.ctx.repo(), checks))
    }

    fn cancelled_runs(
        &self,
        log: &Log,
        attempt: u32,
        sha: &str,
    ) -> Result<Result<Option<CancelledRuns>, TrackerError>, RunError> {
        if log.failed_in_ci_before(attempt, sha).next().is_none() {
            return Ok(Ok(None));
        }
        let runs = match self.ctx.tracker()?.newest_pull_runs(self.ctx.repo(), sha) {
            Ok(runs) => runs,
            Err(error) => return Ok(Err(error)),
        };
        let mut cancelled = CancelledRuns {
            failed: log
                .failed_in_ci_before(attempt, sha)
                .flat_map(|earlier| log.failed_lines_of(earlier.attempt))
                .collect(),
            ..CancelledRuns::default()
        };
        for run in runs {
            let started = log.reruns.get(&(attempt, run.id));
            if run.status != "completed" {
                cancelled.going.insert(run.id);
                let stopped = log.cancelled.get(&run.id);
                if stopped.is_some_and(|&(_, of)| of == run.run_attempt) {
                    cancelled.stopping.insert(run.id);
                }
                if started.is_some() {
                    cancelled.rerunning.insert(run.id);
                }
            } else if run.conclusion.as_deref() == Some("cancelled")
                && started.is_none_or(|&of| of >= run.run_attempt)
            {
                let recorded = started == Some(&run.run_attempt);
                cancelled.restart.push((run, recorded));
            }
        }
        Ok(Ok(Some(cancelled)))
    }

    fn start_again(
        &self,
        attempt: u32,
        sha: &str,
        cancelled: &mut CancelledRuns,
    ) -> Result<Option<TrackerError>, RunError> {
        let mut unanswered = None;
        for (run, recorded) in std::mem::take(&mut cancelled.restart) {
            if !recorded {
                self.write(
                    &Step::CiRerunning {
                        attempt,
                        run: run.id,
                        run_attempt: run.run_attempt,
                    },
                    "ci-rerunning",
                    Some(attempt),
                )?;
            }
            if let Err(error) = self.ctx.tracker()?.rerun_pull_run(self.ctx.repo(), run.id) {
                self.warn_not_rerun(sha, &error);
                if is_refusal(&error) {
                    continue;
                }
                unanswered = Some(error);
            }
            cancelled.restart.push((run, true));
        }
        Ok(unanswered)
    }

    fn warn_not_rerun(&self, sha: &str, error: &TrackerError) {
        let error = crate::secrets::redact(&error.to_string());
        tracing::warn!(
            project = %self.ctx.project.id,
            run = %self.run,
            sha,
            "factory: the pull request's cancelled workflow runs could not be started again: \
             {error}"
        );
    }

    fn read_pull(
        &self,
        budget: &Budget,
        attempt: u32,
    ) -> Result<Result<Option<PullRequest>, GateStep>, RunError> {
        match self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr) {
            Ok(pull) => Ok(Ok(pull)),
            Err(error) => self
                .ci_unread(budget, attempt, CI_UNREAD_PULL, error)
                .map(Err),
        }
    }

    pub(super) fn checks_budget(&self, log: &Log) -> Budget {
        Budget {
            since: log.checks_wait,
            limit: self.checks_limit(),
            reread: false,
        }
    }

    fn reread_budget(&self, log: &Log, since: (u64, u64)) -> Budget {
        let limit = self.checks_limit();
        Budget {
            since: Some(since),
            limit: limit
                .saturating_sub(log.checks_spent)
                .max(REREAD_FLOOR.min(limit)),
            reread: true,
        }
    }

    fn checks_limit(&self) -> Duration {
        let minutes = self.ctx.config.limits.checks_minutes;
        Duration::from_secs(minutes.saturating_mul(60))
    }

    fn ci_moved(
        &self,
        seen: &Seen,
        log: &Log,
        budget: &Budget,
        wait: &CiWaiting,
        pull: &PullRequest,
    ) -> Result<Option<GateStep>, RunError> {
        if log.moved.contains(&wait.attempt) {
            return self
                .head_moved(wait.attempt, pull, log, log.move_kind(wait.attempt))
                .map(Some);
        }
        let head = pull.head_sha.to_lowercase();
        if head == wait.sha && pull.base_ref == wait.base {
            return Ok(None);
        }
        if pull.base_ref != wait.base
            && let Some(step) = self.unbound(seen, Some(pull))?
        {
            return Ok(Some(step));
        }
        if self.ctx.config.review_gate {
            return self.ci_head_moved(seen, log, budget, wait, pull).map(Some);
        }
        Ok(Some(self.head_moved(
            wait.attempt,
            pull,
            log,
            Move::Spent,
        )?))
    }

    fn ci_head_moved(
        &self,
        seen: &Seen,
        log: &Log,
        budget: &Budget,
        wait: &CiWaiting,
        pull: &PullRequest,
    ) -> Result<GateStep, RunError> {
        let attempt = wait.attempt;
        let decided = seen.passed_attempts.contains(&attempt)
            || seen
                .checks_failed
                .as_ref()
                .is_some_and(|failed| failed.attempt == Some(attempt))
            || log
                .reviews
                .reqs
                .iter()
                .any(|req| req.attempt == attempt && req.review_started);
        if log.free_moves.contains(&attempt) {
            return self.head_moved(attempt, pull, log, Move::Free);
        }
        if decided || log.moved.contains(&attempt) {
            return self.head_moved(attempt, pull, log, Move::Spent);
        }
        let required = &self.ctx.config.required_checks;
        let checks = match self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), &wait.sha, required)
        {
            Ok(checks) => checks,
            Err(error) => return self.ci_unread(budget, attempt, CI_UNREAD_CHECKS, error),
        };
        let kind = if checks_pending_after_move(&checks) {
            Move::Free
        } else {
            Move::Spent
        };
        self.head_moved(attempt, pull, log, kind)
    }

    pub(super) fn head_moved(
        &self,
        attempt: u32,
        pull: &PullRequest,
        log: &Log,
        kind: Move,
    ) -> Result<GateStep, RunError> {
        let head = pull.head_sha.to_lowercase();
        let kind = if log.moved.contains(&attempt) {
            log.move_kind(attempt)
        } else {
            kind
        };
        let free = kind == Move::Free;
        if !pull.is_draft
            && let Some(step) = self.back_to_draft(pull)?
        {
            return Ok(step);
        }
        if free {
            self.moved(attempt, &head, log, kind)?;
        }
        if let Some(step) = self.drop_reviews_for(attempt, log)? {
            return Ok(step);
        }
        let (_, log) = self.fresh()?;
        if let Some(step) = self.drop_session(attempt, &log)? {
            return Ok(step);
        }
        if !free {
            self.moved(attempt, &head, &log, kind)?;
        }
        self.after_moved(attempt, &log, kind)
    }

    pub(super) fn ci_reread(
        &self,
        seen: &Seen,
        log: &Log,
        budget: &Budget,
        wait: &CiWaiting,
    ) -> Result<Option<GateStep>, RunError> {
        let now = match self.read_pull(budget, wait.attempt)? {
            Ok(Some(now)) => now,
            Ok(None) => return Err(gone()),
            Err(step) => return Ok(Some(step)),
        };
        self.ci_moved(seen, log, budget, wait, &now)
    }

    fn ci_unread(
        &self,
        budget: &Budget,
        attempt: u32,
        what: &str,
        error: TrackerError,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(budget, attempt)? {
            return Err(error.into());
        }
        let minutes = self.ctx.config.limits.checks_minutes;
        self.stuck(
            StuckCode::ChecksTimedOut,
            Stop::new(format!("{what} could not be read within {minutes} minutes")),
        )
    }

    fn wait_ran_out(&self, budget: &Budget, attempt: u32) -> Result<bool, RunError> {
        let waited = match self.wait_reading(budget.since)? {
            Ok(waited) => waited,
            Err((generation, now)) => {
                let (restart, reason) = if budget.reread {
                    (
                        Step::ChecksRereading {
                            attempt,
                            generation,
                            ms: now,
                        },
                        "checks-rereading",
                    )
                } else {
                    (
                        Step::ChecksWaiting {
                            generation,
                            ms: now,
                        },
                        "checks-waiting",
                    )
                };
                self.write(&restart, reason, Some(attempt))?;
                Duration::ZERO
            }
        };
        Ok(waited >= budget.limit)
    }

    pub(super) fn checks_pending(
        &self,
        budget: &Budget,
        attempt: u32,
        checks: &[CheckStatus],
        read: Event,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(budget, attempt)? {
            return Ok(GateStep::ChecksPending);
        }
        let missing = checks
            .iter()
            .any(|check| check.state == CheckState::Missing);
        self.record(read, CHECKS_TIMED_OUT, attempt)?;
        self.checks_ran_out(missing)
    }

    pub(super) fn checks_ran_out(&self, missing: bool) -> Result<GateStep, RunError> {
        let minutes = self.ctx.config.limits.checks_minutes;
        self.stuck(
            StuckCode::ChecksTimedOut,
            Stop::new(checks_timed_out(minutes, missing)),
        )
    }

    pub(super) fn ci_lines(&self, attempt: u32, lines: &[(String, i32)]) -> Result<(), RunError> {
        let (_, log) = self.fresh()?;
        for (name, exit_code) in lines {
            let command = check_command(name);
            let written = log.lines.iter().any(|(line_attempt, line, code)| {
                *line_attempt == attempt && *line == command && *code == i64::from(*exit_code)
            });
            if written {
                continue;
            }
            self.record(
                Event::GateCommand {
                    attempt,
                    command,
                    exit_code: *exit_code,
                    duration_ms: 0,
                },
                "gate-command",
                attempt,
            )?;
        }
        if !log.finished.contains(&attempt) {
            self.record(
                Event::GateFinished {
                    attempt,
                    total_ms: 0,
                },
                "gate-finished",
                attempt,
            )?;
        }
        Ok(())
    }

    pub(super) fn read_checks(
        &self,
        ci: bool,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, RunError> {
        Ok(read_required_checks(
            self.ctx.tracker()?,
            self.ctx.repo(),
            sha,
            names,
            ci,
        )?)
    }

    pub(super) fn wait_local(
        &self,
        setup: &Req,
        commands: &[String],
        pull: &PullRequest,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if let Some(step) = self.resume_session_stuck(&log, setup.attempt)? {
            return Ok(step);
        }
        if let Some(step) = self.finish_exhausted_session_could_not_run(&log, setup.attempt)? {
            return Ok(step);
        }
        let gated = Gated {
            attempt: setup.attempt,
            sha: setup.sha.clone(),
            base: setup.base.clone(),
            setup_output: setup.ended.as_ref().map(|(_, tail)| tail.clone()),
            runs: GateRuns::Commands(commands.to_vec()),
        };
        if let Some(step) = self.gate_session(&log, &gated, pull, turn, slots)? {
            return Ok(step);
        }
        self.pass_gated(setup, commands, pull, turn)
    }

    fn gate_session(
        &self,
        log: &Log,
        gated: &Gated,
        pull: &PullRequest,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<Option<GateStep>, RunError> {
        let attempt = gated.attempt;
        let held = self.held_session(log, attempt).cloned();
        if !self.ctx.config.review_gate {
            if let Some(step) = self.drop_reviews_for(attempt, log)? {
                return Ok(Some(step));
            }
            let (_, log) = self.fresh()?;
            if self.held_session(&log, attempt).is_some() {
                return self.drop_session(attempt, &log);
            }
            return Ok(None);
        }
        let Some(req) = held else {
            return self.place_session(log, gated, slots).map(Some);
        };
        match req.receipt {
            Some(true) if !req.held() && log.setup_req(attempt).is_some() => {
                return self.place_session(log, gated, slots).map(Some);
            }
            Some(true) => {
                end_live_in(self.ctx, &req)?;
                return Ok(None);
            }
            Some(false) => {
                return self
                    .fail_attempt(req.attempt, Kind::Receipt, Some(pull.clone()), turn)
                    .map(Some);
            }
            None => {}
        }
        if !req.held() {
            return self
                .session_lost(&req, "the gate session's workspace is gone")
                .map(Some);
        }
        self.read_session(&req, gated, pull, turn)
    }

    fn finish_exhausted_session_could_not_run(
        &self,
        log: &Log,
        attempt: u32,
    ) -> Result<Option<GateStep>, RunError> {
        let gate_spent = log
            .gates
            .active_cnr()
            .is_some_and(|cnr| cnr.attempt == attempt && exhausted(cnr.failures));
        if gate_spent {
            return self.wait_out_could_not_run(ReqKind::Gate, log, attempt);
        }
        let review_spent = log
            .reviews
            .active_cnr()
            .is_some_and(|cnr| cnr.attempt == attempt && exhausted(cnr.failures));
        if review_spent {
            return self.wait_out_could_not_run(ReqKind::Review, log, attempt);
        }
        Ok(None)
    }

    fn held_session<'l>(&self, log: &'l Log, attempt: u32) -> Option<&'l Req> {
        log.session_req(attempt).filter(|req| !req.cnr)
    }

    pub(super) fn resume_session_stuck(
        &self,
        log: &Log,
        attempt: u32,
    ) -> Result<Option<GateStep>, RunError> {
        let Some(req) = self.held_session(log, attempt) else {
            return Ok(None);
        };
        match log.session_stuck.get(&req.k) {
            Some(&verdict) => self.session_stuck(req, verdict).map(Some),
            None => Ok(None),
        }
    }

    pub(super) fn session_stuck(
        &self,
        req: &Req,
        verdict: SessionStuck,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if !log.session_stuck.contains_key(&req.k) {
            self.write(
                &Step::GateSessionStuck {
                    attempt: req.attempt,
                    k: req.k,
                    verdict,
                },
                "gate-session-stuck",
                Some(req.attempt),
            )?;
        }
        self.stuck(verdict.into(), Stop::new(verdict.text()))
    }

    fn place_session(
        &self,
        log: &Log,
        gated: &Gated,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        let attempt = gated.attempt;
        if let Some(step) = self.wait_out_could_not_run(ReqKind::Gate, log, attempt)? {
            return Ok(step);
        }
        if slots.gates_free == 0 {
            self.queue(log, attempt, self.session_need(), false)?;
            return Ok(GateStep::Queued);
        }
        let (_, now) = self.fresh()?;
        let k = now.max_k + 1;
        let target = match self.place_on(self.session_need(), &gate::name(self.run, k)) {
            Ok(target) => target,
            Err(refused) => {
                if refused.waits() {
                    return self.waiting_for_room(&now, attempt, self.session_need(), &refused);
                }
                let reason = format!(
                    "no machine can take the gate: {}",
                    refused.reasons.join("; ")
                );
                return self.could_not_run(&now, attempt, k, &reason);
            }
        };
        let criteria = self.attempt_criteria()?;
        slots.gates_free -= 1;
        self.write(
            &Step::GateSessionRequested {
                attempt,
                k,
                head: gated.sha.clone(),
                base: gated.base.clone(),
                target: target.to_string(),
                criteria: criteria.clone(),
            },
            "gate-session-requested",
            Some(attempt),
        )?;
        let req = Req {
            attempt,
            k,
            sha: gated.sha.clone(),
            base: gated.base.clone(),
            machine: target.to_string(),
            session: true,
            criteria,
            ..Req::default()
        };
        self.open_session(&req, &gated.runs)
    }

    fn open_session(&self, req: &Req, runs: &GateRuns) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let target: Target = req
            .machine
            .parse()
            .map_err(|_| RunError::Invalid(format!("the gate's machine {:?}", req.machine)))?;
        let workspace = match &req.created {
            Some(id) => workspace_id(id)?,
            None => match self.session_workspace(req, target)? {
                Ok(id) => id,
                Err(error) => return self.create_refused(req, &error),
            },
        };
        if req.session_id.is_none()
            && let Some(found) = ctx.view.session_of(workspace)
            && !req.retired.contains(&found.body.id.0.to_string())
            && ctx.view.session_turn(found.body.id).is_some()
        {
            self.write(
                &Step::GateSessionStarted {
                    k: req.k,
                    session: found.body.id.0.to_string(),
                },
                "gate-session-started",
                Some(req.attempt),
            )?;
            return Ok(GateStep::Running);
        }
        if req.session_id.is_none() {
            if let Some(step) = self.waits_to_hear(fleet_machine(target)?)? {
                return Ok(step);
            }
            let issue_body = self.attempt_issue_body()?;
            if !self.has_the_criteria(&issue_body, &req.criteria)? {
                return self.session_lost(req, CRITERIA_CHANGED);
            }
            let start = GateStart {
                project: ctx.project.id,
                model: ctx.settings.fleet.model.clone(),
                effort: ctx.settings.fleet.effort.clone(),
            };
            match ctx.worker()?.start_gate_session(
                workspace,
                start,
                messages::gate_session_first(BODY_PATH, &req.criteria, &issue_body, runs),
            ) {
                Ok(session) => self.write(
                    &Step::GateSessionStarted {
                        k: req.k,
                        session: session.0.to_string(),
                    },
                    "gate-session-started",
                    Some(req.attempt),
                )?,
                Err(WorkerError::Unreachable(_)) => return Ok(GateStep::Running),
                Err(error) => {
                    let (_, log) = self.fresh()?;
                    let fresh = log
                        .gates
                        .reqs
                        .iter()
                        .find(|held| held.k == req.k)
                        .cloned()
                        .unwrap_or_else(|| req.clone());
                    return self.session_lost(
                        &fresh,
                        &format!("the gate session could not be started: {error}"),
                    );
                }
            }
        }
        Ok(GateStep::Running)
    }

    fn has_the_criteria(&self, issue_body: &str, placed: &[String]) -> Result<bool, RunError> {
        let current = receipt::criteria(issue_body);
        if placed.is_empty() || current == placed {
            return Ok(true);
        }
        let as_the_ledger_holds = |criteria: &[String]| {
            self.hidden(&serde_json::json!(criteria).to_string(), SESSION_START)
        };
        Ok(as_the_ledger_holds(&current)? == as_the_ledger_holds(placed)?)
    }

    fn read_session(
        &self,
        req: &Req,
        gated: &Gated,
        pull: &PullRequest,
        turn: Option<u64>,
    ) -> Result<Option<GateStep>, RunError> {
        let ctx = self.ctx;
        let target: Target = req
            .machine
            .parse()
            .map_err(|_| RunError::Invalid(format!("the gate's machine {:?}", req.machine)))?;
        let machine = fleet_machine(target)?;
        let gone = gate::could_not_run(
            None,
            ctx.view.unreachable_for(Target::Machine(machine)),
            None,
        );
        if let Some(reason) = gone {
            return self.session_lost(req, &reason).map(Some);
        }
        let Some(started) = req.session_id.as_deref() else {
            return self.open_session(req, &gated.runs).map(Some);
        };
        match ctx.view.session_state(session_id(started)?) {
            None => self.unseen(req, Target::Machine(machine), None).map(Some),
            Some(SessionState::WaitingForYou) => {
                self.session_stuck(req, SessionStuck::Waited).map(Some)
            }
            Some(SessionState::Failed) => self
                .retry_turn(req, gated, "the gate session failed")
                .map(Some),
            Some(SessionState::Finished) => self.check_receipt(req, gated, pull, turn),
            Some(SessionState::Idle)
                if ctx
                    .view
                    .session_turn(session_id(started)?)
                    .is_some_and(|ended| ended.turn >= 1) =>
            {
                self.check_receipt(req, gated, pull, turn)
            }
            Some(_) => Ok(Some(GateStep::Running)),
        }
    }

    fn check_receipt(
        &self,
        req: &Req,
        gated: &Gated,
        pull: &PullRequest,
        turn: Option<u64>,
    ) -> Result<Option<GateStep>, RunError> {
        let ctx = self.ctx;
        let Some(created) = req.created.as_deref() else {
            return self.open_session(req, &gated.runs).map(Some);
        };
        let read = match ctx.worker()?.factory_file(
            workspace_id(created)?,
            FactoryFile::AcReceipt,
            &gated.sha,
        ) {
            Ok(read) => read,
            Err(WorkerError::Unreachable(_)) => return Ok(Some(GateStep::Running)),
            Err(error) => {
                return self
                    .session_lost(req, &format!("the receipt could not be read: {error}"))
                    .map(Some);
            }
        };
        if super::session_wrote(&read, req) {
            return self.session_stuck(req, SessionStuck::Wrote).map(Some);
        }
        let Some(text) = read.text.as_deref() else {
            if !read.too_large.is_empty() {
                let text = messages::receipt_failure_text(&[], &read.too_large);
                return self.reject(req, pull, turn, &text).map(Some);
            }
            return self
                .retry_turn(req, gated, "the gate session wrote no receipt")
                .map(Some);
        };
        let body = if req.criteria.is_empty() {
            issue_detail(ctx, self.issue)?.live(ctx)?.body
        } else {
            held_issue_body(&req.criteria)
        };
        let not_executed = gated
            .setup_output
            .as_deref()
            .map(|output| receipt::not_executed(text, output))
            .unwrap_or_default();
        let attempt = receipt::Attempt {
            issue_body: &body,
            receipt: text,
            blobs: &read.blobs,
            test_texts: &read.texts,
            not_executed: &not_executed,
        };
        let verdict = receipt::check(&attempt);
        if let Verdict::Rejected(rejections) = &verdict
            && names_none(&body, rejections)
        {
            return self
                .retry_turn(req, gated, "the receipt names none of the issue's criteria")
                .map(Some);
        }
        if !read.too_large.is_empty() {
            let text = messages::receipt_failure_text(&[], &read.too_large);
            return self.reject(req, pull, turn, &text).map(Some);
        }
        match verdict {
            Verdict::Absent => {
                if let Some(step) = self.drop_session(gated.attempt, &self.fresh()?.1)? {
                    return Ok(Some(step));
                }
                self.no_criteria().map(Some)
            }
            Verdict::Rejected(rejections) => {
                let text = messages::receipt_failure_text(&rejections, &[]);
                self.reject(req, pull, turn, &text).map(Some)
            }
            Verdict::Accepted => {
                let items = messages::needs_person_kept(
                    receipt::needs_a_person(&attempt)
                        .into_iter()
                        .map(|item| {
                            Ok(receipt::NeedsPerson {
                                criterion: self.hidden(&item.criterion, GATE_VERDICT)?,
                                what: self.hidden(&item.what, GATE_VERDICT)?,
                            })
                        })
                        .collect::<Result<Vec<_>, RunError>>()?,
                );
                if !items.is_empty() {
                    self.write(
                        &Step::GateReceiptNeedsPerson { k: req.k, items },
                        "gate-receipt-needs-person",
                        Some(req.attempt),
                    )?;
                }
                self.write(
                    &Step::GateReceiptPassed { k: req.k },
                    "gate-receipt-passed",
                    Some(req.attempt),
                )?;
                end_session_in(self.ctx, req)?;
                Ok(None)
            }
        }
    }

    fn reject(
        &self,
        req: &Req,
        pull: &PullRequest,
        turn: Option<u64>,
        text: &str,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if log.tail_of(req.k).is_none() {
            self.record(
                Event::GateCleanupFailed {
                    dir: gate::name(self.run, req.k),
                    error: cut_output(text).to_owned(),
                },
                "gate-output",
                req.attempt,
            )?;
        }
        self.write(
            &Step::GateReceiptFailed { k: req.k },
            "gate-receipt-failed",
            Some(req.attempt),
        )?;
        self.fail_attempt(req.attempt, Kind::Receipt, Some(pull.clone()), turn)
    }

    fn retry_turn(&self, req: &Req, gated: &Gated, reason: &str) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        let failures = log
            .could_not_run_count(ReqKind::Gate, req.attempt)
            .saturating_add(1);
        if exhausted(failures) {
            return self.could_not_run(&log, req.attempt, req.k, reason);
        }
        if let Some(machine) = parse_machine(&req.machine)
            && let Some(step) = self.waits_to_hear(machine)?
        {
            return Ok(step);
        }
        self.write(
            &Step::GateSessionRetried {
                attempt: req.attempt,
                k: req.k,
                failures,
                reason: reason.replace('\n', " "),
            },
            "gate-session-retried",
            Some(req.attempt),
        )?;
        end_session_in(self.ctx, req)?;
        let (_, log) = self.fresh()?;
        let fresh = log
            .gates
            .reqs
            .iter()
            .find(|held| held.k == req.k)
            .cloned()
            .unwrap_or_else(|| req.clone());
        self.open_session(&fresh, &gated.runs)
    }

    fn session_lost(&self, req: &Req, reason: &str) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if let Some(step) = self.drop_session(req.attempt, &log)? {
            return Ok(step);
        }
        let (_, log) = self.fresh()?;
        self.could_not_run(&log, req.attempt, req.k, reason)
    }

    fn open_sessions(log: &Log, attempt: u32) -> impl Iterator<Item = &Req> {
        log.gates
            .reqs
            .iter()
            .filter(move |req| req.session && req.attempt == attempt)
            .filter(|req| req.held())
    }

    pub(super) fn session_open(log: &Log, attempt: u32) -> bool {
        Self::open_sessions(log, attempt).next().is_some()
    }

    pub(super) fn drop_session(
        &self,
        attempt: u32,
        log: &Log,
    ) -> Result<Option<GateStep>, RunError> {
        if !Self::session_open(log, attempt) {
            return Ok(None);
        }
        for req in Self::open_sessions(log, attempt) {
            if req.receipt.is_none() {
                end_session_in(self.ctx, req)?;
            }
            if self.archive_gate(ReqKind::Gate, req, Mode::Place)? != Archive::Done {
                return Ok(Some(GateStep::NotReady));
            }
        }
        let (_, now) = self.fresh()?;
        if Self::session_open(&now, attempt) {
            return Ok(Some(GateStep::NotReady));
        }
        Ok(None)
    }
}

pub fn read_required_checks(
    tracker: &(impl Tracker + ?Sized),
    repo: &str,
    sha: &str,
    names: &[String],
    gate_in_ci: bool,
) -> Result<Vec<CheckStatus>, TrackerError> {
    if gate_in_ci {
        tracker.actions_checks(repo, sha, names)
    } else {
        tracker.checks(repo, sha, names)
    }
}

fn passed_read<'a>(seen: &'a Seen, wait: &CiWaiting) -> Option<&'a Vec<CheckStatus>> {
    let (sha, checks) = seen.attempt_reads.get(&wait.attempt)?;
    (sha.as_deref()? == wait.sha.to_lowercase()).then_some(checks)
}

fn checks_pending_after_move(checks: &[CheckStatus]) -> bool {
    let uncancelled: Vec<CheckStatus> = checks
        .iter()
        .cloned()
        .map(|mut check| {
            if check.state == CheckState::Failed && check.conclusion == "cancelled" {
                check.state = CheckState::Pending;
            }
            check
        })
        .collect();
    !checks.is_empty() && checks_say(&uncancelled) == ChecksSay::Waiting
}

fn names_none(body: &str, rejections: &[receipt::Rejection]) -> bool {
    let wanted: BTreeSet<String> = receipt::criteria(body).into_iter().collect();
    let missing = rejections
        .iter()
        .filter(|rejection| rejection.reason == receipt::Reason::Missing)
        .count();
    missing == wanted.len()
}

pub(super) fn held_issue_body(criteria: &[String]) -> String {
    let mut held = String::from("## Acceptance criteria\n\n");
    for criterion in criteria {
        held.push_str(&format!("- [ ] {criterion}\n"));
    }
    held
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director {
    use std::sync::Arc;

    use crate::factory::github::fake::{FakeGitHub, Op};
    use crate::factory::github::{CheckState, CheckStatus};
    use crate::factory::runs::gating::read_required_checks;

    const REPO: &str = "acme/widgets";
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn check(name: &str, state: CheckState, conclusion: &str) -> CheckStatus {
        CheckStatus {
            name: name.into(),
            state,
            conclusion: conclusion.into(),
            url: None,
        }
    }

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new("foundry-bot", Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub.put_checks(
            REPO,
            SHA,
            vec![check("lint", CheckState::Passed, "success")],
        );
        hub.put_actions_checks(
            REPO,
            SHA,
            vec![
                check("lint", CheckState::Failed, "failure"),
                check("test", CheckState::Pending, ""),
            ],
        );
        hub
    }

    fn names() -> Vec<String> {
        vec!["lint".into(), "test".into(), "e2e".into()]
    }

    #[test]
    fn a_project_that_gates_in_ci_reads_the_actions_checks_at_the_commit() {
        let hub = hub();
        let read = read_required_checks(&hub, REPO, SHA, &names(), true).unwrap();
        assert_eq!(
            read,
            vec![
                check("lint", CheckState::Failed, "failure"),
                check("test", CheckState::Pending, ""),
                check("e2e", CheckState::Missing, ""),
            ]
        );
        assert_eq!(hub.calls(), vec![(Op::ActionsChecks, SHA.to_owned())]);
    }

    #[test]
    fn a_project_that_does_not_gate_in_ci_reads_the_checks_at_the_commit() {
        let hub = hub();
        let read = read_required_checks(&hub, REPO, SHA, &names(), false).unwrap();
        assert_eq!(read[0], check("lint", CheckState::Passed, "success"));
        assert_eq!(
            read.iter().map(|c| c.state).collect::<Vec<_>>(),
            vec![CheckState::Passed, CheckState::Missing, CheckState::Missing]
        );
        assert_eq!(hub.calls(), vec![(Op::Checks, SHA.to_owned())]);
    }

    #[test]
    fn a_commit_with_no_checks_reads_each_name_as_missing() {
        let hub = hub();
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        for ci in [true, false] {
            let read = read_required_checks(&hub, REPO, other, &names(), ci).unwrap();
            assert_eq!(
                read.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
                vec!["lint", "test", "e2e"]
            );
            assert!(read.iter().all(|c| c.state == CheckState::Missing), "{ci}");
        }
    }
}
