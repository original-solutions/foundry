use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{QueuePlace, QueueRecord, RunEvent, RunId, RunQueue};

use super::candidate;
use super::entry::{Facts, Project};
use super::history::{self, Made, Now, Past, Written};
use super::landed;
use super::orders::Orders;
use super::rules::{
    Built, Candidate, Check, CheckState, Content, Landing, Merged, Named, Place, Pull, StepOut,
};
use crate::factory::config::ProjectConfig;
use crate::factory::github::read::{CommitShape, Comparison};
use crate::factory::github::{RefCheck, RefCheckState};
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::QueueHeldKind;
use crate::factory::lifecycle::depends_on;
use crate::factory::lifecycle::state::State;
use crate::factory::runs::gating;
use crate::factory::runs::progress::read_progress;
use crate::factory::runs::{RunContext, RunError};

#[derive(Debug, Default)]
pub struct Queues {
    pub(super) ended: BTreeMap<RunId, Ended>,
    pub(super) seen: BTreeMap<String, u64>,
    pub(super) shapes: BTreeMap<String, CommitShape>,
    pub(super) compared: BTreeMap<(String, String), Comparison>,
    pub(super) passed: BTreeMap<String, Vec<RefCheck>>,
    pub(super) landings: BTreeMap<(u64, u32), Landing>,
    pub(super) cleared: BTreeMap<u64, BTreeSet<u32>>,
    pub(super) shown: BTreeMap<RunId, RunQueue>,
    pub(super) capped: BTreeSet<RunId>,
    pub(super) faults: BTreeMap<String, String>,
    pub(super) failing: BTreeMap<u64, Failing>,
    pub(super) facts: BTreeMap<RunId, KeptFacts>,
    pub(super) branch: Option<String>,
    pub(super) closed: Option<u64>,
    pub(super) judged_under: Option<u64>,
    pub(super) landed: BTreeMap<u64, landed::Read>,
    pub(super) verified: BTreeSet<String>,
    pub(super) untested: Option<(u64, String)>,
    pub(super) orders: Orders,
}

impl Queues {
    pub(in crate::factory) fn shown(&self, run: &RunId) -> Option<&RunQueue> {
        self.shown.get(run)
    }

    pub(in crate::factory) fn judged_under(&self, generation: u64) -> bool {
        self.judged_under == Some(generation)
    }

    pub(super) fn judge_under(&mut self, generation: u64) {
        if !self.judged_under(generation) {
            self.shown.clear();
            self.capped.clear();
            self.judged_under = Some(generation);
        }
    }

    pub(in crate::factory) fn sent_back_twice(&self, run: &RunId) -> bool {
        self.capped.contains(run)
            || self.shown(run).is_some_and(|card| {
                card.holds
                    .iter()
                    .any(|hold| history::holds_for(&hold.key, QueueHeldKind::SentBackTwice))
            })
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(in crate::factory) fn show(&mut self, generation: u64, run: &RunId, card: RunQueue) {
        self.judge_under(generation);
        self.shown.insert(run.clone(), card);
    }
}

#[derive(Clone, Debug)]
pub(super) struct Failing {
    pub(super) head: String,
    pub(super) waited_ms: u64,
    pub(super) last_ms: u64,
    pub(super) times: u32,
}

#[derive(Clone, Debug)]
pub(super) struct KeptFacts {
    pub(super) of: FactsOf,
    pub(super) read_ms: u64,
    pub(super) facts: Facts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FactsOf {
    pub(super) project: Project,
    pub(super) head: String,
    pub(super) events: usize,
    pub(super) issue_updated: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Ended {
    pub(super) pull: Option<u64>,
    pub(super) past: Past,
}

#[derive(Clone, Debug)]
pub(super) struct Member {
    pub(super) run: RunId,
    pub(super) pull: u64,
    pub(super) head: Option<String>,
    pub(super) ready_ms: u64,
    pub(super) events: Vec<RunEvent>,
    pub(super) past: Past,
    pub(super) now: Now,
    pub(super) blocks: Vec<u64>,
    older: Past,
}

impl Member {
    fn read(
        run: RunId,
        pull: u64,
        events: Vec<RunEvent>,
        older: Past,
        blocks: Vec<u64>,
        config: &ProjectConfig,
    ) -> Member {
        let history = history::read(&events);
        let mut past = older.clone();
        past.add(&history.past);
        Member {
            run,
            pull,
            head: gating::gate_pass(&events, config.review).map(|pass| pass.head),
            ready_ms: ready_since(&events),
            events,
            past,
            now: history.now,
            blocks,
            older,
        }
    }

    pub(super) fn read_again(
        &mut self,
        ctx: &RunContext<'_>,
        config: &ProjectConfig,
    ) -> Result<(), RunError> {
        let events = ctx.ledger.read(&self.run)?;
        *self = Member::read(
            self.run.clone(),
            self.pull,
            events,
            self.older.clone(),
            self.blocks.clone(),
            config,
        );
        Ok(())
    }

    pub(super) fn joined(&self) -> bool {
        self.now.joined.is_some()
    }

    pub(super) fn joined_under(&self) -> Option<&str> {
        self.now.joined.as_ref().map(|(head, _)| head.as_str())
    }

    pub(super) fn at(&self) -> u32 {
        self.now
            .candidate
            .as_ref()
            .map_or(self.past.built, |candidate| candidate.build)
    }

    pub(super) fn made(&self) -> Option<(u32, &str, &Content)> {
        let candidate = self.now.candidate.as_ref()?;
        match &candidate.result {
            Built::Made(content) if self.joined_under() == Some(candidate.head.as_str()) => {
                Some((candidate.build, candidate.on.as_str(), content))
            }
            _ => None,
        }
    }

    pub(super) fn asked_under(&self, pull: u64, k: u32) -> bool {
        pull == self.pull
            && self
                .joined_under()
                .is_some_and(|head| self.past.named.get(&k).is_some_and(|named| named == head))
    }

    pub(super) fn unanswered(&self) -> bool {
        matches!(self.now.place, Place::Out(StepOut::Unanswered { .. }))
    }

    pub(super) fn aside_key(&self) -> String {
        candidate::branch(self.pull, self.at())
    }

    pub(super) fn windowed(&self) -> bool {
        matches!(self.now.place, Place::Window { .. })
    }
}

fn ready_since(events: &[RunEvent]) -> u64 {
    events
        .iter()
        .rev()
        .find(|event| {
            event.event == names::STATE_CHANGED
                && matches!(
                    Event::from_parts(&event.event, &event.data),
                    Some(Event::StateChanged {
                        to: State::PrOpen,
                        ..
                    })
                )
        })
        .map_or(0, |event| event.ms)
}

pub(super) struct Gathered {
    pub(super) members: Vec<Member>,
    pub(super) ended: BTreeMap<u64, Past>,
}

impl Gathered {
    pub(super) fn pasts(&self) -> Vec<(u64, &Past)> {
        let ended = self.ended.iter().map(|(pull, past)| (*pull, past));
        let members = self.members.iter();
        ended
            .chain(members.map(|member| (member.pull, &member.past)))
            .collect()
    }
}

pub(super) fn gather(
    ctx: &RunContext<'_>,
    config: &ProjectConfig,
    blocks: &BTreeMap<u64, Vec<u64>>,
    only: Option<&BTreeSet<RunId>>,
) -> Result<Gathered, RunError> {
    let wanted = |run: &RunId| only.is_none_or(|only| only.contains(run));
    let live: Vec<RunId> = ctx
        .ledger
        .runs(ctx.repo())?
        .into_iter()
        .filter(|info| !info.unreadable)
        .map(|info| info.id)
        .filter(wanted)
        .collect();
    let every = ctx.ledger.lock().runs_of(ctx.repo())?;
    let over = ctx
        .ledger
        .lock()
        .runs_with_event(ctx.repo(), names::FINISHED)?;
    let mut ended: BTreeMap<u64, Vec<(RunId, Past)>> = BTreeMap::new();
    for run in every
        .into_iter()
        .filter(|run| over.contains(run) && wanted(run))
    {
        let kept = ctx.reads().queue.ended.get(&run).cloned();
        let was = match kept {
            Some(was) => was,
            None => {
                let events = ctx.ledger.read(&run)?;
                let was = Ended {
                    pull: read_progress(&events).last_pr.map(|pull| pull.pr),
                    past: history::read(&events).past,
                };
                ctx.reads().queue.ended.insert(run.clone(), was.clone());
                was
            }
        };
        if let Some(pull) = was.pull {
            ended.entry(pull).or_default().push((run, was.past));
        }
    }
    let mut ended: BTreeMap<u64, Past> = ended
        .into_iter()
        .map(|(pull, mut runs)| {
            runs.sort_by_key(|(run, _)| run.attempt());
            let mut whole = Past::default();
            for (_, past) in &runs {
                whole.add(past);
            }
            whole.end_landing();
            (pull, whole)
        })
        .collect();
    let mut members = Vec::new();
    for run in live {
        let events = ctx.ledger.read(&run)?;
        let seen = read_progress(&events);
        let Some(pull) = seen.last_pr.map(|pull| pull.pr) else {
            continue;
        };
        let older = ended.remove(&pull).unwrap_or_default();
        let blocks = blocks.get(&run.issue()).cloned().unwrap_or_default();
        members.push(Member::read(run, pull, events, older, blocks, config));
    }
    Ok(Gathered { members, ended })
}

pub(super) fn state_of(check: &RefCheck) -> Check {
    Check {
        name: check.name.clone(),
        state: match check.state {
            RefCheckState::NoRun => CheckState::NoRun,
            RefCheckState::Missing => CheckState::Missing,
            RefCheckState::Passed => CheckState::Passed,
            RefCheckState::Pending => CheckState::Pending,
            RefCheckState::Interrupted => CheckState::Cancelled,
            RefCheckState::Failed => CheckState::Failed,
        },
    }
}

pub(super) fn blocked(ctx: &RunContext<'_>) -> BTreeMap<u64, Vec<u64>> {
    let mut blocked = BTreeMap::<u64, Vec<u64>>::new();
    for other in ctx
        .snapshot
        .as_deref()
        .iter()
        .flat_map(|snapshot| &snapshot.issues)
    {
        let blockers: BTreeSet<u64> = depends_on::blockers(&other.body)
            .into_iter()
            .filter(|blocker| {
                blocker.number != other.number
                    && blocker
                        .repo
                        .as_deref()
                        .is_none_or(|repo| repo.eq_ignore_ascii_case(ctx.repo()))
            })
            .map(|blocker| blocker.number)
            .collect();
        for issue in blockers {
            blocked.entry(issue).or_default().push(other.number);
        }
    }
    blocked
}

fn same_tree(past: &Past, content: &Content) -> Vec<Content> {
    past.made
        .iter()
        .map(|made| &made.content)
        .filter(|made| made.tree == content.tree && made.commit != content.commit)
        .cloned()
        .collect()
}

fn landing_of(ctx: &RunContext<'_>, member: &Member, candidate: &Candidate) -> Option<Landing> {
    let reads = ctx.reads();
    let landings = &reads.queue.landings;
    let earlier = || {
        landings
            .iter()
            .rev()
            .filter(|((pull, k), landing)| {
                *k < candidate.build && member.asked_under(*pull, *k) && landing.tip == candidate.on
            })
            .map(|(_, landing)| landing)
            .next()
    };
    landings
        .get(&(member.pull, candidate.build))
        .or_else(earlier)
        .cloned()
}

pub(super) fn pulls(
    ctx: &RunContext<'_>,
    members: &[Member],
    record: Option<&QueueRecord>,
    checks: &BTreeMap<u64, Vec<RefCheck>>,
) -> Vec<Pull> {
    members
        .iter()
        .filter_map(|member| {
            let head = member.joined_under()?.to_owned();
            let mut candidate = member.now.candidate.clone();
            let mut earlier = Vec::new();
            if let Some(candidate) = &mut candidate {
                candidate.landing = landing_of(ctx, member, candidate);
                if let Built::Made(content) = &candidate.result {
                    earlier = same_tree(&member.past, content);
                    candidate.built_ms = built_ms(ctx, member, &content.commit);
                    candidate.checks = checks
                        .get(&member.pull)
                        .map(|checks| checks.iter().map(state_of).collect())
                        .unwrap_or_default();
                }
            }
            Some(Pull {
                number: member.pull,
                issue: member.run.issue(),
                head,
                blocks: u32::try_from(member.blocks.len()).unwrap_or(u32::MAX),
                ready_ms: member.ready_ms,
                marked: record
                    .and_then(|record| record.next.iter().position(|run| *run == member.run))
                    .and_then(|at| u64::try_from(at).ok()),
                sent_back: member.past.sent_back,
                place: place(ctx, member),
                built: member.past.built,
                candidate,
                earlier,
            })
        })
        .collect()
}

pub(super) fn named(members: &[Member], order: &[QueuePlace]) -> Vec<Named> {
    order
        .iter()
        .filter_map(|place| {
            let member = members.iter().find(|member| member.run == place.run)?;
            Some(Named {
                pull: member.pull,
                head: place.head.clone(),
            })
        })
        .collect()
}

fn place(ctx: &RunContext<'_>, member: &Member) -> Place {
    if member.unanswered() {
        let out_ms = written_ms(ctx, member.now.out_at, &member.aside_key());
        return Place::Out(StepOut::Unanswered { out_ms });
    }
    member.now.place.clone()
}

pub(super) fn built_ms(ctx: &RunContext<'_>, member: &Member, commit: &str) -> u64 {
    written_ms(ctx, member.now.built_at, commit)
}

fn written_ms(ctx: &RunContext<'_>, at: Option<Written>, key: &str) -> u64 {
    match at {
        Some(at) if at.generation == ctx.ledger.generation() => at.ms,
        _ => first_seen(ctx, key),
    }
}

pub(super) fn first_seen(ctx: &RunContext<'_>, commit: &str) -> u64 {
    let now = ctx.ledger.now_ms();
    *ctx.reads()
        .queue
        .seen
        .entry(commit.to_owned())
        .or_insert(now)
}

pub(super) fn merged(
    pasts: &[(u64, &Past)],
    tip: &str,
    shape: &CommitShape,
    landed: Option<&(u64, String)>,
) -> Option<Merged> {
    let parent = shape.parents.first()?;
    let passed = |past: &Past, made: &Made| past.passed.contains(&made.k);
    let named = pasts.iter().find_map(|(pull, past)| {
        let recorded = past.merged.as_ref().filter(|(_, sha)| sha == tip);
        let read = landed.filter(|(of, _)| of == pull);
        let head = recorded
            .map(|(head, _)| head)
            .or(read.map(|(_, head)| head))?;
        let made = past.last_passed(head)?;
        Some((*pull, *past, made))
    });
    let (pull, past, made) = named.or_else(|| {
        if shape.parents.len() != 1 {
            return None;
        }
        pasts
            .iter()
            .flat_map(|(pull, past)| past.made.iter().map(move |made| (*pull, *past, made)))
            .rfind(|(_, past, made)| {
                made.on == *parent && made.content.tree == shape.tree && passed(past, made)
            })
    })?;
    Some(Merged {
        pull,
        onto: made.on.clone(),
        parent: parent.clone(),
        landed: Content {
            commit: tip.to_owned(),
            tree: shape.tree.clone(),
        },
        candidate: made.content.clone(),
        earlier: same_tree(past, &made.content),
    })
}

pub(super) fn tree_of<'a>(pasts: &[(u64, &'a Past)], commit: &str) -> Option<&'a str> {
    pasts
        .iter()
        .flat_map(|(_, past)| &past.made)
        .find(|made| made.content.commit == commit)
        .map(|made| made.content.tree.as_str())
}
