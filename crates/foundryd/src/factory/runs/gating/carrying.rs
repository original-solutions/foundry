use std::collections::BTreeSet;

use foundry_proto::factory::RunEvent;

use super::{Gate, Kind, Log, gate_pass};
use crate::factory::config::Review;
use crate::factory::github::TrackerError;
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::{Step, is_forward};
use crate::factory::lifecycle::State;
use crate::factory::runs::RunError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Carried {
    pub(super) reviewed: String,
    pub(super) head: String,
}

struct ConflictRound<'a> {
    before: &'a [RunEvent],
    since: &'a [RunEvent],
    head: String,
    base: String,
}

fn decided_round(event: &RunEvent) -> Option<u32> {
    if event.event != names::FEEDBACK_RELAUNCHING {
        return None;
    }
    match Event::from_parts(&event.event, &event.data)? {
        Event::FeedbackRelaunching { n, .. } => Some(n),
        _ => None,
    }
}

fn newest_round(events: &[RunEvent]) -> Option<(u32, usize)> {
    let newest = events.iter().rev().find_map(decided_round)?;
    let first = events
        .iter()
        .position(|event| decided_round(event) == Some(newest))?;
    Some((newest, first))
}

pub(super) fn before_the_round(events: &[RunEvent]) -> Option<&[RunEvent]> {
    newest_round(events).map(|(_, first)| &events[..first])
}

fn conflict_round(events: &[RunEvent]) -> Option<ConflictRound<'_>> {
    let (round, first) = newest_round(events)?;
    let (before, since) = events.split_at(first);
    since.iter().find_map(|event| match Step::of(event)? {
        Step::ConflictsRound { n, head, base } if n == round => Some(ConflictRound {
            before,
            since,
            head,
            base,
        }),
        _ => None,
    })
}

pub(super) fn brings_words(step: &Step) -> bool {
    match step {
        Step::BodyEditForwarded { .. } => true,
        Step::SendIntent { key, .. } => is_forward(key),
        _ => false,
    }
}

fn words_reached(event: &RunEvent) -> bool {
    matches!(
        event.event.as_str(),
        names::COMMENT_FORWARDED | names::FEEDBACK_FORWARDING
    ) || Step::of(event).is_some_and(|step| brings_words(&step))
}

fn started_once(since: &[RunEvent]) -> bool {
    since
        .iter()
        .filter(|event| {
            event.event == names::STATE_CHANGED
                && matches!(
                    Event::from_parts(&event.event, &event.data),
                    Some(Event::StateChanged {
                        to: State::Building,
                        ..
                    })
                )
        })
        .count()
        == 1
}

fn really_reviewed(round: &ConflictRound<'_>, review: Review) -> Option<String> {
    let pass = gate_pass(round.before, review)?;
    if !pass.reviewed || !pass.head.eq_ignore_ascii_case(&round.head) {
        return None;
    }
    let log = Log::read(round.before);
    Some(
        log.carried(pass.attempt, &pass.head)
            .map_or(pass.head, |carried| carried.reviewed.clone()),
    )
}

impl Log {
    pub(super) fn carried(&self, attempt: u32, sha: &str) -> Option<&Carried> {
        self.carried
            .get(&attempt)
            .filter(|carried| carried.head.eq_ignore_ascii_case(sha))
    }

    pub(super) fn drop_carried(&mut self) {
        for attempt in std::mem::take(&mut self.carried).into_keys() {
            self.reread.remove(&attempt);
        }
    }

    fn only_conflicts_moved_the_head(&self, attempt: u32, sha: &str) -> bool {
        (self.base_attempt + 1..attempt).all(|earlier| {
            if self.failing.get(&earlier).and_then(|kind| Kind::of(kind)) == Some(Kind::Conflict) {
                return true;
            }
            let heads: BTreeSet<String> = self
                .all_reqs()
                .filter(|(_, req)| req.attempt == earlier)
                .map(|(_, req)| req.sha.to_lowercase())
                .chain(
                    self.ci
                        .iter()
                        .filter(|(wait, _)| wait.attempt == earlier)
                        .map(|(wait, _)| wait.sha.to_lowercase()),
                )
                .collect();
            heads.len() == 1 && heads.contains(&sha.to_lowercase())
        })
    }
}

impl Gate<'_, '_> {
    pub(super) fn carry_review(
        &self,
        attempt: u32,
        sha: &str,
        log: &Log,
    ) -> Result<bool, RunError> {
        if log.reviews.reqs.iter().any(|req| req.attempt == attempt) {
            return Ok(false);
        }
        let events = self.ctx.ledger.read(self.run)?;
        let Some(round) = conflict_round(&events) else {
            return Ok(false);
        };
        if !started_once(round.since)
            || round.since.iter().any(words_reached)
            || !log.only_conflicts_moved_the_head(attempt, sha)
        {
            return Ok(false);
        }
        let Some(reviewed) = really_reviewed(&round, self.ctx.config.review) else {
            return Ok(false);
        };
        if !self.holds(&round.head, sha)? || !self.holds(&round.base, sha)? {
            return Ok(false);
        }
        self.write(
            &Step::ReviewCarried {
                attempt,
                reviewed,
                head: sha.to_owned(),
            },
            "review-carried",
            Some(attempt),
        )?;
        Ok(true)
    }

    fn holds(&self, commit: &str, head: &str) -> Result<bool, RunError> {
        if commit.eq_ignore_ascii_case(head) {
            return Ok(true);
        }
        match self
            .ctx
            .tracker()?
            .compare_commits(self.ctx.repo(), commit, head)
        {
            Ok(comparison) => Ok(comparison.holds_base),
            Err(TrackerError::NotFound { .. }) => Ok(false),
            Err(fault) => Err(fault.into()),
        }
    }
}
