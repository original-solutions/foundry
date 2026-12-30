use std::collections::BTreeMap;

use foundry_proto::factory::{
    QueueHold, QueueLine, QueuePlace, QueueRecord, RunId, RunQueue, RunQueueState,
};

use super::entry;
use super::history::PutAside;
use super::members::{self, Member};
use super::rules::{self, Hold, Notice, Place, Pull, Snapshot, Stop};
use crate::factory::ledger::steps::{QueueHeldKind, QueueSentBack};
use crate::factory::runs::feedback;

pub(super) const ANSWER_LOST: &str = "GitHub did not say whether it merged.";
const NOT_ANSWERING: &str = "GitHub is not answering";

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

pub(super) fn line(notices: &[Notice], branch: &str) -> Option<QueueLine> {
    notices
        .iter()
        .min_by_key(|notice| match notice {
            Notice::Paused => 0,
            Notice::Stopped(_) => 1,
            Notice::TipRed { .. } => 2,
            Notice::WaitingForLanding { .. } => 3,
            Notice::WaitingForCheck { .. } => 4,
            Notice::LandedUntested { .. } => 5,
        })
        .map(|notice| match notice {
            Notice::Paused => paused(),
            Notice::Stopped(stop) => QueueLine {
                line: Some(stopped(stop, branch)),
                try_again: true,
            },
            Notice::TipRed { checks } => says(format!("{branch} is red: {}", checks.join(", "))),
            Notice::WaitingForCheck { check, minutes, .. } => {
                says(format!("Waiting for {check} for {minutes} minutes"))
            }
            Notice::WaitingForLanding { pull } => {
                says(format!("Waiting for GitHub to merge #{pull} onto {branch}"))
            }
            Notice::LandedUntested { pull } => {
                says(format!("#{pull} landed on a commit it was not tested on"))
            }
        })
}

fn stopped(stop: &Stop, branch: &str) -> String {
    match stop {
        Stop::Check { check, .. } => {
            format!("Stopped: {check} did not run on a foundry-queue/ branch.")
        }
        Stop::TipCheck { check, .. } => format!("Stopped: {check} did not run on {branch}."),
        Stop::OtherContent { pull, .. } => {
            format!("Stopped: #{pull} landed with content that was not tested.")
        }
    }
}

pub(super) fn held(why: &Hold, branch: &str) -> (QueueHeldKind, String) {
    match why {
        Hold::SentBackTwice(rules::Fault::Checks(checks)) => (
            QueueHeldKind::SentBackTwice,
            format!(
                "The queue sent it back twice, and it failed again: {}.",
                checks.join(", ")
            ),
        ),
        Hold::SentBackTwice(rules::Fault::Conflict) => (
            QueueHeldKind::SentBackTwice,
            format!("The queue sent it back twice, and it conflicts with {branch} again."),
        ),
        Hold::NothingToMerge => (
            QueueHeldKind::NothingToMerge,
            format!("It adds nothing to {branch}."),
        ),
        Hold::BuildRefused(words) => (
            QueueHeldKind::BuildRefused,
            format!("GitHub refused to build its candidate: {words}"),
        ),
        Hold::MergeRefused(words) => (
            QueueHeldKind::MergeRefused,
            format!("GitHub refused the merge: {words}"),
        ),
        Hold::AnswerLost => (QueueHeldKind::AnswerLost, ANSWER_LOST.to_owned()),
        Hold::NoLanding => (
            QueueHeldKind::NoLanding,
            format!("GitHub did not merge it onto {branch} for 10 minutes."),
        ),
        Hold::OtherTree { landing, candidate } => (
            QueueHeldKind::OtherTree,
            format!(
                "GitHub's merge of it onto {branch} has tree {landing}, and its candidate built there has tree {candidate}."
            ),
        ),
    }
}

fn sent_back_last(why: &QueueSentBack, branch: &str) -> String {
    match why {
        QueueSentBack::Checks { names, .. } => {
            format!("The queue sent it back twice, the last time because it failed: {names}.")
        }
        QueueSentBack::Conflict => {
            format!(
                "The queue sent it back twice, the last time because it conflicted with {branch}."
            )
        }
    }
}

fn sent_back_twice(member: &Member, head: &str, branch: &str) -> Option<PutAside> {
    let past = &member.past;
    past.sent_back_last
        .as_ref()
        .filter(|_| past.sent_back >= rules::SENDS_BACK && past.sent_back_twice.is_none())
        .map(|(k, why)| PutAside {
            head: head.to_owned(),
            k: *k,
            kind: QueueHeldKind::SentBackTwice,
            words: sent_back_last(why, branch),
        })
}

fn round_due(member: &Member) -> bool {
    feedback::waiting(&member.events) || feedback::sent_back_unasked(&member.events)
}

fn with_written(member: &Member, derived: Option<PutAside>, head: &str) -> Vec<PutAside> {
    if member.past.merged.is_some() {
        return Vec::new();
    }
    derived
        .into_iter()
        .chain(member.past.standing(head).cloned())
        .collect()
}

pub(super) fn standing(member: &Member, head: &str, branch: &str) -> Vec<PutAside> {
    let derived = sent_back_twice(member, head, branch).filter(|_| !round_due(member));
    with_written(member, derived, head)
}

pub(super) fn sent_back_twice_unwaived(member: &Member, waives: &[String]) -> bool {
    let head = member.head.as_deref().unwrap_or_default();
    with_written(member, sent_back_twice(member, head, ""), head)
        .iter()
        .any(|aside| aside.kind == QueueHeldKind::SentBackTwice && !waives.contains(&aside.key()))
}

fn at_rest(member: &Member, head: &str, branch: &str) -> Option<RunQueue> {
    let asides = with_written(member, sent_back_twice(member, head, branch), head);
    if asides.is_empty() {
        return None;
    }
    if round_due(member) {
        return Some(out(head, entry::ROUND_WAITING));
    }
    Some(waits(head, asides.iter().map(hold).collect()))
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
    if member.unanswered() {
        return Some(NOT_ANSWERING.to_owned());
    }
    if matches!(member.now.place, Place::Window { .. }) {
        return None;
    }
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
    branch: &str,
) -> BTreeMap<RunId, RunQueue> {
    let given = record.map_or(&[][..], |record| &record.order);
    let order = rules::line(&Snapshot {
        now_ms,
        pulls,
        order: Some(members::named(members, given)),
        ..Snapshot::default()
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
                    ..card(
                        match member.now.place {
                            Place::Window { .. } => RunQueueState::Testing,
                            _ => RunQueueState::Waiting,
                        },
                        head,
                    )
                },
                None => RunQueue {
                    next,
                    ..shown
                        .get(&member.run)
                        .filter(|shown| shown.head == gated)
                        .cloned()
                        .or_else(|| at_rest(member, gated, branch))?
                },
            };
            Some((member.run.clone(), card))
        })
        .collect()
}
