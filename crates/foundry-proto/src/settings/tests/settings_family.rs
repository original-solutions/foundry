use std::collections::BTreeSet;

use super::*;
use crate::messages::{
    ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, AWAY_SINCE, COUNCIL_SETTINGS_SINCE,
    DETAILED_SESSIONS_SINCE, DIRECTOR_SETTINGS_SINCE, DISMISSED_SINCE, FLEET_LIMITS_SINCE,
    LEARNINGS_SINCE, LESSONS_SINCE, MACHINE_PAUSE_SINCE, MIN_PROTOCOL, PROTOCOL,
    QUEUE_RECORD_SINCE, REVIEW_PERSONAS_SINCE,
};

fn variant(key: &SettingKey) -> (&'static str, Option<Family>) {
    match key {
        SettingKey::Machine(_) => ("machine", None),
        SettingKey::Priority => ("priority", None),
        SettingKey::Project(_) => ("project", None),
        SettingKey::Limits(_) => ("limits", None),
        SettingKey::Factory => ("factory", Some(Family::Factory)),
        SettingKey::ProjectFactory(_) => ("project_factory", Some(Family::Factory)),
        SettingKey::Host(_) => ("host", Some(Family::Host)),
        SettingKey::ProjectHost(_) => ("project_host", Some(Family::Host)),
        SettingKey::Schedule(_) => ("schedule", Some(Family::Schedule)),
        SettingKey::Skill(_) => ("skill", Some(Family::Skill)),
        SettingKey::Lesson(_) => ("lesson", Some(Family::Lesson)),
        SettingKey::AccountOrder(Provider::Codex) => ("codex_order", Some(Family::Codex)),
        SettingKey::AccountOrder(_) => ("account_order", Some(Family::Account)),
        SettingKey::AccountDisabled(Provider::Codex) => ("codex_disabled", Some(Family::Codex)),
        SettingKey::AccountDisabled(_) => ("account_disabled", Some(Family::Account)),
        SettingKey::AccountRemoved(Provider::Codex) => ("codex_removed", Some(Family::Codex)),
        SettingKey::AccountRemoved(_) => ("account_removed", Some(Family::Account)),
        SettingKey::AccountDefaults => ("account_defaults", Some(Family::Account)),
        SettingKey::Director => ("director", Some(Family::Director)),
        SettingKey::Learning(..) => ("learning", Some(Family::Learning)),
        SettingKey::Paused(_) => ("paused", Some(Family::Pause)),
        SettingKey::Council => ("council", Some(Family::Council)),
        SettingKey::Away => ("away", Some(Family::Away)),
        SettingKey::ProjectQueue(_) => ("project_queue", Some(Family::Queue)),
        SettingKey::Dismissed(_) => ("dismissed", Some(Family::Dismissed)),
        SettingKey::FleetLimits => ("fleet_limits", Some(Family::FleetLimits)),
        SettingKey::ReviewGate => ("review_gate", Some(Family::ReviewGate)),
        SettingKey::DetailedSessions => ("detailed_sessions", Some(Family::DetailedSessions)),
    }
}

const VARIANTS: usize = 28;

fn account_values(held: &ProviderAccounts) -> usize {
    usize::from(!held.order.is_empty())
        + usize::from(!held.disabled.is_empty())
        + usize::from(!held.removed.is_empty())
}

fn held(settings: &SharedSettings, family: Family) -> (usize, BTreeMap<MachineId, u64>) {
    let (values, seen) = match family {
        Family::Factory => (
            usize::from(settings.factory.is_some()) + settings.project_factory.len(),
            &settings.factory_seen,
        ),
        Family::Host => (
            settings.host.len() + settings.project_host.len(),
            &settings.host_seen,
        ),
        Family::Schedule => (settings.schedules.len(), &settings.schedule_seen),
        Family::Skill => (settings.skills.len(), &settings.skill_seen),
        Family::Lesson => (settings.lessons.len(), &settings.lesson_seen),
        Family::Account => (
            settings
                .accounts
                .providers
                .iter()
                .filter(|(provider, _)| **provider != Provider::Codex)
                .map(|(_, held)| account_values(held))
                .sum::<usize>()
                + usize::from(settings.accounts.defaults.is_some()),
            &settings.account_seen,
        ),
        Family::Director => (
            usize::from(!settings.director.is_default()),
            &settings.director_seen,
        ),
        Family::Learning => (
            settings.learnings.values().map(BTreeMap::len).sum(),
            &settings.learning_seen,
        ),
        Family::Pause => (settings.paused.len(), &settings.pause_seen),
        Family::Council => (
            usize::from(!settings.council.is_default()),
            &settings.council_seen,
        ),
        Family::Away => (usize::from(settings.away.is_some()), &settings.away_seen),
        Family::Codex => (
            settings
                .accounts
                .providers
                .get(&Provider::Codex)
                .map_or(0, account_values),
            &settings.codex_seen,
        ),
        Family::Queue => (
            settings
                .project_factory
                .values()
                .filter(|factory| factory.queue() != ProjectQueue::default())
                .count(),
            &settings.queue_seen,
        ),
        Family::Dismissed => (settings.dismissed.len(), &settings.dismissed_seen),
        Family::FleetLimits => (
            usize::from(settings.fleet_limits.is_some()),
            &settings.fleet_limits_seen,
        ),
        Family::ReviewGate => (
            usize::from(!settings.review_gate.is_default()),
            &settings.review_gate_seen,
        ),
        Family::DetailedSessions => (
            usize::from(settings.detailed_sessions),
            &settings.detailed_sessions_seen,
        ),
    };
    (values, (**seen).clone())
}

fn every_key_and_family() -> SharedSettings {
    let mut settings = super::away::settings_with_away();
    super::account_setting::hold_codex(&mut settings);
    super::project_queue::hold_queue(&mut settings);
    super::dismissed::hold_dismissed(&mut settings);
    super::fleet_limits::hold(&mut settings);
    super::review_gate::hold(&mut settings);
    super::detailed_sessions::hold(&mut settings);
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let project = settings.projects[0].id;
    let plain = [
        SettingKey::Machine(mac),
        SettingKey::Priority,
        SettingKey::Project(project),
        SettingKey::Limits(mac),
    ];
    for (seq, key) in (70..).zip(plain) {
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq, by: vps });
        settings
            .stamps
            .insert(StampKey::Overwritten(key.clone()), Stamp { seq, by: vps });
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp { seq: 1, by: mac },
            },
        );
    }
    *settings.factory_seen = [(mac, 46), (vps, 12)].into();
    settings.seq = 73;
    settings
}

#[test]
fn the_fixture_holds_a_value_a_stamp_and_an_item_for_every_key_and_a_seen_for_every_family() {
    let settings = every_key_and_family();
    let names = |keys: Vec<&SettingKey>| -> BTreeSet<&'static str> {
        keys.into_iter().map(|key| variant(key).0).collect()
    };
    let set: Vec<&SettingKey> = settings
        .stamps
        .keys()
        .filter_map(|key| match key {
            StampKey::Setting(key) => Some(key),
            StampKey::Overwritten(_) => None,
        })
        .collect();
    let over: Vec<&SettingKey> = settings
        .stamps
        .keys()
        .filter_map(|key| match key {
            StampKey::Overwritten(key) => Some(key),
            StampKey::Setting(_) => None,
        })
        .collect();
    assert_eq!(names(set).len(), VARIANTS);
    assert_eq!(names(over).len(), VARIANTS);
    assert_eq!(names(settings.overwritten.keys().collect()).len(), VARIANTS);
    for family in Family::ALL {
        let (values, seen) = held(&settings, family);
        assert!(values > 0 && !seen.is_empty(), "{family:?}");
    }
}

#[test]
fn each_key_belongs_to_its_family_and_a_plain_key_to_none() {
    let settings = every_key_and_family();
    for key in settings.overwritten.keys() {
        let family = variant(key).1;
        assert_eq!(key.family(), family, "{key}");
        assert_eq!(key.is_plain(), family.is_none(), "{key}");
        assert_eq!(key.is_factory(), family == Some(Family::Factory), "{key}");
        assert_eq!(key.is_host(), family == Some(Family::Host), "{key}");
        assert_eq!(key.is_schedule(), family == Some(Family::Schedule), "{key}");
        assert_eq!(key.is_skill(), family == Some(Family::Skill), "{key}");
        assert_eq!(key.is_lesson(), family == Some(Family::Lesson), "{key}");
        assert_eq!(
            key.is_account(),
            matches!(family, Some(Family::Account | Family::Codex)),
            "{key}"
        );
        assert_eq!(key.is_director(), family == Some(Family::Director), "{key}");
        assert_eq!(key.is_learning(), family == Some(Family::Learning), "{key}");
        assert_eq!(key.is_pause(), family == Some(Family::Pause), "{key}");
        assert_eq!(key.is_council(), family == Some(Family::Council), "{key}");
        assert_eq!(key.is_away(), family == Some(Family::Away), "{key}");
        assert_eq!(
            key.since(),
            family.map_or(MIN_PROTOCOL, Family::since),
            "{key}"
        );
    }
}

#[test]
fn every_family_is_carried_by_today_s_protocol_and_they_rise_in_order() {
    assert_eq!(
        Family::ALL,
        [
            Family::Factory,
            Family::Host,
            Family::Schedule,
            Family::Skill,
            Family::Lesson,
            Family::Account,
            Family::Director,
            Family::Learning,
            Family::Pause,
            Family::Council,
            Family::Away,
            Family::Codex,
            Family::Queue,
            Family::Dismissed,
            Family::FleetLimits,
            Family::ReviewGate,
            Family::DetailedSessions,
        ]
    );
    assert_eq!(
        Family::ALL.map(Family::since),
        [
            MIN_PROTOCOL,
            MIN_PROTOCOL,
            MIN_PROTOCOL,
            MIN_PROTOCOL,
            LESSONS_SINCE,
            ACCOUNTS_SINCE,
            DIRECTOR_SETTINGS_SINCE,
            LEARNINGS_SINCE,
            MACHINE_PAUSE_SINCE,
            COUNCIL_SETTINGS_SINCE,
            AWAY_SINCE,
            AGENT_PROVIDERS_SINCE,
            QUEUE_RECORD_SINCE,
            DISMISSED_SINCE,
            FLEET_LIMITS_SINCE,
            REVIEW_PERSONAS_SINCE,
            DETAILED_SESSIONS_SINCE,
        ]
    );
    assert_eq!(
        Family::ALL.map(Family::name),
        [
            "factory",
            "host",
            "schedule",
            "skill",
            "lesson",
            "account",
            "director",
            "learning",
            "machine pause",
            "council",
            "away",
            "Codex account",
            "merge queue",
            "dismissed card",
            "fleet limit",
            "review gate",
            "detailed sessions"
        ]
    );
    for family in Family::ALL {
        assert!(family.since() <= PROTOCOL, "{family:?}");
        assert!(family.since() >= MIN_PROTOCOL, "{family:?}");
    }
    for pair in Family::ALL.windows(2) {
        assert!(pair[0].since() <= pair[1].since(), "{pair:?}");
    }
}

#[test]
fn a_copy_for_each_protocol_holds_only_the_keys_and_families_it_carries() {
    let settings = every_key_and_family();
    for protocol in MIN_PROTOCOL..=PROTOCOL {
        let copy = settings.for_protocol(protocol);
        let carried = |key: &SettingKey| key.since() <= protocol;
        let stamps: BTreeSet<&StampKey> = settings
            .stamps
            .keys()
            .filter(|key| carried(key.setting()))
            .collect();
        assert_eq!(
            copy.stamps.keys().collect::<BTreeSet<_>>(),
            stamps,
            "protocol {protocol}"
        );
        let items: BTreeSet<&SettingKey> = settings
            .overwritten
            .keys()
            .filter(|key| carried(key))
            .collect();
        assert_eq!(
            copy.overwritten.keys().collect::<BTreeSet<_>>(),
            items,
            "protocol {protocol}"
        );
        for family in Family::ALL {
            if family.since() > protocol {
                assert_eq!(
                    held(&copy, family),
                    (0, BTreeMap::new()),
                    "protocol {protocol}, {family:?}"
                );
            } else {
                assert_eq!(
                    held(&copy, family),
                    held(&settings, family),
                    "protocol {protocol}, {family:?}"
                );
            }
        }
        assert_eq!(copy.seen, settings.seen, "protocol {protocol}");
        assert_eq!(copy.machines, settings.machines, "protocol {protocol}");
    }
}

#[test]
fn clearing_a_family_empties_its_fields_and_its_seen_and_nothing_else() {
    let settings = every_key_and_family();
    for family in Family::ALL {
        let mut copy = settings.clone();
        copy.clear_family(family);
        assert_eq!(held(&copy, family), (0, BTreeMap::new()), "{family:?}");
        let inside = |other| (family, other) == (Family::Factory, Family::Queue);
        for other in Family::ALL.into_iter().filter(|other| *other != family) {
            let before = held(&settings, other);
            let after = held(&copy, other);
            if inside(other) {
                assert_eq!(after, (0, before.1), "{family:?}");
            } else {
                assert_eq!(after, before, "{family:?}");
            }
        }
        assert_eq!(copy.stamps, settings.stamps, "{family:?}");
        assert_eq!(copy.overwritten, settings.overwritten, "{family:?}");
        assert_eq!(copy.seen, settings.seen, "{family:?}");
    }
}

#[test]
fn a_family_s_seen_is_read_and_written_through_seen_of_and_seen_mut() {
    let mut settings = every_key_and_family();
    let mac = settings.machines[0].id;
    for (seq, family) in (100..).zip(Family::ALL) {
        assert_eq!(*settings.seen_of(family), held(&settings, family).1);
        settings.seen_mut(family).insert(mac, seq);
        assert_eq!(held(&settings, family).1.get(&mac), Some(&seq));
    }
    assert_eq!(settings.factory_seen.get(&mac), Some(&100));
    assert_eq!(settings.lesson_seen.get(&mac), Some(&104));
    assert_eq!(settings.account_seen.get(&mac), Some(&105));
    assert_eq!(settings.director_seen.get(&mac), Some(&106));
    assert_eq!(settings.learning_seen.get(&mac), Some(&107));
    assert_eq!(settings.council_seen.get(&mac), Some(&109));
    assert_eq!(settings.codex_seen.get(&mac), Some(&111));
}
