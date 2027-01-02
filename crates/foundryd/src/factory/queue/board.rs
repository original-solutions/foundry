use std::collections::BTreeMap;

use foundry_proto::factory::{
    QueueHold, QueueLine, QueuePlace, QueueRecord, RunId, RunQueue, RunQueueState,
};

use super::entry;
use super::history::PutAside;
use super::members::{self, Member};
use super::rules::{self, Pull, Snapshot};
use crate::factory::runs::feedback;

pub(super) const ANSWER_LOST: &str = "GitHub did not say whether it merged.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    pub runs: BTreeMap<RunId, RunQueue>,
    pub line: Option<QueueLine>,
}

pub(super) fn says(line: impl Into<String>) -> QueueLine {
    QueueLine {
        line: Some(line.into()),
        try_again: false,
    }
}

pub(super) fn paused() -> QueueLine {
    says("Paused")
}

pub(super) fn red(checks: &[String], branch: &str) -> QueueLine {
    says(format!("{branch} is red: {}", checks.join(", ")))
}

pub(super) fn merge_refused(words: &str) -> String {
    format!("GitHub refused the merge: {words}")
}

fn round_due(member: &Member) -> bool {
    feedback::waiting(&member.events) || feedback::sent_back_unasked(&member.events)
}

pub(super) fn standing<'a>(member: &'a Member, head: &str) -> Option<&'a PutAside> {
    if member.past.merged.is_some() {
        return None;
    }
    member.past.standing(head)
}

fn at_rest(member: &Member, head: &str) -> Option<RunQueue> {
    if member.past.merged.is_none() && round_due(member) {
        return Some(out(head, entry::ROUND_WAITING));
    }
    Some(waits(head, vec![hold(standing(member, head)?)]))
}

pub(super) fn hold(aside: &PutAside) -> QueueHold {
    QueueHold {
        key: aside.key(),
        text: aside.words.clone(),
    }
}

pub(super) fn card(state: RunQueueState, head: &str) -> RunQueue {
    RunQueue {
        state,
        head: head.to_owned(),
        place: None,
        why: None,
        next: false,
        checks_failed: false,
        holds: Vec::new(),
    }
}

pub(super) fn waits(head: &str, holds: Vec<QueueHold>) -> RunQueue {
    RunQueue {
        holds,
        ..card(RunQueueState::Person, head)
    }
}

pub(super) fn out(head: &str, why: impl Into<String>) -> RunQueue {
    RunQueue {
        why: Some(why.into()),
        ..card(RunQueueState::Out, head)
    }
}

fn waits_for(member: &Member, head: &str, order: &[QueuePlace]) -> Option<String> {
    order
        .iter()
        .find(|place| place.run == member.run && place.head == head)
        .map(|place| place.why.clone())
        .filter(|why| !why.is_empty())
}

pub(super) fn runs(
    members: &[Member],
    pulls: Vec<Pull>,
    record: Option<&QueueRecord>,
    now_ms: u64,
    shown: &BTreeMap<RunId, RunQueue>,
) -> BTreeMap<RunId, RunQueue> {
    let given = record.map_or(&[][..], |record| &record.order);
    let order = rules::line(&Snapshot {
        now_ms,
        pulls,
        order: Some(members::named(members, given)),
    });
    members
        .iter()
        .filter_map(|member| {
            let gated = member.head.as_deref()?;
            let next = record.is_some_and(|record| record.next.contains(&member.run));
            let card = match member.joined_under() {
                Some(head) => RunQueue {
                    place: order
                        .iter()
                        .position(|pull| *pull == member.pull)
                        .and_then(|at| u32::try_from(at + 1).ok()),
                    next,
                    why: waits_for(member, head, given),
                    ..card(RunQueueState::Waiting, head)
                },
                None => RunQueue {
                    next,
                    ..shown
                        .get(&member.run)
                        .filter(|shown| shown.head == gated)
                        .cloned()
                        .or_else(|| at_rest(member, gated))?
                },
            };
            Some((member.run.clone(), card))
        })
        .collect()
}
