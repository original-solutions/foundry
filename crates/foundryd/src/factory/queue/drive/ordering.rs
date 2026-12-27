use std::collections::BTreeSet;

use foundry_proto::factory::{QueuePlace, QueueRecord};

use super::{Checks, Driver, MINUTE_MS, Place, Snapshot, Step, candidate, members, refused, rules};
use crate::factory::queue::members::Member;
use crate::factory::queue::orders::{self, Heads, Told, Waited};
use crate::factory::queue::rules::{Named, Pull};
use crate::factory::release_manager;
use crate::factory::runs::RunError;
use crate::factory::runs::release_managing::{Answer, Asker, Asking};
use crate::factory::worker::LeaseLost;

const ENOUGH_TO_ORDER: usize = 2;

pub trait Manager {
    fn ask(
        &self,
        waiting: Vec<release_manager::Candidate>,
        testing: Vec<release_manager::Candidate>,
    ) -> Result<Asking, LeaseLost>;

    fn follow(&self) -> Result<Answer, LeaseLost>;

    fn stop(&self) -> Result<(), LeaseLost>;
}

impl Manager for Asker<'_> {
    fn ask(
        &self,
        waiting: Vec<release_manager::Candidate>,
        testing: Vec<release_manager::Candidate>,
    ) -> Result<Asking, LeaseLost> {
        Asker::ask(self, waiting, testing)
    }

    fn follow(&self) -> Result<Answer, LeaseLost> {
        Asker::follow(self)
    }

    fn stop(&self) -> Result<(), LeaseLost> {
        Asker::stop(self)
    }
}

impl Driver<'_, '_> {
    pub(super) fn stop_ordering(&self) -> Result<(), RunError> {
        self.manager.stop()?;
        self.ctx.reads().queue.orders = orders::Orders::default();
        self.keep_places(|_| false).map(drop)
    }

    pub(super) fn follow_the_order(&self) -> Result<(), RunError> {
        let answer = self.manager.follow()?;
        if let Answer::NoAnswer(why) = &answer {
            tracing::warn!(
                project = %self.ctx.project.id,
                "factory: the Release Manager gave no order, so the queue keeps its rule order: {}",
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
            Answer::NoAnswer(_) => {
                kept.asked = None;
                kept.give(Vec::new());
            }
            Answer::Order(order) => {
                let asked = kept.asked.take().unwrap_or_default();
                kept.give(orders::places(&asked, order));
            }
        }
        Ok(())
    }

    pub(super) fn apply_the_order(
        &self,
        members: &mut [Member],
        record: &mut Option<QueueRecord>,
    ) -> Result<(), RunError> {
        self.remember_the_order(members, record.as_ref());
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

    fn remember_the_order(&self, members: &[Member], record: Option<&QueueRecord>) {
        if self.ctx.reads().queue.orders.told.is_some() {
            return;
        }
        let pulls = members::pulls(self.ctx, members, record, &Checks::new());
        let others = heads(members, &pulls, false);
        self.ctx.reads().queue.orders.told = Some(told_by(record, others));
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
        let pulls: Vec<Pull> = members::pulls(self.ctx, members, record, &Checks::new())
            .into_iter()
            .map(|pull| Pull {
                place: Place::Waiting,
                ..pull
            })
            .collect();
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
                ..Snapshot::default()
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
        let mut pulls = members::pulls(self.ctx, members, record, &Checks::new());
        let line = rules::line(&Snapshot {
            now_ms: self.ctx.ledger.now_ms(),
            pulls: pulls.clone(),
            order: record.map(|record| members::named(members, &record.order)),
            ..Snapshot::default()
        });
        pulls.sort_by_key(|pull| line.iter().position(|number| *number == pull.number));
        let of = |pull: &Pull| members.iter().find(|member| member.pull == pull.number);
        let (waiting, others) = (heads(members, &pulls, true), heads(members, &pulls, false));
        {
            let mut reads = self.ctx.reads();
            let kept = &mut reads.queue.orders;
            let told = kept
                .told
                .get_or_insert_with(|| told_by(record, others.clone()));
            told.note(waiting.clone(), others.clone());
            let changed = told.changed;
            kept.changes.retain(|(number, head), _| {
                pulls
                    .iter()
                    .any(|pull| pull.number == *number && pull.head == *head)
            });
            if waiting.len() < ENOUGH_TO_ORDER
                || !changed
                || kept.asked.is_some()
                || kept.waits_after_a_failure(&waiting, self.ctx.ledger.now_ms())
            {
                return Ok(());
            }
        }
        let mut behind = Vec::new();
        let mut testing = Vec::new();
        let mut asked = Vec::new();
        for pull in &pulls {
            let Some(member) = of(pull) else { continue };
            if waits_behind(pull) {
                behind.push(self.told_of(member, pull)?);
                asked.push(Waited {
                    pull: pull.number,
                    run: member.run.clone(),
                    head: pull.head.clone(),
                });
            } else if matches!(pull.place, Place::Window { .. }) {
                testing.push(self.told_of(member, pull)?);
            }
        }
        let asking = self.manager.ask(behind, testing)?;
        let refused = match &asking {
            Asking::NoSlot => Some("no slot is free".to_owned()),
            Asking::NoMachine(why) => Some(self.ctx.hide(why)),
            Asking::Started | Asking::Already | Asking::Later => None,
        };
        let mut reads = self.ctx.reads();
        let kept = &mut reads.queue.orders;
        match asking {
            Asking::Started => kept.started(asked, Told::of(waiting, others)),
            Asking::Later => kept.failed(waiting, self.ctx.ledger.now_ms()),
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

fn heads(members: &[Member], pulls: &[Pull], waits: bool) -> Heads {
    pulls
        .iter()
        .filter(|pull| waits_behind(pull) == waits)
        .filter_map(|pull| {
            let member = members.iter().find(|member| member.pull == pull.number)?;
            Some((member.run.clone(), pull.head.clone()))
        })
        .collect()
}

fn told_by(record: Option<&QueueRecord>, others: Heads) -> Told {
    let order = record.map(|record| record.order.as_slice());
    match order.unwrap_or_default() {
        [] => Told::default(),
        order => Told::of(
            order
                .iter()
                .map(|place| (place.run.clone(), place.head.clone()))
                .collect(),
            others,
        ),
    }
}

fn waits_behind(pull: &Pull) -> bool {
    matches!(pull.place, Place::Waiting | Place::Out(_))
}
