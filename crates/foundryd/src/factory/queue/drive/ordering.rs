use std::collections::BTreeSet;

use foundry_proto::factory::{QueueNote, QueueNoteState, QueuePlace, QueueRecord};

use super::{Driver, NOTE_WAITED, Snapshot, Step, candidate, members, refused, rules};
use crate::factory::queue::members::Member;
use crate::factory::queue::orders::{self, Heads, Told, Waited};
use crate::factory::queue::rules::{MINUTE_MS, Named, Pull};
use crate::factory::release_manager;
use crate::factory::runs::RunError;
use crate::factory::runs::release_managing::{Answer, Asker, Asking, LOST, Noting};
use crate::factory::worker::LeaseLost;

const ENOUGH_TO_ORDER: usize = 2;
const NOTE_WAITS_MS: u64 = 8 * MINUTE_MS;

pub trait Manager {
    fn ask(
        &self,
        waiting: Vec<release_manager::Candidate>,
        note: Option<Noting<'_>>,
    ) -> Result<Asking, LeaseLost>;

    fn follow(&self) -> Result<Answer, LeaseLost>;

    fn stop(&self) -> Result<(), LeaseLost>;
}

impl Manager for Asker<'_> {
    fn ask(
        &self,
        waiting: Vec<release_manager::Candidate>,
        note: Option<Noting<'_>>,
    ) -> Result<Asking, LeaseLost> {
        Asker::ask(self, waiting, note)
    }

    fn follow(&self) -> Result<Answer, LeaseLost> {
        Asker::follow(self)
    }

    fn stop(&self) -> Result<(), LeaseLost> {
        Asker::stop(self)
    }
}

impl Driver<'_, '_> {
    pub(super) fn stop_ordering(&self, why: &str) -> Result<(), RunError> {
        self.manager.stop()?;
        self.ctx.held()?;
        let records = self.ctx.ledger.queue_records();
        records
            .end_note(self.ctx.project.id, why)
            .map_err(refused)?;
        self.ctx.reads().queue.orders = orders::Orders::default();
        self.keep_places(|_| false).map(drop)
    }

    pub(super) fn follow_the_order(&self) -> Result<(), RunError> {
        let answer = self.manager.follow()?;
        self.end_the_note(&answer)?;
        if let Answer::NoAnswer(why) | Answer::Noted { gave: Err(why), .. } = &answer {
            let stands = if self.ctx.reads().queue.orders.for_a_note {
                "the order it has"
            } else {
                "its rule order"
            };
            tracing::warn!(
                project = %self.ctx.project.id,
                "factory: the Release Manager gave no order, so the queue keeps {stands}: {}",
                self.ctx.hide(why)
            );
        }
        let mut reads = self.ctx.reads();
        let kept = &mut reads.queue.orders;
        match answer {
            Answer::Running => {}
            Answer::Nothing => {
                if kept.asked.take().is_some() {
                    kept.told = None;
                }
            }
            Answer::NoAnswer(_) | Answer::Noted { gave: Err(_), .. } => {
                kept.asked = None;
                if !kept.for_a_note {
                    kept.give(Vec::new());
                }
            }
            Answer::Order(order)
            | Answer::Noted {
                gave: Ok(order), ..
            } => {
                let asked = kept.asked.take().unwrap_or_default();
                kept.give(orders::places(&asked, order));
            }
        }
        Ok(())
    }

    fn end_the_note(&self, answer: &Answer) -> Result<(), RunError> {
        let state = match answer {
            Answer::Running => return Ok(()),
            Answer::Noted {
                reply: Some(reply), ..
            } => QueueNoteState::Answered {
                answer: reply.clone(),
            },
            Answer::Noted { reply: None, .. } | Answer::Order(_) => QueueNoteState::NoReply,
            Answer::NoAnswer(why) => QueueNoteState::Failed {
                reason: self.ctx.hide(why),
            },
            Answer::Nothing => QueueNoteState::Failed {
                reason: LOST.to_owned(),
            },
        };
        match self.note_that_is(&QueueNoteState::Sent)? {
            Some(note) => self
                .move_note(&note, &QueueNoteState::Sent, state)
                .map(drop),
            None => Ok(()),
        }
    }

    pub(super) fn refuse_a_late_note(&self) -> Result<(), RunError> {
        let Some(note) = self.note_that_is(&QueueNoteState::Waiting)? else {
            return Ok(());
        };
        let now_ms = self.ctx.ledger.now_ms();
        let since = {
            let mut reads = self.ctx.reads();
            let orders = &mut reads.queue.orders;
            orders.note_waits_since((note.reply, note.index), now_ms)
        };
        if now_ms.saturating_sub(since) < NOTE_WAITS_MS {
            return Ok(());
        }
        let reason = NOTE_WAITED.into();
        let refused = QueueNoteState::Refused { reason };
        self.move_note(&note, &QueueNoteState::Waiting, refused)
            .map(drop)
    }

    fn move_note(
        &self,
        note: &QueueNote,
        from: &QueueNoteState,
        to: QueueNoteState,
    ) -> Result<bool, RunError> {
        self.ctx.held()?;
        let records = self.ctx.ledger.queue_records();
        let moved = records.move_note(self.ctx.project.id, note.reply, note.index, from, to);
        moved.map_err(refused)
    }

    fn note_that_is(&self, state: &QueueNoteState) -> Result<Option<QueueNote>, RunError> {
        let records = self.ctx.ledger.queue_records();
        let record = records.read(self.ctx.project.id)?;
        Ok(record
            .and_then(|record| record.note)
            .filter(|note| note.state == *state))
    }

    pub(super) fn apply_the_order(
        &self,
        members: &mut [Member],
        record: &mut Option<QueueRecord>,
    ) -> Result<(), RunError> {
        self.remember_the_order(record.as_ref());
        let given = self.ctx.reads().queue.orders.given.clone();
        let joined: BTreeSet<_> = members
            .iter()
            .filter_map(|member| Some((member.run.clone(), member.joined_under()?.to_owned())))
            .collect();
        let stands = |place: &QueuePlace| joined.contains(&(place.run.clone(), place.head.clone()));
        let Some(mut given) = given else {
            let order = self.keep_places(stands)?;
            if let Some(record) = record {
                record.order = order;
            }
            return Ok(());
        };
        given.retain(stands);
        let project = self.ctx.project.id;
        let records = self.ctx.ledger.queue_records();
        let order = records.reasoned(given).map_err(refused)?;
        self.note_the_order(members, order.places(), record.as_ref())?;
        self.ctx.held()?;
        records.give(project, order).map_err(refused)?;
        self.ctx.reads().queue.orders.given = None;
        *record = records.read(project)?;
        Ok(())
    }

    fn remember_the_order(&self, record: Option<&QueueRecord>) {
        if self.ctx.reads().queue.orders.told.is_some() {
            return;
        }
        self.ctx.reads().queue.orders.told = Some(told_by(record));
    }

    fn keep_places(&self, keep: impl Fn(&QueuePlace) -> bool) -> Result<Vec<QueuePlace>, RunError> {
        self.ctx.held()?;
        let records = self.ctx.ledger.queue_records();
        let kept = records.keep_places(self.ctx.project.id, keep);
        kept.map_err(refused)
    }

    fn note_the_order(
        &self,
        members: &mut [Member],
        order: &[QueuePlace],
        record: Option<&QueueRecord>,
    ) -> Result<(), RunError> {
        let pulls = members::pulls(members, record);
        let named = members::named(members, order);
        let line = |order: Option<Vec<Named>>| {
            rules::line(&Snapshot {
                now_ms: self.ctx.ledger.now_ms(),
                pulls: pulls
                    .iter()
                    .filter(|pull| named.iter().any(|named| named.pull == pull.number))
                    .cloned()
                    .collect(),
                order,
            })
        };
        let (gave, rule) = (line(Some(named.clone())), line(None));
        for place in order {
            if self.ctx.reads().queue.orders.noted.contains(&place.run) {
                continue;
            }
            let Some(member) = members.iter_mut().find(|member| member.run == place.run) else {
                continue;
            };
            let step = Step::QueueOrdered {
                head: place.head.clone(),
                gave: gave.clone(),
                rule: rule.clone(),
                why: candidate::short(&place.why),
            };
            self.write(member, &step)?;
            let mut reads = self.ctx.reads();
            reads.queue.orders.noted.insert(place.run.clone());
        }
        Ok(())
    }

    pub(super) fn ask_for_an_order(
        &self,
        members: &[Member],
        record: Option<&QueueRecord>,
    ) -> Result<(), RunError> {
        let mut pulls = members::pulls(members, record);
        let line = rules::line(&Snapshot {
            now_ms: self.ctx.ledger.now_ms(),
            pulls: pulls.clone(),
            order: record.map(|record| members::named(members, &record.order)),
        });
        pulls.sort_by_key(|pull| line.iter().position(|number| *number == pull.number));
        let of = |pull: &Pull| members.iter().find(|member| member.pull == pull.number);
        let waiting = heads(members, &pulls);
        let note = self.note_that_is(&QueueNoteState::Waiting)?;
        let key = note.as_ref().map(|note| (note.reply, note.index));
        let due;
        {
            let mut reads = self.ctx.reads();
            let kept = &mut reads.queue.orders;
            let told = kept.told.get_or_insert_with(|| told_by(record));
            for member in members.iter().filter(|member| member.past.merged.is_some()) {
                told.merged(&member.run);
            }
            told.note(waiting.clone());
            let changed = told.changed;
            kept.changes.retain(|(number, head), _| {
                pulls
                    .iter()
                    .any(|pull| pull.number == *number && pull.head == *head)
            });
            due = waiting.len() >= ENOUGH_TO_ORDER && changed;
            if !(due || note.is_some())
                || kept.asked.is_some()
                || kept.waits_after_a_failure(&waiting, key, self.ctx.ledger.now_ms())
            {
                return Ok(());
            }
        }
        let mut told = Vec::new();
        let mut asked = Vec::new();
        for pull in &pulls {
            let Some(member) = of(pull) else { continue };
            told.push(self.told_of(member, pull)?);
            asked.push(Waited {
                pull: pull.number,
                run: member.run.clone(),
                head: pull.head.clone(),
            });
        }
        let sent = || {
            let Some(note) = &note else { return false };
            let marked = self.move_note(note, &QueueNoteState::Waiting, QueueNoteState::Sent);
            marked.unwrap_or_else(|error| {
                tracing::warn!(
                    project = %self.ctx.project.id,
                    "a note to the merge queue could not be marked as sent: {}",
                    self.ctx.hide(&error.to_string())
                );
                false
            })
        };
        let noting = note.as_ref().map(|note| Noting {
            text: &note.text,
            sent: &sent,
        });
        let mut asking = self.manager.ask(told.clone(), noting)?;
        if due && note.is_some() && matches!(asking, Asking::NoMachine(_)) {
            asking = self.manager.ask(told, None)?;
        }
        if let Some(note) = note.as_ref().filter(|_| asking != Asking::Started) {
            self.move_note(note, &QueueNoteState::Sent, QueueNoteState::Waiting)?;
        }
        let refused = match &asking {
            Asking::NoSlot => Some("no slot is free".to_owned()),
            Asking::NoMachine(why) => Some(self.ctx.hide(why)),
            Asking::Started | Asking::Already | Asking::Later => None,
        };
        let mut reads = self.ctx.reads();
        let kept = &mut reads.queue.orders;
        match asking {
            Asking::Started => {
                kept.started(asked, Told::of(waiting));
                kept.for_a_note = !due;
            }
            Asking::Later => kept.failed(waiting, key, self.ctx.ledger.now_ms()),
            Asking::Already | Asking::NoSlot | Asking::NoMachine(_) => {}
        }
        if let Some(why) = refused.as_ref().filter(|_| kept.refused != refused) {
            tracing::warn!(
                project = %self.ctx.project.id,
                "factory: no Release Manager can start, so the queue keeps the order it has: {why}"
            );
        }
        kept.refused = refused;
        Ok(())
    }

    fn told_of(
        &self,
        member: &Member,
        pull: &Pull,
    ) -> Result<release_manager::Candidate, RunError> {
        let key = (pull.number, pull.head.clone());
        let kept = self.ctx.reads().queue.orders.changes.get(&key).cloned();
        let change = match kept {
            Some(change) => change,
            None => {
                let tracker = self.ctx.tracker()?;
                let change = tracker.pull_request_change(self.ctx.repo(), pull.number)?;
                let mut reads = self.ctx.reads();
                reads.queue.orders.changes.insert(key, change.clone());
                change
            }
        };
        let issue = self.ctx.snapped(pull.issue);
        let now = self.ctx.ledger.now_ms();
        Ok(release_manager::Candidate {
            number: pull.number,
            kind: orders::kind(&change.title),
            paths: orders::paths(&change),
            title: change.title,
            issue_title: issue.map(|issue| issue.title.clone()).unwrap_or_default(),
            blocks: member.blocks.clone(),
            waited_minutes: now.saturating_sub(member.ready_ms) / MINUTE_MS,
        })
    }
}

fn heads(members: &[Member], pulls: &[Pull]) -> Heads {
    pulls
        .iter()
        .filter_map(|pull| {
            let member = members.iter().find(|member| member.pull == pull.number)?;
            Some((member.run.clone(), pull.head.clone()))
        })
        .collect()
}

fn told_by(record: Option<&QueueRecord>) -> Told {
    let order = record.map(|record| record.order.as_slice());
    Told::of(
        order
            .unwrap_or_default()
            .iter()
            .map(|place| (place.run.clone(), place.head.clone()))
            .collect(),
    )
}
