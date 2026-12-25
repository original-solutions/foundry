use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{PoolMode, ProjectFactory, Provider};
use foundry_proto::ids::{LessonId, MachineId, ProjectId, ScheduleId, SkillId};
use foundry_proto::messages::{
    ALLOWED_MACHINES_SINCE, AWAY_SINCE, DIRECTOR_SETTINGS_SINCE, POOL_SINCE, QUEUE_RECORD_SINCE,
    RE_ADDS_SINCE, SCHEDULE_EFFORT_SINCE,
};
use foundry_proto::settings::{
    CouncilSettings, DirectorSettings, Edit, EditId, EditValue, Family, Overwritten,
    ProviderAccounts, Returned, Schedule, SettingKey, SettingValue, SharedSettings, Stamp,
    StampKey,
};
use serde::Serialize;

pub(super) const NUMBERED_KEPT: u64 = 128;

pub fn numbered(held: &SharedSettings, edit: &Edit, me: MachineId) -> SharedSettings {
    let seq = held.seq.saturating_add(1);
    let mut next = held.clone();
    let key = edit.key();
    let value = match edit.value() {
        EditValue::AdjustsHeld => match get(held, &key) {
            Some(value) => Some(value),
            None => return held.clone(),
        },
        EditValue::Sets(SettingValue::Schedule(mut schedule)) => {
            schedule.limit_stamp = limit_stamp(held, &schedule, Stamp { seq, by: me });
            Some(Value::Setting(SettingValue::Schedule(schedule)))
        }
        EditValue::Sets(SettingValue::ProjectFactory(mut factory)) => {
            choose_queue(held, edit, &mut factory, Stamp { seq, by: me });
            Some(Value::Setting(SettingValue::ProjectFactory(factory)))
        }
        EditValue::Sets(value) => Some(Value::Setting(value)),
        EditValue::Removes => None,
    };
    put(&mut next, &key, value, Stamp { seq, by: me });
    show_queues(&mut next);
    if matches!(
        (edit.value(), &key),
        (
            EditValue::Sets(SettingValue::Factory(_)),
            StampKey::Setting(SettingKey::Factory)
        )
    ) {
        next.pool_stamp = Stamp { seq, by: me };
    }
    if let Edit::RemoveMachine { id } = edit
        && held.paused.contains(id)
    {
        put(
            &mut next,
            &StampKey::Setting(SettingKey::Paused(*id)),
            None,
            Stamp { seq, by: me },
        );
        *next.seen_mut(Family::Pause) = family_seen(held, Family::Pause);
        next.seen_mut(Family::Pause).insert(me, seq);
    }
    next.seen.insert(me, seq);
    if let Some(family) = key.setting().family() {
        *next.seen_mut(family) = family_seen(held, family);
        next.seen_mut(family).insert(me, seq);
    }
    next.seq = seq;
    next
}

fn limit_stamp(held: &SharedSettings, next: &Schedule, at: Stamp) -> Stamp {
    let (limit, stamp) = match held.schedules.get(&next.id) {
        Some(ours) => ((ours.limit_minutes, ours.on_limit), ours.limit_stamp),
        None => ((None, None), Stamp::NONE),
    };
    if (next.limit_minutes, next.on_limit) == limit {
        stamp
    } else {
        at
    }
}

fn choose_queue(held: &SharedSettings, edit: &Edit, next: &mut ProjectFactory, at: Stamp) {
    let Edit::SetProjectFactory {
        project, fields, ..
    } = edit
    else {
        return;
    };
    let unset = ProjectFactory::default();
    let ours = held.project_factory.get(project).unwrap_or(&unset);
    (next.merge_queue, next.release_manager) = ours.queue_with(next, fields);
    next.queue_stamp = if same_queue(next, ours) {
        ours.queue_stamp
    } else {
        at
    };
}

fn same_queue(a: &ProjectFactory, b: &ProjectFactory) -> bool {
    (a.merge_queue, a.release_manager) == (b.merge_queue, b.release_manager)
}

pub fn remember(settings: &mut SharedSettings, id: EditId, stamp: Stamp) {
    keep_higher(&mut settings.numbered, id, stamp);
    forget_old(&mut settings.numbered);
}

fn keep_higher(numbered: &mut BTreeMap<EditId, Stamp>, id: EditId, stamp: Stamp) {
    let held = numbered.entry(id).or_insert(stamp);
    *held = (*held).max(stamp);
}

fn forget_old(numbered: &mut BTreeMap<EditId, Stamp>) {
    let Some(top) = numbered.values().map(|stamp| stamp.seq).max() else {
        return;
    };
    numbered.retain(|_, stamp| stamp.seq.saturating_add(NUMBERED_KEPT) > top);
}

#[cfg(test)]
pub(super) fn with_copy(held: &SharedSettings, speak: u16, copy: SharedSettings) -> SharedSettings {
    let speaks = if speak < DIRECTOR_SETTINGS_SINCE {
        BTreeMap::new()
    } else {
        family_seen(&copy, Family::Factory)
            .into_keys()
            .chain(copy.stamps.values().map(|stamp| stamp.by))
            .map(|by| (by, speak))
            .collect()
    };
    with_copy_among(held, speak, copy, &speaks).0
}

pub(super) fn with_copy_among(
    held: &SharedSettings,
    speak: u16,
    mut copy: SharedSettings,
    speaks: &BTreeMap<MachineId, u16>,
) -> (SharedSettings, BTreeSet<SettingKey>) {
    let mut refused: BTreeSet<SettingKey> = BTreeSet::new();
    for family in Family::ALL {
        if speak < family.since() {
            keep_family(held, &mut copy, family);
        }
    }
    if speak < POOL_SINCE {
        keep_pool(held, &mut copy);
    }
    if speak < DIRECTOR_SETTINGS_SINCE {
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            DIRECTOR_SETTINGS_SINCE,
            false,
            |theirs, ours| theirs.director.clone_from(&ours.director),
        ));
    }
    if speak < ALLOWED_MACHINES_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.machines.is_empty());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            ALLOWED_MACHINES_SINCE,
            none_held,
            |theirs, ours| theirs.machines.clone_from(&ours.machines),
        ));
    }
    if speak < QUEUE_RECORD_SINCE {
        let unset = ProjectFactory::default();
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.queue_stamp == Stamp::NONE && same_queue(factory, &unset));
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            QUEUE_RECORD_SINCE,
            none_held,
            keep_queue,
        ));
    }
    if speak < RE_ADDS_SINCE {
        keep_returned(held, &mut copy);
    }
    if speak < SCHEDULE_EFFORT_SINCE {
        keep_schedule_efforts(held, &mut copy);
    }
    if speak < AWAY_SINCE {
        keep_schedule_limits(held, &mut copy);
    }
    keep_keys(held, &mut copy);
    let mut merged = merge(held, &copy);
    if speak >= ALLOWED_MACHINES_SINCE {
        restore_machines(&mut merged, held);
        restore_machines(&mut merged, &copy);
    }
    (merged, refused)
}

fn restore_machines(merged: &mut SharedSettings, side: &SharedSettings) {
    for (project, factory) in &side.project_factory {
        let key = StampKey::Setting(SettingKey::ProjectFactory(*project));
        let same_change = stamp(merged, &key) == stamp(side, &key);
        if let Some(kept) = merged.project_factory.get_mut(project)
            && same_change
            && kept.machines.is_empty()
        {
            kept.machines.clone_from(&factory.machines);
        }
    }
}

fn take_limit(to: &mut Schedule, from: &Schedule) {
    to.limit_minutes = from.limit_minutes;
    to.on_limit = from.on_limit;
    to.limit_stamp = from.limit_stamp;
}

fn keep_schedule_limits(held: &SharedSettings, copy: &mut SharedSettings) {
    keep_in_schedules(held, copy, take_limit);
}

fn keep_schedule_efforts(held: &SharedSettings, copy: &mut SharedSettings) {
    keep_in_schedules(held, copy, |theirs, ours| {
        theirs.effort.clone_from(&ours.effort);
    });
}

fn keep_in_schedules(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    keep: impl Fn(&mut Schedule, &Schedule),
) {
    for (id, theirs) in &mut copy.schedules {
        if let Some(ours) = held.schedules.get(id) {
            keep(theirs, ours);
        }
    }
    for (key, theirs) in &mut copy.overwritten {
        let SettingKey::Schedule(id) = key else {
            continue;
        };
        let guess = held.schedules.get(id).map(|schedule| Schedule {
            limit_stamp: Stamp::NONE,
            ..schedule.clone()
        });
        let ours = held
            .overwritten
            .get(key)
            .filter(|ours| ours.lost_stamp == theirs.lost_stamp);
        for (theirs, ours) in [
            (&mut theirs.kept, ours.map(|ours| &ours.kept)),
            (&mut theirs.lost, ours.map(|ours| &ours.lost)),
        ] {
            let ours = match ours {
                Some(Some(SettingValue::Schedule(ours))) => Some(ours),
                _ => guess.as_ref(),
            };
            if let (Some(SettingValue::Schedule(theirs)), Some(ours)) = (theirs, ours) {
                keep(theirs, ours);
            }
        }
    }
}

fn keep_returned(held: &SharedSettings, copy: &mut SharedSettings) {
    for (provider, accounts) in &held.accounts.providers {
        if accounts.returned.is_empty() {
            continue;
        }
        put_accounts(copy, *provider, |copied| {
            copied.returned = accounts.returned.clone();
        });
    }
}

pub(super) fn vouch(held: &SharedSettings, next: &mut SharedSettings, at: Stamp) {
    let providers: Vec<Provider> = next
        .stamps
        .iter()
        .filter_map(|(key, stamp)| match key {
            StampKey::Setting(SettingKey::AccountRemoved(provider)) if *stamp == at => {
                Some(*provider)
            }
            _ => None,
        })
        .collect();
    for provider in providers {
        let removed_at = stamp(
            held,
            &StampKey::Setting(SettingKey::AccountRemoved(provider)),
        );
        put_accounts(next, provider, |accounts| {
            for entry in accounts.returned.values_mut() {
                if removed_at <= entry.vouched {
                    entry.vouched = at;
                }
            }
        });
    }
}

pub(super) fn known(settings: &SharedSettings, provider: Provider, entry: &Returned) -> bool {
    entry.re_add.is_some()
        && stamp(
            settings,
            &StampKey::Setting(SettingKey::AccountRemoved(provider)),
        ) <= entry.vouched
}

fn keep_pool(held: &SharedSettings, copy: &mut SharedSettings) {
    let pool = pool_of(held);
    if let (Some(theirs), Some(pool)) = (copy.factory.as_mut(), pool) {
        theirs.pool = pool;
    }
    copy.pool_stamp = held.pool_stamp;
    let Some(theirs) = copy.overwritten.get_mut(&SettingKey::Factory) else {
        return;
    };
    let ours = held
        .overwritten
        .get(&SettingKey::Factory)
        .filter(|ours| ours.lost_stamp == theirs.lost_stamp);
    for (theirs, ours) in [
        (&mut theirs.kept, ours.map(|ours| &ours.kept)),
        (&mut theirs.lost, ours.map(|ours| &ours.lost)),
    ] {
        let pool = match ours {
            Some(Some(SettingValue::Factory(ours))) => Some(ours.pool),
            _ => pool,
        };
        if let (Some(SettingValue::Factory(theirs)), Some(pool)) = (theirs, pool) {
            theirs.pool = pool;
        }
    }
}

fn keep_queue(theirs: &mut ProjectFactory, ours: &ProjectFactory) {
    theirs.merge_queue = ours.merge_queue;
    theirs.release_manager = ours.release_manager;
    theirs.queue_stamp = ours.queue_stamp;
}

fn keep_in_factories(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    speaks: &BTreeMap<MachineId, u16>,
    since: u16,
    unheard_is_older: bool,
    keep: impl Fn(&mut ProjectFactory, &ProjectFactory),
) -> BTreeSet<SettingKey> {
    let held_at = |project: &ProjectId| {
        stamp(
            held,
            &StampKey::Setting(SettingKey::ProjectFactory(*project)),
        )
    };
    let held_seen = family_seen(held, Family::Factory);
    let field_known = |by: &MachineId, seq: u64| {
        speaks
            .get(by)
            .map_or(unheard_is_older, |speak| *speak < since)
            || held_seen.get(by).is_some_and(|held| *held >= seq)
    };
    let copy_seen = family_seen(copy, Family::Factory);
    let covered = copy_seen.iter().all(|(by, seq)| field_known(by, *seq));
    let kept = |project: &ProjectId, at: Stamp| {
        (at <= held_at(project) || (covered && field_known(&at.by, at.seq))).then(|| {
            held.project_factory
                .get(project)
                .cloned()
                .unwrap_or_default()
        })
    };
    let mut refused = BTreeSet::new();
    let stamps = copy.stamps.clone();
    let at = |project: &ProjectId| {
        stamps
            .get(&StampKey::Setting(SettingKey::ProjectFactory(*project)))
            .copied()
            .unwrap_or(Stamp::NONE)
    };
    for (project, theirs) in &mut copy.project_factory {
        match kept(project, at(project)) {
            Some(ours) => keep(theirs, &ours),
            None => {
                refused.insert(SettingKey::ProjectFactory(*project));
            }
        }
    }
    for (key, theirs) in &mut copy.overwritten {
        let SettingKey::ProjectFactory(project) = key else {
            continue;
        };
        let ours = held
            .overwritten
            .get(key)
            .filter(|ours| ours.lost_stamp == theirs.lost_stamp);
        let lost_stamp = theirs.lost_stamp;
        for (theirs, ours, guess) in [
            (
                &mut theirs.kept,
                ours.map(|ours| &ours.kept),
                kept(project, at(project)),
            ),
            (
                &mut theirs.lost,
                ours.map(|ours| &ours.lost),
                kept(project, lost_stamp),
            ),
        ] {
            let ours = match ours {
                Some(Some(SettingValue::ProjectFactory(ours))) => Some(ours.clone()),
                _ => guess.map(|guess| ProjectFactory {
                    queue_stamp: Stamp::NONE,
                    ..guess
                }),
            };
            match (theirs, ours) {
                (Some(SettingValue::ProjectFactory(theirs)), Some(ours)) => {
                    keep(theirs, &ours);
                }
                (Some(SettingValue::ProjectFactory(_)), None) => {
                    refused.insert(key.clone());
                }
                _ => {}
            }
        }
    }
    if refused.is_empty() {
        return refused;
    }
    refused.extend(
        stamps
            .iter()
            .filter(|(key, stamp)| {
                key.setting().family() == Some(Family::Factory)
                    && !field_known(&stamp.by, stamp.seq)
            })
            .map(|(key, _)| key.setting().clone()),
    );
    let mut lowest: BTreeMap<MachineId, u64> = BTreeMap::new();
    for (key, stamp) in &stamps {
        if *stamp != Stamp::NONE && refused.contains(key.setting()) {
            let low = lowest.entry(stamp.by).or_insert(stamp.seq);
            *low = (*low).min(stamp.seq);
        }
    }
    refused.extend(
        stamps
            .iter()
            .filter(|(key, stamp)| {
                key.setting().family() == Some(Family::Factory)
                    && lowest.get(&stamp.by).is_some_and(|low| stamp.seq >= *low)
            })
            .map(|(key, _)| key.setting().clone()),
    );
    for key in &refused {
        keep_key(held, copy, key);
    }
    let mut seen: BTreeMap<MachineId, u64> = copy_seen
        .into_iter()
        .filter(|(by, seq)| field_known(by, *seq))
        .collect();
    for (by, low) in &lowest {
        if let Some(seq) = seen.get_mut(by) {
            *seq = (*seq).min(low.saturating_sub(1));
        }
    }
    for (key, stamp) in &copy.stamps {
        if key.setting().family() == Some(Family::Factory) {
            let held = seen.entry(stamp.by).or_default();
            *held = (*held).max(stamp.seq);
        }
    }
    *copy.seen_mut(Family::Factory) = seen;
    refused
}

fn keep_factory_value(held: &SharedSettings, copy: &mut SharedSettings, key: &SettingKey) {
    match key {
        SettingKey::Factory => {
            copy.factory.clone_from(&held.factory);
            copy.pool_stamp = held.pool_stamp;
        }
        SettingKey::ProjectFactory(project) => match held.project_factory.get(project) {
            Some(ours) => {
                copy.project_factory.insert(*project, ours.clone());
            }
            None => {
                copy.project_factory.remove(project);
            }
        },
        SettingKey::Machine(_)
        | SettingKey::Priority
        | SettingKey::Project(_)
        | SettingKey::Limits(_)
        | SettingKey::Host(_)
        | SettingKey::ProjectHost(_)
        | SettingKey::Schedule(_)
        | SettingKey::Skill(_)
        | SettingKey::Lesson(_)
        | SettingKey::AccountOrder(_)
        | SettingKey::AccountDisabled(_)
        | SettingKey::AccountRemoved(_)
        | SettingKey::AccountDefaults
        | SettingKey::Director
        | SettingKey::Learning(..)
        | SettingKey::Paused(_)
        | SettingKey::Council
        | SettingKey::Away => {}
    }
}

fn keep_key(held: &SharedSettings, copy: &mut SharedSettings, key: &SettingKey) {
    keep_factory_value(held, copy, key);
    for stamp_key in [
        StampKey::Setting(key.clone()),
        StampKey::Overwritten(key.clone()),
    ] {
        match held.stamps.get(&stamp_key) {
            Some(ours) => {
                copy.stamps.insert(stamp_key, *ours);
            }
            None => {
                copy.stamps.remove(&stamp_key);
            }
        }
    }
    match held.overwritten.get(key) {
        Some(ours) => {
            copy.overwritten.insert(key.clone(), ours.clone());
        }
        None => {
            copy.overwritten.remove(key);
        }
    }
}

pub fn keep_keys(held: &SharedSettings, copy: &mut SharedSettings) {
    let stamps = copy.stamps.clone();
    for machine in copy.machines.iter_mut().filter(|m| m.key.is_empty()) {
        let key = StampKey::Setting(SettingKey::Machine(machine.id));
        let theirs = stamps.get(&key).copied().unwrap_or(Stamp::NONE);
        if stamp(held, &key) != theirs {
            continue;
        }
        if let Some(kept) = held.machines.iter().find(|m| m.id == machine.id) {
            machine.key.clone_from(&kept.key);
        }
    }
}

pub fn keep_family(held: &SharedSettings, copy: &mut SharedSettings, family: Family) {
    match family {
        Family::Factory => {
            let projects: BTreeSet<ProjectId> = held
                .project_factory
                .keys()
                .chain(copy.project_factory.keys())
                .copied()
                .collect();
            keep_factory_value(held, copy, &SettingKey::Factory);
            for project in projects {
                keep_factory_value(held, copy, &SettingKey::ProjectFactory(project));
            }
        }
        Family::Host => {
            copy.host.clone_from(&held.host);
            copy.project_host.clone_from(&held.project_host);
        }
        Family::Schedule => copy.schedules.clone_from(&held.schedules),
        Family::Skill => copy.skills.clone_from(&held.skills),
        Family::Lesson => copy.lessons.clone_from(&held.lessons),
        Family::Account => copy.accounts.clone_from(&held.accounts),
        Family::Codex => {
            copy.accounts.providers.remove(&Provider::Codex);
            if let Some(ours) = held.accounts.providers.get(&Provider::Codex) {
                copy.accounts
                    .providers
                    .insert(Provider::Codex, ours.clone());
            }
        }
        Family::Director => copy.director = held.director.clone(),
        Family::Council => copy.council = held.council.clone(),
        Family::Away => copy.away.clone_from(&held.away),
        Family::Learning => copy.learnings.clone_from(&held.learnings),
        Family::Pause => {
            copy.paused = held
                .paused
                .iter()
                .filter(|id| !copy.is_removed(**id))
                .copied()
                .collect();
        }
    }
    *copy.seen_mut(family) = family_seen(held, family);
    let of_family = |key: &SettingKey| key.family() == Some(family);
    copy.stamps.retain(|key, _| !of_family(key.setting()));
    copy.stamps.extend(
        held.stamps
            .iter()
            .filter(|(key, _)| of_family(key.setting()))
            .map(|(key, stamp)| (key.clone(), *stamp)),
    );
    copy.overwritten.retain(|key, _| !of_family(key));
    copy.overwritten.extend(
        held.overwritten
            .iter()
            .filter(|(key, _)| of_family(key))
            .map(|(key, item)| (key.clone(), item.clone())),
    );
}

fn pool_of(settings: &SharedSettings) -> Option<PoolMode> {
    settings.factory.as_ref().map(|factory| factory.pool)
}

fn pooled(value: Option<Value>, pool: Option<PoolMode>) -> Option<Value> {
    match (value, pool) {
        (Some(Value::Setting(SettingValue::Factory(mut factory))), Some(pool)) => {
            factory.pool = pool;
            Some(Value::Setting(SettingValue::Factory(factory)))
        }
        (value, _) => value,
    }
}

fn later_limit_first(kept: &mut Schedule, other: &mut Schedule) {
    if other.limit_stamp > kept.limit_stamp {
        let earlier = kept.clone();
        take_limit(kept, other);
        take_limit(other, &earlier);
    }
}

fn later_queue_first(kept: &mut ProjectFactory, other: &mut ProjectFactory) {
    let unset = ProjectFactory::default();
    let chosen = |factory: &ProjectFactory| (factory.queue_stamp, !same_queue(factory, &unset));
    if chosen(other) > chosen(kept) {
        let earlier = kept.clone();
        keep_queue(kept, other);
        keep_queue(other, &earlier);
    }
}

fn settle_limits(kept: &mut Overwritten, other: &mut Overwritten) {
    for (kept, other) in [
        (&mut kept.kept, &mut other.kept),
        (&mut kept.lost, &mut other.lost),
    ] {
        if let (Some(SettingValue::Schedule(kept)), Some(SettingValue::Schedule(other))) =
            (kept, other)
        {
            later_limit_first(kept, other);
        }
    }
}

fn factory_of(side: &mut Option<SettingValue>) -> Option<&mut ProjectFactory> {
    match side {
        Some(SettingValue::ProjectFactory(factory)) => Some(factory),
        _ => None,
    }
}

fn show_queue(settings: &SharedSettings, project: &ProjectId, items: &mut [&mut Overwritten]) {
    let unset = ProjectFactory::default();
    let current = settings.project_factory.get(project).unwrap_or(&unset);
    let mut replaced: Vec<ProjectFactory> = Vec::new();
    for item in &mut *items {
        let kept = factory_of(&mut item.kept).cloned();
        let Some(lost) = factory_of(&mut item.lost) else {
            continue;
        };
        let nothing_replaced = kept.is_some_and(|kept| {
            same_queue(&kept, lost) && [kept.queue_stamp, Stamp::NONE].contains(&lost.queue_stamp)
        });
        if !nothing_replaced {
            replaced.push(lost.clone());
        }
    }
    let latest = replaced
        .iter()
        .max_by_key(|lost| {
            (
                !same_queue(lost, current),
                lost.queue_stamp,
                !same_queue(lost, &unset),
                (lost.merge_queue as u8, lost.release_manager),
            )
        })
        .unwrap_or(current);
    for item in items {
        if let Some(kept) = factory_of(&mut item.kept) {
            keep_queue(kept, current);
        }
        if let Some(lost) = factory_of(&mut item.lost) {
            keep_queue(lost, latest);
        }
        if only_queue_lost(item) && latest.queue_stamp != Stamp::NONE {
            item.lost_stamp = latest.queue_stamp;
        }
    }
}

fn only_queue_lost(item: &Overwritten) -> bool {
    let (Some(SettingValue::ProjectFactory(kept)), Some(SettingValue::ProjectFactory(lost))) =
        (&item.kept, &item.lost)
    else {
        return false;
    };
    let mut lost = lost.clone();
    keep_queue(&mut lost, kept);
    lost == *kept
}

fn join_queue_item(
    (a, sa): (&Overwritten, Stamp),
    (b, sb): (&Overwritten, Stamp),
) -> Option<(Overwritten, Stamp)> {
    let whole = match (only_queue_lost(a), only_queue_lost(b)) {
        (false, true) => a,
        (true, false) => b,
        _ => return None,
    };
    let later = if (sa, a.lost_stamp) >= (sb, b.lost_stamp) {
        a
    } else {
        b
    };
    let joined = Overwritten {
        kept: later.kept.clone(),
        ..whole.clone()
    };
    let joined = if only_queue_lost(&joined) {
        whole.clone()
    } else {
        joined
    };
    Some((joined, sa.max(sb)))
}

fn show_queues(settings: &mut SharedSettings) {
    let mut items = std::mem::take(&mut settings.overwritten);
    for (key, item) in &mut items {
        if let SettingKey::ProjectFactory(project) = key {
            show_queue(settings, project, &mut [item]);
        }
    }
    settings.overwritten = items;
}

pub fn merge(first: &SharedSettings, second: &SharedSettings) -> SharedSettings {
    let pool_stamp = first.pool_stamp.max(second.pool_stamp);
    let pool = if second.pool_stamp > first.pool_stamp {
        pool_of(second)
    } else {
        pool_of(first)
    };
    let (a, b) = (first, second);
    let mut out = SharedSettings {
        pool_stamp,
        ..SharedSettings::default()
    };
    let mut conflicts = Vec::new();
    let family_seens: BTreeMap<Family, [BTreeMap<MachineId, u64>; 2]> = Family::ALL
        .into_iter()
        .map(|family| (family, [family_seen(a, family), family_seen(b, family)]))
        .collect();
    let seen = |setting: &SettingKey| match setting.family() {
        Some(family) => {
            let [seen_a, seen_b] = &family_seens[&family];
            (seen_a, seen_b)
        }
        None => (&a.seen, &b.seen),
    };
    for key in keys(a).union(&keys(b)) {
        let (mut sa, mut sb) = (stamp(a, key), stamp(b, key));
        let (mut va, mut vb) = (get(a, key), get(b, key));
        let (seen_a, seen_b) = seen(key.setting());
        if let StampKey::Overwritten(SettingKey::ProjectFactory(project)) = key
            && let (Some(Value::Item(ia)), Some(Value::Item(ib))) = (&mut va, &mut vb)
        {
            show_queue(&out, project, &mut [ia, ib]);
            let had =
                |seen, item: &Overwritten, at| covers(seen, at) && covers(seen, item.lost_stamp);
            let dismissed = if only_queue_lost(ia) {
                had(seen_a, ib, sb)
            } else {
                had(seen_b, ia, sa)
            };
            if !dismissed && let Some((joined, at)) = join_queue_item((ia, sa), (ib, sb)) {
                (sa, sb) = (at, at);
                *ia = joined.clone();
                *ib = joined;
            }
        }
        let (ra, rb) = match key {
            StampKey::Setting(SettingKey::Machine(id) | SettingKey::Paused(id)) => {
                (a.is_removed(*id), b.is_removed(*id))
            }
            StampKey::Setting(SettingKey::Schedule(id)) => {
                (schedule_removed(a, *id), schedule_removed(b, *id))
            }
            StampKey::Setting(SettingKey::Skill(id)) => {
                (skill_removed(a, *id), skill_removed(b, *id))
            }
            StampKey::Setting(SettingKey::Lesson(id)) => {
                (lesson_removed(a, *id), lesson_removed(b, *id))
            }
            StampKey::Setting(SettingKey::Learning(project, n)) => (
                learning_removed(a, *project, *n),
                learning_removed(b, *project, *n),
            ),
            _ => (false, false),
        };
        let a_holds = match (ra, rb, sa.cmp(&sb)) {
            (true, false, _) => true,
            (false, true, _) => false,
            (_, _, std::cmp::Ordering::Greater) => true,
            (_, _, std::cmp::Ordering::Less) => false,
            (_, _, std::cmp::Ordering::Equal) => va == vb || rank(&va) >= rank(&vb),
        };
        let (held, lost, stamp, lost_stamp) = if a_holds {
            (va, vb, sa, sb)
        } else {
            (vb, va, sb, sa)
        };
        let held = pooled(held, pool);
        let lost_pool_stamp = if a_holds { b.pool_stamp } else { a.pool_stamp };
        let mut lost = if lost_pool_stamp == lost_stamp {
            lost
        } else {
            pooled(lost, pool)
        };
        let (seen_held, seen_lost) = if a_holds {
            (seen_a, seen_b)
        } else {
            (seen_b, seen_a)
        };
        let mut lost_queue = None;
        let (held, alike) = match (held, &mut lost) {
            (
                Some(Value::Setting(SettingValue::Schedule(mut kept))),
                Some(Value::Setting(SettingValue::Schedule(other))),
            ) => {
                kept.fired = kept.fired.max(other.fired);
                let both_chose =
                    !covers(seen_held, other.limit_stamp) && !covers(seen_lost, kept.limit_stamp);
                later_limit_first(&mut kept, other);
                if !both_chose && kept.limit_stamp != other.limit_stamp {
                    take_limit(other, &kept);
                }
                let alike = same_schedule_body(&kept, other);
                (Some(Value::Setting(SettingValue::Schedule(kept))), alike)
            }
            (
                Some(Value::Setting(SettingValue::Lesson(mut kept))),
                Some(Value::Setting(SettingValue::Lesson(other))),
            ) => {
                kept.exported |= other.exported;
                (Some(Value::Setting(SettingValue::Lesson(kept))), true)
            }
            (
                Some(Value::Setting(SettingValue::ProjectFactory(mut kept))),
                Some(Value::Setting(SettingValue::ProjectFactory(other))),
            ) => {
                let both_chose =
                    !covers(seen_held, other.queue_stamp) && !covers(seen_lost, kept.queue_stamp);
                later_queue_first(&mut kept, other);
                if !both_chose || same_queue(&kept, other) {
                    keep_queue(other, &kept);
                } else {
                    let mut replaced = kept.clone();
                    keep_queue(&mut replaced, other);
                    lost_queue = Some(replaced);
                }
                let alike = kept == *other;
                (
                    Some(Value::Setting(SettingValue::ProjectFactory(kept))),
                    alike,
                )
            }
            (Some(Value::Item(mut kept)), Some(Value::Item(other)))
                if stamp == lost_stamp && kept.lost_stamp == other.lost_stamp =>
            {
                settle_limits(&mut kept, other);
                (Some(Value::Item(kept)), true)
            }
            (held, lost) => {
                let alike = held == *lost;
                (held, alike)
            }
        };
        let alike = alike || matches!(key, StampKey::Setting(setting) if setting.is_lesson());
        if let StampKey::Setting(setting) = key
            && !alike
        {
            let overwrote = (!covers(seen_a, sb) && !covers(seen_b, sa))
                || (sa == sb && login_cleared(&held, &lost));
            let lost = match lost_queue {
                _ if overwrote => Some((self::setting(&lost), lost_stamp)),
                Some(replaced) => {
                    let chosen = replaced.queue_stamp;
                    Some((Some(SettingValue::ProjectFactory(replaced)), chosen))
                }
                None => None,
            };
            if let Some((lost, lost_stamp)) = lost {
                let item = Overwritten {
                    kept: self::setting(&held),
                    lost,
                    lost_stamp,
                };
                conflicts.push((setting.clone(), item, stamp));
            }
        }
        put(&mut out, key, held, stamp);
    }
    for (setting, mut item, mut stamp) in conflicts {
        let mut joined = false;
        if let SettingKey::ProjectFactory(project) = &setting
            && let Some(mut held) = out.overwritten.remove(&setting)
        {
            show_queue(&out, project, &mut [&mut held, &mut item]);
            let at = self::stamp(&out, &StampKey::Overwritten(setting.clone()));
            if let Some(join) = join_queue_item((&held, at), (&item, stamp)) {
                (item, stamp) = join;
                joined = true;
            }
            out.overwritten.insert(setting.clone(), held);
        }
        let held_lost = out.overwritten.get(&setting).map(|i| i.lost_stamp);
        let key = StampKey::Overwritten(setting);
        let held = self::stamp(&out, &key);
        let replaces = match held_lost {
            _ if joined => true,
            None => true,
            Some(held_lost) => (stamp, item.lost_stamp) > (held, held_lost),
        };
        if replaces {
            put(&mut out, &key, Some(Value::Item(item)), stamp.max(held));
        }
    }
    show_queues(&mut out);
    for side in [a, b] {
        for (provider, accounts) in &side.accounts.providers {
            put_accounts(&mut out, *provider, |held| {
                for (identity, returned) in &accounts.returned {
                    let kept = held.returned.entry(identity.clone()).or_insert(*returned);
                    if (returned.stamp, returned.vouched) > (kept.stamp, kept.vouched) {
                        *kept = *returned;
                    }
                }
            });
        }
    }
    out.numbered = a.numbered.clone();
    for (id, stamp) in &b.numbered {
        keep_higher(&mut out.numbered, *id, *stamp);
    }
    forget_old(&mut out.numbered);
    out.seen = higher_of_each(&a.seen, &b.seen);
    for (family, [seen_a, seen_b]) in &family_seens {
        *out.seen_mut(*family) = higher_of_each(seen_a, seen_b);
    }
    let top = a.seq.max(b.seq);
    let is_top = [first, second]
        .into_iter()
        .enumerate()
        .filter(|(_, copy)| copy.seq == top)
        .all(|(side, copy)| same_settings_with_seens(copy, &out, &family_seens, side));
    out.seq = if is_top { top } else { top.saturating_add(1) };
    out
}

fn same_schedule_body(a: &Schedule, b: &Schedule) -> bool {
    let Schedule {
        id,
        project,
        base,
        name,
        model,
        prompt,
        when,
        zone,
        paused,
        armed: _,
        fired: _,
        effort,
        limit_minutes,
        on_limit,
        limit_stamp: _,
    } = a;
    id == &b.id
        && project == &b.project
        && base == &b.base
        && name == &b.name
        && model == &b.model
        && prompt == &b.prompt
        && when == &b.when
        && zone == &b.zone
        && paused == &b.paused
        && effort == &b.effort
        && limit_minutes == &b.limit_minutes
        && on_limit == &b.on_limit
}

fn same_settings_with_seens(
    a: &SharedSettings,
    b: &SharedSettings,
    family_seens: &BTreeMap<Family, [BTreeMap<MachineId, u64>; 2]>,
    side: usize,
) -> bool {
    if Family::ALL
        .into_iter()
        .all(|family| a.seen_of(family) == &family_seens[&family][side])
    {
        return same_settings(a, b);
    }
    let SharedSettings {
        seq: _,
        machines,
        priority,
        projects,
        limits,
        stamps,
        seen,
        overwritten,
        numbered,
        factory,
        pool_stamp,
        project_factory,
        factory_seen: _,
        host,
        project_host,
        host_seen: _,
        schedules,
        schedule_seen: _,
        skills,
        skill_seen: _,
        lessons,
        lesson_seen: _,
        accounts,
        account_seen: _,
        director,
        director_seen: _,
        learnings,
        learning_seen: _,
        paused,
        pause_seen: _,
        council,
        council_seen: _,
        away,
        away_seen: _,
        codex_seen: _,
    } = a;
    machines == &b.machines
        && priority == &b.priority
        && projects == &b.projects
        && limits == &b.limits
        && stamps == &b.stamps
        && seen == &b.seen
        && overwritten == &b.overwritten
        && numbered == &b.numbered
        && factory == &b.factory
        && pool_stamp == &b.pool_stamp
        && project_factory == &b.project_factory
        && host == &b.host
        && project_host == &b.project_host
        && schedules == &b.schedules
        && skills == &b.skills
        && lessons == &b.lessons
        && accounts == &b.accounts
        && director == &b.director
        && learnings == &b.learnings
        && paused == &b.paused
        && council == &b.council
        && away == &b.away
        && Family::ALL
            .into_iter()
            .all(|family| &family_seens[&family][side] == b.seen_of(family))
}

pub(super) fn same_settings(a: &SharedSettings, b: &SharedSettings) -> bool {
    let SharedSettings {
        seq: _,
        machines,
        priority,
        projects,
        limits,
        stamps,
        seen,
        overwritten,
        numbered,
        factory,
        pool_stamp,
        project_factory,
        factory_seen,
        host,
        project_host,
        host_seen,
        schedules,
        schedule_seen,
        skills,
        skill_seen,
        lessons,
        lesson_seen,
        accounts,
        account_seen,
        director,
        director_seen,
        learnings,
        learning_seen,
        paused,
        pause_seen,
        council,
        council_seen,
        away,
        away_seen,
        codex_seen,
    } = a;
    machines == &b.machines
        && priority == &b.priority
        && projects == &b.projects
        && limits == &b.limits
        && stamps == &b.stamps
        && seen == &b.seen
        && overwritten == &b.overwritten
        && numbered == &b.numbered
        && factory == &b.factory
        && pool_stamp == &b.pool_stamp
        && project_factory == &b.project_factory
        && factory_seen == &b.factory_seen
        && host == &b.host
        && project_host == &b.project_host
        && host_seen == &b.host_seen
        && schedules == &b.schedules
        && schedule_seen == &b.schedule_seen
        && skills == &b.skills
        && skill_seen == &b.skill_seen
        && lessons == &b.lessons
        && lesson_seen == &b.lesson_seen
        && accounts == &b.accounts
        && account_seen == &b.account_seen
        && director == &b.director
        && director_seen == &b.director_seen
        && learnings == &b.learnings
        && learning_seen == &b.learning_seen
        && paused == &b.paused
        && pause_seen == &b.pause_seen
        && council == &b.council
        && away == &b.away
        && council_seen == &b.council_seen
        && away_seen == &b.away_seen
        && codex_seen == &b.codex_seen
}

fn higher_of_each(
    a: &BTreeMap<MachineId, u64>,
    b: &BTreeMap<MachineId, u64>,
) -> BTreeMap<MachineId, u64> {
    let mut out = a.clone();
    for (by, seq) in b {
        let seen = out.entry(*by).or_default();
        *seen = (*seen).max(*seq);
    }
    out
}

pub(super) fn family_seen(settings: &SharedSettings, family: Family) -> BTreeMap<MachineId, u64> {
    let mut stamps = settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().family() == Some(family))
        .map(|(_, stamp)| *stamp)
        .peekable();
    let held = settings.seen_of(family);
    let mut seen = if family == Family::Factory && held.is_empty() && stamps.peek().is_some() {
        settings.seen.clone()
    } else {
        held.clone()
    };
    for stamp in stamps {
        let held = seen.entry(stamp.by).or_default();
        *held = (*held).max(stamp.seq);
    }
    seen
}

fn lesson_removed(settings: &SharedSettings, id: LessonId) -> bool {
    !settings.lessons.contains_key(&id)
        && settings
            .stamps
            .contains_key(&StampKey::Setting(SettingKey::Lesson(id)))
}

fn learning_removed(settings: &SharedSettings, project: ProjectId, n: u64) -> bool {
    !settings
        .learnings
        .get(&project)
        .is_some_and(|held| held.contains_key(&n))
        && settings
            .stamps
            .contains_key(&StampKey::Setting(SettingKey::Learning(project, n)))
}

fn skill_removed(settings: &SharedSettings, id: SkillId) -> bool {
    !settings.skills.contains_key(&id)
        && settings
            .stamps
            .contains_key(&StampKey::Setting(SettingKey::Skill(id)))
}

fn schedule_removed(settings: &SharedSettings, id: ScheduleId) -> bool {
    !settings.schedules.contains_key(&id)
        && settings
            .stamps
            .contains_key(&StampKey::Setting(SettingKey::Schedule(id)))
}

fn login_cleared(held: &Option<Value>, lost: &Option<Value>) -> bool {
    matches!(
        (held, lost),
        (
            Some(Value::Setting(SettingValue::ProjectFactory(held))),
            Some(Value::Setting(SettingValue::ProjectFactory(lost))),
        ) if held.director.is_empty() && !lost.director.is_empty()
    )
}

fn covers(seen: &BTreeMap<MachineId, u64>, stamp: Stamp) -> bool {
    stamp == Stamp::NONE || seen.get(&stamp.by).is_some_and(|seq| *seq >= stamp.seq)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[allow(clippy::large_enum_variant)]
pub(super) enum Value {
    Setting(SettingValue),
    Item(Overwritten),
}

fn setting(value: &Option<Value>) -> Option<SettingValue> {
    match value {
        Some(Value::Setting(v)) => Some(v.clone()),
        _ => None,
    }
}

fn rank(value: &Option<Value>) -> (Option<Stamp>, String) {
    let lost = match value {
        Some(Value::Item(item)) => Some(item.lost_stamp),
        _ => None,
    };
    (lost, text(value))
}

fn text(value: &Option<Value>) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn keys(settings: &SharedSettings) -> BTreeSet<StampKey> {
    let SharedSettings {
        seq: _,
        machines,
        priority,
        projects,
        limits,
        stamps,
        seen: _,
        overwritten,
        numbered: _,
        factory,
        pool_stamp: _,
        project_factory,
        factory_seen: _,
        host,
        project_host,
        host_seen: _,
        schedules,
        schedule_seen: _,
        skills,
        skill_seen: _,
        lessons,
        lesson_seen: _,
        accounts,
        account_seen: _,
        director,
        director_seen: _,
        learnings,
        learning_seen: _,
        paused,
        pause_seen: _,
        council,
        council_seen: _,
        away,
        away_seen: _,
        codex_seen: _,
    } = settings;
    let mut keys: BTreeSet<StampKey> = stamps.keys().cloned().collect();
    let mut plain: Vec<SettingKey> = Vec::new();
    plain.extend(machines.iter().map(|m| SettingKey::Machine(m.id)));
    plain.extend(projects.iter().map(|p| SettingKey::Project(p.id)));
    plain.extend(limits.keys().map(|id| SettingKey::Limits(*id)));
    if !priority.is_empty() {
        plain.push(SettingKey::Priority);
    }
    if factory.is_some() {
        plain.push(SettingKey::Factory);
    }
    plain.extend(
        project_factory
            .keys()
            .map(|id| SettingKey::ProjectFactory(*id)),
    );
    plain.extend(host.keys().map(|kind| SettingKey::Host(*kind)));
    plain.extend(project_host.keys().map(|id| SettingKey::ProjectHost(*id)));
    plain.extend(schedules.keys().map(|id| SettingKey::Schedule(*id)));
    plain.extend(skills.keys().map(|id| SettingKey::Skill(*id)));
    plain.extend(lessons.keys().map(|id| SettingKey::Lesson(*id)));
    for (provider, held) in &accounts.providers {
        if !held.order.is_empty() {
            plain.push(SettingKey::AccountOrder(*provider));
        }
        if !held.disabled.is_empty() {
            plain.push(SettingKey::AccountDisabled(*provider));
        }
        if !held.removed.is_empty() {
            plain.push(SettingKey::AccountRemoved(*provider));
        }
    }
    if accounts.defaults.is_some() {
        plain.push(SettingKey::AccountDefaults);
    }
    if !director.is_default() {
        plain.push(SettingKey::Director);
    }
    if !council.is_default() {
        plain.push(SettingKey::Council);
    }
    if away.is_some() {
        plain.push(SettingKey::Away);
    }
    for (project, held) in learnings {
        plain.extend(held.keys().map(|n| SettingKey::Learning(*project, *n)));
    }
    plain.extend(paused.iter().map(|id| SettingKey::Paused(*id)));
    keys.extend(plain.into_iter().map(StampKey::Setting));
    keys.extend(overwritten.keys().cloned().map(StampKey::Overwritten));
    keys
}

pub(super) fn stamp(settings: &SharedSettings, key: &StampKey) -> Stamp {
    settings.stamps.get(key).copied().unwrap_or(Stamp::NONE)
}

fn get(settings: &SharedSettings, key: &StampKey) -> Option<Value> {
    let key = match key {
        StampKey::Overwritten(key) => {
            return settings.overwritten.get(key).cloned().map(Value::Item);
        }
        StampKey::Setting(key) => key,
    };
    let value = match key {
        SettingKey::Machine(id) => settings
            .machines
            .iter()
            .find(|m| m.id == *id)
            .cloned()
            .map(SettingValue::Machine),
        SettingKey::Priority => (!settings.priority.is_empty())
            .then(|| SettingValue::Priority(settings.priority.clone())),
        SettingKey::Project(id) => settings
            .projects
            .iter()
            .find(|p| p.id == *id)
            .cloned()
            .map(SettingValue::Project),
        SettingKey::Limits(id) => settings.limits.get(id).cloned().map(SettingValue::Limits),
        SettingKey::Factory => settings.factory.clone().map(SettingValue::Factory),
        SettingKey::ProjectFactory(id) => settings
            .project_factory
            .get(id)
            .cloned()
            .map(SettingValue::ProjectFactory),
        SettingKey::Host(kind) => settings.host.get(kind).cloned().map(SettingValue::Host),
        SettingKey::ProjectHost(id) => settings
            .project_host
            .get(id)
            .cloned()
            .map(SettingValue::ProjectHost),
        SettingKey::Schedule(id) => settings
            .schedules
            .get(id)
            .cloned()
            .map(SettingValue::Schedule),
        SettingKey::Skill(id) => settings.skills.get(id).cloned().map(SettingValue::Skill),
        SettingKey::Lesson(id) => settings.lessons.get(id).cloned().map(SettingValue::Lesson),
        SettingKey::AccountOrder(provider) => settings
            .accounts
            .providers
            .get(provider)
            .filter(|held| !held.order.is_empty())
            .map(|held| SettingValue::AccountOrder(held.order.clone())),
        SettingKey::AccountDisabled(provider) => settings
            .accounts
            .providers
            .get(provider)
            .filter(|held| !held.disabled.is_empty())
            .map(|held| SettingValue::AccountDisabled(held.disabled.clone())),
        SettingKey::AccountRemoved(provider) => settings
            .accounts
            .providers
            .get(provider)
            .filter(|held| !held.removed.is_empty())
            .map(|held| SettingValue::AccountRemoved(held.removed.clone())),
        SettingKey::AccountDefaults => settings
            .accounts
            .defaults
            .clone()
            .map(SettingValue::AccountDefaults),
        SettingKey::Director => (!settings.director.is_default())
            .then(|| SettingValue::Director(settings.director.clone())),
        SettingKey::Council => (!settings.council.is_default())
            .then(|| SettingValue::Council(settings.council.clone())),
        SettingKey::Away => settings.away.clone().map(SettingValue::Away),
        SettingKey::Learning(project, n) => settings
            .learnings
            .get(project)
            .and_then(|held| held.get(n))
            .cloned()
            .map(SettingValue::Learning),
        SettingKey::Paused(id) => settings.paused.contains(id).then_some(SettingValue::Paused),
    };
    value.map(Value::Setting)
}

pub(super) fn put(
    settings: &mut SharedSettings,
    key: &StampKey,
    value: Option<Value>,
    stamp: Stamp,
) {
    match key {
        StampKey::Setting(SettingKey::Machine(id)) => {
            settings.machines.retain(|m| m.id != *id);
            if let Some(Value::Setting(SettingValue::Machine(m))) = value
                && m.id == *id
            {
                settings.machines.push(m);
                settings.machines.sort_by_key(|m| m.id);
            }
        }
        StampKey::Setting(SettingKey::Priority) => {
            settings.priority = match value {
                Some(Value::Setting(SettingValue::Priority(order))) => order,
                _ => Vec::new(),
            };
        }
        StampKey::Setting(SettingKey::Project(id)) => {
            settings.projects.retain(|p| p.id != *id);
            if let Some(Value::Setting(SettingValue::Project(p))) = value
                && p.id == *id
            {
                settings.projects.push(p);
                settings.projects.sort_by_key(|p| p.id);
            }
        }
        StampKey::Setting(SettingKey::Limits(id)) => match value {
            Some(Value::Setting(SettingValue::Limits(limits))) => {
                settings.limits.insert(*id, limits);
            }
            _ => {
                settings.limits.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Factory) => {
            settings.factory = match value {
                Some(Value::Setting(SettingValue::Factory(factory))) => Some(factory),
                _ => None,
            };
        }
        StampKey::Setting(SettingKey::ProjectFactory(id)) => match value {
            Some(Value::Setting(SettingValue::ProjectFactory(factory))) => {
                settings.project_factory.insert(*id, factory);
            }
            _ => {
                settings.project_factory.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Host(kind)) => match value {
            Some(Value::Setting(SettingValue::Host(host))) if host.kind() == *kind => {
                settings.host.insert(*kind, host);
            }
            _ => {
                settings.host.remove(kind);
            }
        },
        StampKey::Setting(SettingKey::ProjectHost(id)) => match value {
            Some(Value::Setting(SettingValue::ProjectHost(host))) => {
                settings.project_host.insert(*id, host);
            }
            _ => {
                settings.project_host.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Schedule(id)) => match value {
            Some(Value::Setting(SettingValue::Schedule(schedule))) if schedule.id == *id => {
                settings.schedules.insert(*id, schedule);
            }
            _ => {
                settings.schedules.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Skill(id)) => match value {
            Some(Value::Setting(SettingValue::Skill(skill))) if skill.id == *id => {
                settings.skills.insert(*id, skill);
            }
            _ => {
                settings.skills.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Lesson(id)) => match value {
            Some(Value::Setting(SettingValue::Lesson(lesson))) if lesson.id == *id => {
                settings.lessons.insert(*id, lesson);
            }
            _ => {
                settings.lessons.remove(id);
            }
        },
        StampKey::Setting(SettingKey::AccountOrder(provider)) => {
            let order = match value {
                Some(Value::Setting(SettingValue::AccountOrder(order))) => order,
                _ => Vec::new(),
            };
            put_accounts(settings, *provider, |held| held.order = order);
        }
        StampKey::Setting(SettingKey::AccountDisabled(provider)) => {
            let disabled = match value {
                Some(Value::Setting(SettingValue::AccountDisabled(disabled))) => disabled,
                _ => BTreeSet::new(),
            };
            put_accounts(settings, *provider, |held| held.disabled = disabled);
        }
        StampKey::Setting(SettingKey::AccountRemoved(provider)) => {
            let removed = match value {
                Some(Value::Setting(SettingValue::AccountRemoved(removed))) => removed,
                _ => BTreeSet::new(),
            };
            put_accounts(settings, *provider, |held| held.removed = removed);
        }
        StampKey::Setting(SettingKey::AccountDefaults) => {
            settings.accounts.defaults = match value {
                Some(Value::Setting(SettingValue::AccountDefaults(defaults))) => Some(defaults),
                _ => None,
            };
        }
        StampKey::Setting(SettingKey::Learning(project, n)) => match value {
            Some(Value::Setting(SettingValue::Learning(learning))) => {
                settings
                    .learnings
                    .entry(*project)
                    .or_default()
                    .insert(*n, learning);
            }
            _ => {
                if let Some(held) = settings.learnings.get_mut(project) {
                    held.remove(n);
                    if held.is_empty() {
                        settings.learnings.remove(project);
                    }
                }
            }
        },
        StampKey::Setting(SettingKey::Paused(id)) => match value {
            Some(Value::Setting(SettingValue::Paused)) => {
                settings.paused.insert(*id);
            }
            _ => {
                settings.paused.remove(id);
            }
        },
        StampKey::Setting(SettingKey::Director) => {
            settings.director = match value {
                Some(Value::Setting(SettingValue::Director(director))) => director,
                _ => DirectorSettings::default(),
            };
        }
        StampKey::Setting(SettingKey::Away) => {
            settings.away = match value {
                Some(Value::Setting(SettingValue::Away(away))) => Some(away),
                _ => None,
            };
        }
        StampKey::Setting(SettingKey::Council) => {
            settings.council = match value {
                Some(Value::Setting(SettingValue::Council(council))) => council,
                _ => CouncilSettings::default(),
            };
        }
        StampKey::Overwritten(inner) => match value {
            Some(Value::Item(item)) => {
                settings.overwritten.insert(inner.clone(), item);
            }
            _ => {
                settings.overwritten.remove(inner);
            }
        },
    }
    if stamp == Stamp::NONE {
        settings.stamps.remove(key);
    } else {
        settings.stamps.insert(key.clone(), stamp);
    }
}

fn put_accounts(
    settings: &mut SharedSettings,
    provider: Provider,
    change: impl FnOnce(&mut ProviderAccounts),
) {
    let held = settings.accounts.providers.entry(provider).or_default();
    change(held);
    if held.is_empty() {
        settings.accounts.providers.remove(&provider);
    }
}

#[cfg(test)]
mod perf_merge_tests {
    use super::*;
    use foundry_proto::settings::Machine;

    #[test]
    fn identical_unsorted_machines_still_canonicalize_and_bump_seq() {
        let mut ids = [MachineId::random(), MachineId::random()];
        ids.sort();
        let [a, b] = ids;
        let mut settings = SharedSettings {
            seq: 1,
            machines: vec![
                Machine {
                    id: b,
                    name: "b".into(),
                    address: "100.64.0.2:7000".into(),
                    key: Default::default(),
                },
                Machine {
                    id: a,
                    name: "a".into(),
                    address: "100.64.0.1:7000".into(),
                    key: Default::default(),
                },
            ],
            ..SharedSettings::default()
        };
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Machine(a)),
            Stamp { seq: 1, by: a },
        );
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Machine(b)),
            Stamp { seq: 1, by: b },
        );
        let merged = merge(&settings, &settings);
        assert_eq!(
            merged.machines.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![a, b]
        );
        assert_eq!(merged.seq, 2);
    }
}
