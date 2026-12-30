use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use foundry_proto::factory::RunEvent;

use super::{Gate, Kind, Log, gate_pass, read_progress};
use crate::factory::config::Review;
use crate::factory::github::TrackerError;
use crate::factory::github::read::{Comparison, MAX_COMPARED_FILES};
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::{Step, is_forward};
use crate::factory::lifecycle::State;
use crate::factory::runs::RunError;
use crate::factory::runs::feedback::CONFLICTS_ITEM;

const MAX_MERGES: usize = 5;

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

struct Merge {
    branch: String,
    base: String,
    head: String,
}

type Comparisons = BTreeMap<(String, String), Option<Rc<Comparison>>>;

fn known<T>(answer: Result<T, TrackerError>) -> Result<Option<T>, RunError> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(TrackerError::NotFound { .. }) => Ok(None),
        Err(fault) => Err(fault.into()),
    }
}

fn paths(comparison: &Comparison) -> Option<BTreeSet<&str>> {
    (comparison.files.len() < MAX_COMPARED_FILES).then(|| {
        comparison
            .files
            .iter()
            .flat_map(|file| {
                [
                    Some(file.filename.as_str()),
                    file.previous_filename.as_deref(),
                ]
            })
            .flatten()
            .collect()
    })
}

fn only_conflicts_decided(event: &RunEvent) -> bool {
    matches!(
        Event::from_parts(&event.event, &event.data),
        Some(Event::FeedbackRelaunching { items, .. }) if items == [CONFLICTS_ITEM]
    )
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
    if !only_conflicts_decided(since.first()?) {
        return None;
    }
    match Step::of(before.last()?)? {
        Step::ConflictsRound { n, head, base } if n == round => Some(ConflictRound {
            before,
            since,
            head,
            base,
        }),
        _ => None,
    }
}

pub(super) fn brings_words(step: &Step) -> bool {
    match step {
        Step::BodyEditForwarded { .. } => true,
        Step::SendIntent { key, .. } => is_forward(key),
        _ => false,
    }
}

pub(super) fn is_word_event(name: &str) -> bool {
    matches!(name, names::COMMENT_FORWARDED | names::FEEDBACK_FORWARDING)
}

fn words_reached(event: &RunEvent) -> bool {
    is_word_event(&event.event) || Step::of(event).is_some_and(|step| brings_words(&step))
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
        for (attempt, carried) in std::mem::take(&mut self.carried) {
            self.reread.remove(&attempt);
            if self.posted.as_ref().is_some_and(|(posted, head)| {
                *posted == attempt && head.eq_ignore_ascii_case(&carried.head)
            }) {
                self.posted = None;
                self.reread_since = None;
            }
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
        if log
            .reviews
            .reqs
            .iter()
            .any(|req| req.attempt > log.base_attempt)
        {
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
        if self.ctx.reads().carry_refused(self.run, attempt, sha) {
            return Ok(false);
        }
        let seen = read_progress(&events);
        if !self.only_resolved(&round, sha, self.base(&seen))? {
            self.ctx.reads().keep_carry_refused(self.run, attempt, sha);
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

    fn only_resolved(
        &self,
        round: &ConflictRound<'_>,
        sha: &str,
        base: &str,
    ) -> Result<bool, RunError> {
        let mut read = Comparisons::new();
        if !self.holds(&mut read, &round.base, sha)? {
            return Ok(false);
        }
        let Some(merges) = self.merges_since(&round.head, sha)? else {
            return Ok(false);
        };
        let Some(newest) = merges.first() else {
            return Ok(true);
        };
        let Some(tip) = known(self.ctx.tracker()?.branch_tip(self.ctx.repo(), base))? else {
            return Ok(false);
        };
        for merge in &merges {
            if !self.holds(&mut read, &merge.base, &tip)? {
                return Ok(false);
            }
        }
        for merge in &merges {
            if !self.only_joins_its_sides(&mut read, merge)? {
                return Ok(false);
            }
        }
        self.changes_no_link(&mut read, newest)
    }

    fn merges_since(&self, reviewed: &str, sha: &str) -> Result<Option<Vec<Merge>>, RunError> {
        let mut merges = Vec::new();
        let mut head = sha.to_owned();
        while !head.eq_ignore_ascii_case(reviewed) {
            if merges.len() == MAX_MERGES {
                return Ok(None);
            }
            let shape = known(self.ctx.tracker()?.commit_shape(self.ctx.repo(), &head))?;
            let Some([branch, base]) =
                shape.and_then(|shape| <[String; 2]>::try_from(shape.parents).ok())
            else {
                return Ok(None);
            };
            merges.push(Merge {
                branch: branch.clone(),
                base,
                head,
            });
            head = branch;
        }
        Ok(Some(merges))
    }

    fn only_joins_its_sides(
        &self,
        read: &mut Comparisons,
        merge: &Merge,
    ) -> Result<bool, RunError> {
        let Merge { branch, base, head } = merge;
        Ok(self.changes_only(read, base, head, branch)?
            && self.changes_only(read, branch, head, base)?)
    }

    fn changes_only(
        &self,
        read: &mut Comparisons,
        from: &str,
        head: &str,
        side: &str,
    ) -> Result<bool, RunError> {
        let Some(brought) = self.compared(read, from, head)? else {
            return Ok(false);
        };
        let Some(own) = self.compared(read, from, side)? else {
            return Ok(false);
        };
        Ok(paths(&brought)
            .zip(paths(&own))
            .is_some_and(|(brought, own)| brought.is_subset(&own)))
    }

    fn changes_no_link(&self, read: &mut Comparisons, merge: &Merge) -> Result<bool, RunError> {
        let Some(comparison) = self.compared(read, &merge.base, &merge.head)? else {
            return Ok(false);
        };
        let Some(changed) = paths(&comparison) else {
            return Ok(false);
        };
        for commit in [&merge.head, &merge.base] {
            let links = known(self.ctx.tracker()?.tree_links(self.ctx.repo(), commit))?.flatten();
            if links.is_none_or(|links| changed.iter().any(|path| links.contains(*path))) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn compared(
        &self,
        read: &mut Comparisons,
        base: &str,
        head: &str,
    ) -> Result<Option<Rc<Comparison>>, RunError> {
        let pair = (base.to_lowercase(), head.to_lowercase());
        if let Some(comparison) = read.get(&pair) {
            return Ok(comparison.clone());
        }
        let comparison = known(
            self.ctx
                .tracker()?
                .compare_commits(self.ctx.repo(), base, head),
        )?
        .map(Rc::new);
        read.insert(pair, comparison.clone());
        Ok(comparison)
    }

    fn holds(&self, read: &mut Comparisons, commit: &str, head: &str) -> Result<bool, RunError> {
        if commit.eq_ignore_ascii_case(head) {
            return Ok(true);
        }
        Ok(self
            .compared(read, commit, head)?
            .is_some_and(|comparison| comparison.holds_base))
    }
}
