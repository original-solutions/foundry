use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::RunEvent;

use crate::factory::ledger::steps::{
    MergeHeld, QueueHeldKind, QueueJoinedBy, QueueSteppedOut, Step,
};
use crate::factory::queue::board;
use crate::factory::runs::progress::step_text;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutAside {
    pub head: String,
    pub k: u32,
    pub kind: QueueHeldKind,
    pub words: String,
}

impl PutAside {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.k)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past {
    pub highest: u32,
    pub named: BTreeMap<u32, String>,
    pub cleared: BTreeSet<u32>,
    pub landing: Option<u32>,
    pub joins: u32,
    pub put_aside: Option<PutAside>,
    pub merged: Option<(String, String)>,
}

impl Past {
    pub fn end_landing(&mut self) {
        if let Some(k) = self.landing.take() {
            self.cleared.remove(&k);
        }
    }

    pub fn add(&mut self, other: &Past) {
        self.end_landing();
        self.landing = other.landing;
        if other.joins > 0 || other.put_aside.is_some() {
            self.put_aside.clone_from(&other.put_aside);
        }
        self.joins += other.joins;
        self.highest = self.highest.max(other.highest);
        self.named
            .extend(other.named.iter().map(|(k, head)| (*k, head.clone())));
        self.cleared.extend(&other.cleared);
        if self.merged.is_none() {
            self.merged.clone_from(&other.merged);
        }
    }

    pub fn next(&self) -> u32 {
        self.highest + 1
    }

    pub fn standing(&self, head: &str) -> Option<&PutAside> {
        self.put_aside.as_ref().filter(|aside| {
            aside.head == head
                && matches!(
                    aside.kind,
                    QueueHeldKind::MergeRefused | QueueHeldKind::AnswerLost
                )
        })
    }

    pub fn left_over(&self) -> impl Iterator<Item = (u32, &str)> {
        self.named
            .iter()
            .filter(|(k, _)| !self.cleared.contains(k))
            .map(|(k, head)| (*k, head.as_str()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub joined: Option<(String, QueueJoinedBy)>,
    pub sending: Option<String>,
    pub lost: Option<String>,
}

impl Now {
    fn leave(&mut self) {
        self.joined = None;
        self.lost = None;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub past: Past,
    pub now: Now,
}

pub fn read(events: &[RunEvent]) -> History {
    let mut history = History::default();
    for step in events.iter().filter_map(step_text) {
        history.take(Step::parse(&step));
    }
    history
}

impl History {
    fn take(&mut self, step: Step) {
        let History { past, now } = self;
        match step {
            Step::QueueJoined { head, by } => {
                now.leave();
                past.end_landing();
                past.put_aside = None;
                past.joins += 1;
                now.joined = Some((head, by));
            }
            Step::QueueWindow { .. } => past.end_landing(),
            Step::QueueBuilding { head, k } => {
                past.highest = past.highest.max(k);
                past.named.insert(k, head);
            }
            Step::QueueSteppedOut {
                k,
                why: QueueSteppedOut::Failed { .. },
                ..
            } => past.landing = Some(k),
            Step::QueueLeft { .. } => {
                let lost = now.lost.take();
                now.leave();
                past.end_landing();
                if let Some(head) = lost {
                    let k = past.next();
                    past.highest = k;
                    past.put_aside = Some(PutAside {
                        head,
                        k,
                        kind: QueueHeldKind::AnswerLost,
                        words: board::ANSWER_LOST.to_owned(),
                    });
                }
            }
            Step::QueueSentBack { .. } => {
                now.leave();
                past.landing = None;
            }
            Step::QueueHeld {
                head,
                k,
                kind,
                words,
            } => {
                now.leave();
                past.end_landing();
                past.highest = past.highest.max(k);
                past.put_aside = Some(PutAside {
                    head,
                    k,
                    kind,
                    words,
                });
            }
            Step::QueueCleared { k, .. } => {
                past.cleared.insert(k);
            }
            Step::MergeSent { head } => now.sending = Some(head),
            Step::MergeHeld { head, held } => {
                now.sending = None;
                let joined = now.joined.as_ref().is_some_and(|(at, _)| *at == head);
                if held == MergeHeld::Lost && joined {
                    now.lost = Some(head);
                }
            }
            Step::QueueRefused { .. } => now.sending = None,
            Step::MergeRecorded { head, sha, .. } => {
                now.sending = None;
                now.leave();
                past.end_landing();
                past.merged = Some((head, sha));
            }
            _ => {}
        }
    }
}
