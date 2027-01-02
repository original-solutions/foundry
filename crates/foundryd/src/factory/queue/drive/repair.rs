use foundry_proto::factory::RunEvent;

use super::{Driver, board, candidate, entry};
use crate::factory::github::read::Mergeable;
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::steps::Step;
use crate::factory::queue::failed_checks::{FailedChecks, Reruns};
use crate::factory::queue::members::Member;
use crate::factory::runs::{RunError, feedback};

const SETTLES_MS: u64 = 120_000;

impl Driver<'_, '_> {
    pub(super) fn repair_checks(
        &self,
        project: &entry::Project,
        member: &mut Member,
        head: &str,
    ) -> Result<(), RunError> {
        let rerun_at = last_rerun(&member.events, head);
        let now_ms = self.ctx.ledger.now_ms();
        if rerun_at.is_some_and(|ms| now_ms.saturating_sub(ms) < SETTLES_MS) {
            return Ok(());
        }
        let rounds = feedback::checks_rounds_unasked(&member.events);
        if rerun_at.is_some() && rounds >= self.ctx.config.limits.gate_retries {
            return Ok(());
        }
        let (tracker, repo) = (self.ctx.tracker()?, self.ctx.repo());
        let pull = tracker.pull_to_merge(repo, member.pull)?;
        if pull.mergeable != Mergeable::Mergeable || !pull.head_sha.eq_ignore_ascii_case(head) {
            return Ok(());
        }
        let checks = FailedChecks::read(tracker, repo, head, &project.checks)?;
        if !checks.any() || !checks.all_ended {
            return Ok(());
        }
        if rerun_at.is_some() {
            return self.send_back(member, head, &checks);
        }
        let Reruns::Ready(runs) = checks.reruns(tracker, repo, head)? else {
            return Ok(());
        };
        let step = Step::QueueChecksRerun {
            head: head.to_owned(),
            ms: now_ms,
        };
        self.write(member, &step)?;
        self.ctx.held()?;
        if let Err(error) = tracker.rerun_failed_jobs(repo, &runs) {
            tracing::warn!(
                run = %member.run,
                "factory: the failed checks of a pull request were not run again: {}",
                candidate::said(self.ctx, &error.to_string())
            );
        }
        Ok(())
    }

    fn send_back(
        &self,
        member: &mut Member,
        head: &str,
        checks: &FailedChecks,
    ) -> Result<(), RunError> {
        feedback::ask_to_fix_checks(
            self.ctx.ledger,
            self.ctx.calls.guard(),
            &member.run,
            CauseStep::Pass,
            head,
            &self.ctx.hide(&checks.named()),
        )?;
        member.read_again(self.ctx, self.ctx.config)?;
        if feedback::waiting(&member.events) {
            self.shows(member, board::out(head, entry::ROUND_WAITING.to_owned()));
        }
        Ok(())
    }
}

fn last_rerun(events: &[RunEvent], head: &str) -> Option<u64> {
    events
        .iter()
        .rev()
        .filter_map(Step::of)
        .find_map(|step| match step {
            Step::QueueChecksRerun { head: on, ms } if on.eq_ignore_ascii_case(head) => Some(ms),
            _ => None,
        })
}
