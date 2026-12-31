use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use foundry_proto::factory::RunId;
use foundry_proto::ids::MachineId;
use foundry_proto::script::{ScriptDrop, ScriptRun};
use foundry_proto::settings::SharedSettings;
use foundry_proto::units::EpochMs;

use crate::lock::lock;
use crate::raise::{self, Fleet, Item, Kind, Source, item_id, occurrence};
use crate::scripts::standing::Standing;
use crate::scripts::starts;
use crate::store::{Store, StoreError};

const NAMED: usize = 5;

pub(crate) type Drops = BTreeMap<String, Vec<(RunId, ScriptDrop)>>;

#[derive(Default)]
struct Held {
    failing: BTreeMap<String, (String, EpochMs)>,
    dropped: Drops,
}

#[derive(Default)]
pub(crate) struct Items(Mutex<Held>);

pub(crate) fn dropped(store: &Store, settings: &SharedSettings) -> Result<Drops, StoreError> {
    let mut of: BTreeMap<(String, RunId), Vec<(MachineId, ScriptRun)>> = BTreeMap::new();
    for held in store.script_runs_that_dropped()? {
        of.entry((held.record.script.clone(), held.record.run.clone()))
            .or_default();
    }
    let mut all = Drops::new();
    for (name, run) in of.into_keys() {
        let Some(script) = settings.scripts.get(&name) else {
            continue;
        };
        let records = super::of_script(store, &name, &run)?;
        let standing = Standing(&records)
            .dropped()
            .into_iter()
            .filter(|drop| drop.at.0 >= script.added)
            .map(|drop| (run.clone(), drop.clone()));
        let mut standing = standing.peekable();
        if standing.peek().is_some() {
            all.entry(name).or_default().extend(standing);
        }
    }
    for drops in all.values_mut() {
        drops.sort_by(|(_, a), (_, b)| (b.at, &b.id).cmp(&(a.at, &a.id)));
    }
    Ok(all)
}

impl Items {
    pub(crate) fn read(
        &self,
        store: &Mutex<Store>,
        home: &Path,
        settings: &SharedSettings,
        acting: bool,
    ) -> Result<(), StoreError> {
        let dropped = dropped(&lock(store), settings)?;
        let before = std::mem::take(&mut lock(&self.0).failing);
        let failing = settings
            .scripts
            .iter()
            .filter(|(_, script)| acting && script.on)
            .filter_map(|(name, script)| {
                let held = starts::last(home, name).ok()?;
                let (reason, at) = starts::failing(&held, EpochMs(script.added))?;
                let since = before.get(name).map(|(_, at)| *at);
                let since = since.filter(|since| since.0 >= script.added);
                Some((name.clone(), (reason.to_owned(), since.unwrap_or(at))))
            })
            .collect();
        *lock(&self.0) = Held { failing, dropped };
        Ok(())
    }
}

fn dismissed_until(settings: &SharedSettings, id: &str) -> Option<EpochMs> {
    settings
        .dismissed
        .iter()
        .filter_map(|card| {
            let (of, at) = card.rsplit_once('@')?;
            (of == id).then(|| at.parse().ok()).flatten()
        })
        .max()
        .map(EpochMs)
}

fn named(drops: &[&(RunId, ScriptDrop)]) -> String {
    let mut said: Vec<String> = drops
        .iter()
        .take(NAMED)
        .map(|(run, drop)| {
            format!(
                "{} of {}#{} ({})",
                drop.event,
                run.repo(),
                run.issue(),
                drop.reason
            )
        })
        .collect();
    if drops.len() > NAMED {
        said.push(format!("{} more", drops.len() - NAMED));
    }
    said.join(", ")
}

fn missed(fleet: &Fleet, name: &str, drops: &[(RunId, ScriptDrop)]) -> Option<Item> {
    let latest = drops.iter().map(|(_, drop)| drop.at).max()?;
    let until = dismissed_until(&fleet.settings, &item_id(Kind::ScriptDropped, name));
    let mut shown: Vec<_> = drops
        .iter()
        .filter(|(_, drop)| until.is_none_or(|until| drop.at > until))
        .collect();
    if shown.is_empty() {
        shown = drops.iter().collect();
    }
    let mut item = fleet.item_detailed(
        Kind::ScriptDropped,
        name,
        fleet.me,
        raise::title(Kind::ScriptDropped).to_owned(),
        format!("{name} was not given {}", named(&shown)),
        "Nothing sends these events again. Dismiss this when you have read it".to_owned(),
    );
    item.raised_at = Some(latest);
    item.card = Some(occurrence(&item.id, latest));
    Some(item)
}

impl Source for Items {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        let held = lock(&self.0);
        let failing = held.failing.iter().map(|(name, (reason, at))| {
            let mut item = fleet.item_detailed(
                Kind::ScriptFailing,
                name,
                fleet.me,
                raise::title(Kind::ScriptFailing).to_owned(),
                format!("{name} failed three times in a row: {reason}"),
                format!(
                    "Run `foundryd plugin log {name}` on {}",
                    fleet.name(fleet.me)
                ),
            );
            item.raised_at = Some(*at);
            item
        });
        let missed = held
            .dropped
            .iter()
            .filter_map(|(name, drops)| missed(fleet, name, drops));
        failing.chain(missed).collect()
    }
}
