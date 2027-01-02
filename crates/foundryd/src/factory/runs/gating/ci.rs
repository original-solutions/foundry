use std::collections::BTreeSet;
use std::time::Duration;

use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;

use super::{
    ARCHIVE_TRIES, Archive, CI_UNREAD_CHECKS, CI_UNREAD_PULL, ChecksSay, Gate, GateStep, Kind, Log,
    Mode, Move, Req, ReqKind, check_command, checks_decided, checks_read, checks_say,
    checks_timed_out, end_call, end_live_in, end_session_in, exhausted, failed_names, gone,
};
use crate::factory::gate;
use crate::factory::github::{CheckState, CheckStatus, CodeHost, PullRequest, TrackerError};
use crate::factory::ledger::events::{Event, causes};
use crate::factory::ledger::steps::{SessionStuck, Step};
use crate::factory::ledger::{OUTPUT_LIMIT, cut_output};
use crate::factory::messages::{self, GateRuns};
use crate::factory::placing::Slots;
use crate::factory::receipt::{self, Verdict};
use crate::factory::runs::progress::{CiWaiting, PassRecord, Seen};
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{CiRead, RunError, Stop, issue_detail, session_id, workspace_id};
use crate::factory::worker::{FactoryFile, Target, WorkerError, fleet_machine};
use crate::sessions::factory::{BODY_PATH, GateStart};

const CI_RUNS: &str = "the commit's CI runs";

pub(super) struct Gated {
    pub(super) attempt: u32,
    pub(super) sha: String,
    pub(super) base: String,
    pub(super) setup_output: Option<String>,
    pub(super) runs: GateRuns,
}

const REREAD_FLOOR: Duration = Duration::from_secs(5 * 60);
const UNREAD_FOR: Duration = Duration::from_secs(5 * 60);
const GATE_VERDICT: &str = "the gate's verdict";
const GATE_SESSION_START_LIMIT: Duration = Duration::from_secs(5 * 60);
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
        self.rerun_cancelled_ci(&head)?;
        let (generation, now) = self.reading()?;
        self.write(
            &Step::CiWaiting {
                attempt,
                head,
                generation,
                ms: now,
                base: pull.base_ref.to_string(),
            },
            "ci-waiting",
            Some(attempt),
        )?;
        let (seen, log) = self.fresh()?;
        let wait = log
            .ci_wait()
            .cloned()
            .ok_or_else(|| RunError::Invalid("the CI wait is not on record".into()))?;
        self.wait_ci(&seen, &log, &wait, Some(pull), turn, slots)
    }

    pub(super) fn left_before_ci(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        head: &str,
        base: &str,
    ) -> Result<Option<GateStep>, RunError> {
        let Some(pull) = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr)? else {
            return match self.unbound(seen, None)? {
                Some(step) => Ok(Some(step)),
                None => Err(gone()),
            };
        };
        if !pull.open {
            return self.pr_ended(seen, &pull).map(Some);
        }
        let since = self.reading()?;
        let unstarted = CiWaiting {
            attempt,
            sha: head.to_owned(),
            since,
            base: base.to_owned(),
        };
        let budget = Budget {
            since: Some(since),
            limit: self.checks_limit(),
            reread: false,
        };
        self.ci_moved(seen, log, &budget, &unstarted, &pull)
    }

    pub(super) fn rerun_cancelled_ci(&self, head: &str) -> Result<(), RunError> {
        let Err(error) = self
            .ctx
            .tracker()?
            .rerun_cancelled_pull_runs(self.ctx.repo(), head)
        else {
            return Ok(());
        };
        if !error.refused() {
            return Err(error.into());
        }
        let error = self.redacted(&error.into());
        tracing::warn!(run = %self.run, head, %error, "GitHub refused to rerun the cancelled CI runs of a commit");
        Ok(())
    }

    pub(super) fn cancel_ci(&self, sha: &str) {
        let cancelled = self.ctx.tracker().and_then(|tracker| {
            tracker
                .cancel_pull_runs(self.ctx.repo(), sha)
                .map_err(RunError::from)
        });
        if let Err(error) = cancelled {
            let error = self.redacted(&error);
            tracing::warn!(run = %self.run, sha, %error, "the CI runs of a commit sent back were not all cancelled");
        }
    }

    fn redacted(&self, error: &RunError) -> String {
        self.hidden(&error.to_string(), CI_RUNS)
            .unwrap_or_else(|_| "an error whose text could not be redacted".to_owned())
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
        let ci_decided = checks_decided(seen, |_, of| of == Some(attempt));
        if !ci_decided && self.conflict_holds(log, attempt, &pull)? {
            return self.conflicted(attempt, pull, turn);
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
        if !ci_decided {
            if log.failing.get(&attempt).and_then(|kind| Kind::of(kind)) == Some(Kind::Review) {
                if let Some(step) = self.drop_session(attempt, log)? {
                    return Ok(step);
                }
                return self.send_back(attempt, Kind::Review, turn);
            }
            if let Some(step) = self.settle_open_verdict(log, attempt, &wait.sha, turn)? {
                return Ok(step);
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
    ) -> Result<Result<(Vec<CheckStatus>, Event), GateStep>, RunError> {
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
        if self.conflict_holds(log, attempt, pull)? {
            return self.conflicted(attempt, pull.clone(), turn).map(Err);
        }
        let checks = match self.read_actions(budget, wait, required)? {
            Ok(checks) => checks,
            Err(step) => return Ok(Err(step)),
        };
        let read = checks_read(&wait.sha, &checks, true);
        let step = match checks_say(&checks) {
            ChecksSay::Passed => return Ok(Ok((checks, read))),
            ChecksSay::Failed => {
                if let Some(step) = self.ci_reread(seen, log, budget, wait)? {
                    return Ok(Err(step));
                }
                let names = failed_names(&checks);
                self.checks_failed(attempt, pull.clone(), state, turn, Some(read), &names)?
            }
            ChecksSay::Waiting => self.checks_pending(budget, attempt, &checks, read)?,
        };
        Ok(Err(step))
    }

    fn read_pull(
        &self,
        budget: &Budget,
        attempt: u32,
    ) -> Result<Result<Option<PullRequest>, GateStep>, RunError> {
        let read = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr);
        self.ci_answer(budget, attempt, CiRead::Pull, read)
    }

    fn read_actions(
        &self,
        budget: &Budget,
        wait: &CiWaiting,
        required: &[String],
    ) -> Result<Result<Vec<CheckStatus>, GateStep>, RunError> {
        let read = self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), &wait.sha, required);
        self.ci_answer(budget, wait.attempt, CiRead::Checks, read)
    }

    fn ci_answer<T>(
        &self,
        budget: &Budget,
        attempt: u32,
        kind: CiRead,
        read: Result<T, TrackerError>,
    ) -> Result<Result<T, GateStep>, RunError> {
        match read {
            Ok(answer) => {
                self.ctx.reads().ci_read_answered(self.run, kind);
                Ok(Ok(answer))
            }
            Err(error) => self.ci_unread(budget, attempt, kind, error).map(Err),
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
        let checks = match self.read_actions(budget, wait, required)? {
            Ok(checks) => checks,
            Err(step) => return Ok(step),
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
        self.after_moved(attempt, kind)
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
        kind: CiRead,
        error: TrackerError,
    ) -> Result<GateStep, RunError> {
        let now = self.ctx.clock.now();
        let failing = self
            .ctx
            .reads()
            .ci_read_failing_for(self.run, kind, attempt, now);
        let ran_out = self.wait_ran_out(budget, attempt)?;
        if !ran_out || failing < UNREAD_FOR.min(self.checks_limit()) {
            return Err(error.into());
        }
        let what = match kind {
            CiRead::Pull => CI_UNREAD_PULL,
            CiRead::Checks => CI_UNREAD_CHECKS,
        };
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
        self.record(read, causes::CHECKS_TIMED_OUT, attempt)?;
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
        if self.conflict_holds(&log, setup.attempt, pull)? {
            return self.conflicted(setup.attempt, pull.clone(), turn);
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
            self.queue(
                log,
                attempt,
                self.session_need(),
                false,
                crate::factory::placing::Floor::Any,
            )?;
            return Ok(GateStep::Queued);
        }
        let (_, now) = self.fresh()?;
        let k = now.max_k + 1;
        if let Some(reason) = self.reviewer_not_ready() {
            return self.could_not_run(&now, attempt, k, &reason);
        }
        let target = match self.place_on(self.session_need(), k)? {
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
        self.mark_reviewer(&now, attempt, k)?;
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
            for_council: self.council(),
            session: true,
            criteria,
            ..Req::default()
        };
        self.open_session(&req, &gated.runs)
    }

    fn open_session(&self, req: &Req, runs: &GateRuns) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let target = req.target()?;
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
            let comments = ctx.instructor_comments(self.issue)?;
            let issue_body = if comments.comments.is_empty() {
                self.attempt_issue_body()?
            } else {
                ctx.tracker()?.issue(ctx.repo(), self.issue)?.body
            };
            if !self.has_the_criteria(&issue_body, &req.criteria)? {
                return self.session_lost(req, CRITERIA_CHANGED);
            }
            let start = GateStart {
                project: ctx.project.id,
                model: ctx.settings.fleet.model.clone(),
                effort: ctx.settings.fleet.effort.clone(),
                run: Some(self.run.clone()),
            };
            let (_, log) = self.fresh()?;
            let first = match log.rejected_for_its_form(req) {
                None => messages::gate_session_first(
                    BODY_PATH,
                    &req.criteria,
                    &issue_body,
                    &comments,
                    runs,
                ),
                Some(rejected) => messages::gate_session_asked_again(
                    BODY_PATH,
                    &req.criteria,
                    &issue_body,
                    &comments,
                    runs,
                    rejected,
                ),
            };
            match ctx.worker()?.start_gate_session(workspace, start, first) {
                Ok(session) if req.retired.contains(&session.0.to_string()) => {
                    return Ok(self.end_surfaced(req)?.unwrap_or(GateStep::Running));
                }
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
        let target = req.target()?;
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
        let session = session_id(started)?;
        let state = ctx.view.session_state(session);
        if self.never_began(session) {
            let now = ctx.clock.now();
            let waited = ctx.reads().gate_session_stalled_for(self.run, session, now);
            if waited < GATE_SESSION_START_LIMIT {
                return Ok(Some(GateStep::Running));
            }
            if let Some(step) = self.end_surfaced(req)? {
                return Ok(Some(step));
            }
            let req = &Req {
                session_id: None,
                ..req.clone()
            };
            let step = self.retry_turn(
                req,
                gated,
                "the gate session did not start within 5 minutes",
            )?;
            ctx.reads().clear_gate_session_stalled(self.run);
            return Ok(Some(step));
        }
        ctx.reads().clear_gate_session_stalled(self.run);
        match state {
            None => self.unseen(req, Target::Machine(machine), None).map(Some),
            Some(SessionState::WaitingForYou) => {
                self.session_stuck(req, SessionStuck::Waited).map(Some)
            }
            Some(SessionState::Failed) => self
                .retry_turn(req, gated, "the gate session failed")
                .map(Some),
            Some(SessionState::Finished | SessionState::Idle) => {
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
            && !req.asked_again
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
                if !req.asked_again
                    && rejections
                        .iter()
                        .all(|rejection| rejection.reason.is_about_form())
                {
                    return self.ask_again(req, gated, &text).map(Some);
                }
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
                    error: cut_output(&self.hidden(text, GATE_VERDICT)?).to_owned(),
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

    fn never_began(&self, session: SessionId) -> bool {
        let view = self.ctx.view;
        match view.session_state(session) {
            Some(SessionState::Starting) => true,
            Some(SessionState::Idle) => view
                .session_turn(session)
                .is_none_or(|ended| ended.turn == 0),
            _ => false,
        }
    }

    fn end_surfaced(&self, req: &Req) -> Result<Option<GateStep>, RunError> {
        let Some(created) = req.created.as_deref() else {
            return Ok(None);
        };
        let error = match end_call(self.ctx, workspace_id(created)?) {
            Ok(()) => return Ok(None),
            Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
                return Ok(Some(GateStep::Running));
            }
            Err(error @ RunError::Worker(_)) => error,
            Err(error) => return Err(error),
        };
        self.write(&Step::GateEndRefused { k: req.k }, "gate-end-refused", None)?;
        if req.end_refused + 1 >= ARCHIVE_TRIES {
            return self
                .archive_stuck(
                    StuckCode::GateEndRefused,
                    "a gate session could not be ended",
                    &error.to_string(),
                )
                .map(Some);
        }
        Err(error)
    }

    fn retry_turn(&self, req: &Req, gated: &Gated, reason: &str) -> Result<GateStep, RunError> {
        self.retry_turn_recording(req, gated, reason, None)
    }

    fn ask_again(&self, req: &Req, gated: &Gated, rejected: &str) -> Result<GateStep, RunError> {
        let rejected = Event::GateCleanupFailed {
            dir: gate::receipt_name(self.run, req.k),
            error: messages::cut_at_end(&self.hidden(rejected, GATE_VERDICT)?, OUTPUT_LIMIT),
        };
        self.retry_turn_recording(req, gated, super::REJECTED_FOR_ITS_FORM, Some(rejected))
    }

    fn retry_turn_recording(
        &self,
        req: &Req,
        gated: &Gated,
        reason: &str,
        rejected: Option<Event>,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        let failures = log
            .could_not_run_count(ReqKind::Gate, req.attempt)
            .saturating_add(1);
        if exhausted(failures) {
            return self.could_not_run(&log, req.attempt, req.k, reason);
        }
        let has_session = req.session_id.is_some();
        if has_session
            && let Some(machine) = req.machine_id()
            && let Some(step) = self.waits_to_hear(machine)?
        {
            return Ok(step);
        }
        if let Some(rejected) = rejected {
            self.record(rejected, "gate-receipt-rejected", req.attempt)?;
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
        if has_session {
            end_session_in(self.ctx, req)?;
        }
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

    pub(super) fn open_sessions(log: &Log, attempt: u32) -> impl Iterator<Item = &Req> {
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
    tracker: &(impl CodeHost + ?Sized),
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
