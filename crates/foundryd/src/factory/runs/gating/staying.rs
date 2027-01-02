use foundry_proto::factory::{RunEvent, RunId};

use super::{Log, passed_by};
use crate::factory::config::{ProjectConfig, Review};
use crate::factory::council::Record;
use crate::factory::ledger::steps::{CouncilKind, Step};
use crate::factory::runs::progress::{read_progress, step_text};
use crate::factory::runs::question::{self, FindingIds, History};
use crate::factory::runs::{RunContext, RunError, ruling};

const EVERY_ROUND: u32 = u32::MAX;

pub(in crate::factory) fn with_its_reviewer(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    config: ProjectConfig,
) -> Result<ProjectConfig, RunError> {
    if !config.follows_the_gate() {
        return Ok(config);
    }
    let council_now = config.review == Review::Council;
    let kept = ctx.reads().reviewer(run, events.len(), council_now);
    let by_the_council = match kept {
        Some(kept) => kept,
        None => {
            let read = decided_by_the_council(ctx, run, events, council_now)?;
            ctx.reads()
                .keep_reviewer(run, events.len(), council_now, read);
            read
        }
    };
    if by_the_council == council_now {
        return Ok(config);
    }
    let review = if council_now {
        Review::ReviewGate
    } else {
        Review::Council
    };
    Ok(ProjectConfig { review, ..config })
}

fn decided_by_the_council(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    council_now: bool,
) -> Result<bool, RunError> {
    if let Some(council) = Log::read(events).at_work_for_the_council() {
        return Ok(council);
    }
    let Some(pr) = read_progress(events).last_pr.map(|pull| pull.pr) else {
        return Ok(council_now);
    };
    let old_has_a_finding = if council_now {
        review_gate_has_a_finding(&History::of(ctx), run, events, pr)?
    } else {
        let record = Record::read(ctx.ledger, ctx.repo(), run.issue(), pr, CouncilKind::Review)?;
        !record.open().is_empty()
    };
    Ok(council_now != old_has_a_finding)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeptBecause {
    Passed,
    OpenFinding,
    InReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeptPull {
    pub pr: u64,
    pub because: KeptBecause,
}

pub(crate) fn kept_by_review_gate(
    history: &History<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Option<KeptPull>, RunError> {
    let Some(pr) = read_progress(events).last_pr.map(|pull| pull.pr) else {
        return Ok(None);
    };
    let kept = |because| Ok(Some(KeptPull { pr, because }));
    let log = Log::read(events);
    let passed = passed_by(events, Review::ReviewGate)
        .is_some_and(|pass| pass.reviewed && !log.moved.contains(&pass.attempt));
    if passed {
        return kept(KeptBecause::Passed);
    }
    match log.at_work_for_the_council() {
        Some(true) => return Ok(None),
        Some(false) => return kept(KeptBecause::InReview),
        None => {}
    }
    if review_gate_has_a_finding(history, run, events, pr)? {
        return kept(KeptBecause::OpenFinding);
    }
    Ok(None)
}

fn review_gate_has_a_finding(
    history: &History<'_>,
    run: &RunId,
    events: &[RunEvent],
    pr: u64,
) -> Result<bool, RunError> {
    if let Some(open) = left_open(events) {
        return still_open(history, run, pr, open);
    }
    for attempt in (1..run.attempt()).rev() {
        let held = history.attempt(run, attempt)?;
        let events = history.ledger.read(&held)?;
        let of_another = read_progress(&events)
            .last_pr
            .is_some_and(|pull| pull.pr != pr);
        if of_another {
            return Ok(false);
        }
        if let Some(open) = left_open(&events) {
            return still_open(history, run, pr, open);
        }
        if question::completed(&events) {
            return Ok(false);
        }
    }
    Ok(false)
}

fn left_open(events: &[RunEvent]) -> Option<Vec<String>> {
    let mut open = None;
    for step in events.iter().filter_map(step_text) {
        match Step::parse(&step) {
            Step::ReviewSaved { ids, .. } => open = Some(ids),
            Step::ReviewPassed { .. } => open = Some(Vec::new()),
            _ => {}
        }
    }
    let settled = ruling::settled_rulings(events, EVERY_ROUND);
    let settled: FindingIds = settled.iter().map(|settle| settle.id.as_str()).collect();
    open.map(|ids| ids.into_iter().filter(|id| !settled.holds(id)).collect())
}

fn still_open(
    history: &History<'_>,
    run: &RunId,
    pr: u64,
    open: Vec<String>,
) -> Result<bool, RunError> {
    if open.is_empty() {
        return Ok(false);
    }
    let settles = history.kept_settles(run, pr, EVERY_ROUND)?;
    let settled: FindingIds = settles.iter().map(|settle| settle.id.as_str()).collect();
    Ok(open.iter().any(|id| !settled.holds(id)))
}

impl Log {
    fn at_work_for_the_council(&self) -> Option<bool> {
        let session = self.gates.reqs.iter().rev().find(|req| req.session);
        let review = self.reviews.reqs.last();
        let attempt = session
            .into_iter()
            .chain(review)
            .map(|req| req.attempt)
            .max()?;
        if self.moved.contains(&attempt) || self.failing.contains_key(&attempt) {
            return None;
        }
        let review = review.filter(|req| req.attempt == attempt && !req.dropped && !req.cnr);
        if let Some(review) = review {
            return Some(review.council.is_some());
        }
        session
            .filter(|req| req.attempt == attempt && !req.cnr)
            .filter(|req| req.left.is_none() || req.receipt == Some(true))
            .map(|req| req.for_council)
    }
}
