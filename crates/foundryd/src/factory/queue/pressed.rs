use foundry_proto::factory::{RunEvent, RunId};

use crate::factory::github::CodeHost;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Cause, CauseStep, Event};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::queue::entry;
use crate::factory::queue::failed_checks::{FailedChecks, Reruns};
use crate::factory::runs::RunError;
use crate::factory::runs::feedback::{self, ConflictsAsk};
use crate::factory::runs::progress::read_progress;
use crate::factory::worker::Guard;

pub const RERUN_CHECKS: &str = "rerun-checks";

pub struct Pressing<'a> {
    pub code: &'a dyn CodeHost,
    pub ledger: &'a Ledger,
    pub guard: &'a dyn Guard,
    pub run: &'a RunId,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    Done,
    NotWaiting,
    Moved,
    NoneFailed,
    StillRunning,
    NotByActions,
    Unreadable(String),
}

enum Found {
    Failed { head: String, checks: FailedChecks },
    Not(Pressed),
}

impl Pressing<'_> {
    pub fn rerun(&self) -> Result<Pressed, RunError> {
        let events = self.ledger.read(self.run)?;
        if feedback::waiting(&events) {
            return Ok(Pressed::NotWaiting);
        }
        let (head, checks) = match self.found(&events)? {
            Found::Failed { head, checks } => (head, checks),
            Found::Not(why) => return Ok(why),
        };
        let runs = match checks.reruns(self.code, self.run.repo(), &head)? {
            Reruns::Ready(runs) if runs.is_empty() => return Ok(Pressed::NotByActions),
            Reruns::Ready(runs) => runs,
            Reruns::StillRunning => return Ok(Pressed::StillRunning),
        };
        self.guard.check()?;
        let step = Step::QueueChecksRerun {
            head,
            ms: self.ledger.now_ms(),
        };
        let event = Event::StepChanged {
            step: step.to_string(),
        };
        let cause = Cause::new(CauseStep::Operator, RERUN_CHECKS);
        self.ledger.write(self.run, &event, &cause)?;
        self.guard.check()?;
        self.code.rerun_failed_jobs(self.run.repo(), &runs)?;
        Ok(Pressed::Done)
    }

    pub fn fix(&self) -> Result<Pressed, RunError> {
        let events = self.ledger.read(self.run)?;
        let (head, checks) = match self.found(&events)? {
            Found::Failed { head, checks } => (head, checks),
            Found::Not(why) => return Ok(why),
        };
        let asked = feedback::ask_to_fix_checks(
            self.ledger,
            self.guard,
            self.run,
            CauseStep::Operator,
            &head,
            &checks.named(),
        )?;
        Ok(match asked {
            ConflictsAsk::Recorded | ConflictsAsk::Already => Pressed::Done,
            ConflictsAsk::NotWaiting => Pressed::NotWaiting,
        })
    }

    fn found(&self, events: &[RunEvent]) -> Result<Found, RunError> {
        let seen = read_progress(events);
        let (Some(pull), Some(pass), false, Some(State::PrOpen)) =
            (&seen.last_pr, &seen.pass, seen.finished, seen.state)
        else {
            return Ok(Found::Not(Pressed::NotWaiting));
        };
        let repo = self.run.repo();
        match self.code.pull_request(repo, pull.pr)? {
            Some(now) if now.open && now.head_sha.eq_ignore_ascii_case(&pass.sha) => {}
            Some(now) if now.open => return Ok(Found::Not(Pressed::Moved)),
            _ => return Ok(Found::Not(Pressed::NotWaiting)),
        }
        let project = match entry::project(self.code, repo) {
            Ok(project) => project,
            Err(stopped) => {
                return match stopped.fault {
                    Some(fault) => Err(fault.into()),
                    None => Ok(Found::Not(Pressed::Unreadable(stopped.why))),
                };
            }
        };
        let checks = FailedChecks::read(self.code, repo, &pass.sha, &project.checks)?;
        if !checks.any() {
            return Ok(Found::Not(Pressed::NoneFailed));
        }
        Ok(Found::Failed {
            head: pass.sha.clone(),
            checks,
        })
    }
}
