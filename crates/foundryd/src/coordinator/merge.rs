use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{
    FactorySettings, Follows, PoolMode, Priority, ProjectDefaults, ProjectFactory, ProjectQueue,
    Provider,
};
use foundry_proto::ids::{LessonId, MachineId, ProjectId, ScheduleId, SkillId};
use foundry_proto::messages::{
    ALLOWED_MACHINES_SINCE, AWAY_SINCE, BUILDER_SINCE, COUNCIL_FIRST_SINCE, COUNCIL_MEMBERS_SINCE,
    DIRECTOR_RESPONSES_SINCE, DIRECTOR_SETTINGS_SINCE, POOL_SINCE, PROJECT_DEFAULTS_SINCE,
    PROJECT_LOGIN_SINCE, PROJECT_MODEL_SINCE, RE_ADDS_SINCE, SCHEDULE_EFFORT_SINCE,
};
use foundry_proto::settings::{
    CouncilSettings, DirectorSettings, Edit, EditId, EditValue, Family, KeptCouncil, Overwritten,
    Project, ProviderAccounts, Returned, ReviewGateSettings, Schedule, SettingKey, SettingValue,
    SharedSettings, Stamp, StampKey,
};
use serde::Serialize;

use crate::factory::UnmetToBeOn;
use crate::secrets::same_logins;

pub(super) const NUMBERED_KEPT: u64 = 128;
pub(super) const DISMISSED_KEPT: usize = 256;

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
        EditValue::Sets(value) => Some(Value::Setting(value)),
        EditValue::Removes => None,
    };
    let queue = queue_choice(held, edit);
    let queue_alone = queue.is_some() && leaves_the_rest(held, edit);
    if !queue_alone {
        put(&mut next, &key, value, Stamp { seq, by: me });
    }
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
    if let Some((project, queue)) = queue {
        put(
            &mut next,
            &StampKey::Setting(SettingKey::ProjectQueue(project)),
            Some(Value::Setting(SettingValue::ProjectQueue(queue))),
            Stamp { seq, by: me },
        );
        *next.seen_mut(Family::Queue) = family_seen(held, Family::Queue);
        next.seen_mut(Family::Queue).insert(me, seq);
    }
    forget_dismissed(held, &mut next, edit, me, seq);
    let at = Stamp { seq, by: me };
    if defaults_of(&next).is_some() && defaults_of(&next) != defaults_of(held) {
        next.defaults_stamp = at;
    }
    if defaults_of(&next).is_some() && defaults_of(held).is_none() {
        next.defaults_origin = at;
    }
    let followed = follow_equal(held, &mut next, at)
        | follow_new(held, &mut next, edit, at)
        | normalize(&mut next, at);
    if followed {
        *next.seen_mut(Family::Factory) = family_seen(held, Family::Factory);
        next.seen_mut(Family::Factory).insert(me, seq);
    }
    for (project, factory) in &next.project_factory {
        let was = held.project_factory.get(project);
        if own(factory) != was.map(own).unwrap_or_default() {
            next.own_stamps.insert(*project, at);
        }
        let words = was.map(|was| was.director_responses);
        if factory.director_responses != words.unwrap_or_default() {
            next.director_stamps.insert(*project, at);
        }
    }
    next.seen.insert(me, seq);
    if let Some(family) = key.setting().family().filter(|_| !queue_alone) {
        *next.seen_mut(family) = family_seen(held, family);
        next.seen_mut(family).insert(me, seq);
    }
    next.seq = seq;
    next
}

fn own(factory: &ProjectFactory) -> (&str, &str, &str, Follows) {
    (
        &factory.model,
        &factory.effort,
        &factory.builder,
        factory.follows,
    )
}

pub(super) fn take_builder(theirs: &mut ProjectFactory, ours: &ProjectFactory) {
    theirs.builder.clone_from(&ours.builder);
    if !ours.builder.is_empty() && !theirs.on {
        theirs.on = ours.on;
        theirs.follows.on = ours.follows.on;
    }
}

fn with_own_of(newer: &ProjectFactory, factory: ProjectFactory) -> ProjectFactory {
    let (theirs, unchanged) = (factory.follows, still_followed(newer, &factory));
    let kept = ProjectFactory {
        model: newer.model.clone(),
        effort: newer.effort.clone(),
        builder: newer.builder.clone(),
        follows: Follows {
            login: unchanged.login || (newer.follows.login && theirs.login),
            on: unchanged.on || (newer.follows.on && theirs.on),
            priority: unchanged.priority || (newer.follows.priority && theirs.priority),
        },
        priority: match theirs.priority && !newer.follows.priority {
            true => newer.priority,
            false => factory.priority,
        },
        ..factory
    };
    let mut switched = kept.clone();
    if theirs.on && !newer.follows.on {
        (switched.on, switched.paused) = (newer.on, newer.paused);
    }
    let mut chosen = switched.clone();
    if theirs.login && (!newer.follows.login || kept.logins.is_empty()) {
        chosen.logins.clone_from(&newer.logins);
    }
    [chosen, switched]
        .into_iter()
        .find(|factory| can_hold(factory, None, true))
        .unwrap_or(kept)
}

fn with_lost_flags(
    kept: ProjectFactory,
    other: &ProjectFactory,
    chosen: &ProjectDefaults,
) -> ProjectFactory {
    let flagged = ProjectFactory {
        follows: other.follows,
        ..kept.clone()
    };
    let lost = still_followed(&flagged, &flagged.clone().followed(chosen));
    ProjectFactory {
        follows: Follows {
            login: kept.follows.login || lost.login,
            on: kept.follows.on || lost.on,
            priority: kept.follows.priority || lost.priority,
        },
        ..kept
    }
}

fn can_hold(factory: &ProjectFactory, repo: Option<&str>, was_on: bool) -> bool {
    let known = repo.unwrap_or_default();
    let unmet = UnmetToBeOn::to_be_on(known, &factory.logins, was_on || repo.is_none());
    !(factory.on && (unmet.repo || unmet.login))
        && !crate::secrets::lists_login(&factory.logins, &factory.director)
}

fn take_defaults(
    repo: Option<&str>,
    factory: &ProjectFactory,
    defaults: &ProjectDefaults,
) -> ProjectFactory {
    let sound = |now: &ProjectFactory| can_hold(now, repo, factory.on);
    [(true, true), (false, true), (true, false), (false, false)]
        .into_iter()
        .map(|(login, on)| {
            let follows = Follows {
                login: factory.follows.login && login,
                on: factory.follows.on && on,
                ..factory.follows
            };
            ProjectFactory {
                follows,
                ..factory.clone()
            }
            .followed(defaults)
        })
        .find(sound)
        .unwrap_or_else(|| factory.clone().followed(defaults))
}

pub(crate) fn defaults_of(settings: &SharedSettings) -> Option<&ProjectDefaults> {
    settings
        .factory
        .as_ref()
        .and_then(|factory| factory.project_defaults.as_ref())
}

fn put_factory(next: &mut SharedSettings, project: ProjectId, factory: ProjectFactory, at: Stamp) {
    put(
        next,
        &StampKey::Setting(SettingKey::ProjectFactory(project)),
        Some(Value::Setting(SettingValue::ProjectFactory(factory))),
        at,
    );
}

pub(crate) fn normalize(next: &mut SharedSettings, at: Stamp) -> bool {
    let Some(defaults) = defaults_of(next).cloned() else {
        return false;
    };
    let changed: Vec<(ProjectId, ProjectFactory)> = next
        .project_factory
        .iter()
        .filter(|(_, factory)| factory.follows.any())
        .filter_map(|(project, factory)| {
            let repo = next.project(*project).map(|project| project.repo.as_str());
            let followed = take_defaults(repo, factory, &defaults);
            (followed != *factory).then_some((*project, followed))
        })
        .collect();
    let any = !changed.is_empty();
    for (project, factory) in changed {
        let was = next.project_factory.get(&project).map(|was| was.follows);
        if was != Some(factory.follows) {
            next.own_stamps.insert(project, at);
        }
        put_factory(next, project, factory, at);
    }
    any
}

pub(crate) fn normalized(held: &SharedSettings, me: MachineId) -> Option<SharedSettings> {
    let seq = held.seq.saturating_add(1);
    let mut next = held.clone();
    if !normalize(&mut next, Stamp { seq, by: me }) {
        return None;
    }
    next.seen_mut(Family::Factory).insert(me, seq);
    next.seen.insert(me, seq);
    next.seq = seq;
    Some(next)
}

pub(crate) fn seeded(held: &SharedSettings, me: MachineId) -> SharedSettings {
    let settings = FactorySettings {
        project_defaults: Some(seeded_defaults(held)),
        ..held.factory.clone().unwrap_or_default()
    };
    let mut next = numbered(held, &Edit::SetFactory { settings }, me);
    let key = StampKey::Setting(SettingKey::Factory);
    match held.stamps.get(&key) {
        Some(at) => next.stamps.insert(key, *at),
        None => next.stamps.remove(&key),
    };
    next.pool_stamp = held.pool_stamp;
    next.defaults_stamp = held.defaults_stamp;
    next
}

pub(crate) fn seeded_defaults(held: &SharedSettings) -> ProjectDefaults {
    let factory_of = |project: &ProjectId| held.project_factory.get(project);
    let mut counted: Vec<(String, usize)> = Vec::new();
    for project in &held.projects {
        let Some(factory) = factory_of(&project.id).filter(|factory| factory.enabled()) else {
            continue;
        };
        let mut listed: Vec<String> = Vec::new();
        for login in &factory.logins {
            if crate::secrets::lists_login(&listed, login) {
                continue;
            }
            listed.push(login.clone());
            match counted
                .iter_mut()
                .find(|(seen, _)| seen.eq_ignore_ascii_case(login))
            {
                Some((_, count)) => *count += 1,
                None => counted.push((login.clone(), 1)),
            }
        }
    }
    let most = counted.iter().map(|(_, count)| *count).max().unwrap_or(0);
    let login = counted
        .into_iter()
        .find(|(_, count)| *count == most)
        .map(|(login, _)| login)
        .unwrap_or_default();
    let enabled = held
        .projects
        .iter()
        .filter(|project| factory_of(&project.id).is_some_and(ProjectFactory::enabled))
        .count();
    ProjectDefaults {
        login,
        on: enabled > 0 && enabled * 2 >= held.projects.len(),
        priority: Priority::Normal,
    }
}

pub(super) fn still_followed(stored: &ProjectFactory, now: &ProjectFactory) -> Follows {
    Follows {
        login: stored.follows.login && same_logins(&now.logins, &stored.logins),
        on: stored.follows.on && now.enabled() == stored.enabled(),
        priority: stored.follows.priority && now.priority == stored.priority,
    }
}

pub(crate) fn follows_next(
    was: Option<&ProjectDefaults>,
    defaults: &ProjectDefaults,
    factory: &ProjectFactory,
) -> Follows {
    let login_changed = was.is_none_or(|was| !was.login.eq_ignore_ascii_case(&defaults.login));
    let on_changed = was.is_none_or(|was| was.on != defaults.on);
    let priority_changed = was.is_none_or(|was| was.priority != defaults.priority);
    let takes_login = match factory.logins.as_slice() {
        [] => defaults.login.is_empty() || !factory.director.eq_ignore_ascii_case(&defaults.login),
        [login] => login.eq_ignore_ascii_case(&defaults.login),
        _ => false,
    };
    let held = was.map_or_else(Follows::default, |_| factory.follows);
    Follows {
        login: held.login || (login_changed && takes_login),
        on: held.on || (on_changed && factory.enabled() == defaults.on),
        priority: held.priority || (priority_changed && factory.priority == defaults.priority),
    }
}

fn follow_equal(held: &SharedSettings, next: &mut SharedSettings, at: Stamp) -> bool {
    let Some(defaults) = defaults_of(next).cloned() else {
        return false;
    };
    if defaults_of(held) == Some(&defaults) {
        return false;
    }
    let mut any = false;
    for project in next.projects.clone() {
        let factory = next
            .project_factory
            .get(&project.id)
            .cloned()
            .unwrap_or_default();
        let follows = follows_next(defaults_of(held), &defaults, &factory);
        if follows == factory.follows {
            continue;
        }
        any = true;
        put_factory(next, project.id, ProjectFactory { follows, ..factory }, at);
    }
    any
}

fn follow_new(held: &SharedSettings, next: &mut SharedSettings, edit: &Edit, at: Stamp) -> bool {
    let Edit::SetProject { project } = edit else {
        return false;
    };
    if held.project(project.id).is_some() || next.project_factory.contains_key(&project.id) {
        return false;
    }
    let Some(defaults) = defaults_of(next).cloned() else {
        return false;
    };
    let fresh = ProjectFactory {
        follows: Follows::ALL,
        ..ProjectFactory::default()
    };
    let factory = take_defaults(Some(&project.repo), &fresh, &defaults);
    put_factory(next, project.id, factory, at);
    true
}

fn forget_dismissed(
    held: &SharedSettings,
    next: &mut SharedSettings,
    edit: &Edit,
    me: MachineId,
    seq: u64,
) {
    let forgotten = match edit {
        Edit::RemoveMachine { id } => dismissed_about(next, &id.to_string()),
        Edit::RemoveProject { id } => dismissed_about(next, &id.to_string()),
        Edit::SetDismissed {
            dismissed: true, ..
        } => dismissed_beyond_kept(next),
        _ => return,
    };
    if forgotten.is_empty() {
        return;
    }
    for card in forgotten {
        let key = StampKey::Setting(SettingKey::Dismissed(card));
        put(next, &key, None, Stamp::NONE);
    }
    *next.seen_mut(Family::Dismissed) = family_seen(held, Family::Dismissed);
    next.seen_mut(Family::Dismissed).insert(me, seq);
}

fn dismissed_cards(settings: &SharedSettings) -> BTreeSet<String> {
    let stamped = settings.stamps.keys().filter_map(|key| match key {
        StampKey::Setting(SettingKey::Dismissed(card)) => Some(card.clone()),
        _ => None,
    });
    settings.dismissed.iter().cloned().chain(stamped).collect()
}

fn subject(card: &str) -> &str {
    card.split_once(':').map_or(card, |(_, subject)| subject)
}

fn dismissed_about(settings: &SharedSettings, id: &str) -> Vec<String> {
    dismissed_cards(settings)
        .into_iter()
        .filter(|card| {
            subject(card).strip_prefix(id).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with("__") || rest.starts_with('@')
            })
        })
        .collect()
}

fn dismissed_beyond_kept(settings: &SharedSettings) -> Vec<String> {
    let lasting: BTreeSet<String> = settings
        .machines
        .iter()
        .map(|machine| machine.id.to_string())
        .chain(
            settings
                .projects
                .iter()
                .map(|project| project.id.to_string()),
        )
        .collect();
    let stamp = |card: &String| {
        let key = StampKey::Setting(SettingKey::Dismissed(card.clone()));
        settings.stamps.get(&key).copied().unwrap_or(Stamp::NONE)
    };
    let mut once: Vec<String> = dismissed_cards(settings)
        .into_iter()
        .filter(|card| !lasting.contains(subject(card)))
        .collect();
    once.sort_by_cached_key(|card| std::cmp::Reverse(stamp(card)));
    once.split_off(once.len().min(DISMISSED_KEPT))
}

fn queue_choice(held: &SharedSettings, edit: &Edit) -> Option<(ProjectId, ProjectQueue)> {
    let Edit::SetProjectFactory {
        project,
        factory,
        fields,
        ..
    } = edit
    else {
        return None;
    };
    let ours = held.project_factory.get(project);
    let ours = ours.cloned().unwrap_or_default();
    let queue = ours.queue_with(factory, fields);
    (queue != ours.queue()).then_some((*project, queue))
}

fn leaves_the_rest(held: &SharedSettings, edit: &Edit) -> bool {
    let Edit::SetProjectFactory {
        project, factory, ..
    } = edit
    else {
        return false;
    };
    let ours = held.project_factory.get(project);
    ours.is_some_and(|ours| *ours == factory.clone().with_queue(ours.queue()))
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
    with_copy_among(held, speak, copy, &BTreeMap::new()).0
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
            false,
            |theirs, ours| theirs.machines.clone_from(&ours.machines),
        ));
    }
    if speak < PROJECT_MODEL_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.model.is_empty() && factory.effort.is_empty());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            PROJECT_MODEL_SINCE,
            none_held,
            false,
            |theirs, ours| {
                theirs.model.clone_from(&ours.model);
                theirs.effort.clone_from(&ours.effort);
            },
        ));
    }
    if speak < BUILDER_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.builder.is_empty());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            BUILDER_SINCE,
            none_held,
            false,
            take_builder,
        ));
    }
    if speak < PROJECT_DEFAULTS_SINCE {
        let none_held = defaults_of(held).is_none()
            && held
                .project_factory
                .values()
                .all(|factory| !factory.follows.any());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            PROJECT_DEFAULTS_SINCE,
            none_held,
            true,
            |theirs, ours| theirs.follows = ours.follows,
        ));
        copy.own_stamps.clone_from(&held.own_stamps);
        copy.defaults_stamp = held.defaults_stamp;
        copy.defaults_origin = held.defaults_origin;
        unfollow_what_was_changed(held, &mut copy);
    }
    if speak < DIRECTOR_RESPONSES_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.director_responses.is_empty());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            DIRECTOR_RESPONSES_SINCE,
            none_held,
            false,
            |theirs, ours| theirs.director_responses = ours.director_responses,
        ));
        copy.director_stamps.clone_from(&held.director_stamps);
    }
    if speak < COUNCIL_FIRST_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| !factory.council_first);
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            COUNCIL_FIRST_SINCE,
            none_held,
            false,
            |theirs, ours| theirs.council_first = ours.council_first,
        ));
    }
    if speak < COUNCIL_MEMBERS_SINCE {
        let none_held = held
            .project_factory
            .values()
            .all(|factory| factory.council_gate.is_none());
        refused.extend(keep_in_factories(
            held,
            &mut copy,
            speaks,
            COUNCIL_MEMBERS_SINCE,
            none_held,
            false,
            |theirs, ours| theirs.council_gate = ours.council_gate,
        ));
        refused.extend(keep_council_extras(held, &mut copy, speaks));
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
    if speak < PROJECT_LOGIN_SINCE {
        keep_logins(held, &mut copy);
    }
    keep_keys(held, &mut copy);
    let mut merged = merge(held, &copy);
    if speak >= ALLOWED_MACHINES_SINCE {
        for side in [held, &copy] {
            restore_machines(&mut merged, side);
        }
    }
    if speak >= COUNCIL_MEMBERS_SINCE {
        for side in [held, &copy] {
            restore_gates(&mut merged, side);
            restore_council_extras(&mut merged, side);
        }
    }
    if speak >= COUNCIL_FIRST_SINCE {
        for side in [held, &copy] {
            restore_council_first(&mut merged, side);
        }
    }
    if !refused.is_empty() {
        number_after_a_refusal(held, copy.seq, &mut merged);
    }
    (merged, refused)
}

fn number_after_a_refusal(held: &SharedSettings, copy_seq: u64, merged: &mut SharedSettings) {
    merged.seq = held.seq;
    if merged != held {
        merged.seq = held.seq.max(copy_seq).saturating_add(1);
    }
}

struct Relayed<'a> {
    speaks: &'a BTreeMap<MachineId, u16>,
    since: u16,
    unheard_is_older: bool,
    held_seen: BTreeMap<MachineId, u64>,
    covered: bool,
}

impl<'a> Relayed<'a> {
    fn new(
        held: &SharedSettings,
        copy_seen: &BTreeMap<MachineId, u64>,
        family: Family,
        speaks: &'a BTreeMap<MachineId, u16>,
        since: u16,
        unheard_is_older: bool,
    ) -> Self {
        let mut relayed = Self {
            speaks,
            since,
            unheard_is_older,
            held_seen: family_seen(held, family),
            covered: false,
        };
        relayed.covered = copy_seen.iter().all(|(by, seq)| relayed.known(by, *seq));
        relayed
    }

    fn known(&self, by: &MachineId, seq: u64) -> bool {
        self.speaks
            .get(by)
            .map_or(self.unheard_is_older, |speak| *speak < self.since)
            || self.held_seen.get(by).is_some_and(|held| *held >= seq)
    }

    fn taken(&self, at: Stamp, held_at: Stamp) -> bool {
        at <= held_at || (self.covered && self.known(&at.by, at.seq))
    }
}

fn fill_council(theirs: &mut CouncilSettings, ours: &CouncilSettings) {
    KeptCouncil::EXTRAS.fill(theirs, ours);
    theirs.keep_accounts(ours);
}

fn keep_council_extras(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    speaks: &BTreeMap<MachineId, u16>,
) -> BTreeSet<SettingKey> {
    let held_at = stamp(held, &StampKey::Setting(SettingKey::Council));
    let relayed = Relayed::new(
        held,
        &family_seen(copy, Family::Council),
        Family::Council,
        speaks,
        COUNCIL_MEMBERS_SINCE,
        !held.council.has_extras(),
    );
    let copy_at = stamp(copy, &StampKey::Setting(SettingKey::Council));
    let mut taken = relayed.taken(copy_at, held_at);
    if taken {
        fill_council(&mut copy.council, &held.council);
    }
    if let Some(theirs) = copy.overwritten.get_mut(&SettingKey::Council) {
        let stamps = [copy_at, theirs.lost_stamp];
        let sides = overwritten_sides(held, &SettingKey::Council, theirs);
        for ((theirs, ours), at) in sides.into_iter().zip(stamps) {
            let Some(SettingValue::Council(theirs)) = theirs else {
                continue;
            };
            match ours {
                Some(SettingValue::Council(ours)) => fill_council(theirs, ours),
                _ if relayed.taken(at, held_at) => fill_council(theirs, &held.council),
                _ => taken = false,
            }
        }
    }
    if taken {
        return BTreeSet::new();
    }
    keep_family(held, copy, Family::Council);
    BTreeSet::from([SettingKey::Council])
}

fn restore_council_extras(merged: &mut SharedSettings, side: &SharedSettings) {
    let key = StampKey::Setting(SettingKey::Council);
    if stamp(merged, &key) != stamp(side, &key) {
        return;
    }
    let lost = KeptCouncil {
        members: merged.council.members.is_empty(),
        lenses: merged.council.lenses.is_empty(),
        gate: merged.council.gate.is_off(),
        ..KeptCouncil::default()
    };
    lost.fill(&mut merged.council, &side.council);
    merged.council.keep_accounts(&side.council);
}

fn restore_gates(merged: &mut SharedSettings, side: &SharedSettings) {
    for (project, factory) in &side.project_factory {
        let key = StampKey::Setting(SettingKey::ProjectFactory(*project));
        let same_change = stamp(merged, &key) == stamp(side, &key);
        if let Some(kept) = merged.project_factory.get_mut(project)
            && same_change
            && kept.council_gate.is_none()
        {
            kept.council_gate = factory.council_gate;
        }
    }
}

fn restore_council_first(merged: &mut SharedSettings, side: &SharedSettings) {
    for (project, factory) in &side.project_factory {
        let key = StampKey::Setting(SettingKey::ProjectFactory(*project));
        let same_change = stamp(merged, &key) == stamp(side, &key);
        if let Some(kept) = merged.project_factory.get_mut(project)
            && same_change
        {
            kept.council_first |= factory.council_first;
        }
    }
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

type OverwrittenSide<'a> = (&'a mut Option<SettingValue>, Option<&'a SettingValue>);

fn overwritten_sides<'a>(
    held: &'a SharedSettings,
    key: &SettingKey,
    theirs: &'a mut Overwritten,
) -> [OverwrittenSide<'a>; 2] {
    let ours = held
        .overwritten
        .get(key)
        .filter(|ours| ours.lost_stamp == theirs.lost_stamp);
    [
        (&mut theirs.kept, ours.and_then(|ours| ours.kept.as_ref())),
        (&mut theirs.lost, ours.and_then(|ours| ours.lost.as_ref())),
    ]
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
        for (theirs, ours) in overwritten_sides(held, key, theirs) {
            let ours = match ours {
                Some(SettingValue::Schedule(ours)) => Some(ours),
                _ => guess.as_ref(),
            };
            if let (Some(SettingValue::Schedule(theirs)), Some(ours)) = (theirs, ours) {
                keep(theirs, ours);
            }
        }
    }
}

fn keep_logins(held: &SharedSettings, copy: &mut SharedSettings) {
    for theirs in &mut copy.projects {
        if let Some(ours) = held.project(theirs.id) {
            fill_login(theirs, ours);
        }
    }
    for (key, theirs) in &mut copy.overwritten {
        let SettingKey::Project(id) = key else {
            continue;
        };
        for (theirs, ours) in overwritten_sides(held, key, theirs) {
            let ours = match ours {
                Some(SettingValue::Project(ours)) => Some(ours),
                _ => held.project(*id),
            };
            if let (Some(SettingValue::Project(theirs)), Some(ours)) = (theirs, ours) {
                fill_login(theirs, ours);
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
    copy.pool_stamp = held.pool_stamp;
    keep_in_fleet(held, copy, |theirs, ours| theirs.pool = ours.pool);
}

fn keep_in_fleet(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    keep: impl Fn(&mut FactorySettings, &FactorySettings),
) {
    let Some(live) = held.factory.as_ref() else {
        return;
    };
    if let Some(theirs) = copy.factory.as_mut() {
        keep(theirs, live);
    }
    let Some(theirs) = copy.overwritten.get_mut(&SettingKey::Factory) else {
        return;
    };
    for (theirs, ours) in overwritten_sides(held, &SettingKey::Factory, theirs) {
        let ours = match ours {
            Some(SettingValue::Factory(ours)) => ours,
            _ => live,
        };
        if let Some(SettingValue::Factory(theirs)) = theirs {
            keep(theirs, ours);
        }
    }
}

fn unfollow_what_was_changed(held: &SharedSettings, copy: &mut SharedSettings) {
    let seen = family_seen(copy, Family::Factory);
    for (project, theirs) in &mut copy.project_factory {
        let key = StampKey::Setting(SettingKey::ProjectFactory(*project));
        let was = stamp(held, &key);
        let at = copy.stamps.get(&key).copied().unwrap_or(Stamp::NONE);
        let Some(ours) = held.project_factory.get(project) else {
            continue;
        };
        if at <= was || !covers(&seen, was) {
            continue;
        }
        let follows = still_followed(ours, theirs);
        if follows != theirs.follows {
            theirs.follows = follows;
            copy.own_stamps.insert(*project, at);
        }
    }
}

fn keep_in_factories(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    speaks: &BTreeMap<MachineId, u16>,
    since: u16,
    unheard_is_older: bool,
    fleet_defaults: bool,
    keep: impl Fn(&mut ProjectFactory, &ProjectFactory),
) -> BTreeSet<SettingKey> {
    let held_at = |key: SettingKey| stamp(held, &StampKey::Setting(key));
    let copy_seen = family_seen(copy, Family::Factory);
    let relayed = Relayed::new(
        held,
        &copy_seen,
        Family::Factory,
        speaks,
        since,
        unheard_is_older,
    );
    let taken = |key: SettingKey, at: Stamp| relayed.taken(at, held_at(key));
    let kept = |project: &ProjectId, at: Stamp| {
        taken(SettingKey::ProjectFactory(*project), at).then(|| {
            held.project_factory
                .get(project)
                .cloned()
                .unwrap_or_default()
        })
    };
    let mut refused = BTreeSet::new();
    let stamps = copy.stamps.clone();
    if fleet_defaults {
        let at = stamp(copy, &StampKey::Setting(SettingKey::Factory));
        if !taken(SettingKey::Factory, at) {
            refused.insert(SettingKey::Factory);
        }
        keep_in_fleet(held, copy, |theirs, ours| {
            theirs.project_defaults.clone_from(&ours.project_defaults);
        });
    }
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
        let stamps = [at(project), theirs.lost_stamp];
        for ((theirs, ours), stamp) in overwritten_sides(held, key, theirs).into_iter().zip(stamps)
        {
            let ours = match ours {
                Some(SettingValue::ProjectFactory(ours)) => Some(ours.clone()),
                _ => kept(project, stamp),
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
                    && !relayed.known(&stamp.by, stamp.seq)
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
        .filter(|(by, seq)| relayed.known(by, *seq))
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
            copy.defaults_stamp = held.defaults_stamp;
            copy.defaults_origin = held.defaults_origin;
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
        | SettingKey::Dismissed(_)
        | SettingKey::FleetLimits
        | SettingKey::ReviewGate
        | SettingKey::DetailedSessions
        | SettingKey::Council
        | SettingKey::Away
        | SettingKey::ProjectQueue(_) => {}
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
        if let Some(kept) = held.machine(machine.id) {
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
        Family::Dismissed => copy.dismissed.clone_from(&held.dismissed),
        Family::FleetLimits => copy.fleet_limits.clone_from(&held.fleet_limits),
        Family::ReviewGate => copy.review_gate.clone_from(&held.review_gate),
        Family::DetailedSessions => copy.detailed_sessions = held.detailed_sessions,
        Family::Queue => {
            for (project, theirs) in &mut copy.project_factory {
                let ours = held.project_factory.get(project);
                let queue = ours.map(ProjectFactory::queue).unwrap_or_default();
                *theirs = std::mem::take(theirs).with_queue(queue);
            }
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

fn defaulted(value: Option<Value>, defaults: Option<&ProjectDefaults>) -> Option<Value> {
    match (value, defaults) {
        (Some(Value::Setting(SettingValue::Factory(mut factory))), Some(defaults)) => {
            factory.project_defaults = Some(defaults.clone());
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

fn share_login(one: &mut Project, other: &mut Project) {
    fill_login(one, other);
    fill_login(other, one);
}

fn fill_login(missing: &mut Project, from: &Project) {
    if missing.login.is_none() && missing.id == from.id && missing.repo == from.repo {
        missing.login.clone_from(&from.login);
    }
}

fn later_responses_first(
    (kept, kept_at): (&mut ProjectFactory, Stamp),
    (other, other_at): (&mut ProjectFactory, Stamp),
    both_chose: bool,
) {
    if (other_at, other.director_responses) > (kept_at, kept.director_responses) {
        std::mem::swap(&mut kept.director_responses, &mut other.director_responses);
    }
    if !both_chose && other_at != kept_at {
        other.director_responses = kept.director_responses;
    }
}

fn settle_items(kept: &mut Overwritten, other: &mut Overwritten) {
    for (kept, other) in [
        (&mut kept.kept, &mut other.kept),
        (&mut kept.lost, &mut other.lost),
    ] {
        match (kept, other) {
            (Some(SettingValue::Schedule(kept)), Some(SettingValue::Schedule(other))) => {
                later_limit_first(kept, other);
            }
            (Some(SettingValue::Project(kept)), Some(SettingValue::Project(other))) => {
                share_login(kept, other);
            }
            _ => {}
        }
    }
}

pub fn merge(first: &SharedSettings, second: &SharedSettings) -> SharedSettings {
    let pool_stamp = first.pool_stamp.max(second.pool_stamp);
    let pool = if second.pool_stamp > first.pool_stamp {
        pool_of(second)
    } else {
        pool_of(first)
    };
    let (a, b) = (first, second);
    let defaults_stamp = a.defaults_stamp.max(b.defaults_stamp);
    let defaults = [a, b]
        .into_iter()
        .filter_map(|side| defaults_of(side).map(|defaults| (side, defaults)))
        .max_by_key(|(side, defaults)| {
            let text = serde_json::to_string(defaults).unwrap_or_default();
            (side.defaults_stamp, text, side.defaults_origin)
        });
    let defaults_origin = defaults.map_or(Stamp::NONE, |(side, _)| side.defaults_origin);
    let defaults = defaults.map(|(_, defaults)| defaults);
    let mut out = SharedSettings {
        pool_stamp,
        defaults_stamp,
        defaults_origin,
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
        let (sa, sb) = (stamp(a, key), stamp(b, key));
        let (mut va, mut vb) = (get(a, key), get(b, key));
        if let (
            Some(Value::Setting(SettingValue::Project(one))),
            Some(Value::Setting(SettingValue::Project(other))),
        ) = (&mut va, &mut vb)
        {
            share_login(one, other);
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
            StampKey::Setting(setting @ SettingKey::Dismissed(_)) => {
                let (seen_a, seen_b) = seen(setting);
                (
                    sa == Stamp::NONE && sb != Stamp::NONE && covers(seen_a, sb),
                    sb == Stamp::NONE && sa != Stamp::NONE && covers(seen_b, sa),
                )
            }
            _ => (false, false),
        };
        let a_holds = match (ra, rb, sa.cmp(&sb)) {
            (true, false, _) => true,
            (false, true, _) => false,
            (_, _, Ordering::Greater) => true,
            (_, _, Ordering::Less) => false,
            (_, _, Ordering::Equal) => va == vb || rank(&va) >= rank(&vb),
        };
        let (held, lost, stamp, lost_stamp) = if a_holds {
            (va, vb, sa, sb)
        } else {
            (vb, va, sb, sa)
        };
        let held = defaulted(pooled(held, pool), defaults);
        let lost_pool_stamp = if a_holds { b.pool_stamp } else { a.pool_stamp };
        let mut lost = if lost_pool_stamp == lost_stamp {
            lost
        } else {
            pooled(lost, pool)
        };
        let mut held = match (key, held, &lost) {
            (
                StampKey::Setting(SettingKey::ProjectFactory(project)),
                Some(Value::Setting(SettingValue::ProjectFactory(mut kept))),
                Some(Value::Setting(SettingValue::ProjectFactory(other))),
            ) => {
                let (kept_at, other_at) = match a_holds {
                    true => (a.own_stamps.get(project), b.own_stamps.get(project)),
                    false => (b.own_stamps.get(project), a.own_stamps.get(project)),
                };
                let order = other_at.cmp(&kept_at);
                let dropped = kept.builder.is_empty()
                    && !other.builder.is_empty()
                    && match order {
                        Ordering::Greater => stamp == lost_stamp,
                        Ordering::Equal => kept_at.is_some(),
                        Ordering::Less => false,
                    };
                if dropped {
                    take_builder(&mut kept, other);
                }
                let kept = match (order, defaults) {
                    (Ordering::Greater, _) => with_own_of(other, kept),
                    (Ordering::Equal, Some(chosen)) => with_lost_flags(kept, other, chosen),
                    _ => kept,
                };
                Some(Value::Setting(SettingValue::ProjectFactory(kept)))
            }
            (_, held, _) => held,
        };
        let (seen_a, seen_b) = seen(key.setting());
        let (seen_held, seen_lost) = if a_holds {
            (seen_a, seen_b)
        } else {
            (seen_b, seen_a)
        };
        let lost_defaults = if a_holds { b } else { a }.defaults_stamp;
        if covers(seen_held, lost_defaults) {
            lost = defaulted(lost, defaults);
        }
        if let StampKey::Setting(SettingKey::ProjectFactory(project)) = key
            && let Some(Value::Setting(SettingValue::ProjectFactory(kept))) = &mut held
            && let Some(Value::Setting(SettingValue::ProjectFactory(other))) = &mut lost
        {
            let (kept_side, other_side) = if a_holds { (a, b) } else { (b, a) };
            let both_chose = |kept_at: Stamp, other_at: Stamp| {
                !covers(seen_held, other_at) && !covers(seen_lost, kept_at)
            };
            let at = |stamps: &BTreeMap<ProjectId, Stamp>| {
                stamps.get(project).copied().unwrap_or(Stamp::NONE)
            };
            let kept_at = at(&kept_side.director_stamps);
            let other_at = at(&other_side.director_stamps);
            let apart = both_chose(kept_at, other_at);
            later_responses_first((kept, kept_at), (other, other_at), apart);
        }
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
            (Some(Value::Item(mut kept)), Some(Value::Item(other)))
                if stamp == lost_stamp && kept.lost_stamp == other.lost_stamp =>
            {
                settle_items(&mut kept, other);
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
            && ((!covers(seen_a, sb) && !covers(seen_b, sa))
                || (sa == sb && login_cleared(&held, &lost)))
        {
            let item = Overwritten {
                kept: self::setting(&held),
                lost: self::setting(&lost),
                lost_stamp,
            };
            conflicts.push((setting.clone(), item, stamp));
        }
        put(&mut out, key, held, stamp);
    }
    for (setting, item, stamp) in conflicts {
        let held_lost = out.overwritten.get(&setting).map(|i| i.lost_stamp);
        let key = StampKey::Overwritten(setting);
        let held = self::stamp(&out, &key);
        let replaces = match held_lost {
            None => true,
            Some(held_lost) => (stamp, item.lost_stamp) > (held, held_lost),
        };
        if replaces {
            put(&mut out, &key, Some(Value::Item(item)), stamp.max(held));
        }
    }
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
    for (project, at) in a.own_stamps.iter().chain(&b.own_stamps) {
        let held = out.own_stamps.entry(*project).or_insert(*at);
        *held = (*held).max(*at);
    }
    for (project, at) in a.director_stamps.iter().chain(&b.director_stamps) {
        let held = out.director_stamps.entry(*project).or_insert(*at);
        *held = (*held).max(*at);
    }
    if let Some(chosen) = defaults
        && a.defaults_origin != b.defaults_origin
    {
        for factory in out.project_factory.values_mut() {
            factory.follows = still_followed(factory, &factory.clone().followed(chosen));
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

fn same_payload(a: &SharedSettings, b: &SharedSettings) -> bool {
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
        defaults_stamp,
        defaults_origin,
        project_factory,
        own_stamps,
        director_stamps,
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
        dismissed,
        dismissed_seen: _,
        fleet_limits,
        fleet_limits_seen: _,
        detailed_sessions,
        detailed_sessions_seen: _,
        review_gate,
        review_gate_seen: _,
        council,
        council_seen: _,
        away,
        away_seen: _,
        codex_seen: _,
        queue_seen: _,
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
        && defaults_stamp == &b.defaults_stamp
        && defaults_origin == &b.defaults_origin
        && project_factory == &b.project_factory
        && own_stamps == &b.own_stamps
        && director_stamps == &b.director_stamps
        && host == &b.host
        && project_host == &b.project_host
        && schedules == &b.schedules
        && skills == &b.skills
        && lessons == &b.lessons
        && accounts == &b.accounts
        && director == &b.director
        && learnings == &b.learnings
        && paused == &b.paused
        && dismissed == &b.dismissed
        && fleet_limits == &b.fleet_limits
        && detailed_sessions == &b.detailed_sessions
        && review_gate == &b.review_gate
        && council == &b.council
        && away == &b.away
}

fn same_settings_with_seens(
    a: &SharedSettings,
    b: &SharedSettings,
    family_seens: &BTreeMap<Family, [BTreeMap<MachineId, u64>; 2]>,
    side: usize,
) -> bool {
    same_payload(a, b)
        && Family::ALL
            .into_iter()
            .all(|family| &family_seens[&family][side] == b.seen_of(family))
}

#[cfg(test)]
pub(super) fn same_settings(a: &SharedSettings, b: &SharedSettings) -> bool {
    same_payload(a, b)
        && Family::ALL
            .into_iter()
            .all(|family| a.seen_of(family) == b.seen_of(family))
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
        defaults_stamp: _,
        defaults_origin: _,
        project_factory,
        own_stamps: _,
        director_stamps: _,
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
        dismissed,
        dismissed_seen: _,
        fleet_limits,
        fleet_limits_seen: _,
        detailed_sessions,
        detailed_sessions_seen: _,
        review_gate,
        review_gate_seen: _,
        council,
        council_seen: _,
        away,
        away_seen: _,
        codex_seen: _,
        queue_seen: _,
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
    plain.extend(
        project_factory
            .iter()
            .filter(|(_, factory)| factory.queue() != ProjectQueue::default())
            .map(|(id, _)| SettingKey::ProjectQueue(*id)),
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
    if fleet_limits.is_some() {
        plain.push(SettingKey::FleetLimits);
    }
    if *detailed_sessions {
        plain.push(SettingKey::DetailedSessions);
    }
    if !review_gate.is_default() {
        plain.push(SettingKey::ReviewGate);
    }
    for (project, held) in learnings {
        plain.extend(held.keys().map(|n| SettingKey::Learning(*project, *n)));
    }
    plain.extend(paused.iter().map(|id| SettingKey::Paused(*id)));
    plain.extend(dismissed.iter().cloned().map(SettingKey::Dismissed));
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
        SettingKey::Machine(id) => settings.machine(*id).cloned().map(SettingValue::Machine),
        SettingKey::Priority => (!settings.priority.is_empty())
            .then(|| SettingValue::Priority(settings.priority.clone())),
        SettingKey::Project(id) => settings.project(*id).cloned().map(SettingValue::Project),
        SettingKey::Limits(id) => settings.limits.get(id).cloned().map(SettingValue::Limits),
        SettingKey::Factory => settings.factory.clone().map(SettingValue::Factory),
        SettingKey::ProjectFactory(id) => settings
            .project_factory
            .get(id)
            .cloned()
            .map(|factory| factory.with_queue(ProjectQueue::default()))
            .map(SettingValue::ProjectFactory),
        SettingKey::ProjectQueue(id) => settings
            .project_factory
            .get(id)
            .map(|factory| SettingValue::ProjectQueue(factory.queue())),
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
        SettingKey::FleetLimits => settings.fleet_limits.clone().map(SettingValue::Limits),
        SettingKey::DetailedSessions => settings
            .detailed_sessions
            .then_some(SettingValue::DetailedSessions),
        SettingKey::ReviewGate => (!settings.review_gate.is_default())
            .then(|| SettingValue::ReviewGate(settings.review_gate.clone())),
        SettingKey::Learning(project, n) => settings
            .learnings
            .get(project)
            .and_then(|held| held.get(n))
            .cloned()
            .map(SettingValue::Learning),
        SettingKey::Paused(id) => settings.paused.contains(id).then_some(SettingValue::Paused),
        SettingKey::Dismissed(card) => settings
            .dismissed
            .contains(card)
            .then_some(SettingValue::Dismissed),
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
                let queue = settings.project_factory.get(id).map(ProjectFactory::queue);
                settings
                    .project_factory
                    .insert(*id, factory.with_queue(queue.unwrap_or_default()));
            }
            _ => {
                settings.project_factory.remove(id);
            }
        },
        StampKey::Setting(SettingKey::ProjectQueue(id)) => {
            let queue = match value {
                Some(Value::Setting(SettingValue::ProjectQueue(queue))) => queue,
                _ => ProjectQueue::default(),
            };
            if let Some(factory) = settings.project_factory.get_mut(id) {
                *factory = std::mem::take(factory).with_queue(queue);
            }
        }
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
        StampKey::Setting(SettingKey::Dismissed(card)) => match value {
            Some(Value::Setting(SettingValue::Dismissed)) => {
                settings.dismissed.insert(card.clone());
            }
            _ => {
                settings.dismissed.remove(card);
            }
        },
        StampKey::Setting(SettingKey::Director) => {
            settings.director = match value {
                Some(Value::Setting(SettingValue::Director(director))) => director,
                _ => DirectorSettings::default(),
            };
        }
        StampKey::Setting(SettingKey::FleetLimits) => {
            settings.fleet_limits = match value {
                Some(Value::Setting(SettingValue::Limits(limits))) => Some(limits),
                _ => None,
            };
        }
        StampKey::Setting(SettingKey::DetailedSessions) => {
            settings.detailed_sessions =
                matches!(value, Some(Value::Setting(SettingValue::DetailedSessions)));
        }
        StampKey::Setting(SettingKey::Away) => {
            settings.away = match value {
                Some(Value::Setting(SettingValue::Away(away))) => Some(away),
                _ => None,
            };
        }
        StampKey::Setting(SettingKey::ReviewGate) => {
            settings.review_gate = match value {
                Some(Value::Setting(SettingValue::ReviewGate(review_gate))) => review_gate,
                _ => ReviewGateSettings::default(),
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

#[cfg(test)]
mod settings_comparison_tests {
    use super::*;
    use foundry_proto::factory::{
        FactorySettings, HostKind, HostOptions, HostSettings, ProjectHost, VimsOptions,
        VimsSettings,
    };
    use foundry_proto::ids::SessionId;
    use foundry_proto::settings::{
        AwaySettings, CouncilLens, Hour, Learning, LensSeat, Lesson, Limits, Machine, Minute,
        Project, SessionDefaults, Skill, When,
    };
    use foundry_proto::units::{Bytes, EpochMs};

    type Change = fn(&mut SharedSettings);

    const PAYLOAD_CHANGES: [(&str, Change); 30] = [
        ("machines", |s| {
            s.machines.push(Machine {
                id: MachineId::random(),
                name: "a".into(),
                address: "100.64.0.1:7000".into(),
                key: Default::default(),
            })
        }),
        ("priority", |s| s.priority.push(MachineId::random())),
        ("projects", |s| {
            s.projects.push(Project {
                id: ProjectId::random(),
                name: "a".into(),
                repo: "o/a".into(),
                login: None,
            })
        }),
        ("limits", |s| {
            let limits = Limits {
                max_sessions: 1,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(1),
            };
            s.limits.insert(MachineId::random(), limits);
        }),
        ("stamps", |s| {
            let key = StampKey::Setting(SettingKey::Priority);
            s.stamps.insert(key, stamped(1));
        }),
        ("seen", |s| {
            s.seen.insert(MachineId::random(), 1);
        }),
        ("overwritten", |s| {
            let overwritten = Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp::NONE,
            };
            s.overwritten.insert(SettingKey::Priority, overwritten);
        }),
        ("numbered", |s| {
            s.numbered.insert(EditId::random(), stamped(1));
        }),
        ("factory", |s| s.factory = Some(FactorySettings::default())),
        ("pool_stamp", |s| s.pool_stamp = stamped(1)),
        ("defaults_stamp", |s| s.defaults_stamp = stamped(1)),
        ("defaults_origin", |s| s.defaults_origin = stamped(1)),
        ("own_stamps", |s| {
            s.own_stamps.insert(ProjectId::random(), stamped(1));
        }),
        ("director_stamps", |s| {
            s.director_stamps.insert(ProjectId::random(), stamped(1));
        }),
        ("project_factory", |s| {
            s.project_factory
                .insert(ProjectId::random(), ProjectFactory::default());
        }),
        ("host", |s| {
            let host = HostSettings::Vims(VimsSettings::default());
            s.host.insert(HostKind::Vims, host);
        }),
        ("project_host", |s| {
            let host = ProjectHost {
                on: true,
                paused: false,
                login: "a".into(),
                options: HostOptions::Vims(VimsOptions::default()),
            };
            s.project_host.insert(ProjectId::random(), host);
        }),
        ("schedules", |s| {
            let schedule = Schedule {
                id: ScheduleId::random(),
                project: ProjectId::random(),
                base: None,
                name: "a".into(),
                model: "opus".into(),
                prompt: "a".into(),
                when: When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                zone: "UTC".into(),
                paused: false,
                armed: EpochMs(1),
                fired: None,
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: Stamp::NONE,
            };
            s.schedules.insert(schedule.id, schedule);
        }),
        ("skills", |s| {
            let skill = Skill {
                id: SkillId::random(),
                name: "a".into(),
                description: "a".into(),
                digest: "a".into(),
                size: 1,
                files: 1,
            };
            s.skills.insert(skill.id, skill);
        }),
        ("lessons", |s| {
            let lesson = Lesson {
                id: LessonId([1; 16]),
                skill: "a".into(),
                text: "a".into(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported: false,
            };
            s.lessons.insert(lesson.id, lesson);
        }),
        ("accounts", |s| {
            s.accounts.defaults = Some(SessionDefaults {
                provider: "claude".into(),
                model: "opus".into(),
                effort: "high".into(),
            })
        }),
        ("director", |s| s.director.paused = !s.director.paused),
        ("learnings", |s| {
            let learning = Learning { text: "a".into() };
            s.learnings
                .insert(ProjectId::random(), BTreeMap::from([(1, learning)]));
        }),
        ("paused", |s| {
            s.paused.insert(MachineId::random());
        }),
        ("dismissed", |s| {
            s.dismissed.insert("workspace_idle:a".into());
        }),
        ("fleet_limits", |s| s.fleet_limits = Some(Limits::NONE)),
        ("detailed_sessions", |s| s.detailed_sessions = true),
        ("review_gate", |s| s.review_gate.built_in = true),
        ("council", |s| {
            s.council = CouncilSettings::of(vec![LensSeat {
                lens: CouncilLens::Intent,
                seat: Default::default(),
            }])
        }),
        ("away", |s| {
            s.away = Some(AwaySettings {
                digest_at: "07:30".into(),
                zone: "UTC".into(),
                notify: BTreeSet::new(),
            })
        }),
    ];

    fn stamped(seq: u64) -> Stamp {
        let by = MachineId::random();
        Stamp { seq, by }
    }

    fn effective(
        first: &SharedSettings,
        second: &SharedSettings,
    ) -> BTreeMap<Family, [BTreeMap<MachineId, u64>; 2]> {
        Family::ALL
            .into_iter()
            .map(|family| {
                let seens = [family_seen(first, family), family_seen(second, family)];
                (family, seens)
            })
            .collect()
    }

    fn with_histories() -> SharedSettings {
        let mut settings = SharedSettings::default();
        for (seq, family) in (1..).zip(Family::ALL) {
            settings.seen_mut(family).insert(MachineId::random(), seq);
        }
        settings
    }

    fn setting_of(family: Family) -> SettingKey {
        match family {
            Family::Factory => SettingKey::Factory,
            Family::Host => SettingKey::Host(HostKind::Vims),
            Family::Schedule => SettingKey::Schedule(ScheduleId::random()),
            Family::Skill => SettingKey::Skill(SkillId::random()),
            Family::Lesson => SettingKey::Lesson(LessonId([1; 16])),
            Family::Account => SettingKey::AccountDefaults,
            Family::Director => SettingKey::Director,
            Family::Learning => SettingKey::Learning(ProjectId::random(), 1),
            Family::Pause => SettingKey::Paused(MachineId::random()),
            Family::Council => SettingKey::Council,
            Family::Away => SettingKey::Away,
            Family::Codex => SettingKey::AccountOrder(Provider::Codex),
            Family::Queue => SettingKey::ProjectQueue(ProjectId::random()),
            Family::Dismissed => SettingKey::Dismissed("workspace_idle:a".into()),
            Family::FleetLimits => SettingKey::FleetLimits,
            Family::DetailedSessions => SettingKey::DetailedSessions,
            Family::ReviewGate => SettingKey::ReviewGate,
        }
    }

    fn inferring(family: Family, stamp: Stamp) -> SharedSettings {
        let mut settings = SharedSettings {
            seq: stamp.seq,
            ..SharedSettings::default()
        };
        settings
            .stamps
            .insert(StampKey::Setting(setting_of(family)), stamp);
        settings
    }

    #[test]
    fn a_difference_in_any_payload_field_is_seen_when_the_histories_are_identical() {
        let held = with_histories();
        for (field, change) in PAYLOAD_CHANGES {
            let mut other = held.clone();
            change(&mut other);
            let seens = Family::ALL
                .into_iter()
                .map(|family| (family, [(); 2].map(|()| held.seen_of(family).clone())))
                .collect();
            for (a, b) in [(&held, &other), (&other, &held)] {
                assert!(!same_payload(a, b), "{field}");
                assert!(!same_settings(a, b), "{field}");
                assert!(!same_settings_with_seens(a, b, &seens, 0), "{field}");
                assert!(!same_settings_with_seens(a, b, &seens, 1), "{field}");
            }
        }
    }

    #[test]
    fn a_difference_in_seq_alone_is_the_same_settings() {
        let mut held = with_histories();
        for (_, change) in PAYLOAD_CHANGES {
            change(&mut held);
        }
        for family in Family::ALL {
            *held.seen_mut(family) = family_seen(&held, family);
        }
        let mut later = held.clone();
        later.seq += 1;
        let seens = effective(&held, &later);
        assert!(same_payload(&held, &later));
        assert!(same_settings(&held, &later));
        assert!(same_settings_with_seens(&held, &later, &seens, 0));
        assert!(same_settings_with_seens(&later, &held, &seens, 1));
    }

    #[test]
    fn each_family_history_is_compared_apart_from_the_payload() {
        let held = with_histories();
        for family in Family::ALL {
            let mut other = held.clone();
            other.seen_mut(family).insert(MachineId::random(), 1);
            let seens = effective(&held, &other);
            assert!(same_payload(&held, &other), "{family:?}");
            assert!(!same_settings(&held, &other), "{family:?}");
            assert!(!same_settings(&other, &held), "{family:?}");
            assert!(
                !same_settings_with_seens(&held, &other, &seens, 0),
                "{family:?}"
            );
            assert!(
                !same_settings_with_seens(&other, &held, &seens, 1),
                "{family:?}"
            );
        }
    }

    #[test]
    fn the_supplied_side_is_compared_by_its_inferred_history_not_its_raw_one() {
        for family in Family::ALL {
            let raw = inferring(family, stamped(3));
            let mut settled = raw.clone();
            *settled.seen_mut(family) = family_seen(&raw, family);
            let empty = SharedSettings::default();
            assert!(!same_settings(&raw, &settled), "{family:?}");
            for (seens, side) in [(effective(&raw, &empty), 0), (effective(&empty, &raw), 1)] {
                assert!(
                    same_settings_with_seens(&raw, &settled, &seens, side),
                    "{family:?} on side {side}"
                );
                assert!(
                    !same_settings_with_seens(&raw, &raw, &seens, side),
                    "{family:?} on side {side}"
                );
                assert!(
                    !same_settings_with_seens(&raw, &settled, &seens, 1 - side),
                    "{family:?} on side {side}"
                );
            }
        }
    }

    #[test]
    fn a_merge_keeps_the_top_seq_when_its_copy_infers_the_merged_history() {
        for family in Family::ALL {
            let top = inferring(family, stamped(3));
            let behind = SharedSettings::default();
            for merged in [merge(&top, &behind), merge(&behind, &top)] {
                assert_eq!(merged.seq, 3, "{family:?}");
                assert_eq!(merged.seen_of(family), &family_seen(&top, family));
            }
        }
    }

    #[test]
    fn a_merge_advances_when_the_other_copy_adds_to_the_inferred_history() {
        for family in Family::ALL {
            let top = inferring(family, stamped(3));
            let mut other = SharedSettings::default();
            other.seen_mut(family).insert(MachineId::random(), 2);
            for merged in [merge(&top, &other), merge(&other, &top)] {
                assert_eq!(merged.seq, 4, "{family:?}");
                assert_eq!(merged.seen_of(family).len(), 2, "{family:?}");
            }
        }
    }

    #[test]
    fn a_factory_history_inferred_from_the_ordinary_one_keeps_the_top_seq() {
        let mut top = inferring(Family::Factory, stamped(3));
        top.seen.insert(MachineId::random(), 2);
        let behind = SharedSettings::default();
        for merged in [merge(&top, &behind), merge(&behind, &top)] {
            assert_eq!(merged.seq, 3);
            assert_eq!(merged.factory_seen.len(), 2);
        }
    }

    #[test]
    fn raw_and_effective_comparisons_agree_when_the_inferred_history_is_the_raw_one() {
        let mut held = with_histories();
        for family in Family::ALL {
            let stamp = stamped(3);
            held.stamps
                .insert(StampKey::Setting(setting_of(family)), stamp);
            held.seen_mut(family).insert(stamp.by, stamp.seq);
        }
        let mut others = vec![held.clone()];
        for (_, change) in PAYLOAD_CHANGES {
            let mut other = held.clone();
            change(&mut other);
            others.push(other);
        }
        for family in Family::ALL {
            let mut other = held.clone();
            other.seen_mut(family).insert(MachineId::random(), 1);
            others.push(other);
        }
        for (at, other) in others.iter().enumerate() {
            let seens = effective(&held, other);
            for family in Family::ALL {
                assert_eq!(&seens[&family][0], held.seen_of(family));
                assert_eq!(&seens[&family][1], other.seen_of(family));
            }
            let raw = same_settings(&held, other);
            assert_eq!(raw, at == 0);
            assert_eq!(raw, same_settings_with_seens(&held, other, &seens, 0));
            assert_eq!(raw, same_settings_with_seens(other, &held, &seens, 1));
        }
    }
}
