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
        self.keep_order(Vec::clear).map(drop)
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
                kept.given = Some(Vec::new());
            }
            Answer::Order(order) => {
                let asked = kept.asked.take().unwrap_or_default();
                kept.given = Some(orders::places(&asked, order));
            }
        }
        Ok(())
    }

    pub(super) fn apply_the_order(
        &self,
        members: &mut [Member],
        record: &mut Option<QueueRecord>,
    ) -> Result<(), RunError> {
        let given = self.ctx.reads().queue.orders.given.clone();
        let joined: BTreeSet<_> = members
            .iter()
            .filter_map(|member| Some((member.run.clone(), member.joined_under()?.to_owned())))
            .collect();
        let stands = |place: &QueuePlace| joined.contains(&(place.run.clone(), place.head.clone()));
        let order = self.keep_order(|order| {
            if let Some(given) = &given {
                order.clone_from(given);
            }
            order.retain(stands);
        })?;
        match record {
            Some(record) => record.order.clone_from(&order),
            None => {
                let records = self.ctx.ledger.queue_records();
                *record = records.read(self.ctx.project.id)?;
            }
        }
        self.ctx.reads().queue.orders.given = None;
        if given.is_some() {
            self.note_the_order(members, &order, record.as_ref())?;
        }
        Ok(())
    }

    fn keep_order(
        &self,
        edit: impl FnOnce(&mut Vec<QueuePlace>),
    ) -> Result<Vec<QueuePlace>, RunError> {
        self.ctx.held()?;
        let records = self.ctx.ledger.queue_records();
        records.order(self.ctx.project.id, edit).map_err(refused)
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
            let Some(member) = members.iter_mut().find(|member| member.run == place.run) else {
                continue;
            };
            let step = Step::QueueOrdered {
                head: place.head.clone(),
                gave: gave.clone(),
                rule: rule.clone(),
                why: candidate::said(self.ctx, &place.why),
            };
            self.write(member, &step)?;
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
        let heads = |waits: bool| -> Heads {
            pulls
                .iter()
                .filter(|pull| waits_behind(pull) == waits)
                .filter_map(|pull| Some((of(pull)?.run.clone(), pull.head.clone())))
                .collect()
        };
        let (waiting, others) = (heads(true), heads(false));
        {
            let mut reads = self.ctx.reads();
            let kept = &mut reads.queue.orders;
            let told = kept.told.get_or_insert_with(|| {
                let order = record.map(|record| record.order.as_slice());
                match order.unwrap_or_default() {
                    [] => Told::default(),
                    order => Told::of(
                        order
                            .iter()
                            .map(|place| (place.run.clone(), place.head.clone()))
                            .collect(),
                        others.clone(),
                    ),
                }
            });
            told.note(waiting.clone(), others.clone());
            let changed = told.changed;
            kept.changes.retain(|(number, head), _| {
                pulls
                    .iter()
                    .any(|pull| pull.number == *number && pull.head == *head)
            });
            if waiting.len() < ENOUGH_TO_ORDER || !changed || kept.asked.is_some() {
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
        if self.manager.ask(behind, testing)? == Asking::Started {
            let mut reads = self.ctx.reads();
            reads.queue.orders.asked = Some(asked);
            reads.queue.orders.told = Some(Told::of(waiting, others));
        }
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

fn waits_behind(pull: &Pull) -> bool {
    matches!(pull.place, Place::Waiting | Place::Out(_))
}
