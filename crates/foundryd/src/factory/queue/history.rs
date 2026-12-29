use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::RunEvent;

use crate::factory::ledger::steps::{
    MergeHeld, QueueFailure, QueueHeldKind, QueueJoinedBy, QueueResult, QueueSentBack,
    QueueSteppedOut, QueueUnbuilt, Step,
};
use crate::factory::queue::board;
use crate::factory::queue::rules::{Built, Candidate, Content, Failure, Place, Sent, StepOut};
use crate::factory::runs::progress::step_text;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub k: u32,
    pub head: String,
    pub content: Content,
    pub on: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutAside {
    pub head: String,
    pub k: u32,
    pub kind: QueueHeldKind,
    pub words: String,
}

impl PutAside {
    pub fn key(&self) -> String {
        format!("{}{}", key_prefix(self.kind), self.k)
    }
}

fn key_prefix(kind: QueueHeldKind) -> String {
    format!("{kind}:")
}

pub fn holds_for(key: &str, kind: QueueHeldKind) -> bool {
    key.starts_with(&key_prefix(kind))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub generation: u64,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past {
    pub built: u32,
    pub sent_back: u32,
    pub sent_back_last: Option<(u32, QueueSentBack)>,
    pub made: Vec<Made>,
    pub named: BTreeMap<u32, String>,
    pub cleared: BTreeSet<u32>,
    pub landing: Option<u32>,
    pub passed: BTreeSet<u32>,
    pub joins: u32,
    pub put_aside: Option<PutAside>,
    pub sent_back_twice: Option<PutAside>,
    pub merged: Option<(String, String)>,
}

impl Past {
    pub fn is_empty(&self) -> bool {
        *self == Past::default()
    }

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
        if other.sent_back_twice.is_some() {
            self.sent_back_twice.clone_from(&other.sent_back_twice);
        }
        self.joins += other.joins;
        self.built = self.built.max(other.built);
        self.sent_back += other.sent_back;
        if other.sent_back_last.is_some() {
            self.sent_back_last.clone_from(&other.sent_back_last);
        }
        self.made.extend(other.made.iter().cloned());
        self.named
            .extend(other.named.iter().map(|(k, head)| (*k, head.clone())));
        self.cleared.extend(&other.cleared);
        self.passed.extend(&other.passed);
        if self.merged.is_none() {
            self.merged.clone_from(&other.merged);
        }
    }

    pub fn standing(&self, head: &str) -> impl Iterator<Item = &PutAside> {
        self.sent_back_twice.iter().chain(
            self.put_aside
                .iter()
                .filter(move |aside| aside.head == head),
        )
    }

    pub fn last_made(&self, head: &str) -> Option<&Made> {
        self.made.iter().rev().find(|made| made.head == head)
    }

    pub fn last_passed(&self, head: &str) -> Option<&Made> {
        self.made
            .iter()
            .rfind(|made| made.head == head && self.passed.contains(&made.k))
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
    pub place: Place,
    pub candidate: Option<Candidate>,
    pub built_at: Option<Written>,
    pub out_at: Option<Written>,
    pub answered: BTreeSet<u32>,
    pub sending: Option<String>,
}

impl Now {
    fn leave(&mut self) {
        self.joined = None;
        self.place = Place::Waiting;
        self.candidate = None;
        self.built_at = None;
        self.out_at = None;
    }

    fn building(&mut self, head: &str, k: u32) -> Option<&mut Candidate> {
        self.candidate
            .as_mut()
            .filter(|candidate| candidate.build == k && candidate.head == head)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub past: Past,
    pub now: Now,
}

pub fn read(events: &[RunEvent]) -> History {
    let mut history = History::default();
    for event in events {
        let Some(step) = step_text(event).map(|text| Step::parse(&text)) else {
            continue;
        };
        let at = Written {
            generation: event.generation,
            ms: event.ms,
        };
        history.take(step, at);
    }
    history
}

impl History {
    fn take(&mut self, step: Step, at: Written) {
        let History { past, now } = self;
        match step {
            Step::QueueJoined { head, by } => {
                now.leave();
                past.end_landing();
                past.put_aside = None;
                past.joins += 1;
                now.joined = Some((head, by));
            }
            Step::QueueWindow {
                head,
                k,
                entered,
                on,
                misses,
                failed,
            } => {
                past.end_landing();
                now.place = Place::Window { entered };
                now.built_at = None;
                now.out_at = None;
                now.candidate = Some(Candidate {
                    build: k,
                    head,
                    on,
                    result: Built::Building,
                    built_ms: 0,
                    checks: Vec::new(),
                    failed: failed.map(|QueueFailure { tree, checks }| Failure { tree, checks }),
                    misses,
                    landing: None,
                    sent: None,
                });
            }
            Step::QueueBuilding { head, k } => {
                past.built = past.built.max(k);
                past.named.insert(k, head);
            }
            Step::QueueBuilt {
                head,
                k,
                commit,
                tree,
                on,
            } => {
                let content = Content { commit, tree };
                if let Some(candidate) = now.building(&head, k) {
                    candidate.result = Built::Made(content.clone());
                    now.built_at = Some(at);
                }
                past.made.push(Made {
                    k,
                    head,
                    content,
                    on,
                });
            }
            Step::QueueUnbuilt { head, k, why } => {
                if let Some(candidate) = now.building(&head, k) {
                    candidate.result = match why {
                        QueueUnbuilt::Conflict => Built::Conflict,
                        QueueUnbuilt::Nothing => Built::Nothing,
                        QueueUnbuilt::Refused { words } => Built::Refused(words),
                    };
                }
            }
            Step::QueueResult { k, result, .. } => {
                now.answered.insert(k);
                if result == QueueResult::Passed {
                    past.passed.insert(k);
                }
            }
            Step::QueueSteppedOut { head, k, why } => {
                if now.building(&head, k).is_some() {
                    now.out_at = Some(at);
                    now.place = Place::Out(match why {
                        QueueSteppedOut::Failed { checks } => {
                            past.landing = Some(k);
                            StepOut::Failed { checks }
                        }
                        QueueSteppedOut::Beside { pull } => StepOut::Beside { pull },
                        QueueSteppedOut::TipRed { checks } => StepOut::TipRed { checks },
                        QueueSteppedOut::Unanswered => StepOut::Unanswered { out_ms: 0 },
                    });
                }
            }
            Step::QueueLeft { .. } => {
                let sent = now.candidate.take();
                now.leave();
                past.end_landing();
                if let Some(lost) = sent.filter(|at| matches!(at.sent, Some(Sent::Lost))) {
                    past.put_aside = Some(PutAside {
                        head: lost.head,
                        k: lost.build,
                        kind: QueueHeldKind::AnswerLost,
                        words: board::ANSWER_LOST.to_owned(),
                    });
                }
            }
            Step::QueueSentBack { why, .. } => {
                let k = now
                    .candidate
                    .as_ref()
                    .map_or(past.built, |candidate| candidate.build);
                now.leave();
                past.landing = None;
                past.sent_back += 1;
                past.sent_back_last = Some((k, why));
            }
            Step::QueueHeld {
                head,
                k,
                kind,
                words,
            } => {
                now.leave();
                past.end_landing();
                let twice = kind == QueueHeldKind::SentBackTwice;
                let aside = Some(PutAside {
                    head,
                    k,
                    kind,
                    words,
                });
                if twice {
                    past.sent_back_twice = aside;
                    past.put_aside = None;
                } else {
                    past.put_aside = aside;
                }
            }
            Step::QueueCleared { k, .. } => {
                past.cleared.insert(k);
            }
            Step::MergeSent { head } => now.sending = Some(head),
            Step::MergeHeld { head, held } => {
                now.sending = None;
                if held == MergeHeld::Lost
                    && let Some(candidate) = now.candidate.as_mut().filter(|at| at.head == head)
                {
                    candidate.sent = Some(Sent::Lost);
                }
            }
            Step::QueueRefused {
                head,
                k,
                tip,
                words,
            } => {
                now.sending = None;
                if let Some(candidate) = now.building(&head, k) {
                    candidate.sent = Some(Sent::Refused { tip, words });
                }
            }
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
