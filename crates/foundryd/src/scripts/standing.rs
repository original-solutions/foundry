use std::collections::BTreeMap;

use foundry_proto::factory::RunId;
use foundry_proto::ids::MachineId;
use foundry_proto::script::{
    Placed, ScriptBadge, ScriptDrop, ScriptEntry, ScriptFact, ScriptPlace, ScriptRun,
    ScriptRunning, ScriptTries,
};
use foundry_proto::units::EpochMs;
use uuid::Uuid;

use super::answer::Answer;

#[derive(Clone, Copy)]
pub(crate) struct Standing<'a>(pub(crate) &'a [(MachineId, ScriptRun)]);

impl<'a> Standing<'a> {
    fn records(self) -> impl Iterator<Item = &'a ScriptRun> {
        self.0.iter().map(|(_, record)| record)
    }

    fn entries(self, entry: Uuid) -> impl Iterator<Item = &'a ScriptEntry> {
        self.records()
            .filter_map(|record| record.entry.as_ref())
            .filter(move |held| held.id == entry)
    }

    fn answered(self, event: &str) -> bool {
        self.records()
            .any(|record| record.answered.iter().any(|id| id == event))
    }

    pub(crate) fn settled(self, event: &str) -> bool {
        self.answered(event)
            || self
                .records()
                .any(|record| record.dropped.iter().any(|drop| drop.id == event))
    }

    pub(crate) fn dropped(self) -> Vec<&'a ScriptDrop> {
        let mut first: BTreeMap<&str, &ScriptDrop> = BTreeMap::new();
        for drop in self.records().flat_map(|record| &record.dropped) {
            let held = first.entry(&drop.id).or_insert(drop);
            if drop.at < held.at {
                *held = drop;
            }
        }
        first
            .into_values()
            .filter(|drop| !self.answered(&drop.id))
            .collect()
    }

    pub(crate) fn tries(self, entry: Uuid, event: &str) -> Option<ScriptTries> {
        self.entries(entry)
            .filter_map(|held| held.tries.get(event).copied())
            .max_by_key(|tries| (tries.count, tries.retry_at))
    }

    pub(crate) fn badge(self, entry: Uuid) -> Option<&'a ScriptBadge> {
        newest(self.entries(entry).filter_map(|held| held.badge.as_ref()))
    }

    pub(crate) fn facts(self, entry: Uuid) -> &'a [ScriptFact] {
        newest(self.entries(entry).filter_map(|held| held.facts.as_ref()))
            .map_or(&[], Vec::as_slice)
    }
}

fn newest<'a, T>(placed: impl Iterator<Item = &'a Placed<T>>) -> Option<&'a T> {
    placed
        .max_by_key(|placed| placed.place)
        .and_then(|placed| placed.shows.as_ref())
}

pub(crate) fn blank(script: &str, run: &RunId) -> ScriptRun {
    ScriptRun {
        script: script.to_owned(),
        run: run.clone(),
        answered: Vec::new(),
        dropped: Vec::new(),
        entry: None,
        press: None,
    }
}

pub(crate) fn starts(record: &mut ScriptRun, entry: Uuid, event: &str, count: u32, at: EpochMs) {
    let held = record
        .entry
        .take()
        .filter(|held| held.id == entry)
        .unwrap_or(ScriptEntry {
            id: entry,
            tries: BTreeMap::new(),
            running: None,
            badge: None,
            facts: None,
        });
    let held = record.entry.insert(held);
    held.running = Some(ScriptRunning {
        event: event.to_owned(),
        at,
    });
    held.tries.insert(
        event.to_owned(),
        ScriptTries {
            count,
            retry_at: None,
        },
    );
}

pub(crate) fn did_not_count(record: &mut ScriptRun, event: &str) {
    let Some(entry) = record.entry.as_mut() else {
        return;
    };
    entry.running = None;
    if let Some(tries) = entry.tries.get_mut(event) {
        tries.count = tries.count.saturating_sub(1);
        if tries.count == 0 {
            entry.tries.remove(event);
        }
    }
}

pub(crate) fn failed(record: &mut ScriptRun, event: &str, retry_at: EpochMs) {
    let Some(entry) = record.entry.as_mut() else {
        return;
    };
    entry.running = None;
    if let Some(tries) = entry.tries.get_mut(event) {
        tries.retry_at = Some(retry_at);
    }
}

fn settles(record: &mut ScriptRun, event: &str) {
    if let Some(entry) = record.entry.as_mut() {
        entry.tries.remove(event);
        entry.running = entry.running.take().filter(|held| held.event != event);
    }
}

pub(crate) fn drops(record: &mut ScriptRun, drop: ScriptDrop) {
    settles(record, &drop.id);
    if !record.dropped.iter().any(|held| held.id == drop.id) {
        record.dropped.push(drop);
    }
}

pub(crate) fn answers(record: &mut ScriptRun, event: &str, place: ScriptPlace, answer: Answer) {
    settles(record, event);
    if !record.answered.iter().any(|id| id == event) {
        record.answered.push(event.to_owned());
    }
    record.dropped.retain(|drop| drop.id != event);
    let Some(entry) = record.entry.as_mut() else {
        return;
    };
    if let Some(badge) = answer.badge {
        put(&mut entry.badge, place, badge.map(ScriptBadge::from));
    }
    if let Some(facts) = answer.facts {
        let facts: Vec<_> = facts.into_iter().map(ScriptFact::from).collect();
        put(
            &mut entry.facts,
            place,
            Some(facts).filter(|facts| !facts.is_empty()),
        );
    }
}

fn put<T>(held: &mut Option<Placed<T>>, place: ScriptPlace, shows: Option<T>) {
    if held.as_ref().is_none_or(|held| held.place <= place) {
        *held = Some(Placed { place, shows });
    }
}

#[cfg(test)]
mod tests;
