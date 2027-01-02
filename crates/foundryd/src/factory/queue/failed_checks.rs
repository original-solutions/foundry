use std::collections::BTreeSet;

use crate::factory::github::read::{CheckState, CheckStatus, actions_job};
use crate::factory::github::{CodeHost, TrackerError};

const NO_CONCLUSION: &str = "failure";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedChecks {
    failed: Vec<CheckStatus>,
    pub all_ended: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reruns {
    Ready(Vec<u64>),
    StillRunning,
}

impl FailedChecks {
    pub fn read<G: CodeHost + ?Sized>(
        tracker: &G,
        repo: &str,
        head: &str,
        required: &[String],
    ) -> Result<FailedChecks, TrackerError> {
        let checks = tracker.actions_checks(repo, head, required)?;
        Ok(FailedChecks {
            all_ended: checks
                .iter()
                .all(|check| matches!(check.state, CheckState::Passed | CheckState::Failed)),
            failed: checks
                .into_iter()
                .filter(|check| check.state == CheckState::Failed)
                .collect(),
        })
    }

    pub fn any(&self) -> bool {
        !self.failed.is_empty()
    }

    pub fn named(&self) -> String {
        let named = self.failed.iter().map(|check| {
            let result = match check.conclusion.as_str() {
                "" => NO_CONCLUSION,
                conclusion => conclusion,
            };
            let link = check.url.iter().map(|url| format!(", {url}"));
            format!("{} ({result}{})", check.name, link.collect::<String>())
        });
        let line = named.collect::<Vec<_>>().join("; ");
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn reruns<G: CodeHost + ?Sized>(
        &self,
        tracker: &G,
        repo: &str,
        head: &str,
    ) -> Result<Reruns, TrackerError> {
        let found = tracker.failed_pull_runs(repo, head)?;
        let runs: BTreeSet<u64> = self
            .failed
            .iter()
            .filter_map(|check| actions_job(repo, check.url.as_deref()?))
            .map(|(run, _)| run)
            .collect();
        if found.going.iter().any(|run| runs.contains(run)) {
            return Ok(Reruns::StillRunning);
        }
        Ok(Reruns::Ready(found.failed))
    }
}
