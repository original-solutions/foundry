use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::ids::{LessonId, MachineId, ScheduleId, SkillId};
use foundry_proto::messages::{
    ANSWERS_SINCE, FACTORY_SINCE, HOSTS_SINCE, LESSONS_SINCE, SCHEDULES_SINCE, SKILLS_SINCE,
};
use foundry_proto::settings::{
    Edit, EditId, EditValue, Overwritten, Schedule, SettingKey, SettingValue, SharedSettings,
    Stamp, StampKey,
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
        EditValue::Sets(value) => Some(Value::Setting(value)),
        EditValue::Removes => None,
    };
    put(&mut next, &key, value, Stamp { seq, by: me });
    next.seen.insert(me, seq);
    if key.setting().is_factory() {
        *next.factory_seen = factory_seen(held);
        next.factory_seen.insert(me, seq);
    }
    if key.setting().is_host() {
        *next.host_seen = host_seen(held);
        next.host_seen.insert(me, seq);
    }
    if key.setting().is_schedule() {
        *next.schedule_seen = schedule_seen(held);
        next.schedule_seen.insert(me, seq);
    }
    if key.setting().is_skill() {
        *next.skill_seen = skill_seen(held);
        next.skill_seen.insert(me, seq);
    }
    if key.setting().is_lesson() {
        *next.lesson_seen = lesson_seen(held);
        next.lesson_seen.insert(me, seq);
    }
    next.seq = seq;
    next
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

pub(super) fn with_copy(
    held: &SharedSettings,
    speak: u16,
    mut copy: SharedSettings,
) -> SharedSettings {
    if speak < ANSWERS_SINCE {
        copy.numbered = held.numbered.clone();
    }
    if speak < FACTORY_SINCE {
        keep_factory(held, &mut copy);
    }
    if speak < HOSTS_SINCE {
        keep_hosts(held, &mut copy);
    }
    if speak < SCHEDULES_SINCE {
        keep_schedules(held, &mut copy);
    }
    if speak < SKILLS_SINCE {
        keep_skills(held, &mut copy);
    }
    if speak < LESSONS_SINCE {
        keep_lessons(held, &mut copy);
    }
    keep_keys(held, &mut copy);
    merge(held, &copy)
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

pub fn keep_factory(held: &SharedSettings, copy: &mut SharedSettings) {
    copy.factory.clone_from(&held.factory);
    *copy.factory_seen = factory_seen(held);
    copy.project_factory.clone_from(&held.project_factory);
    keep_stamps_and_items(held, copy, SettingKey::is_factory);
}

pub fn keep_hosts(held: &SharedSettings, copy: &mut SharedSettings) {
    copy.host.clone_from(&held.host);
    *copy.host_seen = host_seen(held);
    copy.project_host.clone_from(&held.project_host);
    keep_stamps_and_items(held, copy, SettingKey::is_host);
}

pub fn keep_schedules(held: &SharedSettings, copy: &mut SharedSettings) {
    copy.schedules.clone_from(&held.schedules);
    *copy.schedule_seen = schedule_seen(held);
    keep_stamps_and_items(held, copy, SettingKey::is_schedule);
}

pub fn keep_skills(held: &SharedSettings, copy: &mut SharedSettings) {
    copy.skills.clone_from(&held.skills);
    *copy.skill_seen = skill_seen(held);
    keep_stamps_and_items(held, copy, SettingKey::is_skill);
}

pub fn keep_lessons(held: &SharedSettings, copy: &mut SharedSettings) {
    copy.lessons.clone_from(&held.lessons);
    *copy.lesson_seen = lesson_seen(held);
    keep_stamps_and_items(held, copy, SettingKey::is_lesson);
}

fn keep_stamps_and_items(
    held: &SharedSettings,
    copy: &mut SharedSettings,
    family: fn(&SettingKey) -> bool,
) {
    copy.stamps.retain(|key, _| !family(key.setting()));
    copy.stamps.extend(
        held.stamps
            .iter()
            .filter(|(key, _)| family(key.setting()))
            .map(|(key, stamp)| (key.clone(), *stamp)),
    );
    copy.overwritten.retain(|key, _| !family(key));
    copy.overwritten.extend(
        held.overwritten
            .iter()
            .filter(|(key, _)| family(key))
            .map(|(key, item)| (key.clone(), item.clone())),
    );
}

pub fn merge(a: &SharedSettings, b: &SharedSettings) -> SharedSettings {
    let mut out = SharedSettings::default();
    let mut conflicts = Vec::new();
    let (factory_a, factory_b) = (factory_seen(a), factory_seen(b));
    let (host_a, host_b) = (host_seen(a), host_seen(b));
    let (schedule_a, schedule_b) = (schedule_seen(a), schedule_seen(b));
    let (skill_a, skill_b) = (skill_seen(a), skill_seen(b));
    let (lesson_a, lesson_b) = (lesson_seen(a), lesson_seen(b));
    let seen = |setting: &SettingKey| {
        if setting.is_lesson() {
            (&lesson_a, &lesson_b)
        } else if setting.is_skill() {
            (&skill_a, &skill_b)
        } else if setting.is_schedule() {
            (&schedule_a, &schedule_b)
        } else if setting.is_factory() {
            (&factory_a, &factory_b)
        } else if setting.is_host() {
            (&host_a, &host_b)
        } else {
            (&a.seen, &b.seen)
        }
    };
    for key in keys(a).union(&keys(b)) {
        let (sa, sb) = (stamp(a, key), stamp(b, key));
        let (va, vb) = (get(a, key), get(b, key));
        let (ra, rb) = match key {
            StampKey::Setting(SettingKey::Machine(id)) => (
                crate::join::is_removed(a, *id),
                crate::join::is_removed(b, *id),
            ),
            StampKey::Setting(SettingKey::Schedule(id)) => {
                (schedule_removed(a, *id), schedule_removed(b, *id))
            }
            StampKey::Setting(SettingKey::Skill(id)) => {
                (skill_removed(a, *id), skill_removed(b, *id))
            }
            StampKey::Setting(SettingKey::Lesson(id)) => {
                (lesson_removed(a, *id), lesson_removed(b, *id))
            }
            _ => (false, false),
        };
        let a_holds = match (ra, rb, sa.cmp(&sb)) {
            (true, false, _) => true,
            (false, true, _) => false,
            (_, _, std::cmp::Ordering::Greater) => true,
            (_, _, std::cmp::Ordering::Less) => false,
            (_, _, std::cmp::Ordering::Equal) => rank(&va) >= rank(&vb),
        };
        let (held, lost, stamp, lost_stamp) = if a_holds {
            (va, vb, sa, sb)
        } else {
            (vb, va, sb, sa)
        };
        let (held, alike) = match (held, &lost) {
            (
                Some(Value::Setting(SettingValue::Schedule(mut kept))),
                Some(Value::Setting(SettingValue::Schedule(other))),
            ) => {
                kept.fired = kept.fired.max(other.fired);
                let alike = kept
                    == Schedule {
                        fired: kept.fired,
                        armed: kept.armed,
                        ..other.clone()
                    };
                (Some(Value::Setting(SettingValue::Schedule(kept))), alike)
            }
            (
                Some(Value::Setting(SettingValue::Lesson(mut kept))),
                Some(Value::Setting(SettingValue::Lesson(other))),
            ) => {
                kept.exported |= other.exported;
                (Some(Value::Setting(SettingValue::Lesson(kept))), true)
            }
            (held, lost) => {
                let alike = held == *lost;
                (held, alike)
            }
        };
        let alike = alike || matches!(key, StampKey::Setting(setting) if setting.is_lesson());
        let (seen_a, seen_b) = seen(key.setting());
        if let StampKey::Setting(setting) = key
            && !alike
            && !covers(seen_a, sb)
            && !covers(seen_b, sa)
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
    out.numbered = a.numbered.clone();
    for (id, stamp) in &b.numbered {
        keep_higher(&mut out.numbered, *id, *stamp);
    }
    forget_old(&mut out.numbered);
    out.seen = higher_of_each(&a.seen, &b.seen);
    *out.factory_seen = higher_of_each(&factory_a, &factory_b);
    *out.host_seen = higher_of_each(&host_a, &host_b);
    *out.schedule_seen = higher_of_each(&schedule_a, &schedule_b);
    *out.skill_seen = higher_of_each(&skill_a, &skill_b);
    *out.lesson_seen = higher_of_each(&lesson_a, &lesson_b);
    let top = a.seq.max(b.seq);
    let is_top = [
        (a, &factory_a, &host_a, &schedule_a, &skill_a, &lesson_a),
        (b, &factory_b, &host_b, &schedule_b, &skill_b, &lesson_b),
    ]
    .into_iter()
    .filter(|(copy, ..)| copy.seq == top)
    .all(|(copy, factory, host, schedule, skill, lesson)| {
        let counted = SharedSettings {
            factory_seen: Box::new(factory.clone()),
            host_seen: Box::new(host.clone()),
            schedule_seen: Box::new(schedule.clone()),
            skill_seen: Box::new(skill.clone()),
            lesson_seen: Box::new(lesson.clone()),
            ..copy.clone()
        };
        same_settings(&counted, &out)
    });
    out.seq = if is_top { top } else { top.saturating_add(1) };
    out
}

pub(super) fn same_settings(a: &SharedSettings, b: &SharedSettings) -> bool {
    SharedSettings {
        seq: 0,
        ..a.clone()
    } == SharedSettings {
        seq: 0,
        ..b.clone()
    }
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

pub(super) fn factory_seen(settings: &SharedSettings) -> BTreeMap<MachineId, u64> {
    let mut stamps = settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().is_factory())
        .map(|(_, stamp)| *stamp)
        .peekable();
    let mut seen = if settings.factory_seen.is_empty() && stamps.peek().is_some() {
        settings.seen.clone()
    } else {
        (*settings.factory_seen).clone()
    };
    for stamp in stamps {
        let held = seen.entry(stamp.by).or_default();
        *held = (*held).max(stamp.seq);
    }
    seen
}

fn host_seen(settings: &SharedSettings) -> BTreeMap<MachineId, u64> {
    let mut seen = (*settings.host_seen).clone();
    for (_, stamp) in settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().is_host())
    {
        let held = seen.entry(stamp.by).or_default();
        *held = (*held).max(stamp.seq);
    }
    seen
}

fn schedule_seen(settings: &SharedSettings) -> BTreeMap<MachineId, u64> {
    let mut seen = (*settings.schedule_seen).clone();
    for (_, stamp) in settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().is_schedule())
    {
        let held = seen.entry(stamp.by).or_default();
        *held = (*held).max(stamp.seq);
    }
    seen
}

fn skill_seen(settings: &SharedSettings) -> BTreeMap<MachineId, u64> {
    let mut seen = (*settings.skill_seen).clone();
    for (_, stamp) in settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().is_skill())
    {
        let held = seen.entry(stamp.by).or_default();
        *held = (*held).max(stamp.seq);
    }
    seen
}

fn lesson_seen(settings: &SharedSettings) -> BTreeMap<MachineId, u64> {
    let mut seen = (*settings.lesson_seen).clone();
    for (_, stamp) in settings
        .stamps
        .iter()
        .filter(|(key, _)| key.setting().is_lesson())
    {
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
