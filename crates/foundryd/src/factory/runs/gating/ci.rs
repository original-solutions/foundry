use std::time::Duration;

use super::{
    CHECKS_TIMED_OUT, CI_UNREAD_CHECKS, CI_UNREAD_PULL, ChecksSay, Gate, GateStep, Log,
    check_command, checks_read, checks_say, checks_timed_out, failed_names, gone,
};
use crate::factory::github::{CheckState, CheckStatus, Mergeable, PullRequest, TrackerError};
use crate::factory::ledger::events::Event;
use crate::factory::ledger::steps::Step;
use crate::factory::placing::Slots;
use crate::factory::runs::progress::{CiWaiting, Seen};
use crate::factory::runs::{RunError, Stop};

impl Gate<'_, '_> {
    pub(super) fn begin_ci(
        &self,
        attempt: u32,
        pull: PullRequest,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        let head = pull.head_sha.to_lowercase();
        let generation = self.ctx.held()?;
        let now = u64::try_from(self.ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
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
        let pull = match pull {
            Some(pull) => Some(pull),
            None => match self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr) {
                Ok(pull) => pull,
                Err(error) => return self.ci_unread(log, attempt, CI_UNREAD_PULL, error),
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
        if let Some(step) = self.ci_moved(seen, log, wait, &pull)? {
            return Ok(step);
        }
        let state = self.ctx.view.session_state(self.session);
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
            return self.checks_failed(attempt, pull, state, turn, None, &names);
        }
        if let Some(timed) = seen
            .checks_timed_out
            .as_ref()
            .filter(|timed| timed.attempt == Some(attempt))
        {
            return self.checks_ran_out(timed.missing);
        }
        if pull.mergeable == Mergeable::Conflicting {
            return self.conflicted(seen, attempt, pull, turn);
        }
        let required = &self.ctx.config.required_checks;
        let checks = match self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), &wait.sha, required)
        {
            Ok(checks) => checks,
            Err(error) => return self.ci_unread(log, attempt, CI_UNREAD_CHECKS, error),
        };
        let read = checks_read(&wait.sha, &checks, true);
        match checks_say(&checks) {
            ChecksSay::Failed => {
                if let Some(step) = self.ci_reread(seen, log, wait)? {
                    return Ok(step);
                }
                let names = failed_names(&checks);
                self.checks_failed(attempt, pull, state, turn, Some(read), &names)
            }
            ChecksSay::Passed => {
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
                self.after_pass(&seen, &log, &pass, state, turn, slots)
            }
            ChecksSay::Waiting => self.checks_pending(log, attempt, &checks, read),
        }
    }

    fn ci_moved(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
        pull: &PullRequest,
    ) -> Result<Option<GateStep>, RunError> {
        let head = pull.head_sha.to_lowercase();
        if head == wait.sha && pull.base_ref == wait.base {
            return Ok(None);
        }
        if pull.base_ref != wait.base
            && let Some(step) = self.unbound(seen, Some(pull))?
        {
            return Ok(Some(step));
        }
        Ok(Some(self.head_moved(wait.attempt, pull, log)?))
    }

    pub(super) fn head_moved(
        &self,
        attempt: u32,
        pull: &PullRequest,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        if !pull.is_draft
            && let Some(step) = self.back_to_draft(pull)?
        {
            return Ok(step);
        }
        self.moved(attempt, &pull.head_sha.to_lowercase(), log)?;
        self.after_moved(attempt, log)
    }

    pub(super) fn ci_reread(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
    ) -> Result<Option<GateStep>, RunError> {
        let now = match self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr) {
            Ok(Some(now)) => now,
            Ok(None) => return Err(gone()),
            Err(error) => {
                return self
                    .ci_unread(log, wait.attempt, CI_UNREAD_PULL, error)
                    .map(Some);
            }
        };
        self.ci_moved(seen, log, wait, &now)
    }

    fn ci_unread(
        &self,
        log: &Log,
        attempt: u32,
        what: &str,
        error: TrackerError,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(log, attempt)? {
            return Err(error.into());
        }
        let minutes = self.ctx.config.limits.checks_minutes;
        self.stuck(
            "checks-timed-out",
            Stop::new(format!("{what} could not be read within {minutes} minutes")),
        )
    }

    fn wait_ran_out(&self, log: &Log, attempt: u32) -> Result<bool, RunError> {
        let minutes = self.ctx.config.limits.checks_minutes;
        let waited = match self.wait_reading(log.checks_wait)? {
            Ok(waited) => waited,
            Err((generation, now)) => {
                self.write(
                    &Step::ChecksWaiting {
                        generation,
                        ms: now,
                    },
                    "checks-waiting",
                    Some(attempt),
                )?;
                Duration::ZERO
            }
        };
        Ok(waited >= Duration::from_secs(minutes.saturating_mul(60)))
    }

    pub(super) fn checks_pending(
        &self,
        log: &Log,
        attempt: u32,
        checks: &[CheckStatus],
        read: Event,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(log, attempt)? {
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
            "checks-timed-out",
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
        let (tracker, repo) = (self.ctx.tracker()?, self.ctx.repo());
        Ok(if ci {
            tracker.actions_checks(repo, sha, names)?
        } else {
            tracker.checks(repo, sha, names)?
        })
    }
}
