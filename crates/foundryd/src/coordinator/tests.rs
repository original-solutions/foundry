use std::collections::BTreeSet;
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{
    Edit, EditId, KeptFactory, Limits, Machine, Overwritten, Project, SettingKey, SettingValue,
    SharedSettings, Stamp, StampKey,
};

use super::merge::{family_seen, seeded_defaults};
use super::*;
use crate::sync::{Conn, Dialer};
use foundry_proto::hex::Hex;
use foundry_proto::settings::Machine as SettingsMachine;
use foundry_proto::units::Bytes;
use futures::future::BoxFuture;

struct NoDial;

impl Dialer for NoDial {
    fn dial(&self, _: &SettingsMachine) -> BoxFuture<'static, std::io::Result<Conn>> {
        Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
    }
}

pub(super) fn alone() -> (tempfile::TempDir, Arc<Coordinator>) {
    let dir = tempfile::tempdir().unwrap();
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.path().join("foundry.db")).unwrap(),
    ));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    (dir, Arc::new(Coordinator::new(me, store, peers)))
}

fn id(n: u128) -> MachineId {
    MachineId(uuid::Uuid::from_u128(n))
}

fn reachable(ids: &[MachineId]) -> BTreeSet<MachineId> {
    ids.iter().copied().collect()
}

#[test]
fn the_first_reachable_machine_in_the_order_acts() {
    let (a, b, c) = (id(3), id(1), id(2));
    let order = [a, b, c];
    assert_eq!(acting(&order, &reachable(&[a, b, c])), a);
    assert_eq!(acting(&order, &reachable(&[b, c])), b);
    assert_eq!(acting(&order, &reachable(&[c])), c);
}

#[test]
fn with_no_reachable_machine_in_the_order_the_lowest_reachable_id_acts() {
    let (a, b, c) = (id(3), id(1), id(2));
    assert_eq!(acting(&[a], &reachable(&[b, c])), b);
    assert_eq!(acting(&[], &reachable(&[c, a])), c);
}

const A: u128 = 1;
const B: u128 = 2;

fn project(n: u128, name: &str) -> Project {
    Project {
        id: ProjectId(uuid::Uuid::from_u128(n)),
        name: name.into(),
        repo: format!("https://example.invalid/{name}.git"),
        login: None,
    }
}

fn limits(max_sessions: u32) -> Limits {
    Limits {
        max_sessions,
        max_load_per_core: 1.0,
        min_free_disk: Bytes(1),
    }
}

fn base() -> SharedSettings {
    let machines = [id(A), id(B)]
        .iter()
        .enumerate()
        .map(|(i, id)| Machine {
            id: *id,
            name: format!("m{i}"),
            address: format!("100.64.0.{i}"),
            key: Hex::default(),
        })
        .collect();
    SharedSettings {
        seq: 1,
        machines,
        priority: vec![id(A), id(B)],
        ..SharedSettings::default()
    }
}

fn set_project(n: u128, name: &str) -> Edit {
    Edit::SetProject {
        project: project(n, name),
    }
}

fn project_named(settings: &SharedSettings, n: u128) -> Option<String> {
    settings
        .projects
        .iter()
        .find(|p| p.id.0 == uuid::Uuid::from_u128(n))
        .map(|p| p.name.clone())
}

fn merged(a: &SharedSettings, b: &SharedSettings) -> SharedSettings {
    let ab = merge(a, b);
    let ba = merge(b, a);
    assert_eq!(ab, ba, "the merge depends on its order");
    assert_eq!(
        merge(&ab, a),
        ab,
        "merging a side in again changes the result"
    );
    assert_eq!(
        merge(&ab, b),
        ab,
        "merging a side in again changes the result"
    );
    assert_eq!(merge(&ab, &ab), ab, "a merge with itself changes it");
    ab
}

#[test]
fn a_factory_edit_is_numbered_and_held_like_any_setting() {
    use foundry_proto::factory::{FactorySettings, ProjectFactory};

    let fleet = FactorySettings {
        max_runs: 5,
        ..FactorySettings::default()
    };
    let one = ProjectFactory {
        on: true,
        logins: vec!["rawphp".into()],
        paused: false,
        ..Default::default()
    };
    let project = ProjectId(uuid::Uuid::from_u128(7));
    let held = numbered(
        &base(),
        &Edit::SetFactory {
            settings: fleet.clone(),
        },
        id(A),
    );
    let held = numbered(
        &held,
        &Edit::SetProjectFactory {
            project,
            factory: one.clone(),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(A),
    );
    assert_eq!(held.factory, Some(fleet));
    assert_eq!(held.project_factory.get(&project), Some(&one));
    assert_eq!(
        held.stamps[&StampKey::Setting(SettingKey::Factory)],
        Stamp { seq: 2, by: id(A) }
    );
    assert_eq!(
        held.stamps[&StampKey::Setting(SettingKey::ProjectFactory(project))],
        Stamp { seq: 3, by: id(A) }
    );
    assert_eq!(held.machines, base().machines);
    assert_eq!(held.priority, base().priority);
}

#[test]
fn a_factory_setting_survives_a_merge_and_a_split_over_it_is_overwritten() {
    use foundry_proto::factory::{FactorySettings, ProjectFactory};

    let project = ProjectId(uuid::Uuid::from_u128(7));
    let fleet = |max_runs| FactorySettings {
        max_runs,
        ..FactorySettings::default()
    };
    let one = ProjectFactory {
        on: true,
        logins: vec!["rawphp".into()],
        paused: false,
        ..Default::default()
    };
    let set = numbered(&base(), &Edit::SetFactory { settings: fleet(5) }, id(A));
    let set = numbered(
        &set,
        &Edit::SetProjectFactory {
            project,
            factory: one.clone(),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(A),
    );
    let kept = merged(&set, &base());
    assert_eq!(kept.factory, Some(fleet(5)));
    assert_eq!(kept.project_factory.get(&project), Some(&one));
    assert_eq!(kept.stamps, set.stamps);
    assert!(kept.overwritten.is_empty(), "{:?}", kept.overwritten);

    let a = numbered(&base(), &Edit::SetFactory { settings: fleet(4) }, id(A));
    let b = numbered(&base(), &Edit::SetFactory { settings: fleet(6) }, id(B));
    let split = merged(&a, &b);
    let item = &split.overwritten[&SettingKey::Factory];
    let kept = split.factory.clone().expect("one side holds");
    assert_eq!(item.kept, Some(SettingValue::Factory(kept.clone())));
    let lost = if kept == fleet(4) { fleet(6) } else { fleet(4) };
    assert_eq!(item.lost, Some(SettingValue::Factory(lost)));
}

fn factory_settings(max_runs: u32) -> foundry_proto::factory::FactorySettings {
    foundry_proto::factory::FactorySettings {
        max_runs,
        ..foundry_proto::factory::FactorySettings::default()
    }
}

fn set_factory(max_runs: u32) -> Edit {
    Edit::SetFactory {
        settings: factory_settings(max_runs),
    }
}

fn factory_value(max_runs: u32) -> SettingValue {
    SettingValue::Factory(factory_settings(max_runs))
}

#[test]
fn only_a_factory_edit_raises_the_factory_seen_of_the_machine_that_numbers_it() {
    let held = numbered(&base(), &set_project(7, "p"), id(A));
    assert!(held.factory_seen.is_empty(), "{:?}", held.factory_seen);
    assert_eq!(held.seen, [(id(A), 2)].into());

    let held = numbered(&held, &set_factory(5), id(B));
    assert_eq!(*held.factory_seen, [(id(B), 3)].into());
    assert_eq!(held.seen, [(id(A), 2), (id(B), 3)].into());

    let held = numbered(&held, &set_project(8, "q"), id(A));
    assert_eq!(*held.factory_seen, [(id(B), 3)].into(), "a project edit");
    let held = numbered(
        &held,
        &Edit::SetLimits {
            machine: id(A),
            limits: limits(2),
        },
        id(B),
    );
    assert_eq!(*held.factory_seen, [(id(B), 3)].into(), "a limits edit");

    let project = ProjectId(uuid::Uuid::from_u128(7));
    let held = numbered(
        &held,
        &Edit::SetProjectFactory {
            project,
            factory: foundry_proto::factory::ProjectFactory::default(),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(A),
    );
    assert_eq!(*held.factory_seen, [(id(A), 6), (id(B), 3)].into());
    let held = numbered(
        &held,
        &Edit::Dismiss {
            setting: SettingKey::ProjectFactory(project),
        },
        id(B),
    );
    assert_eq!(*held.factory_seen, [(id(A), 6), (id(B), 7)].into());
    assert_eq!(held.seen, [(id(A), 6), (id(B), 7)].into());
}

#[test]
fn a_merge_takes_the_higher_factory_seen_of_each_machine() {
    let mut a = base();
    *a.factory_seen = [(id(A), 3), (id(B), 1)].into();
    let mut b = base();
    *b.factory_seen = [(id(B), 4), (id(9), 2)].into();
    let out = merged(&a, &b);
    assert_eq!(
        *out.factory_seen,
        [(id(A), 3), (id(B), 4), (id(9), 2)].into()
    );
}

#[tokio::test]
async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_factory_seen() {
    let (_dir, coordinator) = alone();
    let held = numbered(&base(), &set_factory(5), id(A));
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
    theirs.factory_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), MIN_PROTOCOL, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
    assert_eq!(*after.factory_seen, [(id(A), 2), (id(9), 40)].into());
}

#[test]
fn a_factory_key_is_judged_by_the_factory_seen_and_every_other_key_by_seen() {
    let side = |by: u128, name: &str, max_runs: u32| {
        let mut side = numbered(&base(), &set_project(7, name), id(by));
        side = numbered(&side, &set_factory(max_runs), id(by));
        side.seen = [(id(A), 3), (id(B), 3)].into();
        side
    };
    let (a, b) = (side(A, "a", 4), side(B, "b", 6));
    assert_eq!(*a.factory_seen, [(id(A), 3)].into());
    assert_eq!(*b.factory_seen, [(id(B), 3)].into());

    let out = merged(&a, &b);

    assert_eq!(project_named(&out, 7).as_deref(), Some("a"));
    assert_eq!(
        out.overwritten,
        [(
            SettingKey::Factory,
            Overwritten {
                kept: Some(factory_value(4)),
                lost: Some(factory_value(6)),
                lost_stamp: Stamp { seq: 3, by: id(B) },
            }
        )]
        .into()
    );
    let mut covered = b.clone();
    covered.factory_seen.insert(id(A), 3);
    assert!(merged(&a, &covered).overwritten.is_empty());
}

fn stored_before_the_factory_seen(
    by: u128,
    max_runs: u32,
    seq: u64,
    seen: &[(u128, u64)],
) -> SharedSettings {
    let mut copy = base();
    copy.factory = Some(factory_settings(max_runs));
    copy.stamps.insert(
        StampKey::Setting(SettingKey::Factory),
        Stamp { seq, by: id(by) },
    );
    copy.seen = seen.iter().map(|(by, seq)| (id(*by), *seq)).collect();
    copy.seq = seq;
    copy
}

fn stored_held_and_behind() -> (SharedSettings, SharedSettings) {
    let held = stored_before_the_factory_seen(9, 4, 3, &[(8, 2), (9, 3)]);
    let behind = stored_before_the_factory_seen(8, 2, 2, &[(8, 2)]);
    (held, behind)
}

#[test]
fn a_copy_stored_before_the_factory_seen_has_seen_the_factory_edits_its_seen_counts() {
    let (held, behind) = stored_held_and_behind();
    assert!(held.factory_seen.is_empty() && behind.factory_seen.is_empty());
    let caught_up = merged(&held, &behind);
    assert!(
        caught_up.overwritten.is_empty(),
        "{:?}",
        caught_up.overwritten
    );
    assert_eq!(caught_up.factory, Some(factory_settings(4)));
    assert_eq!(*caught_up.factory_seen, [(id(8), 2), (id(9), 3)].into());

    let next = numbered(&held, &set_factory(7), id(A));
    assert_eq!(
        *next.factory_seen,
        [(id(A), 4), (id(8), 2), (id(9), 3)].into()
    );
    for copy in [&held, &behind, &caught_up] {
        let out = merged(copy, &next);
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        assert_eq!(out.factory, Some(factory_settings(7)));
    }
}

#[test]
fn a_copy_counts_the_factory_edit_of_each_factory_stamp_it_holds() {
    let project = ProjectId(uuid::Uuid::from_u128(7));
    let mut copy = numbered(&base(), &set_factory(4), id(A));
    copy.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 5, by: id(9) },
    );
    copy.stamps.insert(
        StampKey::Setting(SettingKey::ProjectFactory(project)),
        Stamp { seq: 3, by: id(8) },
    );
    copy.stamps.insert(
        StampKey::Setting(SettingKey::Priority),
        Stamp { seq: 9, by: id(7) },
    );
    assert_eq!(
        family_seen(&copy, Family::Factory),
        [(id(A), 2), (id(8), 3), (id(9), 5)].into()
    );
}

#[test]
fn copies_passed_between_this_build_and_an_older_build_without_the_factory_seen_settle() {
    let held = numbered(&base(), &set_factory(5), id(A));
    let held = numbered(&held, &set_project(7, "p"), id(A));
    let mut newer = held.clone();
    let mut seqs = Vec::new();
    for _ in 0..20 {
        let mut older = newer.clone();
        older.factory_seen.clear();
        let out = with_copy(&newer, MIN_PROTOCOL, older);
        if out.seq > newer.seq {
            newer = out;
        }
        seqs.push(newer.seq);
    }
    assert!(seqs[0] <= held.seq + 1, "{seqs:?}");
    assert!(seqs.iter().all(|seq| *seq == seqs[0]), "{seqs:?}");
    let bare = |copy: &SharedSettings| SharedSettings {
        seq: 0,
        factory_seen: Box::default(),
        ..copy.clone()
    };
    assert_eq!(bare(&newer), bare(&held));

    let mut older = numbered(&held, &set_factory(8), id(B));
    older.factory_seen.clear();
    let out = with_copy(&held, MIN_PROTOCOL, older.clone());
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    assert_eq!(out.factory, Some(factory_settings(8)));
    assert_eq!(*out.factory_seen, [(id(A), 3), (id(B), 4)].into());
    assert_eq!(out.seq, older.seq);
}

fn vims(vcpu_limit: u32) -> foundry_proto::factory::HostSettings {
    foundry_proto::factory::HostSettings::Vims(foundry_proto::factory::VimsSettings {
        vcpu_limit,
        ..foundry_proto::factory::VimsSettings::default()
    })
}

fn set_host(vcpu_limit: u32) -> Edit {
    Edit::SetHost {
        settings: vims(vcpu_limit),
    }
}

fn project_host(template: &str) -> foundry_proto::factory::ProjectHost {
    foundry_proto::factory::ProjectHost {
        on: true,
        paused: false,
        login: "tomkaczocha".into(),
        options: foundry_proto::factory::HostOptions::Vims(foundry_proto::factory::VimsOptions {
            template: template.into(),
            gate_template: String::new(),
        }),
    }
}

fn set_project_host(n: u128, template: &str) -> Edit {
    Edit::SetProjectHost {
        project: ProjectId(uuid::Uuid::from_u128(n)),
        host: project_host(template),
    }
}

fn host_value(vcpu_limit: u32) -> SettingValue {
    SettingValue::Host(vims(vcpu_limit))
}

const VIMS: SettingKey = SettingKey::Host(foundry_proto::factory::HostKind::Vims);

#[test]
fn a_host_edit_is_numbered_and_held_like_any_setting_and_raises_only_the_host_seen() {
    let held = numbered(&base(), &set_host(12), id(A));
    let held = numbered(&held, &set_project_host(7, "portal"), id(B));
    let project = ProjectId(uuid::Uuid::from_u128(7));
    assert_eq!(
        held.host.get(&foundry_proto::factory::HostKind::Vims),
        Some(&vims(12))
    );
    assert_eq!(
        held.project_host.get(&project),
        Some(&project_host("portal"))
    );
    assert_eq!(
        held.stamps[&StampKey::Setting(VIMS)],
        Stamp { seq: 2, by: id(A) }
    );
    assert_eq!(
        held.stamps[&StampKey::Setting(SettingKey::ProjectHost(project))],
        Stamp { seq: 3, by: id(B) }
    );
    assert_eq!(*held.host_seen, [(id(A), 2), (id(B), 3)].into());
    assert!(held.factory_seen.is_empty(), "{:?}", held.factory_seen);
    assert_eq!(held.seen, [(id(A), 2), (id(B), 3)].into());

    let held = numbered(&held, &set_factory(5), id(A));
    let held = numbered(&held, &set_project(8, "q"), id(B));
    assert_eq!(*held.host_seen, [(id(A), 2), (id(B), 3)].into());
    assert_eq!(*held.factory_seen, [(id(A), 4)].into());
    assert_eq!(held.machines, base().machines);
    assert_eq!(held.priority, base().priority);
}

#[test]
fn a_host_setting_survives_a_merge_and_a_split_over_it_is_overwritten() {
    let set = numbered(&base(), &set_host(12), id(A));
    let set = numbered(&set, &set_project_host(7, "portal"), id(A));
    let kept = merged(&set, &base());
    assert_eq!(kept.host, set.host);
    assert_eq!(kept.project_host, set.project_host);
    assert_eq!(kept.stamps, set.stamps);
    assert!(kept.overwritten.is_empty(), "{:?}", kept.overwritten);

    let a = numbered(&base(), &set_host(4), id(A));
    let b = numbered(&base(), &set_host(6), id(B));
    let split = merged(&a, &b);
    assert_eq!(
        split.overwritten,
        [(
            VIMS,
            Overwritten {
                kept: Some(host_value(4)),
                lost: Some(host_value(6)),
                lost_stamp: Stamp { seq: 2, by: id(B) },
            }
        )]
        .into()
    );
    assert_eq!(*split.host_seen, [(id(A), 2), (id(B), 2)].into());
}

#[tokio::test]
async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_host_seen() {
    let (_dir, coordinator) = alone();
    let held = numbered(&base(), &set_host(5), id(A));
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
    theirs.host_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), MIN_PROTOCOL, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
    assert_eq!(*after.host_seen, [(id(A), 2), (id(9), 40)].into());
}

#[test]
fn a_host_key_is_judged_by_the_host_seen_and_not_by_the_factory_seen_or_seen() {
    let side = |by: u128, vcpu: u32| {
        let mut side = numbered(&base(), &set_host(vcpu), id(by));
        side.seen = [(id(A), 2), (id(B), 2)].into();
        *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
        side
    };
    let (a, b) = (side(A, 4), side(B, 6));
    let out = merged(&a, &b);
    assert_eq!(
        out.overwritten,
        [(
            VIMS,
            Overwritten {
                kept: Some(host_value(4)),
                lost: Some(host_value(6)),
                lost_stamp: Stamp { seq: 2, by: id(B) },
            }
        )]
        .into()
    );
    let mut covered = b.clone();
    covered.host_seen.insert(id(A), 2);
    assert!(merged(&a, &covered).overwritten.is_empty());
}

#[test]
fn a_copy_whose_host_seen_falls_short_of_its_host_stamps_keeps_its_number_on_a_merge() {
    let mut held = numbered(&base(), &set_host(5), id(A));
    held.host_seen.clear();
    let out = merge(&held, &base());
    assert_eq!(out.seq, held.seq, "{out:?}");
    assert_eq!(*out.host_seen, [(id(A), 2)].into());
    let theirs = numbered(&base(), &set_project(9, "nine"), id(B));
    assert_eq!(merge(&held, &theirs).seq, held.seq + 1);
}

#[test]
fn a_host_edit_is_sent_to_an_acting_machine_at_the_floor() {
    let (_dir, coordinator) = alone();
    let dismiss = Edit::Dismiss { setting: VIMS };
    lock(&coordinator.speaks).insert(id(B), MIN_PROTOCOL);
    for edit in [
        set_host(4),
        set_project_host(7, "portal"),
        dismiss,
        set_factory(4),
        set_project(7, "p"),
    ] {
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Default::default()),
            None,
            "{edit:?}"
        );
    }
}

mod settings_family {
    use super::*;

    #[test]
    fn an_acting_machine_too_old_for_some_families_names_each_and_the_protocol_it_needs() {
        use foundry_proto::messages::{
            ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, AWAY_SINCE, COUNCIL_SETTINGS_SINCE,
            DETAILED_SESSIONS_SINCE, DIRECTOR_SETTINGS_SINCE, DISMISSED_SINCE, FLEET_LIMITS_SINCE,
            LEARNINGS_SINCE, MACHINE_PAUSE_SINCE, QUEUE_RECORD_SINCE, REVIEW_PERSONAS_SINCE,
        };
        assert_eq!(
            older(MIN_PROTOCOL),
            format!(
                "which does not carry account, director, learning, machine pause, council, \
                    away, Codex account, merge queue, dismissed card, fleet limit, review gate or detailed sessions settings, so the edit was \
                    not sent; an account setting can be edited once the acting coordinator speaks \
                    protocol {ACCOUNTS_SINCE}, a Director setting once it speaks protocol \
                    {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a dismissed card once it speaks protocol \
                    {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(ACCOUNTS_SINCE),
            format!(
                "which does not carry director, learning, machine pause, council, away, Codex \
                    account, merge queue, dismissed card, fleet limit, review gate or detailed sessions settings, so the edit was not sent; a \
                    Director setting can be edited once the acting coordinator speaks protocol \
                    {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a dismissed card once it speaks protocol \
                    {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(DIRECTOR_SETTINGS_SINCE),
            format!(
                "which does not carry learning, machine pause, council, away, Codex account, \
                    merge queue, dismissed card, fleet limit, review gate or detailed sessions settings, so the edit was not sent; a learning \
                    can be edited once the acting coordinator speaks protocol {LEARNINGS_SINCE}, a \
                    machine pause once it speaks protocol {MACHINE_PAUSE_SINCE}, a council setting \
                    once it speaks protocol {COUNCIL_SETTINGS_SINCE}, a notification setting once \
                    it speaks protocol {AWAY_SINCE}, a Codex account setting once it speaks \
                    protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks \
                    protocol {QUEUE_RECORD_SINCE}, a dismissed card once it speaks protocol \
                    {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(LEARNINGS_SINCE),
            format!(
                "which does not carry machine pause, council, away, Codex account, merge queue, \
                    dismissed card, fleet limit, review gate or detailed sessions settings, so the edit was not sent; a machine pause can be \
                    edited once the acting coordinator speaks protocol {MACHINE_PAUSE_SINCE}, a \
                    council setting once it speaks protocol {COUNCIL_SETTINGS_SINCE}, a \
                    notification setting once it speaks protocol {AWAY_SINCE}, a Codex account \
                    setting once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting \
                    once it speaks protocol {QUEUE_RECORD_SINCE}, a dismissed card once it \
                    speaks protocol {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(MACHINE_PAUSE_SINCE),
            format!(
                "which does not carry council, away, Codex account, merge queue, dismissed \
                    card, fleet limit, review gate or detailed sessions settings, so the edit was not sent; a council setting can be edited once \
                    the acting coordinator speaks protocol {COUNCIL_SETTINGS_SINCE}, a \
                    notification setting once it speaks protocol {AWAY_SINCE}, a Codex account \
                    setting once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting \
                    once it speaks protocol {QUEUE_RECORD_SINCE}, a dismissed card once it \
                    speaks protocol {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(COUNCIL_SETTINGS_SINCE),
            format!(
                "which does not carry away, Codex account, merge queue, dismissed card, fleet limit, review gate or detailed sessions \
                    settings, so the edit was not sent; a notification setting can be edited once \
                    the acting coordinator speaks protocol {AWAY_SINCE}, a Codex account setting \
                    once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting once it \
                    speaks protocol {QUEUE_RECORD_SINCE}, a dismissed card once it speaks \
                    protocol {DISMISSED_SINCE}, a fleet limit once it speaks protocol {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(AGENT_PROVIDERS_SINCE - 1),
            format!(
                "which does not carry Codex account, merge queue, dismissed card, fleet limit, \
                    review gate or detailed sessions settings, so the edit was not sent; a Codex account setting can \
                    be edited once the acting coordinator speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a dismissed card once it speaks protocol \
                    {DISMISSED_SINCE}, a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}, \
                    a review gate setting once it speaks protocol {REVIEW_PERSONAS_SINCE} and a \
                    detailed sessions setting once it speaks protocol {DETAILED_SESSIONS_SINCE}"
            )
        );
        assert_eq!(
            older(foundry_proto::messages::PROTOCOL),
            older(DETAILED_SESSIONS_SINCE - 1)
        );
    }

    #[test]
    fn only_the_factory_family_reads_seen_in_place_of_an_empty_family_seen() {
        let keys = [
            (Family::Factory, SettingKey::Factory),
            (Family::Host, SettingKey::Host(HostKind::Vims)),
            (
                Family::Schedule,
                SettingKey::Schedule(foundry_proto::ids::ScheduleId::random()),
            ),
            (
                Family::Skill,
                SettingKey::Skill(foundry_proto::ids::SkillId::random()),
            ),
            (
                Family::Lesson,
                SettingKey::Lesson(foundry_proto::ids::LessonId([7; 16])),
            ),
            (Family::Account, SettingKey::AccountDefaults),
            (
                Family::Account,
                SettingKey::AccountOrder(foundry_proto::factory::Provider::Claude),
            ),
            (Family::Director, SettingKey::Director),
            (
                Family::Learning,
                SettingKey::Learning(ProjectId::random(), 1),
            ),
            (Family::Pause, SettingKey::Paused(id(9))),
            (Family::Council, SettingKey::Council),
            (Family::ReviewGate, SettingKey::ReviewGate),
            (Family::Away, SettingKey::Away),
            (
                Family::Codex,
                SettingKey::AccountOrder(foundry_proto::factory::Provider::Codex),
            ),
            (Family::Queue, SettingKey::ProjectQueue(ProjectId::random())),
            (
                Family::Dismissed,
                SettingKey::Dismissed("factory_idle:one".into()),
            ),
        ];
        for (family, key) in keys {
            let mut copy = SharedSettings::default();
            copy.stamps
                .insert(StampKey::Setting(key), Stamp { seq: 2, by: id(A) });
            copy.seen = [(id(A), 2), (id(B), 9)].into();
            let read = family_seen(&copy, family);
            if family == Family::Factory {
                assert_eq!(read, [(id(A), 2), (id(B), 9)].into(), "{family:?}");
            } else {
                assert_eq!(read, [(id(A), 2)].into(), "{family:?}");
            }
            copy.seen_mut(family).insert(id(8), 1);
            assert_eq!(
                family_seen(&copy, family),
                [(id(A), 2), (id(8), 1)].into(),
                "{family:?}"
            );
        }
    }

    #[test]
    fn a_forwarded_edit_is_refused_with_its_family_s_name_and_protocol() {
        use foundry_proto::messages::COUNCIL_SETTINGS_SINCE;

        let acting = id(B);
        assert_eq!(
            passed_on_refusal(&SettingKey::Council, acting, MIN_PROTOCOL),
            format!(
                "cannot pass a council setting on to {acting}, the acting coordinator, which \
                     speaks protocol {MIN_PROTOCOL}: council settings need protocol \
                     {COUNCIL_SETTINGS_SINCE}"
            )
        );
    }
}

const EARLY: Duration = Duration::from_secs(1);

#[test]
fn the_acting_machine_numbers_once_caught_up_or_after_the_offline_limit() {
    let (held, all) = (base(), reachable(&[id(A), id(B)]));
    assert_eq!(
        next(id(A), None, &held, &all, false, true, EARLY),
        Next::Number
    );
    assert_eq!(
        next(id(A), None, &held, &all, false, false, EARLY),
        Next::Wait
    );
    let late = OFFLINE_AFTER;
    assert_eq!(
        next(id(A), None, &held, &all, false, false, late),
        Next::Number
    );
    let from = Some(id(B));
    assert_eq!(
        next(id(A), from, &held, &all, false, true, EARLY),
        Next::Number
    );
}

#[test]
fn an_edit_on_a_machine_that_does_not_act_goes_to_the_one_that_does() {
    let (held, all) = (base(), reachable(&[id(A), id(B)]));
    assert_eq!(
        next(id(B), None, &held, &all, false, false, EARLY),
        Next::Send(id(A))
    );
    let other = Some(id(9));
    assert_eq!(
        next(id(B), other, &held, &all, false, false, EARLY),
        Next::Send(id(A))
    );
    let alone = reachable(&[id(B)]);
    assert_eq!(
        next(id(B), None, &held, &alone, false, true, EARLY),
        Next::Number
    );
}

#[test]
fn an_edit_from_the_acting_machine_waits_until_it_sends_a_copy_or_the_offline_limit() {
    let (held, all) = (base(), reachable(&[id(A), id(B)]));
    let from = Some(id(A));
    assert_eq!(
        next(id(B), from, &held, &all, false, true, EARLY),
        Next::Wait
    );
    assert_eq!(
        next(id(B), from, &held, &all, true, true, EARLY),
        Next::Send(id(A))
    );
    let late = OFFLINE_AFTER;
    assert_eq!(
        next(id(B), from, &held, &all, false, true, late),
        Next::Send(id(A))
    );
}

#[test]
fn a_copy_from_the_sender_that_hands_this_machine_the_role_numbers_the_edit_here() {
    let mut held = base();
    held.priority = vec![id(B), id(A)];
    let all = reachable(&[id(A), id(B)]);
    assert_eq!(
        next(id(B), Some(id(A)), &held, &all, true, true, EARLY),
        Next::Number
    );
}

#[test]
fn an_edit_takes_the_next_number_and_stamps_its_setting() {
    let held = base();
    let next = numbered(&held, &set_project(7, "p"), id(B));
    assert_eq!(next.seq, 2);
    assert_eq!(next.seen, [(id(B), 2)].into());
    assert_eq!(
        next.stamps[&StampKey::Setting(SettingKey::Project(project(7, "p").id))],
        Stamp { seq: 2, by: id(B) }
    );
    assert_eq!(project_named(&next, 7).as_deref(), Some("p"));
    assert_eq!(next.machines, held.machines);
    assert_eq!(next.priority, held.priority);
}

#[test]
fn a_removal_keeps_its_stamp() {
    let held = numbered(&base(), &set_project(7, "p"), id(A));
    let id7 = project(7, "p").id;
    let next = numbered(&held, &Edit::RemoveProject { id: id7 }, id(A));
    assert_eq!(project_named(&next, 7), None);
    assert_eq!(
        next.stamps[&StampKey::Setting(SettingKey::Project(id7))],
        Stamp { seq: 3, by: id(A) }
    );
}

#[test]
fn each_kind_of_edit_changes_its_setting() {
    let mut held = base();
    let c = Machine {
        id: id(9),
        name: "c".into(),
        address: "100.64.0.9".into(),
        key: Hex::default(),
    };
    held = numbered(
        &held,
        &Edit::SetMachine {
            machine: c.clone(),
            protocol: None,
        },
        id(A),
    );
    assert!(held.machines.contains(&c));
    held = numbered(&held, &Edit::Priority { order: vec![id(9)] }, id(A));
    assert_eq!(held.priority, vec![id(9)]);
    held = numbered(
        &held,
        &Edit::SetLimits {
            machine: id(9),
            limits: limits(3),
        },
        id(A),
    );
    assert_eq!(held.limits[&id(9)], limits(3));
    held = numbered(&held, &Edit::RemoveLimits { machine: id(9) }, id(A));
    assert!(!held.limits.contains_key(&id(9)));
    held = numbered(&held, &Edit::RemoveMachine { id: id(9) }, id(A));
    assert!(!held.machines.contains(&c));
    assert_eq!(held.seq, 6);
}

#[test]
fn a_copy_that_dropped_a_machines_key_does_not_take_it_from_the_same_edit() {
    let c = Machine {
        id: id(9),
        name: "c".into(),
        address: "100.64.0.9".into(),
        key: Hex::of(&[0xab; 32]),
    };
    let keyed = numbered(
        &base(),
        &Edit::SetMachine {
            machine: c.clone(),
            protocol: None,
        },
        id(A),
    );
    let mut stripped = keyed.clone();
    for m in &mut stripped.machines {
        m.key = Hex::default();
    }

    keep_keys(&keyed, &mut stripped);

    assert!(stripped.machines.contains(&c), "{:?}", stripped.machines);
    assert_eq!(
        merged(&keyed, &stripped),
        keyed,
        "the merge takes no new number"
    );
}

#[tokio::test]
async fn a_copy_from_a_machine_that_drops_keys_changes_nothing_held() {
    let (_dir, coordinator) = alone();
    let c = Machine {
        id: id(9),
        name: "c".into(),
        address: "100.64.0.9".into(),
        key: Hex::of(&[0xab; 32]),
    };
    let keyed = numbered(
        &base(),
        &Edit::SetMachine {
            machine: c,
            protocol: None,
        },
        id(A),
    );
    lock(&coordinator.store)
        .apply_settings(keyed.clone())
        .unwrap();
    let mut stripped = keyed.clone();
    for m in &mut stripped.machines {
        m.key = Hex::default();
    }

    coordinator
        .take_settings(id(B), foundry_proto::messages::PROTOCOL, stripped)
        .await
        .unwrap();

    assert_eq!(lock(&coordinator.store).settings().unwrap(), keyed);
}

#[test]
fn a_copy_without_a_key_from_another_edit_keeps_its_own_value() {
    let c = Machine {
        id: id(9),
        name: "c".into(),
        address: "100.64.0.9".into(),
        key: Hex::of(&[0xab; 32]),
    };
    let keyed = numbered(
        &base(),
        &Edit::SetMachine {
            machine: c.clone(),
            protocol: None,
        },
        id(A),
    );
    let renamed = Machine {
        name: "renamed".into(),
        key: Hex::default(),
        ..c
    };
    let mut later = numbered(
        &keyed,
        &Edit::SetMachine {
            machine: renamed.clone(),
            protocol: None,
        },
        id(B),
    );

    keep_keys(&keyed, &mut later);

    assert!(later.machines.contains(&renamed), "{:?}", later.machines);
}

#[test]
fn after_a_split_the_side_with_the_higher_number_holds_and_an_item_shows_both() {
    let id7 = project(7, "x").id;
    let a = numbered(&base(), &set_project(7, "from a"), id(A));
    let b = numbered(&base(), &Edit::RemoveLimits { machine: id(B) }, id(B));
    let b = numbered(&b, &set_project(7, "from b"), id(B));
    let out = merged(&a, &b);
    assert_eq!(project_named(&out, 7).as_deref(), Some("from b"));
    assert_eq!(
        out.overwritten[&SettingKey::Project(id7)],
        Overwritten {
            kept: Some(SettingValue::Project(project(7, "from b"))),
            lost: Some(SettingValue::Project(project(7, "from a"))),
            lost_stamp: Stamp { seq: 2, by: id(A) },
        }
    );
    assert_eq!(
        out.stamps[&StampKey::Overwritten(SettingKey::Project(id7))],
        Stamp { seq: 3, by: id(B) }
    );
}

#[test]
fn an_equal_number_goes_to_the_lower_machine_id() {
    let a = numbered(&base(), &set_project(7, "from a"), id(A));
    let b = numbered(&base(), &set_project(7, "from b"), id(B));
    let out = merged(&a, &b);
    assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
    assert_eq!(out.overwritten.len(), 1);
}

#[test]
fn three_sides_of_a_split_reach_one_result_in_any_order_and_the_item_keeps_the_runner_up() {
    const C: u128 = 3;
    let id7 = project(7, "x").id;
    let a = numbered(&base(), &set_project(7, "from the first side"), id(A));
    let b = numbered(&base(), &set_project(8, "b's other"), id(B));
    let b = numbered(&b, &set_project(7, "from b"), id(B));
    let mut c = base();
    for n in [9, 10] {
        c = numbered(&c, &set_project(n, "c's other"), id(C));
    }
    let c = numbered(&c, &set_project(7, "from c"), id(C));

    let copies = [("a", &a), ("b", &b), ("c", &c)];
    let mut results = Vec::new();
    for [x, y, z] in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let ((nx, x), (ny, y), (nz, z)) = (copies[x], copies[y], copies[z]);
        results.push((format!("({nx} {ny}) {nz}"), merge(&merge(x, y), z)));
        results.push((
            format!("({nx} {nz}) ({ny} {nz})"),
            merge(&merge(x, z), &merge(y, z)),
        ));
    }
    let (_, first) = &results[0];
    for (order, result) in &results {
        assert!(
            same_settings(result, first),
            "{order} gives {:?}, not {:?}",
            result.overwritten,
            first.overwritten
        );
    }
    assert_eq!(project_named(first, 7).as_deref(), Some("from c"));
    assert_eq!(
        first.overwritten[&SettingKey::Project(id7)],
        Overwritten {
            kept: Some(SettingValue::Project(project(7, "from c"))),
            lost: Some(SettingValue::Project(project(7, "from b"))),
            lost_stamp: Stamp { seq: 3, by: id(B) },
        }
    );
}

#[test]
fn edits_to_different_settings_on_each_side_both_hold_with_no_item() {
    let a = numbered(&base(), &set_project(7, "from a"), id(A));
    let b = numbered(
        &base(),
        &Edit::SetLimits {
            machine: id(B),
            limits: limits(2),
        },
        id(B),
    );
    let out = merged(&a, &b);
    assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
    assert_eq!(out.limits[&id(B)], limits(2));
    assert!(out.overwritten.is_empty());
    assert_eq!(out.seen, [(id(A), 2), (id(B), 2)].into());
    assert_eq!(out.seq, 3);
}

#[test]
fn a_takeover_that_edits_what_the_old_coordinator_edited_is_no_conflict() {
    let old = numbered(&base(), &set_project(7, "by a"), id(A));
    let new = numbered(&old, &set_project(7, "by b"), id(B));
    let out = merged(&old, &new);
    assert_eq!(project_named(&out, 7).as_deref(), Some("by b"));
    assert!(out.overwritten.is_empty());
    assert_eq!(out, new);
}

#[test]
fn a_machine_that_was_only_behind_takes_the_newer_copy_unchanged() {
    let behind = base();
    let ahead = numbered(&base(), &set_project(7, "p"), id(A));
    let ahead = numbered(&ahead, &set_project(7, "q"), id(A));
    let out = merged(&behind, &ahead);
    assert_eq!(out, ahead);
}

#[test]
fn a_removal_on_one_side_holds_unless_the_other_side_edited_it_later() {
    let synced = numbered(&base(), &set_project(7, "p"), id(A));
    let id7 = project(7, "p").id;
    let removed = numbered(&synced, &Edit::RemoveProject { id: id7 }, id(A));
    let other = numbered(&synced, &Edit::RemoveLimits { machine: id(B) }, id(B));
    let out = merged(&removed, &other);
    assert_eq!(project_named(&out, 7), None);
    assert!(out.overwritten.is_empty());
    let other = numbered(&other, &set_project(7, "kept"), id(B));
    let out = merged(&removed, &other);
    assert_eq!(project_named(&out, 7).as_deref(), Some("kept"));
    assert_eq!(
        out.overwritten[&SettingKey::Project(id7)],
        Overwritten {
            kept: Some(SettingValue::Project(project(7, "kept"))),
            lost: None,
            lost_stamp: Stamp { seq: 3, by: id(A) },
        }
    );
}

fn listed_machine(n: u128, address: &str) -> Machine {
    Machine {
        id: id(n),
        name: format!("m{n}"),
        address: address.into(),
        key: Hex::default(),
    }
}

fn lists(settings: &SharedSettings, n: u128) -> bool {
    settings.machines.iter().any(|m| m.id == id(n))
}

#[test]
fn a_machine_removed_on_one_side_stays_removed_though_it_listed_itself_later_on_the_other() {
    const C: u128 = 9;
    let key = StampKey::Setting(SettingKey::Machine(id(C)));
    let synced = numbered(
        &base(),
        &Edit::SetMachine {
            machine: listed_machine(C, "100.64.0.9"),
            protocol: None,
        },
        id(A),
    );
    let removed = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
    let mut on_c = synced.clone();
    for n in 0..3 {
        let machine = listed_machine(C, &format!("100.64.1.{n}"));
        on_c = numbered(
            &on_c,
            &Edit::SetMachine {
                machine,
                protocol: None,
            },
            id(C),
        );
    }
    assert!(stamp(&on_c, &key) > stamp(&removed, &key));

    let out = merged(&removed, &on_c);

    assert!(!lists(&out, C), "the removed machine is listed again");
    assert!(out.is_removed(id(C)));
}

#[test]
fn a_machine_that_missed_a_removal_and_took_the_removed_machines_copy_drops_it_on_meeting_the_removal()
 {
    const C: u128 = 9;
    let synced = numbered(
        &base(),
        &Edit::SetMachine {
            machine: listed_machine(C, "100.64.0.9"),
            protocol: None,
        },
        id(A),
    );
    let removed = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
    let mut on_c = synced.clone();
    for n in 0..2 {
        let machine = listed_machine(C, &format!("100.64.1.{n}"));
        on_c = numbered(
            &on_c,
            &Edit::SetMachine {
                machine,
                protocol: None,
            },
            id(C),
        );
    }
    let on_d = merged(&synced, &on_c);
    assert!(lists(&on_d, C), "D lists C until it hears of the removal");

    let out = merged(&on_d, &removed);
    assert!(!lists(&out, C) && out.is_removed(id(C)));
    let other_grouping = merged(&merged(&removed, &on_c), &on_d);
    assert_eq!(out.machines, other_grouping.machines);
    assert_eq!(out.stamps, other_grouping.stamps);
}

#[test]
fn two_removals_of_one_machine_keep_the_higher_stamp() {
    const C: u128 = 9;
    let key = StampKey::Setting(SettingKey::Machine(id(C)));
    let synced = numbered(
        &base(),
        &Edit::SetMachine {
            machine: listed_machine(C, "100.64.0.9"),
            protocol: None,
        },
        id(A),
    );
    let on_a = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
    let on_b = numbered(
        &numbered(&synced, &Edit::RemoveLimits { machine: id(B) }, id(B)),
        &Edit::RemoveMachine { id: id(C) },
        id(B),
    );

    let out = merged(&on_a, &on_b);

    assert!(!lists(&out, C));
    assert_eq!(
        stamp(&out, &key),
        stamp(&on_a, &key).max(stamp(&on_b, &key))
    );
}

#[test]
fn a_dismissed_item_stays_dismissed_when_it_meets_a_copy_that_still_holds_it() {
    let a = numbered(&base(), &set_project(7, "from a"), id(A));
    let b = numbered(&base(), &set_project(7, "from b"), id(B));
    let joined = merged(&a, &b);
    let key = SettingKey::Project(project(7, "p").id);
    assert!(joined.overwritten.contains_key(&key));
    let dismissed = numbered(
        &joined,
        &Edit::Dismiss {
            setting: key.clone(),
        },
        id(A),
    );
    assert!(dismissed.overwritten.is_empty());
    let out = merged(&dismissed, &joined);
    assert!(out.overwritten.is_empty());
    assert_eq!(out, dismissed);
    let out = merged(&dismissed, &b);
    assert!(out.overwritten.is_empty());
    assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
}

#[test]
fn a_dismissal_made_during_a_split_does_not_hide_a_conflict_the_split_raised() {
    let a = numbered(&base(), &set_project(7, "from a"), id(A));
    let b = numbered(&base(), &set_project(7, "from b"), id(B));
    let joined = merged(&a, &b);
    let key = SettingKey::Project(project(7, "p").id);
    let x = numbered(&joined, &set_project(7, "x"), id(A));
    let x = numbered(
        &x,
        &Edit::Dismiss {
            setting: key.clone(),
        },
        id(A),
    );
    let y = numbered(&joined, &set_project(7, "y"), id(B));
    let out = merged(&x, &y);
    assert_eq!(project_named(&out, 7).as_deref(), Some("x"));
    assert_eq!(
        out.overwritten.get(&key),
        Some(&Overwritten {
            kept: Some(SettingValue::Project(project(7, "x"))),
            lost: Some(SettingValue::Project(project(7, "y"))),
            lost_stamp: y.stamps[&StampKey::Setting(key.clone())],
        })
    );
    let dismissed = numbered(&out, &Edit::Dismiss { setting: key }, id(A));
    assert!(merged(&dismissed, &y).overwritten.is_empty());
    assert!(merged(&dismissed, &x).overwritten.is_empty());
}

#[test]
fn copies_that_differ_only_in_the_order_of_their_lists_merge_to_one_order() {
    let mut a = numbered(&base(), &set_project(9, "nine"), id(A));
    a = numbered(&a, &set_project(8, "eight"), id(A));
    let mut b = a.clone();
    b.projects.reverse();
    b.machines.reverse();
    assert_eq!(merge(&a, &b).projects, merge(&b, &a).projects);
    assert_eq!(merge(&a, &b).machines, merge(&b, &a).machines);
}

#[test]
fn the_merged_seq_is_the_higher_one_when_the_result_is_that_copy() {
    let a = numbered(&base(), &set_project(7, "p"), id(A));
    let mut same = a.clone();
    same.seq = 9;
    let out = merged(&a, &same);
    assert_eq!(out.seq, 9);
    let mut stale = base();
    stale.seq = 9;
    let out = merged(&a, &stale);
    assert_eq!(project_named(&out, 7).as_deref(), Some("p"));
    assert_eq!(out.seq, 10);
}

#[test]
fn a_merge_keeps_the_numbered_edit_ids_of_both_copies() {
    let (x, y) = (EditId::random(), EditId::random());
    let mut a = numbered(&base(), &set_project(7, "from a"), id(A));
    remember(&mut a, x, Stamp { seq: 2, by: id(A) });
    let mut b = numbered(&base(), &set_project(8, "from b"), id(B));
    remember(&mut b, y, Stamp { seq: 2, by: id(B) });
    let out = merged(&a, &b);
    assert_eq!(
        out.numbered,
        [
            (x, Stamp { seq: 2, by: id(A) }),
            (y, Stamp { seq: 2, by: id(B) })
        ]
        .into()
    );
}

#[test]
fn one_id_numbered_on_two_sides_of_a_split_keeps_the_higher_stamp() {
    let x = EditId::random();
    let mut a = numbered(&base(), &set_project(7, "p"), id(A));
    remember(&mut a, x, Stamp { seq: 2, by: id(A) });
    let mut b = numbered(&base(), &Edit::RemoveLimits { machine: id(B) }, id(B));
    b = numbered(&b, &set_project(7, "p"), id(B));
    remember(&mut b, x, Stamp { seq: 3, by: id(B) });
    assert_eq!(merged(&a, &b).numbered[&x], Stamp { seq: 3, by: id(B) });
}

#[test]
fn an_id_numbered_far_below_the_newest_is_forgotten_whatever_the_order() {
    let (old, new) = (EditId::random(), EditId::random());
    let low = Stamp { seq: 2, by: id(A) };
    let high = Stamp {
        seq: 2 + NUMBERED_KEPT,
        by: id(B),
    };
    let mut a = base();
    a.seq = low.seq;
    remember(&mut a, old, low);
    let mut b = base();
    b.seq = high.seq;
    remember(&mut b, new, high);
    let out = merged(&a, &b);
    assert_eq!(out.numbered, [(new, high)].into());

    let mut near = b.clone();
    near.numbered.clear();
    remember(
        &mut near,
        new,
        Stamp {
            seq: high.seq - 1,
            ..high
        },
    );
    assert_eq!(merged(&a, &near).numbered.len(), 2);

    remember(&mut a, new, high);
    assert_eq!(a.numbered, [(new, high)].into());
}

#[test]
fn a_factory_setting_with_no_stamp_is_kept_by_a_merge() {
    use foundry_proto::factory::{FactorySettings, ProjectFactory};

    let project = ProjectId(uuid::Uuid::from_u128(7));
    let fleet = FactorySettings {
        max_runs: 5,
        ..FactorySettings::default()
    };
    let one = ProjectFactory {
        on: true,
        logins: vec!["rawphp".into()],
        paused: false,
        ..Default::default()
    };
    let mut a = base();
    a.factory = Some(fleet.clone());
    a.project_factory.insert(project, one.clone());
    let out = merged(&a, &base());
    assert_eq!(out.factory, Some(fleet));
    assert_eq!(out.project_factory.get(&project), Some(&one));
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
}

#[test]
fn copies_with_no_stamps_merge_with_no_item() {
    let mut a = base();
    a.projects = vec![project(7, "a")];
    let mut b = base();
    b.projects = vec![project(7, "b")];
    let out = merged(&a, &b);
    assert!(out.overwritten.is_empty());
    assert_eq!(out.projects.len(), 1);
}

#[tokio::test]
async fn two_waiters_on_one_id_each_read_its_answer_after_the_first_stops_waiting() {
    let (_dir, coordinator) = alone();
    let id = EditId::random();
    let first = coordinator.wait_on(id);
    let _second = coordinator.wait_on(id);
    drop(first);
    let outcome = Outcome::Refused {
        reason: "no".into(),
        conflict: false,
        field: None,
        runs: Vec::new(),
    };
    coordinator.take_answer(id, outcome.clone());
    let held = coordinator
        .known()
        .get(&id)
        .and_then(|known| known.answer.clone());
    assert_eq!(held, Some(outcome));
}

#[tokio::test]
async fn one_id_made_twice_at_once_is_numbered_once() {
    let (_dir, coordinator) = alone();
    let id = EditId::random();
    let before = coordinator.held().await.unwrap().seq;
    let (own, forwarded) = tokio::join!(
        coordinator.edit_from(None, Instant::now(), id, set_project(7, "p")),
        coordinator.edit_from(
            Some(MachineId::random()),
            Instant::now(),
            id,
            set_project(7, "p")
        ),
    );
    assert_eq!(own.unwrap(), forwarded.unwrap());
    assert_eq!(coordinator.held().await.unwrap().seq, before + 1);
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_edit_whose_settings_cannot_be_read_until_the_limit_ends_as_a_store_error() {
    let (dir, coordinator) = alone();
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        })
        .unwrap();
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute("UPDATE settings SET settings = 'unreadable'", [])
        .unwrap();
    let error = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            set_project(7, "unread"),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, CoordinatorError::Store(_)), "{error}");
}

fn refusing_writes() -> (tempfile::TempDir, Arc<Coordinator>) {
    let (dir, coordinator) = alone();
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        })
        .unwrap();
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON settings \
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    (dir, coordinator)
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_edit_that_cannot_be_written_is_refused_when_nothing_else_waits_on_its_id() {
    let (_dir, coordinator) = refusing_writes();
    let error = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            set_project(7, "p"),
        )
        .await
        .unwrap_err();
    let reason = format!("{} could not store it", coordinator.me);
    assert!(
        matches!(&error, CoordinatorError::Refused { reason: given, field: None } if *given == reason),
        "{error}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_edit_that_cannot_be_written_is_not_refused_while_another_waits_on_its_id() {
    let (_dir, coordinator) = refusing_writes();
    let id = EditId::random();
    let _other = coordinator.wait_on(id);
    let error = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            id,
            set_project(7, "p"),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, CoordinatorError::Store(_)), "{error}");
}

#[test]
fn only_a_stamp_or_a_refusal_is_answered_and_every_other_end_is_not() {
    let acting = MachineId::random();
    let stamp = Stamp { seq: 3, by: acting };
    assert_eq!(outcome(Ok(stamp)), Some(Outcome::Numbered { stamp }));
    let refused = CoordinatorError::Refused {
        reason: "no".into(),
        field: None,
    };
    assert_eq!(
        outcome(Err(refused)),
        Some(Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: None,
            runs: Vec::new(),
        })
    );
    let broken = CoordinatorError::Conflict {
        reason: "no".into(),
        field: None,
        runs: Vec::new(),
    };
    assert_eq!(
        outcome(Err(broken)),
        Some(Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: None,
            runs: Vec::new(),
        })
    );
    let named = CoordinatorError::Conflict {
        reason: "no".into(),
        field: Some("template".into()),
        runs: Vec::new(),
    };
    assert_eq!(
        outcome(Err(named)),
        Some(Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: Some("template".into()),
            runs: Vec::new(),
        })
    );
    let runs = vec![UnendedRun {
        run: RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
        step: "stuck".into(),
    }];
    let listing = CoordinatorError::Conflict {
        reason: "no".into(),
        field: Some("on".into()),
        runs: runs.clone(),
    };
    assert_eq!(
        outcome(Err(listing)),
        Some(Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: Some("on".into()),
            runs,
        })
    );
    let unwritable = serde_json::from_str::<u8>("x").unwrap_err();
    for error in [
        CoordinatorError::Store(StoreError::TooLarge {
            what: "x",
            value: 1,
        }),
        CoordinatorError::NoAnswer { acting },
        CoordinatorError::NotLinked(acting),
        CoordinatorError::Older {
            acting,
            speaks: MIN_PROTOCOL,
        },
        CoordinatorError::Unwritable(unwritable),
        CoordinatorError::Unsettled {
            from: MachineId::random(),
            acting,
        },
    ] {
        let text = error.to_string();
        assert_eq!(outcome(Err(error)), None, "{text}");
    }
}

#[test]
fn an_edit_is_refused_only_when_no_machine_can_have_numbered_it() {
    let (a, b) = (MachineId::random(), MachineId::random());
    let known = |waiting: usize, sent_to: &[MachineId]| Known {
        waiting,
        sent_to: sent_to.iter().copied().collect(),
        ..Known::default()
    };
    let rows = [
        (known(1, &[a]), true, Cause::Answered, true),
        (known(1, &[a]), false, Cause::Answered, true),
        (known(2, &[a]), true, Cause::Answered, true),
        (known(1, &[a, b]), true, Cause::Answered, false),
        (known(1, &[a, b]), false, Cause::Answered, false),
        (known(1, &[]), true, Cause::Here, true),
        (known(1, &[]), false, Cause::Here, false),
        (known(1, &[a]), true, Cause::Here, false),
        (known(2, &[]), true, Cause::Here, false),
    ];
    for (known, forwarded, cause, want) in rows {
        assert_eq!(
            may_refuse(&known, forwarded, cause),
            want,
            "{known:?} forwarded {forwarded} {cause:?}"
        );
    }
}

#[test]
fn a_forwarded_edit_goes_only_after_the_ones_its_machine_forwarded_before_it() {
    let (a, b) = (MachineId::random(), MachineId::random());
    let wait = (Next::Wait, None);
    let rows: [(Next, &[Sent], Sent, Turn); 13] = [
        (Next::Number, &[], None, (Next::Number, None)),
        (Next::Number, &[], Some((a, 3)), (Next::Number, None)),
        (Next::Number, &[Some((a, 1))], None, wait),
        (Next::Send(a), &[], None, (Next::Send(a), None)),
        (Next::Send(a), &[], Some((a, 3)), (Next::Send(a), Some(3))),
        (Next::Send(a), &[], Some((b, 3)), (Next::Send(a), None)),
        (
            Next::Send(a),
            &[Some((a, 1))],
            Some((a, 3)),
            (Next::Send(a), Some(1)),
        ),
        (
            Next::Send(a),
            &[Some((a, 1)), Some((a, 1))],
            None,
            (Next::Send(a), Some(1)),
        ),
        (Next::Send(a), &[None], None, wait),
        (Next::Send(a), &[Some((b, 1))], None, wait),
        (Next::Send(a), &[Some((a, 1)), Some((a, 2))], None, wait),
        (Next::Send(a), &[Some((a, 1)), None], None, wait),
        (Next::Wait, &[None], None, wait),
    ];
    for (next, earlier, last, want) in rows {
        assert_eq!(
            in_turn(next, earlier, last),
            want,
            "{next:?} {earlier:?} {last:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_edit_is_numbered_only_once_the_edit_its_machine_sent_before_is_done() {
    let (_dir, coordinator) = alone();
    let peer = MachineId::random();
    let earlier = Queued::new(&coordinator, peer, Some(EditId::random())).unwrap();
    let other = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            set_project(8, "elsewhere"),
        )
        .await;
    assert!(other.is_ok(), "{other:?}");

    let later = tokio::spawn({
        let coordinator = Arc::clone(&coordinator);
        async move {
            coordinator
                .edit_from(
                    Some(peer),
                    Instant::now(),
                    EditId::random(),
                    set_project(7, "later"),
                )
                .await
        }
    });
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!later.is_finished(), "numbered before the earlier edit");
    assert_eq!(project_named(&coordinator.held().await.unwrap(), 7), None);
    drop(earlier);
    let stamp = tokio::time::timeout(Duration::from_secs(1), later)
        .await
        .expect("numbered once the earlier edit is done")
        .unwrap()
        .unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(
        held.stamps[&StampKey::Setting(SettingKey::Project(project(7, "").id))],
        stamp
    );
}

#[tokio::test]
async fn a_refusal_held_for_an_id_whose_stamp_is_in_the_held_copy_is_not_reported() {
    let (_dir, coordinator) = alone();
    let (peer, id) = (MachineId::random(), EditId::random());
    let other = MachineId::random();
    let stamp = Stamp { seq: 5, by: other };
    let mut held = coordinator.held().await.unwrap();
    held.seq = 5;
    remember(&mut held, id, stamp);
    lock(&coordinator.store).apply_settings(held).unwrap();
    let _earlier = coordinator.wait_on(id);
    coordinator.sent_to(id, other);
    coordinator.take_answer(
        id,
        Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: None,
            runs: Vec::new(),
        },
    );
    let made = coordinator
        .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
        .await;
    assert_eq!(made.unwrap(), stamp);
}

#[tokio::test]
async fn an_id_this_machine_numbered_keeps_its_stamp_over_later_numbers_and_a_late_refusal() {
    let (_dir, coordinator) = alone();
    let (peer, id) = (MachineId::random(), EditId::random());
    let stamp = coordinator
        .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
        .await
        .unwrap();
    coordinator.sent_to(id, MachineId::random());
    for n in 0..=NUMBERED_KEPT {
        let id = EditId::random();
        coordinator
            .edit_from(
                Some(peer),
                Instant::now(),
                id,
                set_project(8, &n.to_string()),
            )
            .await
            .unwrap();
    }
    let held = coordinator.held().await.unwrap();
    assert!(
        !held.numbered.contains_key(&id),
        "the shared copy forgot it"
    );
    coordinator.take_answer(
        id,
        Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: None,
            runs: Vec::new(),
        },
    );
    let again = coordinator
        .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
        .await;
    assert_eq!(again.unwrap(), stamp);
    assert_eq!(coordinator.held().await.unwrap().seq, held.seq);
}

fn alone_with(projects: &[Project]) -> (tempfile::TempDir, Arc<Coordinator>) {
    let (dir, coordinator) = alone();
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 1,
            projects: projects.to_vec(),
            ..SharedSettings::default()
        })
        .unwrap();
    (dir, coordinator)
}

fn workspace_of(coordinator: &Coordinator, n: u128, archived: bool) {
    use foundry_proto::ids::WorkspaceId;
    use foundry_proto::record::{AnyRecord, Record, Workspace};
    let owner = MachineId::random();
    let record = AnyRecord::Workspace(Record {
        owner,
        version: 1,
        deleted: archived,
        body: Workspace {
            id: WorkspaceId::random(),
            project: project(n, "").id,
            name: "fix login".into(),
            branch: "fix-login".into(),
            base: "main".into(),
            setup: None,
        },
    });
    lock(&coordinator.store).apply(&record, owner).unwrap();
}

fn remove_project(n: u128) -> Edit {
    Edit::RemoveProject {
        id: project(n, "").id,
    }
}

fn conflict(made: Result<Stamp, CoordinatorError>) -> String {
    match made {
        Err(CoordinatorError::Conflict { reason, .. }) => reason,
        other => panic!("not a rule refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_forwarded_add_of_a_name_another_project_has_is_refused_naming_no_value() {
    let held = project(1, "Foundry");
    let (_dir, coordinator) = alone_with(std::slice::from_ref(&held));
    let before = coordinator.held().await.unwrap();
    let mut add = project(2, "  fOUNDRY ");
    add.repo = "https://tom:hunter2@example.invalid/other.git".into();
    let made = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            Edit::SetProject { project: add },
        )
        .await;
    let reason = conflict(made);
    assert!(reason.contains(&coordinator.me.to_string()), "{reason}");
    for value in ["oundry", "OUNDRY", "hunter2", "example.invalid"] {
        assert!(!reason.contains(value), "{value} in {reason}");
    }
    assert_eq!(coordinator.held().await.unwrap(), before);
}

#[tokio::test]
async fn the_acting_machines_own_add_of_a_name_another_project_has_is_refused() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
    let made = coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            set_project(2, "Foundry"),
        )
        .await;
    conflict(made);
    assert_eq!(coordinator.held().await.unwrap().projects.len(), 1);
}

#[tokio::test]
async fn an_add_of_a_new_name_or_a_set_of_a_held_project_is_numbered() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
    for edit in [set_project(2, "api"), set_project(1, "foundry")] {
        coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                edit,
            )
            .await
            .unwrap();
    }
    assert_eq!(coordinator.held().await.unwrap().projects.len(), 2);
}

#[tokio::test]
async fn a_forwarded_remove_of_a_project_with_a_live_workspace_is_refused_naming_no_value() {
    let held = project(1, "foundry");
    let (_dir, coordinator) = alone_with(std::slice::from_ref(&held));
    workspace_of(&coordinator, 1, false);
    let made = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            remove_project(1),
        )
        .await;
    let reason = conflict(made);
    for value in ["foundry", "fix login", "example.invalid"] {
        assert!(!reason.contains(value), "{value} in {reason}");
    }
    assert_eq!(coordinator.held().await.unwrap().projects, [held]);
}

#[tokio::test]
async fn a_remove_of_a_project_whose_workspaces_are_archived_or_elsewhere_is_numbered() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
    workspace_of(&coordinator, 1, true);
    workspace_of(&coordinator, 2, false);
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), remove_project(1))
        .await
        .unwrap();
    assert!(coordinator.held().await.unwrap().projects.is_empty());
}

#[test]
fn a_project_is_held_only_by_its_own_live_workspaces() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry"), project(2, "api")]);
    workspace_of(&coordinator, 1, true);
    workspace_of(&coordinator, 2, false);
    let store = lock(&coordinator.store);
    assert!(holding(&store, project(1, "").id).unwrap().is_empty());
    let held = holding(&store, project(2, "").id).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].body.project, project(2, "").id);
}

#[tokio::test(start_paused = true)]
async fn a_rule_refusal_is_not_reported_while_another_task_waits_on_its_id() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
    let id = EditId::random();
    let _other = coordinator.wait_on(id);
    let made = coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            id,
            set_project(2, "foundry"),
        )
        .await;
    assert!(
        !matches!(made, Ok(_) | Err(CoordinatorError::Conflict { .. })),
        "{made:?}"
    );
    assert_eq!(coordinator.held().await.unwrap().projects.len(), 1);
}

#[tokio::test]
async fn the_acting_machine_refuses_to_list_a_machine_its_copy_shows_removed() {
    let (_dir, coordinator) = alone();
    let c = MachineId::random();
    let entry = |address: &str| Edit::SetMachine {
        machine: Machine {
            id: c,
            name: "c".into(),
            address: address.into(),
            key: Hex::default(),
        },
        protocol: None,
    };
    for edit in [entry("100.64.0.9"), Edit::RemoveMachine { id: c }] {
        coordinator
            .number(Some(EditId::random()), &edit)
            .await
            .unwrap_or_else(|_| panic!("not numbered"));
    }

    let again = coordinator
        .number(Some(EditId::random()), &entry("100.64.1.1"))
        .await;

    assert!(
        matches!(again, Err(Unnumbered::Breaks(_))),
        "a removed machine was listed again"
    );
    assert!(coordinator.held().await.unwrap().is_removed(c));
}

#[tokio::test]
async fn an_edit_with_no_id_from_an_older_machine_is_numbered_unchecked() {
    let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
    coordinator
        .number(None, &set_project(2, "foundry"))
        .await
        .unwrap_or_else(|_| panic!("not numbered"));
    assert_eq!(coordinator.held().await.unwrap().projects.len(), 2);
}

#[tokio::test]
async fn a_refusal_answered_with_its_field_ends_the_edit_with_that_field_and_one_without_has_none()
{
    for (field, conflict) in [
        (Some("template"), true),
        (None, true),
        (Some("login"), false),
        (None, false),
    ] {
        let (_dir, coordinator) = alone();
        let (peer, id) = (MachineId::random(), EditId::random());
        let _waiting = coordinator.wait_on(id);
        coordinator.sent_to(id, peer);
        coordinator.take_answer(
            id,
            Outcome::Refused {
                reason: "no".into(),
                conflict,
                field: field.map(str::to_owned),
                runs: Vec::new(),
            },
        );
        let made = coordinator
            .run_edit(None, Instant::now(), id, set_project(7, "p"))
            .await;
        match (made, conflict) {
            (Err(CoordinatorError::Conflict { field: given, .. }), true)
            | (Err(CoordinatorError::Refused { field: given, .. }), false) => {
                assert_eq!(given.as_deref(), field);
            }
            (other, _) => panic!("not that refusal: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_rule_refusal_answered_to_this_machine_keeps_the_runs_it_names() {
    let (_dir, coordinator) = alone();
    let (peer, id) = (MachineId::random(), EditId::random());
    let _waiting = coordinator.wait_on(id);
    coordinator.sent_to(id, peer);
    let runs = vec![
        UnendedRun {
            run: RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
            step: "stuck".into(),
        },
        UnendedRun {
            run: RunId::new("Trilogy-Care/portal", 915, 1).unwrap(),
            step: "pr-open".into(),
        },
    ];
    coordinator.take_answer(
        id,
        Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: Some("on".into()),
            runs: runs.clone(),
        },
    );
    let made = coordinator
        .run_edit(None, Instant::now(), id, set_project(7, "p"))
        .await;
    match made {
        Err(CoordinatorError::Conflict { runs: given, .. }) => assert_eq!(given, runs),
        other => panic!("not a rule refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_rule_refusal_answered_to_this_machine_ends_its_edit_as_a_rule_refusal() {
    let (_dir, coordinator) = alone();
    let (peer, id) = (MachineId::random(), EditId::random());
    let _waiting = coordinator.wait_on(id);
    coordinator.sent_to(id, peer);
    let refused = Outcome::Refused {
        reason: format!("{peer} holds another project with that name"),
        conflict: true,
        field: None,
        runs: Vec::new(),
    };
    coordinator.take_answer(id, refused);
    let made = coordinator
        .run_edit(None, Instant::now(), id, set_project(7, "p"))
        .await;
    assert_eq!(
        conflict(made),
        format!("{peer} holds another project with that name")
    );
}

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, Follows, HostKind, HostOptions, HostSettings, HostWorkspace,
    MachineHeld, NotHolding, ProjectFactory, ProjectHost, RunEvent, RunId, VimsOptions,
    VimsSettings,
};

use crate::factory::vims::fake::real;
use crate::factory::vims::{FakeVims, Reply};

struct Hosted {
    _dir: tempfile::TempDir,
    coordinator: Arc<Coordinator>,
    vims: Arc<FakeVims>,
}

fn fleet_vims() -> VimsSettings {
    VimsSettings {
        login: "tomkaczocha".into(),
        ..VimsSettings::default()
    }
}

fn portal() -> Project {
    Project {
        id: project(1, "").id,
        name: "portal".into(),
        repo: "https://github.com/Trilogy-Care/portal".into(),
        login: None,
    }
}

fn machine(n: u128) -> Machine {
    Machine {
        id: id(n),
        name: format!("m{n}"),
        address: format!("100.64.0.{n}"),
        key: Hex::default(),
    }
}

fn held_for(coordinator: &Coordinator, logins: &[&str]) {
    let me = coordinator.me;
    let mut store = lock(&coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    store
        .apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::Held(MachineHeld {
                    agents: Vec::new(),
                    unread_agents: Vec::new(),
                    claude_unnamed: false,
                    writes_lessons: false,
                    sandbox: None,
                    sandbox_reason: None,
                    vims: None,
                    logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                    skill: false,
                    default: None,
                    gateway: None,
                    review: false,
                    session_keys: None,
                    claude: None,
                    hub: None,
                    skipped: Vec::new(),
                    unheard: Vec::new(),
                    cli_updates: Vec::new(),
                    notify_webhook: None,
                    service_tokens: None,
                }),
            },
            me,
        )
        .unwrap();
}

fn hosted(change: impl FnOnce(&mut SharedSettings)) -> Hosted {
    hosted_over(change, |vims, _| vims)
}

fn hosted_over(
    change: impl FnOnce(&mut SharedSettings),
    wrap: impl FnOnce(Arc<FakeVims>, Arc<Mutex<Store>>) -> Arc<dyn Vims>,
) -> Hosted {
    hosted_limited(ASK_LIMIT, change, wrap)
}

fn hosted_limited(
    limit: Duration,
    change: impl FnOnce(&mut SharedSettings),
    wrap: impl FnOnce(Arc<FakeVims>, Arc<Mutex<Store>>) -> Arc<dyn Vims>,
) -> Hosted {
    let dir = tempfile::tempdir().unwrap();
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.path().join("foundry.db")).unwrap(),
    ));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let vims = Arc::new(FakeVims::new());
    let over = wrap(vims.clone(), store.clone());
    let coordinator = Arc::new(
        Coordinator::new(me, store, peers)
            .with_vims(over)
            .with_ask_limit(limit),
    );
    let mut held = SharedSettings {
        seq: 1,
        projects: vec![portal()],
        ..SharedSettings::default()
    };
    held.host
        .insert(HostKind::Vims, HostSettings::Vims(fleet_vims()));
    held.project_factory.insert(
        portal().id,
        ProjectFactory {
            logins: vec!["tomkaczocha".into()],
            ..ProjectFactory::default()
        },
    );
    change(&mut held);
    lock(&coordinator.store).apply_settings(held).unwrap();
    held_for(&coordinator, &["tomkaczocha"]);
    Hosted {
        _dir: dir,
        coordinator,
        vims,
    }
}

fn linked(vims: &FakeVims, login: &str) {
    vims.on(
        "github",
        Reply::ok(real::github(&[("Trilogy-Care", login)])),
    );
    vims.on("templates show", good_template());
}

fn good_template() -> Reply {
    Reply::ok(real::template(
        "portal",
        None,
        &[("Trilogy-Care/portal", "/w/portal")],
        Some(4),
    ))
}

fn host(on: bool, template: &str, gate: &str, login: &str) -> ProjectHost {
    ProjectHost {
        on,
        paused: false,
        login: login.into(),
        options: HostOptions::Vims(VimsOptions {
            template: template.into(),
            gate_template: gate.into(),
        }),
    }
}

fn host_edit(on: bool, template: &str, login: &str) -> Edit {
    Edit::SetProjectHost {
        project: portal().id,
        host: host(on, template, "", login),
    }
}

fn turn_on(template: &str) -> Edit {
    host_edit(true, template, "")
}

fn on_already(held: &mut SharedSettings) {
    held.project_host
        .insert(portal().id, host(true, "portal", "", "tomkaczocha"));
}

fn fleet_on(held: &mut SharedSettings) {
    held.project_factory.insert(
        portal().id,
        ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into()],
            ..ProjectFactory::default()
        },
    );
}

fn run_event(h: &Hosted, issue: u64, event: &str) {
    let me = h.coordinator.me;
    let mut store = lock(&h.coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    store
        .apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::RunEvent(RunEvent {
                    run: RunId::new("Trilogy-Care/portal", issue, 1).unwrap(),
                    generation: 1,
                    ts: "2026-10-04T10:00:00.000Z".into(),
                    ms: 0,
                    event: event.into(),
                    data: serde_json::json!({}),
                    cause: None,
                }),
            },
            me,
        )
        .unwrap();
}

fn store_status(
    h: &Hosted,
    writer: MachineId,
    version: u64,
    holds: bool,
    generation: u64,
    listed: bool,
) {
    let mut status = crate::factory::status::not_holding(
        portal().id,
        NotHolding::NoToken {
            login: String::new(),
        },
    );
    status.not_holding = None;
    status.holds = holds;
    status.generation = generation;
    if listed {
        status.to_remove = vec![HostWorkspace {
            kind: HostKind::Vims,
            run: RunId::new("Trilogy-Care/portal", 9, 1).unwrap(),
            name: "portal-9-build".into(),
            waits_on: None,
            on_host: None,
        }];
    }
    lock(&h.coordinator.store)
        .apply_factory(
            &FactoryRecord {
                owner: writer,
                version,
                body: FactoryBody::Status(status),
            },
            writer,
        )
        .unwrap();
}

fn store_to_remove(h: &Hosted, holds: bool, generation: u64) {
    let me = h.coordinator.me;
    let version = lock(&h.coordinator.store)
        .own_next_factory_version()
        .unwrap();
    store_status(h, me, version, holds, generation, true);
}

async fn refusal(h: &Hosted, edit: &Edit) -> (String, Option<&'static str>) {
    match h.coordinator.number(Some(EditId::random()), edit).await {
        Err(Unnumbered::Breaks(Refusal { why, field, .. })) => {
            for value in ["Trilogy-Care", "trilogy-care", "tomkaczocha", "portal"] {
                assert!(!why.contains(value), "{value} in {why}");
            }
            (why, field)
        }
        Err(Unnumbered::Store { .. }) => panic!("a store error"),
        Ok(_) => panic!("numbered an edit that breaks a rule"),
    }
}

async fn refused(h: &Hosted, edit: &Edit) -> String {
    refusal(h, edit).await.0
}

async fn numbered_ok(h: &Hosted, edit: &Edit) {
    match h.coordinator.number(Some(EditId::random()), edit).await {
        Ok(_) => {}
        Err(Unnumbered::Breaks(Refusal { why, .. })) => panic!("refused: {why}"),
        Err(Unnumbered::Store { .. }) => panic!("a store error"),
    }
}

async fn stored_host(h: &Hosted) -> Option<ProjectHost> {
    h.coordinator
        .held()
        .await
        .unwrap()
        .project_host
        .get(&portal().id)
        .cloned()
}

#[tokio::test]
async fn a_turn_on_that_passes_every_rule_is_numbered_with_the_fleet_login_written() {
    let h = hosted(|held| held.machines = vec![machine(5)]);
    lock(&h.coordinator.speaks).insert(id(5), OVERFLOW_SINCE);
    linked(&h.vims, "tomkaczocha");
    run_event(&h, 3, "finished");
    numbered_ok(&h, &turn_on("portal")).await;
    let stored = stored_host(&h).await.unwrap();
    assert!(stored.on);
    assert_eq!(stored.login, "tomkaczocha");
    assert_eq!(h.vims.calls().len(), 2);
}

#[tokio::test]
async fn a_turn_on_is_numbered_with_a_listed_machine_on_overflow_since_or_above() {
    for speaks in [OVERFLOW_SINCE, OVERFLOW_SINCE + 1] {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        lock(&h.coordinator.speaks).insert(id(5), speaks);
        linked(&h.vims, "tomkaczocha");
        run_event(&h, 3, "finished");
        numbered_ok(&h, &turn_on("portal")).await;
        assert!(stored_host(&h).await.unwrap().on);
    }
}

#[tokio::test]
async fn the_login_written_at_turn_on_is_the_fleets_not_the_edits() {
    let h = hosted(|held| {
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                login: "robot".into(),
                ..fleet_vims()
            }),
        );
        held.project_factory.insert(
            portal().id,
            ProjectFactory {
                logins: vec!["robot".into()],
                ..ProjectFactory::default()
            },
        );
    });
    held_for(&h.coordinator, &["robot"]);
    linked(&h.vims, "robot");
    numbered_ok(&h, &host_edit(true, "portal", "ROBOT")).await;
    assert_eq!(stored_host(&h).await.unwrap().login, "robot");
}

#[tokio::test]
async fn turning_vims_on_is_refused_while_a_listed_machines_protocol_is_not_known() {
    let h = hosted(|held| held.machines = vec![machine(5)]);
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("on"));
    assert!(why.contains("protocol"), "{why}");
    assert!(why.contains("not known"), "{why}");
    assert!(h.vims.calls().is_empty());
}

async fn link_from(h: &Hosted, n: u128, protocol: u16) -> Conn {
    let (here, there) = Conn::pair();
    let peers = h.coordinator.peers.clone();
    tokio::spawn(async move { peers.accept(here).await });
    let hello = foundry_proto::messages::PeerMessage::Hello {
        protocol,
        machine: id(n),
        versions: BTreeMap::new(),
        factory_versions: BTreeMap::new(),
        newer_kinds: None,
    };
    there
        .send
        .send(serde_json::to_string(&hello).unwrap())
        .await
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while h.coordinator.peers.protocols().get(&id(n)) != Some(&protocol) {
        assert!(
            Instant::now() < until,
            "the link from machine {n} never opened"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    there
}

#[tokio::test]
async fn turning_vims_on_is_refused_while_a_listed_machines_open_link_speaks_below_overflow_since()
{
    let h = hosted(|held| held.machines = vec![machine(5)]);
    lock(&h.coordinator.speaks).insert(id(5), OVERFLOW_SINCE);
    let _link = link_from(&h, 5, MIN_PROTOCOL).await;
    linked(&h.vims, "tomkaczocha");
    let why = refused(&h, &turn_on("portal")).await;
    assert!(why.contains(&id(5).to_string()), "{why}");
    assert!(why.contains(&format!("protocol {MIN_PROTOCOL}")), "{why}");
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_listed_machines_open_link_in_overflow_since_lets_a_turn_on_go_on_over_an_older_copy() {
    let h = hosted(|held| held.machines = vec![machine(5)]);
    lock(&h.coordinator.speaks).insert(id(5), MIN_PROTOCOL);
    let _link = link_from(&h, 5, OVERFLOW_SINCE).await;
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &turn_on("portal")).await;
    assert!(stored_host(&h).await.unwrap().on);
}

#[tokio::test]
async fn turning_vims_on_with_a_blank_template_is_refused() {
    let h = hosted(|_| {});
    for blank in ["", "  "] {
        let (why, field) = refusal(&h, &turn_on(blank)).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("blank template"), "{why}");
    }
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn an_edit_that_leaves_vims_on_with_a_blank_template_is_refused() {
    let h = hosted(on_already);
    let (why, field) = refusal(&h, &host_edit(true, "", "")).await;
    assert_eq!(field, Some("template"));
    assert!(why.contains("blank template"), "{why}");
}

#[tokio::test]
async fn vims_is_turned_on_for_a_github_project_of_an_owner_no_setting_names() {
    let h = hosted(|held| {
        held.machines = vec![machine(5)];
        held.projects[0].repo = "https://github.com/Acme/widget".into();
    });
    lock(&h.coordinator.speaks).insert(id(5), OVERFLOW_SINCE);
    h.vims.on(
        "github",
        Reply::ok(real::github(&[("Acme", "tomkaczocha")])),
    );
    h.vims.on(
        "templates show",
        Reply::ok(real::template(
            "portal",
            None,
            &[("Acme/widget", "/w/widget")],
            Some(4),
        )),
    );
    run_event(&h, 3, "finished");
    numbered_ok(&h, &host_edit(false, "portal", "")).await;
    numbered_ok(&h, &turn_on("portal")).await;
    assert!(stored_host(&h).await.unwrap().on);
}

#[tokio::test]
async fn a_host_setting_for_a_repo_that_is_not_on_github_is_refused_with_no_field() {
    let h = hosted(|held| {
        held.projects[0].repo = "https://example.invalid/portal.git".into();
    });
    for edit in [turn_on("portal"), host_edit(false, "portal", "")] {
        let (why, field) = refusal(&h, &edit).await;
        assert_eq!(why, rules::NOT_ON_GITHUB);
        assert_eq!(field, None);
    }
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_host_setting_edit_is_never_refused_for_owners() {
    let h = hosted(on_already);
    let edit = Edit::SetHost {
        settings: HostSettings::Vims(VimsSettings {
            login: "tomkaczocha".into(),
            vcpu_limit: 16,
            ..VimsSettings::default()
        }),
    };
    numbered_ok(&h, &edit).await;
}

#[tokio::test]
async fn a_host_setting_for_a_project_the_copy_does_not_hold_is_refused() {
    let h = hosted(|_| {});
    let edit = Edit::SetProjectHost {
        project: project(9, "").id,
        host: host(false, "portal", "", ""),
    };
    let (why, field) = refusal(&h, &edit).await;
    assert_eq!(field, None);
    assert!(
        why.contains("holds no project for that host setting"),
        "{why}"
    );
}

#[tokio::test]
async fn turning_vims_on_is_numbered_while_the_project_has_a_fleet_run_that_has_not_ended() {
    let h = hosted(|_| {});
    run_event(&h, 3, "step_changed");
    run_event(&h, 4, "finished");
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &turn_on("portal")).await;
    assert!(stored_host(&h).await.unwrap().on);
}

#[tokio::test]
async fn turning_vims_on_is_refused_while_this_machine_holds_no_token_for_the_fleet_login() {
    let h = hosted(|_| {});
    held_for(&h.coordinator, &["someone-else"]);
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("login"));
    assert!(why.contains("github:<login>"), "{why}");
    assert!(why.contains("host:vims.login"), "{why}");
    assert!(h.vims.calls().is_empty());
    held_for(&h.coordinator, &["TomKaczocha"]);
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &turn_on("portal")).await;
}

#[tokio::test]
async fn turning_vims_on_with_a_blank_fleet_login_is_refused() {
    let h = hosted(|held| {
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                login: " ".into(),
                ..fleet_vims()
            }),
        );
    });
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("login"));
    assert_eq!(why, rules::NO_FLEET_LOGIN);
}

#[tokio::test]
async fn turning_vims_on_is_refused_unless_vims_names_the_fleet_login_for_the_owner() {
    let h = hosted(|_| {});
    linked(&h.vims, "someone-else");
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("login"));
    assert!(why.contains("host:vims.login"), "{why}");
    assert!(why.contains("Vims"), "{why}");
    assert!(stored_host(&h).await.is_none());
}

#[tokio::test]
async fn turning_vims_on_is_refused_for_a_template_vims_does_not_have() {
    let h = hosted(|_| {});
    h.vims.on(
        "github",
        Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
    );
    h.vims
        .on("templates show", Reply::refused("NOT_FOUND", "no such"));
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("template"));
    assert!(why.contains("the template does not exist on Vims"), "{why}");
}

#[tokio::test]
async fn turning_vims_on_is_refused_for_a_retired_template_or_one_for_another_repo() {
    for (answer, words) in [
        (
            Reply::ok(real::retired(&real::template(
                "t",
                None,
                &[("Trilogy-Care/portal", "/w")],
                Some(4),
            ))),
            "the template is retired",
        ),
        (
            Reply::ok(real::template(
                "t",
                None,
                &[("Trilogy-Care/other", "/w")],
                Some(4),
            )),
            "the template does not have the project's repo as its source",
        ),
    ] {
        let h = hosted(|_| {});
        h.vims.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
        );
        h.vims.on("templates show", answer);
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains(words), "{why}");
    }
}

#[tokio::test]
async fn the_gate_template_is_checked_too() {
    use crate::factory::vims::rules::testing::ByTemplate;
    let h = hosted_over(
        |_| {},
        |_, _| {
            let github = FakeVims::new();
            linked(&github, "tomkaczocha");
            let template = |reply| {
                let fake = FakeVims::new();
                fake.on("templates show", reply);
                fake
            };
            Arc::new(ByTemplate {
                github,
                templates: [
                    ("portal".to_owned(), template(good_template())),
                    ("gate".to_owned(), template(Reply::refused("NOT_FOUND", ""))),
                ]
                .into(),
            })
        },
    );
    let edit = Edit::SetProjectHost {
        project: portal().id,
        host: host(true, "portal", "gate", ""),
    };
    let (why, field) = refusal(&h, &edit).await;
    assert_eq!(field, Some("gate_template"));
    assert!(
        why.contains("the gate template does not exist on Vims"),
        "{why}"
    );
}

#[tokio::test]
async fn turning_vims_on_is_refused_for_a_template_that_gives_no_vcpu() {
    let h = hosted(|_| {});
    h.vims.on(
        "github",
        Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
    );
    h.vims.on(
        "templates show",
        Reply::ok(real::template(
            "t",
            None,
            &[("Trilogy-Care/portal", "/w")],
            None,
        )),
    );
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("template"));
    assert!(why.contains("the template gives no vCPU"), "{why}");
    assert!(stored_host(&h).await.is_none());
}

#[tokio::test]
async fn a_vims_that_cannot_be_asked_refuses_the_turn_on_without_its_error() {
    let h = hosted(|_| {});
    h.vims.on("github", Reply::not_run("vims is gone"));
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("on"));
    assert!(why.contains("Vims could not be asked"), "{why}");
    assert!(!why.contains("vims is gone"), "{why}");
}

#[tokio::test]
async fn a_coordinator_with_no_vims_client_refuses_a_turn_on_that_needs_to_ask() {
    let (_dir, coordinator) = alone();
    let mut held = SharedSettings {
        seq: 1,
        projects: vec![portal()],
        ..SharedSettings::default()
    };
    held.project_host.clear();
    held.host
        .insert(HostKind::Vims, HostSettings::Vims(fleet_vims()));
    held.project_factory.insert(
        portal().id,
        ProjectFactory {
            logins: vec!["tomkaczocha".into()],
            ..ProjectFactory::default()
        },
    );
    lock(&coordinator.store).apply_settings(held).unwrap();
    held_for(&coordinator, &["tomkaczocha"]);
    match coordinator
        .number(Some(EditId::random()), &turn_on("portal"))
        .await
    {
        Err(Unnumbered::Breaks(Refusal { why, field, .. })) => {
            assert!(why.contains("no Vims client"), "{why}");
            assert_eq!(field, Some("on"));
        }
        _ => panic!("not refused"),
    }
}

#[tokio::test]
async fn an_answer_from_vims_for_another_turn_on_is_not_used() {
    let h = hosted(|_| {});
    let store = lock(&h.coordinator.store);
    let held = store.settings().unwrap();
    let rules = |vims| Facts {
        me: h.coordinator.me,
        protocols: [(h.coordinator.me, MIN_PROTOCOL)].into(),
        now: 0,
        vims,
        sender_speaks: None,
    };
    let asks = match breaks(&store, &held, &turn_on("portal"), &rules(None)).unwrap() {
        Verdict::Ask(asks) => asks,
        _ => panic!("not asked"),
    };
    let mut stale = asks.clone();
    stale.template = "another".into();
    let verdict = breaks(
        &store,
        &held,
        &turn_on("portal"),
        &rules(Some((stale, Ok(())))),
    );
    assert!(matches!(verdict.unwrap(), Verdict::Ask(again) if again == asks));
    let verdict = breaks(
        &store,
        &held,
        &turn_on("portal"),
        &rules(Some((asks.clone(), Ok(())))),
    );
    assert!(matches!(verdict.unwrap(), Verdict::Holds(_)));
    let verdict = breaks(
        &store,
        &held,
        &turn_on("portal"),
        &rules(Some((
            asks,
            Err(Refusal::of("cannot turn vims on: no", Some("login"))),
        ))),
    );
    assert!(matches!(
        verdict.unwrap(),
        Verdict::Breaks(Refusal { why, field: Some("login"), .. }) if why.contains("no")
    ));
}

#[tokio::test]
async fn turning_vims_off_is_refused_while_a_run_has_not_ended() {
    let h = hosted(on_already);
    run_event(&h, 3, "pr_opened");
    let (why, field) = refusal(&h, &host_edit(false, "portal", "")).await;
    assert_eq!(field, Some("on"));
    assert!(why.contains("a run that has not ended"), "{why}");
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn turning_vims_off_or_changing_a_template_is_refused_while_a_workspace_is_to_be_removed() {
    let h = hosted(on_already);
    store_to_remove(&h, true, 3);
    for (edit, named) in [
        (host_edit(false, "portal", ""), "on"),
        (host_edit(true, "other", ""), "template"),
    ] {
        let (why, field) = refusal(&h, &edit).await;
        assert_eq!(field, Some(named));
        assert!(why.contains("still to be removed"), "{why}");
    }
}

#[tokio::test]
async fn a_workspace_listed_by_a_status_that_does_not_hold_the_lease_is_not_waited_on() {
    let h = hosted(on_already);
    store_to_remove(&h, false, 9);
    numbered_ok(&h, &host_edit(false, "portal", "")).await;
}

#[tokio::test]
async fn turning_vims_off_with_every_run_ended_and_no_workspace_left_is_numbered() {
    let h = hosted(on_already);
    run_event(&h, 3, "step_changed");
    run_event(&h, 3, "finished");
    numbered_ok(&h, &host_edit(false, "portal", "")).await;
    let stored = stored_host(&h).await.unwrap();
    assert!(!stored.on);
    assert_eq!(stored.login, "tomkaczocha");
}

#[tokio::test]
async fn an_edit_that_keeps_vims_on_and_its_templates_is_numbered_while_a_run_is_live() {
    let h = hosted(on_already);
    run_event(&h, 3, "step_changed");
    store_to_remove(&h, true, 3);
    let mut host = host(true, "portal", "", "");
    host.paused = true;
    let edit = Edit::SetProjectHost {
        project: portal().id,
        host,
    };
    numbered_ok(&h, &edit).await;
    let stored = stored_host(&h).await.unwrap();
    assert!(stored.paused);
    assert_eq!(stored.login, "tomkaczocha");
}

#[tokio::test]
async fn removing_a_project_is_refused_while_its_vims_switch_is_on() {
    let h = hosted(on_already);
    let why = refused(&h, &remove_project(1)).await;
    assert!(why.contains("while its vims switch is on"), "{why}");
    assert_eq!(h.coordinator.held().await.unwrap().projects.len(), 1);
}

#[tokio::test]
async fn removing_a_project_is_refused_while_a_workspace_is_to_be_removed() {
    let h = hosted(|_| {});
    store_to_remove(&h, true, 2);
    let why = refused(&h, &remove_project(1)).await;
    assert!(why.contains("still to be removed"), "{why}");
}

#[tokio::test]
async fn removing_a_project_with_vims_off_and_nothing_to_remove_is_numbered() {
    let h = hosted(|_| {});
    numbered_ok(&h, &remove_project(1)).await;
    assert!(h.coordinator.held().await.unwrap().projects.is_empty());
}

#[tokio::test]
async fn the_fleet_switch_is_turned_on_while_the_vims_switch_is_on_with_the_vims_login_alone() {
    let h = hosted(on_already);
    let with = |logins: &[&str]| Edit::SetProjectFactory {
        project: portal().id,
        factory: ProjectFactory {
            on: true,
            logins: logins.iter().map(|l| (*l).to_owned()).collect(),
            ..ProjectFactory::default()
        },
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    };
    let (why, field) = refusal(&h, &with(&["someone"])).await;
    assert_eq!(field, Some("logins"));
    assert!(why.contains("host:vims.login alone"), "{why}");
    numbered_ok(&h, &with(&["tomkaczocha"])).await;
    let off = Edit::SetProjectFactory {
        project: portal().id,
        factory: ProjectFactory::default(),
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    };
    numbered_ok(&h, &off).await;
}

#[tokio::test]
async fn the_vims_switch_is_turned_on_while_the_fleet_switch_is_on() {
    let h = hosted(fleet_on);
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &turn_on("portal")).await;
    assert!(stored_host(&h).await.unwrap().on);
}

#[tokio::test]
async fn a_vims_projects_login_cannot_be_edited_directly() {
    let h = hosted(on_already);
    let (why, field) = refusal(&h, &host_edit(true, "portal", "mallory")).await;
    assert_eq!(field, Some("login"));
    assert!(why.contains("login"), "{why}");
    assert!(why.contains("host:vims.login"), "{why}");
    assert_eq!(
        refusal(&h, &host_edit(false, "portal", "mallory")).await.1,
        Some("login")
    );
    let fresh = hosted(|_| {});
    let why = refused(&fresh, &host_edit(true, "portal", "mallory")).await;
    assert!(why.contains("host:vims.login"), "{why}");
}

#[tokio::test]
async fn an_edit_that_gives_the_stored_login_or_none_keeps_it() {
    for login in ["", "tomkaczocha", "TOMKACZOCHA"] {
        let h = hosted(on_already);
        let mut host = host(true, "portal", "", login);
        host.paused = true;
        let edit = Edit::SetProjectHost {
            project: portal().id,
            host,
        };
        numbered_ok(&h, &edit).await;
        assert_eq!(stored_host(&h).await.unwrap().login, "tomkaczocha");
    }
}

fn set_repo(repo: &str) -> Edit {
    Edit::SetProject {
        project: Project {
            repo: repo.into(),
            ..portal()
        },
    }
}

fn off_already(held: &mut SharedSettings) {
    held.project_host
        .insert(portal().id, host(false, "portal", "", "tomkaczocha"));
}

#[tokio::test]
async fn a_projects_repo_cannot_change_while_its_vims_switch_is_on() {
    let h = hosted(on_already);
    let why = refused(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
    assert!(why.contains("change a project's repo"), "{why}");
    assert!(why.contains("vims switch is on"), "{why}");
    for same in [
        "https://github.com/trilogy-care/PORTAL.git",
        "git@github.com:Trilogy-Care/portal.git",
    ] {
        numbered_ok(&h, &set_repo(same)).await;
    }
}

#[tokio::test]
async fn a_projects_repo_cannot_change_while_a_workspace_is_to_be_removed() {
    let h = hosted(|_| {});
    store_to_remove(&h, true, 2);
    let why = refused(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
    assert!(why.contains("change a project's repo"), "{why}");
    assert!(why.contains("still to be removed"), "{why}");
}

fn store_host_run(h: &Hosted, workspaces: usize) {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun, VimsWorkspace, WorkspaceRole};
    let me = h.coordinator.me;
    let mut store = lock(&h.coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    let workspace = VimsWorkspace {
        role: WorkspaceRole::Build,
        source: "golden:aa".into(),
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        setup: vec![],
        attempts: [("create".to_owned(), 1), ("stop".to_owned(), 1)].into(),
        vims_id: Some("wsp_1".into()),
        session: None,
        model: None,
        effort: None,
        launch: None,
        sleep_starts: Default::default(),
        gate_source: None,
        provisions: None,
        gate_path: None,
        grant_connection: None,
        rederived: false,
        vcpu: None,
    };
    store
        .apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::HostRun(HostRun {
                    run: RunId::new("Trilogy-Care/portal", 9, 1).unwrap(),
                    generation: 3,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: vec![workspace; workspaces],
                        excused: Vec::new(),
                        turn_mode: Default::default(),
                        placed_by: None,
                    }),
                }),
            },
            me,
        )
        .unwrap();
}

#[tokio::test]
async fn a_workspace_the_host_run_records_still_hold_is_left_on_the_host_whatever_the_status_says()
{
    let h = hosted(on_already);
    run_event(&h, 9, "finished");
    store_status(&h, h.coordinator.me, 1, true, 3, false);
    store_host_run(&h, 1);
    for edit in [host_edit(false, "portal", ""), host_edit(true, "other", "")] {
        let why = refused(&h, &edit).await;
        assert!(why.contains("still to be removed"), "{why}");
    }
    let h = hosted(|_| {});
    store_host_run(&h, 1);
    for edit in [
        remove_project(1),
        set_repo("https://github.com/Trilogy-Care/other"),
    ] {
        let why = refused(&h, &edit).await;
        assert!(why.contains("still to be removed"), "{why}");
    }
    store_host_run(&h, 0);
    numbered_ok(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
}

#[tokio::test]
async fn a_projects_repo_changes_with_vims_off_and_nothing_to_remove() {
    for off in [false, true] {
        let h = hosted(|held| {
            if off {
                off_already(held);
            }
        });
        numbered_ok(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
        let held = h.coordinator.held().await.unwrap();
        assert_eq!(
            held.projects[0].repo,
            "https://github.com/Trilogy-Care/other"
        );
    }
}

#[tokio::test]
async fn the_workspace_to_remove_is_read_at_the_highest_generation_that_holds() {
    let (a, b) = (id(7), id(8));
    let h = hosted(on_already);
    store_status(&h, a, 1, true, 2, true);
    store_status(&h, b, 1, true, 3, false);
    numbered_ok(&h, &host_edit(false, "portal", "")).await;
    let h = hosted(on_already);
    store_status(&h, a, 1, true, 3, true);
    store_status(&h, b, 1, true, 2, false);
    let why = refused(&h, &host_edit(false, "portal", "")).await;
    assert!(why.contains("still to be removed"), "{why}");
}

#[tokio::test]
async fn a_host_setting_that_is_off_does_not_hold_back_a_removal_or_a_fleet_switch() {
    let h = hosted(off_already);
    let on = Edit::SetProjectFactory {
        project: portal().id,
        factory: ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into()],
            ..ProjectFactory::default()
        },
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    };
    numbered_ok(&h, &on).await;
    numbered_ok(&h, &remove_project(1)).await;
    assert!(h.coordinator.held().await.unwrap().projects.is_empty());
}

#[tokio::test]
async fn a_turn_on_that_carries_the_stored_login_is_accepted_and_the_fleets_is_written() {
    let h = hosted(|held| {
        held.project_host
            .insert(portal().id, host(false, "portal", "", "legacy"));
    });
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &host_edit(true, "portal", "legacy")).await;
    assert_eq!(stored_host(&h).await.unwrap().login, "tomkaczocha");
    let h = hosted(|_| {});
    let why = refused(&h, &host_edit(true, "portal", "mallory")).await;
    assert!(why.contains("host:vims.login"), "{why}");
}

#[tokio::test]
async fn a_template_name_that_starts_with_a_dash_is_refused_without_asking_vims() {
    let h = hosted(|_| {});
    for (template, gate, named) in [
        ("-x", "", "template"),
        ("--help", "", "template"),
        ("-x", "gate", "template"),
        ("portal", "-gate", "gate_template"),
        ("-x", "-gate", "gate_template"),
    ] {
        let edit = Edit::SetProjectHost {
            project: portal().id,
            host: host(true, template, gate, ""),
        };
        let (why, field) = refusal(&h, &edit).await;
        assert_eq!(field, Some(named));
        assert!(why.contains("starts with `-`"), "{why}");
        assert!(why.contains("template"), "{why}");
    }
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_vims_that_does_not_answer_in_time_refuses_the_turn_on_and_does_not_hang_it() {
    use crate::factory::vims::rules::testing::Slow;
    let h = hosted_limited(
        Duration::from_millis(50),
        |_| {},
        |vims, _| {
            linked(&vims, "tomkaczocha");
            Arc::new(Slow {
                inner: vims,
                delay: Duration::from_millis(600),
            })
        },
    );
    let started = std::time::Instant::now();
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("on"));
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(why.contains("did not answer in time"), "{why}");
    assert!(stored_host(&h).await.is_none());
}

#[tokio::test]
async fn vims_is_asked_once_across_the_rounds_of_an_edit_that_waits() {
    let h = hosted(|_| {});
    linked(&h.vims, "someone-else");
    let id = EditId::random();
    let _other = h.coordinator.wait_on(id);
    let waited = tokio::time::timeout(
        Duration::from_millis(1000),
        h.coordinator.edit_from(
            Some(MachineId::random()),
            Instant::now(),
            id,
            turn_on("portal"),
        ),
    )
    .await;
    assert!(waited.is_err(), "the edit went on waiting");
    assert_eq!(h.vims.calls().len(), 2, "{:?}", h.vims.calls());
}

#[tokio::test]
async fn factory_logins_changed_while_vims_is_asked_refuse_the_turn_on() {
    use crate::factory::vims::rules::testing::Hooked;
    let h = hosted_over(
        |_| {},
        |vims, store| {
            linked(&vims, "tomkaczocha");
            Arc::new(Hooked {
                inner: vims,
                hook: Box::new(move || {
                    let mut store = lock(&store);
                    let mut held = store.settings().unwrap();
                    fleet_on(&mut held);
                    if let Some(factory) = held.project_factory.get_mut(&portal().id) {
                        factory.logins = vec!["someone".into()];
                    }
                    held.seq += 1;
                    store.apply_settings(held).unwrap();
                }),
            })
        },
    );
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("on"));
    assert_eq!(why, rules::LOGINS_NOT_ALONE);
    assert!(stored_host(&h).await.is_none());
}

#[tokio::test]
async fn a_project_that_changes_under_every_ask_is_refused_after_the_ask_limit() {
    use crate::factory::vims::rules::testing::Hooked;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let h = hosted_over(
        |_| {},
        |vims, store| {
            for _ in 0..=ASKS {
                linked(&vims, "tomkaczocha");
            }
            let calls = AtomicUsize::new(0);
            Arc::new(Hooked {
                inner: vims,
                hook: Box::new(move || {
                    let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                    let mut store = lock(&store);
                    let mut held = store.settings().unwrap();
                    held.projects[0].repo = format!("https://github.com/Trilogy-Care/p{n}");
                    held.seq += 1;
                    store.apply_settings(held).unwrap();
                }),
            })
        },
    );
    let (why, field) = refusal(&h, &turn_on("portal")).await;
    assert_eq!(field, Some("on"));
    assert!(why.contains("changed while Vims was asked"), "{why}");
    let asks = h
        .vims
        .calls()
        .iter()
        .filter(|call| call.command() == "github")
        .count();
    assert_eq!(asks, ASKS);
    assert!(stored_host(&h).await.is_none());
}

fn templates_edit(template: &str, gate: &str, paused: bool) -> Edit {
    let mut host = host(true, template, gate, "");
    host.paused = paused;
    Edit::SetProjectHost {
        project: portal().id,
        host,
    }
}

#[tokio::test]
async fn a_template_name_that_starts_with_a_dash_is_refused_while_vims_is_on_without_asking() {
    let h = hosted(on_already);
    for (template, gate, named) in [
        ("-x", "", "template"),
        ("-x", "gate", "template"),
        ("portal", "--gate", "gate_template"),
        ("-x", "--gate", "gate_template"),
    ] {
        let (why, field) = refusal(&h, &templates_edit(template, gate, false)).await;
        assert_eq!(field, Some(named));
        assert!(why.contains("starts with `-`"), "{why}");
    }
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_template_changed_while_vims_is_on_is_checked_with_vims() {
    for (answer, words) in [
        (
            Reply::refused("NOT_FOUND", ""),
            "the template does not exist on Vims",
        ),
        (
            Reply::ok(real::retired(&real::template(
                "t",
                None,
                &[("Trilogy-Care/portal", "/w")],
                Some(4),
            ))),
            "the template is retired",
        ),
    ] {
        let h = hosted(on_already);
        h.vims.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
        );
        h.vims.on("templates show", answer);
        let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains(words), "{why}");
        let held = stored_host(&h).await.unwrap();
        assert_eq!(
            held.options,
            HostOptions::Vims(VimsOptions {
                template: "portal".into(),
                gate_template: String::new()
            })
        );
    }
    let h = hosted(on_already);
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &templates_edit("other", "", false)).await;
    assert_eq!(h.vims.calls().len(), 1);
}

#[tokio::test]
async fn a_gate_template_changed_while_vims_is_on_is_checked_with_vims() {
    use crate::factory::vims::rules::testing::ByTemplate;
    let h = hosted_over(on_already, |_, _| {
        let github = FakeVims::new();
        linked(&github, "tomkaczocha");
        let template = |reply| {
            let fake = FakeVims::new();
            fake.on("templates show", reply);
            fake
        };
        Arc::new(ByTemplate {
            github,
            templates: [
                ("portal".to_owned(), template(good_template())),
                ("gate".to_owned(), template(Reply::refused("NOT_FOUND", ""))),
            ]
            .into(),
        })
    });
    let (why, field) = refusal(&h, &templates_edit("portal", "gate", false)).await;
    assert_eq!(field, Some("gate_template"));
    assert!(
        why.contains("the gate template does not exist on Vims"),
        "{why}"
    );
}

#[tokio::test]
async fn an_edit_that_changes_only_pause_while_vims_is_on_asks_vims_nothing() {
    let h = hosted(on_already);
    numbered_ok(&h, &templates_edit("portal", "", true)).await;
    assert!(stored_host(&h).await.unwrap().paused);
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_workspace_is_waited_on_only_from_a_status_that_holds_the_lease() {
    let h = hosted(on_already);
    store_status(&h, id(7), 1, false, 5, false);
    store_status(&h, id(8), 1, true, 2, true);
    let (why, field) = refusal(&h, &host_edit(false, "portal", "")).await;
    assert_eq!(field, Some("on"));
    assert!(why.contains("still to be removed"), "{why}");
}

#[tokio::test]
async fn a_template_change_asks_vims_about_the_templates_only() {
    let h = hosted(on_already);
    linked(&h.vims, "tomkaczocha");
    numbered_ok(&h, &templates_edit("other", "", false)).await;
    let calls = h.vims.calls();
    assert!(
        calls.iter().all(|call| call.command() == "templates show"),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_template_change_vims_cannot_be_asked_about_names_the_template() {
    let h = hosted(on_already);
    h.vims.on("templates show", Reply::not_run("vims is gone"));
    let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
    assert!(why.contains("Vims could not be asked"), "{why}");
    assert_eq!(field, Some("template"));
}

#[tokio::test]
async fn a_template_change_is_numbered_for_a_project_whose_login_is_not_the_fleets() {
    let h = hosted(|held| {
        on_already(held);
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                login: "robot".into(),
                ..fleet_vims()
            }),
        );
    });
    h.vims.on("templates show", good_template());
    numbered_ok(&h, &templates_edit("other", "", false)).await;
    let stored = stored_host(&h).await.unwrap();
    assert_eq!(stored.login, "tomkaczocha");
    assert_eq!(
        stored.options,
        HostOptions::Vims(VimsOptions {
            template: "other".into(),
            gate_template: String::new()
        })
    );
}

#[tokio::test]
async fn a_refused_template_change_says_so_in_its_lead() {
    let h = hosted(on_already);
    h.vims.on(
        "templates show",
        Reply::ok(real::retired(&real::template(
            "t",
            None,
            &[("Trilogy-Care/portal", "/w")],
            Some(4),
        ))),
    );
    let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
    assert_eq!(field, Some("template"));
    assert_eq!(
        why,
        "cannot change the vims templates: the template is retired"
    );
    let why = refused(&h, &templates_edit("-other", "", false)).await;
    assert!(why.starts_with("cannot change the vims templates"), "{why}");
}

#[tokio::test]
async fn a_template_change_is_numbered_with_a_listed_machine_at_the_floor() {
    let h = hosted(|held| {
        on_already(held);
        held.machines = vec![machine(5)];
    });
    lock(&h.coordinator.speaks).insert(id(5), MIN_PROTOCOL);
    h.vims.on("templates show", good_template());
    numbered_ok(&h, &templates_edit("other", "", false)).await;
}

#[tokio::test]
async fn turning_vims_off_is_numbered_whatever_templates_the_edit_carries_and_asks_nothing() {
    for (template, gate) in [("", ""), ("other", "gate")] {
        let h = hosted(on_already);
        let edit = Edit::SetProjectHost {
            project: portal().id,
            host: host(false, template, gate, ""),
        };
        numbered_ok(&h, &edit).await;
        assert!(!stored_host(&h).await.unwrap().on);
        assert!(h.vims.calls().is_empty());
    }
}

#[tokio::test]
async fn a_non_holding_status_at_the_holders_generation_does_not_hold_back_an_edit() {
    let h = hosted(on_already);
    store_status(&h, id(7), 1, true, 3, false);
    store_status(&h, id(8), 1, false, 3, true);
    numbered_ok(&h, &host_edit(false, "portal", "")).await;
    assert!(!stored_host(&h).await.unwrap().on);
}

mod schedules;

mod schedule_changes;

mod schedule_effort;

mod vims_defaults {
    use super::*;

    #[tokio::test]
    async fn turning_vims_on_while_host_vims_is_unset_is_refused_for_its_blank_login() {
        let h = hosted(|held| {
            held.host.remove(&HostKind::Vims);
        });
        linked(&h.vims, "tomkaczocha");
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(why, rules::NO_FLEET_LOGIN);
        assert_eq!(field, Some(field::LOGIN));
        assert!(h.vims.calls().is_empty());
        assert_eq!(stored_host(&h).await, None);
    }
}

mod overflow;

mod merge_queue_turned_on {
    use foundry_proto::factory::{MergeQueue, ProjectQueue};
    use foundry_proto::messages::MERGE_QUEUE_SINCE;

    use super::*;

    fn pid() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(7))
    }

    const BELOW: u16 = MERGE_QUEUE_SINCE - 1;

    fn facts(protocols: &[(u128, u16)]) -> Facts {
        Facts {
            me: id(A),
            protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
            now: 0,
            vims: None,
            sender_speaks: None,
        }
    }

    fn in_mode(merge_queue: MergeQueue) -> ProjectFactory {
        ProjectFactory::default().with_queue(ProjectQueue {
            merge_queue,
            release_manager: true,
        })
    }

    fn holding(mode: MergeQueue) -> SharedSettings {
        let mut held = base();
        held.project_factory.insert(pid(), in_mode(mode));
        held
    }

    fn sent(mode: MergeQueue, fields: &[&str]) -> Edit {
        Edit::SetProjectFactory {
            project: pid(),
            factory: in_mode(mode),
            fields: fields.iter().map(|field| (*field).to_owned()).collect(),
            keeps: KeptFactory::default(),
        }
    }

    fn turned(mode: MergeQueue) -> Edit {
        sent(mode, &[ProjectFactory::MERGE_QUEUE])
    }

    fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<(), Refusal> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        match breaks(&store, held, edit, facts).unwrap() {
            Verdict::Holds(_) => Ok(()),
            Verdict::Breaks(refusal) => Err(refusal),
            Verdict::Ask(_) | Verdict::Removes { .. } => panic!("asked for more"),
        }
    }

    #[test]
    fn a_queue_is_not_turned_on_while_a_listed_machine_is_below_merge_queue_since() {
        let name = base().machine_name(id(B));
        for mode in [MergeQueue::Press, MergeQueue::Auto] {
            for protocols in [&[(A, MERGE_QUEUE_SINCE), (B, BELOW)][..], &[]] {
                let held = holding(MergeQueue::Off);
                let refusal = judged(&held, &turned(mode), &facts(protocols)).unwrap_err();
                assert_eq!(refusal.why, format!("Waits for {name} to update."));
                assert_eq!(refusal.field, Some(field::MERGE_QUEUE));
            }
        }
    }

    #[test]
    fn a_queue_is_turned_on_once_every_listed_machine_speaks_merge_queue_since() {
        let all = facts(&[(B, MERGE_QUEUE_SINCE)]);
        for mode in [MergeQueue::Press, MergeQueue::Auto] {
            let held = holding(MergeQueue::Off);
            assert_eq!(judged(&held, &turned(mode), &all), Ok(()));
        }
    }

    #[test]
    fn what_turns_no_queue_on_is_saved_beside_an_older_machine() {
        let older = facts(&[(B, BELOW)]);
        let on = holding(MergeQueue::Auto);
        for edit in [
            turned(MergeQueue::Off),
            turned(MergeQueue::Auto),
            sent(MergeQueue::Off, &[]),
            sent(MergeQueue::Press, &[ProjectFactory::RELEASE_MANAGER]),
        ] {
            assert_eq!(judged(&on, &edit, &older), Ok(()), "{edit:?}");
        }
        let refused = judged(&on, &turned(MergeQueue::Press), &older);
        assert_eq!(refused.unwrap_err().field, Some(field::MERGE_QUEUE));
    }
}

mod relay_setting {
    use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
    use foundry_proto::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};

    use super::*;

    fn facts(protocols: &[(u128, u16)]) -> Facts {
        Facts {
            me: id(A),
            protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
            now: 0,
            vims: None,
            sender_speaks: None,
        }
    }

    fn relay(on: bool) -> Edit {
        Edit::SetHost {
            settings: HostSettings::Vims(VimsSettings {
                relay: on,
                ..VimsSettings::default()
            }),
        }
    }

    fn holding(on: bool) -> SharedSettings {
        let mut held = base();
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                relay: on,
                ..VimsSettings::default()
            }),
        );
        held
    }

    fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, Refusal> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        match breaks(&store, held, edit, facts).unwrap() {
            Verdict::Holds(edit) => Ok(edit),
            Verdict::Breaks(refusal) => Err(refusal),
            Verdict::Ask(_) => panic!("asked Vims about relay"),
            Verdict::Removes { .. } => panic!("took an account out of disabled for relay"),
        }
    }

    #[test]
    fn relay_is_refused_on_while_a_listed_machine_is_below_relay_turns_since() {
        let behind = facts(&[(A, RELAY_TURNS_SINCE), (B, HOST_SESSIONS_SINCE)]);
        let refusal = judged(&holding(false), &relay(true), &behind).unwrap_err();
        assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
        assert!(
            refusal.why.contains(&format!(
                "protocol {HOST_SESSIONS_SINCE}, below {RELAY_TURNS_SINCE}"
            )),
            "{refusal:?}"
        );
        assert_eq!(refusal.field, Some(field::RELAY));
        let unknown = facts(&[(A, RELAY_TURNS_SINCE)]);
        let refusal = judged(&holding(false), &relay(true), &unknown).unwrap_err();
        assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
        assert!(refusal.why.contains("not known"), "{refusal:?}");
        assert_eq!(refusal.field, Some(field::RELAY));
    }

    #[test]
    fn relay_turns_on_once_every_listed_machine_speaks_relay_turns_since() {
        let all = facts(&[(A, RELAY_TURNS_SINCE), (B, RELAY_TURNS_SINCE)]);
        assert_eq!(judged(&holding(false), &relay(true), &all), Ok(relay(true)));
    }

    #[test]
    fn a_relay_on_edit_is_not_sent_to_an_acting_machine_below_relay_turns_since() {
        let (_dir, coordinator) = alone();
        lock(&coordinator.speaks).insert(id(B), HOST_SESSIONS_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &relay(true), Default::default()),
            Some(HOST_SESSIONS_SINCE)
        );
        assert_eq!(
            coordinator.uncarried(id(B), &relay(false), Default::default()),
            None
        );
        lock(&coordinator.speaks).insert(id(B), RELAY_TURNS_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &relay(true), Default::default()),
            None
        );
    }

    #[test]
    fn a_relay_edit_refused_on_its_way_names_relay_and_the_protocol_it_needs() {
        let why =
            passed_on_refusal_of(&relay(true), id(B), HOST_SESSIONS_SINCE, Default::default());
        assert!(why.contains(&id(B).to_string()), "{why}");
        assert!(why.contains("relay"), "{why}");
        assert!(
            why.contains(&format!("protocol {HOST_SESSIONS_SINCE}")),
            "{why}"
        );
        assert!(
            why.contains(&format!("protocol {RELAY_TURNS_SINCE}")),
            "{why}"
        );
        let plain = passed_on_refusal_of(&relay(false), id(B), MIN_PROTOCOL, Default::default());
        assert_eq!(
            plain,
            passed_on_refusal(&SettingKey::Host(HostKind::Vims), id(B), MIN_PROTOCOL)
        );
    }

    #[test]
    fn a_forwarded_relay_edit_held_back_is_refused_naming_relay_and_its_field() {
        let (_dir, coordinator) = alone();
        let error = coordinator.held_back(
            &relay(true),
            id(B),
            HOST_SESSIONS_SINCE,
            true,
            Default::default(),
        );
        let CoordinatorError::Refused {
            reason,
            field: named,
        } = error
        else {
            panic!("{error:?}");
        };
        assert!(
            reason.contains(&format!("relay needs protocol {RELAY_TURNS_SINCE}")),
            "{reason}"
        );
        assert_eq!(named.as_deref(), Some(field::RELAY));
        let plain =
            coordinator.held_back(&relay(false), id(B), MIN_PROTOCOL, true, Default::default());
        let CoordinatorError::Refused {
            reason,
            field: named,
        } = plain
        else {
            panic!("{plain:?}");
        };
        assert!(
            reason.ends_with(&passed_on_refusal(
                &SettingKey::Host(HostKind::Vims),
                id(B),
                MIN_PROTOCOL
            )),
            "{reason}"
        );
        assert_eq!(named, None);
    }

    #[test]
    fn this_machines_relay_edit_held_back_from_an_older_acting_coordinator_names_relay() {
        let (_dir, coordinator) = alone();
        let error = coordinator.held_back(
            &relay(true),
            id(B),
            HOST_SESSIONS_SINCE,
            false,
            Default::default(),
        );
        let CoordinatorError::Refused {
            reason,
            field: named,
        } = error
        else {
            panic!("{error:?}");
        };
        assert!(reason.contains(&id(B).to_string()), "{reason}");
        assert!(
            reason.contains(&format!("relay needs protocol {RELAY_TURNS_SINCE}")),
            "{reason}"
        );
        assert_eq!(named.as_deref(), Some(field::RELAY));
        let plain = coordinator.held_back(
            &relay(false),
            id(B),
            MIN_PROTOCOL,
            false,
            Default::default(),
        );
        assert!(
            matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
            "{plain:?}"
        );
    }

    #[test]
    fn relay_off_or_left_as_it_is_holds_with_a_machine_behind() {
        let behind = facts(&[(A, RELAY_TURNS_SINCE), (B, HOST_SESSIONS_SINCE)]);
        assert!(judged(&holding(true), &relay(false), &behind).is_ok());
        assert!(judged(&holding(true), &relay(true), &behind).is_ok());
        assert!(judged(&holding(false), &relay(false), &behind).is_ok());
    }
}

mod pool_setting;

mod director_login_older;

mod director_login_kept;

mod allowed_machines;

mod project_model;

mod project_login;

mod project_builder;

mod a_copy_with_a_tracker;
mod director_responses;

mod project_council_first;
mod project_council_gate;
mod project_defaults;

mod edits_that_keep_the_rest;

mod merge_queue_older;

mod detailed_sessions_older;
mod fleet_limits_older;
mod review_personas;

mod agent_providers;

mod relay_listing {
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostKind, HostSettings, RunEvent, RunId, VimsSettings,
    };
    use foundry_proto::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};

    use super::*;

    const REPO: &str = "Trilogy-Care/portal";

    fn holding(relay: bool) -> (tempfile::TempDir, Arc<Coordinator>) {
        let (dir, coordinator) = alone();
        let mut held = SharedSettings {
            seq: 1,
            machines: vec![Machine {
                id: coordinator.me,
                name: "personal-mac".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            }],
            priority: vec![coordinator.me],
            ..SharedSettings::default()
        };
        held.projects.push(Project {
            id: ProjectId(uuid::Uuid::from_u128(0x90)),
            name: "portal".into(),
            repo: format!("https://github.com/{REPO}"),
            login: None,
        });
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                relay,
                ..VimsSettings::default()
            }),
        );
        lock(&coordinator.store).apply_settings(held).unwrap();
        (dir, coordinator)
    }

    fn joining() -> Machine {
        Machine {
            id: MachineId(uuid::Uuid::from_u128(0x77)),
            name: "studio-mac".into(),
            address: "100.64.0.7".into(),
            key: Hex::default(),
        }
    }

    fn listing(protocol: Option<u16>) -> Edit {
        Edit::SetMachine {
            machine: joining(),
            protocol,
        }
    }

    fn lists_joining(coordinator: &Coordinator) -> bool {
        lock(&coordinator.store)
            .settings()
            .unwrap()
            .machines
            .iter()
            .any(|m| m.id == joining().id)
    }

    fn listers_words(speaks: &str) -> String {
        format!(
            "\"studio-mac\" speaks {speaks}, below {RELAY_TURNS_SINCE}, so it is not listed \
                 while host:vims.relay is on or a relay run has not ended; update it to this \
                 build, then run the command again"
        )
    }

    async fn made(
        coordinator: &Arc<Coordinator>,
        from: Option<MachineId>,
        edit: Edit,
    ) -> Result<Stamp, CoordinatorError> {
        coordinator
            .edit_from(from, Instant::now(), EditId::random(), edit)
            .await
    }

    fn relay_run_not_ended(coordinator: &Coordinator) {
        let me = coordinator.me;
        let mut store = lock(&coordinator.store);
        for (event, data) in [
            (
                "claimed",
                serde_json::json!({"machine": "vims", "github_user": "tomkaczocha"}),
            ),
            (
                "step_changed",
                serde_json::json!({"step": "turn-mode relay"}),
            ),
        ] {
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me,
                        version,
                        body: FactoryBody::RunEvent(RunEvent {
                            run: RunId::new(REPO, 9, 1).unwrap(),
                            generation: 1,
                            ts: "2026-12-05T10:00:00.000Z".into(),
                            ms: 0,
                            event: event.into(),
                            data,
                            cause: None,
                        }),
                    },
                    me,
                )
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_machine_below_relay_turns_since_is_not_listed_while_relay_is_on_in_the_listers_words()
     {
        for from in [Some(id(B)), None] {
            let (_dir, coordinator) = holding(true);
            let before = coordinator.held().await.unwrap();
            let reason =
                conflict(made(&coordinator, from, listing(Some(HOST_SESSIONS_SINCE))).await);
            assert_eq!(
                reason,
                format!(
                    "{} {}",
                    coordinator.me,
                    listers_words(&format!("protocol {HOST_SESSIONS_SINCE}"))
                )
            );
            assert!(!lists_joining(&coordinator));
            assert_eq!(coordinator.held().await.unwrap(), before);
        }
    }

    #[tokio::test]
    async fn a_listing_that_names_no_protocol_is_not_numbered_while_relay_is_on() {
        let (_dir, coordinator) = holding(true);
        let reason = conflict(made(&coordinator, Some(id(B)), listing(None)).await);
        assert!(reason.ends_with(&listers_words("no protocol")), "{reason}");
        assert!(!lists_joining(&coordinator));
    }

    #[tokio::test]
    async fn a_machine_that_speaks_relay_turns_since_is_listed_while_relay_is_on() {
        let (_dir, coordinator) = holding(true);
        made(&coordinator, Some(id(B)), listing(Some(RELAY_TURNS_SINCE)))
            .await
            .unwrap();
        assert!(lists_joining(&coordinator));
    }

    #[tokio::test]
    async fn a_machine_below_is_listed_with_relay_off_and_no_relay_run() {
        let (_dir, coordinator) = holding(false);
        made(
            &coordinator,
            Some(id(B)),
            listing(Some(HOST_SESSIONS_SINCE)),
        )
        .await
        .unwrap();
        assert!(lists_joining(&coordinator));
    }

    #[tokio::test]
    async fn a_machine_below_is_not_listed_while_a_relay_run_has_not_ended_with_relay_off() {
        let (_dir, coordinator) = holding(false);
        relay_run_not_ended(&coordinator);
        let reason = conflict(
            made(
                &coordinator,
                Some(id(B)),
                listing(Some(HOST_SESSIONS_SINCE)),
            )
            .await,
        );
        assert!(
            reason.ends_with(&listers_words(&format!("protocol {HOST_SESSIONS_SINCE}"))),
            "{reason}"
        );
        assert!(!lists_joining(&coordinator));
    }

    #[tokio::test]
    async fn a_removed_machine_is_refused_as_removed_not_as_below_relay_turns_since() {
        let (_dir, coordinator) = holding(true);
        for edit in [
            listing(Some(RELAY_TURNS_SINCE)),
            Edit::RemoveMachine { id: joining().id },
        ] {
            coordinator
                .number(Some(EditId::random()), &edit)
                .await
                .unwrap_or_else(|_| panic!("not numbered"));
        }
        let reason = conflict(made(&coordinator, Some(id(B)), listing(None)).await);
        assert!(
            reason.ends_with("holds that machine removed from the machine list"),
            "{reason}"
        );
        assert!(!lists_joining(&coordinator));
    }

    #[tokio::test]
    async fn an_entry_of_a_listed_machine_naming_no_protocol_is_numbered_while_relay_is_on() {
        let (_dir, coordinator) = holding(true);
        let listed = coordinator.held().await.unwrap().machines[0].clone();
        let renamed = Machine {
            name: "renamed".into(),
            ..listed
        };
        made(
            &coordinator,
            Some(id(B)),
            Edit::SetMachine {
                machine: renamed.clone(),
                protocol: None,
            },
        )
        .await
        .unwrap();
        let held = coordinator.held().await.unwrap();
        assert!(held.machines.contains(&renamed), "{:?}", held.machines);
    }
}

mod skills_setting;

mod skill_library_removal {
    use foundry_proto::ids::SkillId;
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::settings::Skill;

    use super::*;

    const FROM_THE_HUB: &str = "skills come from each machine's hub";

    fn kid(n: u128) -> SkillId {
        SkillId(uuid::Uuid::from_u128(n))
    }

    fn skill(n: u128, name: &str) -> Skill {
        Skill {
            id: kid(n),
            name: name.into(),
            description: format!("what {name} does"),
            digest: "a".repeat(64),
            size: 1000,
            files: 3,
        }
    }

    fn facts() -> Facts {
        Facts {
            me: id(A),
            protocols: [(id(A), PROTOCOL), (id(B), PROTOCOL)].into(),
            now: 0,
            vims: None,
            sender_speaks: None,
        }
    }

    fn holding(skill: Skill) -> SharedSettings {
        numbered(&base(), &Edit::PutSkill { skill }, id(A))
    }

    fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, String> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        match breaks(&store, held, edit, &facts()).unwrap() {
            Verdict::Holds(edit) => Ok(edit),
            Verdict::Breaks(refusal) => Err(refusal.why),
            Verdict::Ask(_) => panic!("asked Vims about a skill"),
            Verdict::Removes { .. } => panic!("took an account out of disabled for a skill"),
        }
    }

    #[test]
    fn every_put_skill_is_refused_with_its_text() {
        let held = holding(skill(1, "fine"));
        for asked in [skill(2, "new-name"), skill(3, "fine"), skill(1, "fine")] {
            assert_eq!(
                judged(&held, &Edit::PutSkill { skill: asked }),
                Err(FROM_THE_HUB.to_owned())
            );
        }
        assert_eq!(
            judged(
                &base(),
                &Edit::PutSkill {
                    skill: skill(4, "Bad Name")
                }
            ),
            Err(FROM_THE_HUB.to_owned())
        );
    }

    #[test]
    fn a_remove_skill_of_a_held_skill_still_holds() {
        let held = holding(skill(1, "fine"));
        let remove = Edit::RemoveSkill { id: kid(1) };
        assert_eq!(judged(&held, &remove), Ok(remove.clone()));
        assert!(judged(&base(), &remove).is_err());
    }

    #[tokio::test]
    async fn the_coordinator_refuses_a_put_skill_and_still_removes_a_held_skill() {
        let (_dir, coordinator) = alone();
        let why = conflict(
            coordinator
                .edit(Edit::PutSkill {
                    skill: skill(1, "fine"),
                })
                .await,
        );
        assert!(why.ends_with(FROM_THE_HUB), "{why}");
        assert!(coordinator.held().await.unwrap().skills.is_empty());

        let me = coordinator.me;
        let held = coordinator.held().await.unwrap();
        lock(&coordinator.store)
            .apply_settings(numbered(
                &held,
                &Edit::PutSkill {
                    skill: skill(2, "kept"),
                },
                me,
            ))
            .unwrap();
        assert_eq!(coordinator.held().await.unwrap().skills.len(), 1);
        coordinator
            .edit(Edit::RemoveSkill { id: kid(2) })
            .await
            .unwrap();
        let held = coordinator.held().await.unwrap();
        assert!(held.skills.is_empty());
        assert!(
            held.stamps
                .contains_key(&StampKey::Setting(SettingKey::Skill(kid(2))))
        );
    }
}

mod director_learnings {
    use foundry_proto::messages::{LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE};
    use foundry_proto::settings::{LEARNING_MAX_CHARS, LEARNING_TEXT_RULE};

    use super::*;

    const BEFORE_LEARNINGS: u16 = SCHEDULE_CHANGES_SINCE;

    fn portal() -> ProjectId {
        project(7, "portal").id
    }

    fn holding() -> SharedSettings {
        let mut held = base();
        held.projects.push(project(7, "portal"));
        held
    }

    fn facts() -> Facts {
        Facts {
            me: id(A),
            protocols: [(id(A), LEARNINGS_SINCE), (id(B), LEARNINGS_SINCE)].into(),
            now: 0,
            vims: None,
            sender_speaks: None,
        }
    }

    fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        match breaks(&store, held, edit, &facts()).unwrap() {
            Verdict::Holds(edit) => Ok(edit),
            Verdict::Breaks(refusal) => Err(refusal),
            Verdict::Ask(_) => panic!("asked Vims about a learning"),
            Verdict::Removes { .. } => panic!("took an account out of disabled"),
        }
    }

    fn add(text: &str) -> Edit {
        Edit::AddLearning {
            project: portal(),
            text: text.into(),
        }
    }

    fn set(number: u64, text: &str) -> Edit {
        Edit::SetLearning {
            project: portal(),
            number,
            text: text.into(),
        }
    }

    fn remove(number: u64) -> Edit {
        Edit::RemoveLearning {
            project: portal(),
            number,
        }
    }

    fn added(held: &SharedSettings, text: &str) -> SharedSettings {
        let edit = judged(held, &add(text)).unwrap();
        assert!(matches!(edit, Edit::SetLearning { .. }), "{edit:?}");
        numbered(held, &edit, id(A))
    }

    fn text_of(held: &SharedSettings, number: u64) -> Option<String> {
        held.learnings
            .get(&portal())
            .and_then(|learnings| learnings.get(&number))
            .map(|learning| learning.text.clone())
    }

    fn refusal_of(held: &SharedSettings, edit: &Edit, field: &str) -> Refusal {
        let refusal = judged(held, edit).unwrap_err();
        assert_eq!(refusal.field, Some(field), "{refusal:?}");
        refusal
    }

    #[test]
    fn two_adds_in_a_row_are_numbered_one_and_two() {
        let held = added(&holding(), "first");
        let held = added(&held, "second");
        assert_eq!(text_of(&held, 1).as_deref(), Some("first"));
        assert_eq!(text_of(&held, 2).as_deref(), Some("second"));
        assert_eq!(held.learnings[&portal()].len(), 2);
    }

    #[test]
    fn the_first_add_holds_as_a_set_of_number_one() {
        assert_eq!(judged(&holding(), &add("first")), Ok(set(1, "first")));
    }

    #[test]
    fn a_number_is_not_given_again_after_the_learning_is_removed() {
        let held = added(&added(&holding(), "first"), "second");
        let held = numbered(&held, &remove(2), id(A));
        assert_eq!(text_of(&held, 2), None);
        assert_eq!(judged(&held, &add("third")), Ok(set(3, "third")));
        let held = numbered(&held, &remove(1), id(A));
        let held = numbered(&held, &remove(3), id(A));
        assert_eq!(judged(&held, &add("fourth")), Ok(set(4, "fourth")));
    }

    #[test]
    fn an_add_and_a_set_trim_the_text() {
        let held = holding();
        assert_eq!(judged(&held, &add("  \n padded \n")), Ok(set(1, "padded")));
        let held = added(&held, "first");
        assert_eq!(judged(&held, &set(1, "  edited\n")), Ok(set(1, "edited")));
    }

    #[test]
    fn a_text_of_nothing_or_over_500_characters_is_refused_naming_text() {
        let held = added(&holding(), "first");
        for text in ["", "   ", "\n\t "] {
            refusal_of(&held, &add(text), "text");
            refusal_of(&held, &set(1, text), "text");
        }
        let long = "x".repeat(LEARNING_MAX_CHARS + 1);
        refusal_of(&held, &add(&long), "text");
        refusal_of(&held, &set(1, &long), "text");
        let padded_long = format!("  {}  ", "x".repeat(LEARNING_MAX_CHARS));
        assert_eq!(
            judged(&held, &add(&padded_long)),
            Ok(set(2, &"x".repeat(LEARNING_MAX_CHARS)))
        );
        let wide = "é".repeat(LEARNING_MAX_CHARS);
        assert!(judged(&held, &add(&wide)).is_ok());
    }

    #[test]
    fn a_text_refusal_gives_the_one_rule_the_route_gives() {
        let held = added(&holding(), "first");
        assert_eq!(refusal_of(&held, &add(""), "text").why, LEARNING_TEXT_RULE);
        let long = "x".repeat(LEARNING_MAX_CHARS + 1);
        assert_eq!(
            refusal_of(&held, &set(1, &long), "text").why,
            LEARNING_TEXT_RULE
        );
    }

    #[test]
    fn a_project_that_is_not_held_is_refused_naming_project() {
        let held = base();
        refusal_of(&held, &add("first"), "project");
    }

    #[test]
    fn a_set_or_remove_of_a_number_not_held_is_refused_naming_number() {
        let held = added(&holding(), "first");
        refusal_of(&held, &set(2, "x"), "number");
        refusal_of(&held, &remove(2), "number");
        refusal_of(&held, &set(0, "x"), "number");
        let gone = numbered(&held, &remove(1), id(A));
        refusal_of(&gone, &set(1, "x"), "number");
        refusal_of(&gone, &remove(1), "number");
        assert_eq!(judged(&held, &remove(1)), Ok(remove(1)));
        assert_eq!(judged(&held, &set(1, "x")), Ok(set(1, "x")));
    }

    #[test]
    fn a_set_on_one_learning_never_changes_another() {
        let held = added(&added(&holding(), "first"), "second");
        let after = numbered(&held, &set(1, "changed"), id(A));
        assert_eq!(text_of(&after, 1).as_deref(), Some("changed"));
        assert_eq!(text_of(&after, 2).as_deref(), Some("second"));
        let key = |n| StampKey::Setting(SettingKey::Learning(portal(), n));
        assert_eq!(after.stamps[&key(2)], held.stamps[&key(2)]);
        assert_ne!(after.stamps[&key(1)], held.stamps[&key(1)]);
    }

    #[test]
    fn an_add_is_not_sent_to_an_acting_machine_below_learnings_since() {
        let (_dir, coordinator) = alone();
        lock(&coordinator.speaks).insert(id(B), BEFORE_LEARNINGS);
        for edit in [add("first"), set(1, "first"), remove(1)] {
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::default()),
                Some(BEFORE_LEARNINGS),
                "{edit:?}"
            );
        }
        lock(&coordinator.speaks).insert(id(B), LEARNINGS_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &add("first"), Held::default()),
            None
        );
        assert!(
            older(BEFORE_LEARNINGS).contains(&format!("protocol {LEARNINGS_SINCE}")),
            "{}",
            older(BEFORE_LEARNINGS)
        );
    }

    #[test]
    fn a_remove_on_one_side_wins_over_a_later_change_of_the_same_learning_on_the_other() {
        let start = added(&holding(), "first");
        let removed = numbered(&start, &remove(1), id(A));
        let changed = numbered(
            &numbered(&start, &set(1, "once"), id(B)),
            &set(1, "twice"),
            id(B),
        );
        let both = merged(&removed, &changed);
        assert_eq!(text_of(&both, 1), None);
        let both = with_copy(&removed, LEARNINGS_SINCE, changed.clone());
        assert_eq!(text_of(&both, 1), None);
        let both = with_copy(&changed, LEARNINGS_SINCE, removed);
        assert_eq!(text_of(&both, 1), None);
    }

    #[test]
    fn a_copy_from_a_peer_below_learnings_since_keeps_the_held_learnings() {
        let held = added(&added(&holding(), "first"), "second");
        let mut copy = holding();
        copy.seq = held.seq + 5;
        let out = with_copy(&held, BEFORE_LEARNINGS, copy);
        assert_eq!(out.learnings, held.learnings);
        assert_eq!(out.learning_seen, held.learning_seen);
        let speaks = BTreeMap::from([(id(B), BEFORE_LEARNINGS)]);
        let copy = holding();
        let (out, _) = with_copy_among(&held, BEFORE_LEARNINGS, copy, &speaks);
        assert_eq!(out.learnings, held.learnings);
    }

    #[test]
    fn a_removed_projects_learnings_can_be_removed_but_not_added_to_or_changed() {
        let held = added(&added(&holding(), "first"), "second");
        let gone = numbered(&held, &Edit::RemoveProject { id: portal() }, id(A));
        assert!(gone.projects.iter().all(|p| p.id != portal()));
        assert_eq!(text_of(&gone, 1).as_deref(), Some("first"));
        refusal_of(&gone, &add("third"), "project");
        refusal_of(&gone, &set(1, "x"), "project");
        refusal_of(&gone, &remove(3), "number");
        assert_eq!(judged(&gone, &remove(1)), Ok(remove(1)));
        let after = numbered(&gone, &remove(1), id(A));
        assert_eq!(text_of(&after, 1), None);
        assert_eq!(judged(&after, &remove(2)), Ok(remove(2)));
        let empty = numbered(&after, &remove(2), id(A));
        refusal_of(&empty, &remove(2), "project");
    }

    #[tokio::test]
    async fn an_add_made_twice_under_one_id_is_numbered_once() {
        let (_dir, coordinator) = alone_with(&[project(7, "portal")]);
        let edit = EditId::random();
        let first = coordinator.edit_as(edit, add("first")).await.unwrap();
        let again = coordinator.edit_as(edit, add("first")).await.unwrap();
        assert_eq!(again, first);
        let held = coordinator.held().await.unwrap();
        assert_eq!(held.learnings[&portal()].len(), 1, "{:?}", held.learnings);
        let other = coordinator.edit(add("first")).await.unwrap();
        assert_ne!(other, first);
        let held = coordinator.held().await.unwrap();
        assert_eq!(held.learnings[&portal()].len(), 2);
    }
}

mod project_rename {
    use super::*;

    #[tokio::test]
    async fn a_project_edit_for_a_removed_project_is_refused_and_the_removal_stands() {
        let (_dir, coordinator) = alone_with(&[project(7, "portal"), project(8, "other")]);
        coordinator.edit(remove_project(7)).await.unwrap();
        let reason = conflict(coordinator.edit(set_project(7, "forge")).await);
        assert!(reason.ends_with("holds that project removed"), "{reason}");
        let held = coordinator.held().await.unwrap();
        assert_eq!(project_named(&held, 7), None);
        assert_eq!(project_named(&held, 8).as_deref(), Some("other"));
    }

    #[tokio::test]
    async fn a_project_held_or_never_held_is_still_set() {
        let (_dir, coordinator) = alone_with(&[project(7, "portal")]);
        coordinator.edit(set_project(7, "anvil")).await.unwrap();
        coordinator.edit(set_project(7, "forge")).await.unwrap();
        coordinator.edit(set_project(9, "new")).await.unwrap();
        let held = coordinator.held().await.unwrap();
        assert_eq!(project_named(&held, 7).as_deref(), Some("forge"));
        assert_eq!(project_named(&held, 9).as_deref(), Some("new"));
    }

    #[tokio::test]
    async fn a_rename_to_a_name_another_project_has_in_any_case_is_refused_naming_no_value() {
        let (_dir, coordinator) = alone_with(&[project(7, "portal"), project(8, "forge")]);
        let renamed = Edit::SetProject {
            project: Project {
                name: " FORGE ".into(),
                ..project(7, "portal")
            },
        };
        let reason = conflict(coordinator.edit(renamed).await);
        assert!(
            reason.ends_with("holds another project with that name"),
            "{reason}"
        );
        assert!(
            !reason.contains("forge") && !reason.contains("FORGE"),
            "{reason}"
        );
        let held = coordinator.held().await.unwrap();
        assert_eq!(project_named(&held, 7).as_deref(), Some("portal"));
    }

    #[tokio::test]
    async fn projects_that_already_share_a_name_can_still_be_edited_keeping_it() {
        let (_dir, coordinator) = alone_with(&[project(7, "dup"), project(8, "dup")]);
        let recased = Edit::SetProject {
            project: Project {
                name: "DUP".into(),
                ..project(7, "dup")
            },
        };
        coordinator.edit(recased).await.unwrap();
        let held = coordinator.held().await.unwrap();
        assert_eq!(project_named(&held, 7).as_deref(), Some("DUP"));
        assert_eq!(project_named(&held, 8).as_deref(), Some("dup"));
    }
}

mod machine_pause {
    use foundry_proto::messages::{LEARNINGS_SINCE, MACHINE_PAUSE_SINCE};

    use super::*;

    const BEFORE_PAUSE: u16 = LEARNINGS_SINCE;

    fn pause(paused: bool) -> Edit {
        Edit::SetPaused {
            machine: id(B),
            paused,
        }
    }

    fn paused_key() -> StampKey {
        StampKey::Setting(SettingKey::Paused(id(B)))
    }

    fn limited() -> SharedSettings {
        numbered(
            &base(),
            &Edit::SetLimits {
                machine: id(B),
                limits: limits(3),
            },
            id(A),
        )
    }

    fn facts() -> Facts {
        Facts {
            me: id(A),
            protocols: [(id(A), MACHINE_PAUSE_SINCE), (id(B), MACHINE_PAUSE_SINCE)].into(),
            now: 0,
            vims: None,
            sender_speaks: None,
        }
    }

    fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        match breaks(&store, held, edit, &facts()).unwrap() {
            Verdict::Holds(edit) => Ok(edit),
            Verdict::Breaks(refusal) => Err(refusal),
            Verdict::Ask(_) => panic!("asked Vims about a pause"),
            Verdict::Removes { .. } => panic!("took an account out of disabled"),
        }
    }

    #[test]
    fn a_pause_and_an_unpause_change_only_the_pause_and_leave_the_limits() {
        let held = limited();
        let paused = numbered(&held, &pause(true), id(A));
        assert_eq!(paused.paused, [id(B)].into());
        assert_eq!(paused.limits, held.limits);
        assert_eq!(paused.machines, held.machines);
        assert_eq!(
            paused.stamps[&paused_key()],
            Stamp {
                seq: held.seq + 1,
                by: id(A)
            }
        );
        assert_eq!(paused.pause_seen.get(&id(A)), Some(&(held.seq + 1)));
        let unpaused = numbered(&paused, &pause(false), id(A));
        assert!(unpaused.paused.is_empty());
        assert_eq!(unpaused.limits, held.limits);
        assert_eq!(
            unpaused.stamps[&paused_key()],
            Stamp {
                seq: held.seq + 2,
                by: id(A)
            }
        );
    }

    #[test]
    fn removing_a_paused_machine_clears_its_pause_under_the_removal_s_number() {
        let paused = numbered(&limited(), &pause(true), id(A));
        let gone = numbered(&paused, &Edit::RemoveMachine { id: id(B) }, id(A));
        assert!(gone.is_removed(id(B)));
        assert!(gone.paused.is_empty());
        assert_eq!(
            gone.stamps[&paused_key()],
            Stamp {
                seq: gone.seq,
                by: id(A)
            }
        );
        assert_eq!(gone.pause_seen.get(&id(A)), Some(&gone.seq));
        let back = numbered(
            &gone,
            &Edit::SetMachine {
                machine: base().machines[1].clone(),
                protocol: None,
            },
            id(A),
        );
        assert!(back.machines.iter().any(|m| m.id == id(B)));
        assert!(back.paused.is_empty());
    }

    #[test]
    fn removing_a_machine_that_is_not_paused_writes_no_pause() {
        let gone = numbered(&limited(), &Edit::RemoveMachine { id: id(B) }, id(A));
        assert!(!gone.stamps.contains_key(&paused_key()));
        assert!(gone.pause_seen.is_empty());
    }

    #[test]
    fn a_removal_on_one_side_wins_over_a_later_pause_on_the_other() {
        let start = limited();
        let gone = numbered(&start, &Edit::RemoveMachine { id: id(B) }, id(A));
        let paused = numbered(&numbered(&start, &pause(false), id(B)), &pause(true), id(B));
        let both = merged(&gone, &paused);
        assert!(both.is_removed(id(B)));
        assert!(both.paused.is_empty());
        let paused_first = numbered(&start, &pause(true), id(A));
        let gone_later = numbered(&paused_first, &Edit::RemoveMachine { id: id(B) }, id(B));
        let both = merged(&paused_first, &gone_later);
        assert!(both.is_removed(id(B)));
        assert!(both.paused.is_empty());
    }

    #[test]
    fn a_copy_from_a_peer_below_machine_pause_since_keeps_the_held_pause() {
        let held = numbered(&limited(), &pause(true), id(A));
        let mut copy = limited();
        copy.seq = held.seq + 5;
        let out = with_copy(&held, BEFORE_PAUSE, copy);
        assert_eq!(out.paused, held.paused);
        assert_eq!(out.pause_seen, held.pause_seen);
        assert_eq!(
            out.stamps.get(&paused_key()),
            held.stamps.get(&paused_key())
        );
        assert_eq!(out.limits, held.limits);
        let speaks = BTreeMap::from([(id(B), BEFORE_PAUSE)]);
        let (out, _) = with_copy_among(&held, BEFORE_PAUSE, limited(), &speaks);
        assert_eq!(out.paused, held.paused);
    }

    #[test]
    fn a_copy_from_a_peer_below_machine_pause_since_that_differs_only_by_the_pause_merges_to_the_held_copy()
     {
        let held = numbered(&limited(), &pause(true), id(A));
        let copy = held.for_protocol(BEFORE_PAUSE);
        assert_ne!(copy, held);
        let out = with_copy(&held, BEFORE_PAUSE, copy);
        assert_eq!(out, held);
    }

    #[test]
    fn a_pause_with_no_stamp_is_kept_by_a_merge() {
        let mut paused = limited();
        paused.paused.insert(id(B));
        let out = merged(&paused, &limited());
        assert_eq!(out.paused, [id(B)].into());
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }

    #[test]
    fn a_removal_in_a_copy_from_a_peer_below_machine_pause_since_still_clears_the_pause() {
        let held = numbered(&limited(), &pause(true), id(A));
        let copy = numbered(
            &held.for_protocol(BEFORE_PAUSE),
            &Edit::RemoveMachine { id: id(B) },
            id(B),
        );
        let out = with_copy(&held, BEFORE_PAUSE, copy);
        assert!(out.is_removed(id(B)));
        assert!(out.paused.is_empty());
    }

    #[test]
    fn a_pause_is_not_sent_to_an_acting_machine_below_machine_pause_since() {
        let (_dir, coordinator) = alone();
        lock(&coordinator.speaks).insert(id(B), BEFORE_PAUSE);
        for edit in [pause(true), pause(false)] {
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::default()),
                Some(BEFORE_PAUSE),
                "{edit:?}"
            );
        }
        let set_limits = Edit::SetLimits {
            machine: id(B),
            limits: limits(2),
        };
        assert_eq!(
            coordinator.uncarried(id(B), &set_limits, Held::default()),
            None
        );
        lock(&coordinator.speaks).insert(id(B), MACHINE_PAUSE_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &pause(true), Held::default()),
            None
        );
    }

    #[test]
    fn a_pause_passed_on_to_an_older_acting_machine_is_refused_naming_machine_pause() {
        let acting = id(B);
        assert_eq!(
            passed_on_refusal(&SettingKey::Paused(id(B)), acting, BEFORE_PAUSE),
            format!(
                "cannot pass a machine pause setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE_PAUSE}: machine pause settings need protocol \
                     {MACHINE_PAUSE_SINCE}"
            )
        );
    }

    #[test]
    fn pausing_a_machine_that_is_not_listed_is_refused_naming_machine_and_unpausing_holds() {
        let held = limited();
        assert_eq!(judged(&held, &pause(true)), Ok(pause(true)));
        assert_eq!(judged(&held, &pause(false)), Ok(pause(false)));
        let unknown = Edit::SetPaused {
            machine: id(9),
            paused: true,
        };
        let refusal = judged(&held, &unknown).unwrap_err();
        assert_eq!(refusal.field, Some("machine"), "{refusal:?}");
        let gone = numbered(&held, &Edit::RemoveMachine { id: id(B) }, id(A));
        let refusal = judged(&gone, &pause(true)).unwrap_err();
        assert_eq!(refusal.field, Some("machine"), "{refusal:?}");
        assert_eq!(judged(&gone, &pause(false)), Ok(pause(false)));
    }

    #[tokio::test]
    async fn a_pause_edit_made_on_the_acting_machine_is_held_and_leaves_the_limits() {
        let (_dir, coordinator) = alone();
        let me = coordinator.me;
        let mut only_me = base().machines[1].clone();
        only_me.id = me;
        lock(&coordinator.store)
            .apply_settings(SharedSettings {
                seq: 1,
                machines: vec![only_me],
                ..SharedSettings::default()
            })
            .unwrap();
        coordinator
            .edit(Edit::SetLimits {
                machine: me,
                limits: limits(4),
            })
            .await
            .unwrap();
        coordinator
            .edit(Edit::SetPaused {
                machine: me,
                paused: true,
            })
            .await
            .unwrap();
        let held = coordinator.held().await.unwrap();
        assert_eq!(held.paused, [me].into());
        assert_eq!(held.limits[&me], limits(4));
        coordinator
            .edit(Edit::SetPaused {
                machine: me,
                paused: false,
            })
            .await
            .unwrap();
        let held = coordinator.held().await.unwrap();
        assert!(held.paused.is_empty());
        assert_eq!(held.limits[&me], limits(4));
    }
}

mod dismissed_cards {
    use foundry_proto::messages::DISMISSED_SINCE;

    use super::super::edit_rules::DISMISSED_CARD_MAX;
    use super::super::merge::DISMISSED_KEPT;
    use super::*;

    const BEFORE: u16 = DISMISSED_SINCE - 1;
    const IDLE: &str = "factory_idle:one";
    const LOGIN: &str = "credential:one";

    fn dismiss(card: &str, dismissed: bool) -> Edit {
        Edit::SetDismissed {
            card: card.into(),
            dismissed,
        }
    }

    fn key(card: &str) -> StampKey {
        StampKey::Setting(SettingKey::Dismissed(card.into()))
    }

    fn cards(of: &[&str]) -> std::collections::BTreeSet<String> {
        of.iter().map(|card| (*card).to_owned()).collect()
    }

    fn judged(edit: &Edit) -> Result<Edit, Refusal> {
        let (_dir, coordinator) = alone();
        let store = lock(&coordinator.store);
        let facts = Facts {
            me: id(A),
            protocols: [(id(A), DISMISSED_SINCE)].into(),
            now: 0,
            vims: None,
            sender_speaks: None,
        };
        match breaks(&store, &base(), edit, &facts).unwrap() {
            Verdict::Holds(edit) => Ok(edit),
            Verdict::Breaks(refusal) => Err(refusal),
            Verdict::Ask(_) => panic!("asked Vims about a dismissed card"),
            Verdict::Removes { .. } => panic!("took an account out of disabled"),
        }
    }

    #[test]
    fn a_dismissal_and_a_restore_change_only_that_card() {
        let held = numbered(&base(), &dismiss(LOGIN, true), id(A));
        let gone = numbered(&held, &dismiss(IDLE, true), id(A));
        assert_eq!(gone.dismissed, cards(&[IDLE, LOGIN]));
        assert_eq!(gone.machines, held.machines);
        assert_eq!(gone.projects, held.projects);
        assert_eq!(
            gone.stamps[&key(IDLE)],
            Stamp {
                seq: held.seq + 1,
                by: id(A)
            }
        );
        assert_eq!(gone.dismissed_seen.get(&id(A)), Some(&(held.seq + 1)));
        let back = numbered(&gone, &dismiss(IDLE, false), id(A));
        assert_eq!(back.dismissed, cards(&[LOGIN]));
    }

    #[test]
    fn dismissals_made_on_two_sides_of_a_split_are_all_held() {
        let a = numbered(&base(), &dismiss(IDLE, true), id(A));
        let b = numbered(&base(), &dismiss(LOGIN, true), id(B));
        for out in [merge(&a, &b), merge(&b, &a)] {
            assert_eq!(out.dismissed, cards(&[IDLE, LOGIN]));
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }
    }

    #[test]
    fn a_later_restore_wins_over_the_dismissal_it_saw() {
        let gone = numbered(&base(), &dismiss(IDLE, true), id(A));
        let back = numbered(&gone, &dismiss(IDLE, false), id(B));
        for out in [merge(&gone, &back), merge(&back, &gone)] {
            assert!(out.dismissed.is_empty());
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }
    }

    #[test]
    fn removing_a_machine_or_a_project_forgets_the_cards_about_it() {
        let mut held = base();
        held.projects.push(project(7, "seven"));
        let (gone_machine, gone_project) = (id(B), held.projects[0].id);
        let forgotten = [
            (
                Edit::RemoveMachine { id: gone_machine },
                vec![format!("machine_offline:{gone_machine}")],
            ),
            (
                Edit::RemoveProject { id: gone_project },
                vec![
                    format!("factory_idle:{gone_project}"),
                    format!("foreign_claim:{gone_project}__12"),
                ],
            ),
        ];
        let kept = format!("machine_offline:{}", id(A));
        for (remove, about) in forgotten {
            let mut before = numbered(&held, &dismiss(&kept, true), id(A));
            for card in &about {
                before = numbered(&before, &dismiss(card, true), id(A));
            }
            let after = numbered(&before, &remove, id(B));
            assert_eq!(after.dismissed, cards(&[&kept]), "{remove:?}");
            for card in &about {
                assert!(!after.stamps.contains_key(&key(card)), "{card}");
            }
            for out in [merge(&before, &after), merge(&after, &before)] {
                assert_eq!(out.dismissed, cards(&[&kept]), "{remove:?}");
            }
        }
    }

    #[test]
    fn only_the_newest_one_off_cards_are_held_and_a_forgotten_one_does_not_return() {
        let standing = format!("machine_offline:{}", id(A));
        let run = |n: usize| format!("run_stuck:o__alpha__{n}__1@{n}");
        let mut held = numbered(&base(), &dismiss(&standing, true), id(A));
        held = numbered(&held, &dismiss(&run(0), true), id(A));
        held = numbered(&held, &dismiss(&run(0), false), id(A));
        for n in 1..=DISMISSED_KEPT {
            held = numbered(&held, &dismiss(&run(n), true), id(A));
        }
        assert_eq!(held.dismissed.len(), DISMISSED_KEPT + 1);
        assert!(!held.stamps.contains_key(&key(&run(0))));
        let next = numbered(&held, &dismiss(&run(DISMISSED_KEPT + 1), true), id(A));
        assert_eq!(next.dismissed.len(), DISMISSED_KEPT + 1);
        assert!(next.dismissed.contains(&standing));
        assert!(!next.dismissed.contains(&run(1)));
        assert!(next.dismissed.contains(&run(2)));
        for out in [merge(&held, &next), merge(&next, &held)] {
            assert_eq!(out.dismissed, next.dismissed);
        }
    }

    #[test]
    fn a_copy_from_a_peer_below_dismissed_since_keeps_the_held_dismissals() {
        let held = numbered(&base(), &dismiss(IDLE, true), id(A));
        let out = with_copy(&held, BEFORE, held.for_protocol(BEFORE));
        assert_eq!(out, held);
        let mut newer = base();
        newer.seq = held.seq + 5;
        let out = with_copy(&held, BEFORE, newer);
        assert_eq!(out.dismissed, held.dismissed);
        assert_eq!(out.dismissed_seen, held.dismissed_seen);
        assert_eq!(out.stamps.get(&key(IDLE)), held.stamps.get(&key(IDLE)));
    }

    #[test]
    fn copies_that_differ_only_in_dismissed_cards_or_their_seen_are_not_the_same_settings() {
        let held = base();
        let mut other = held.clone();
        other.dismissed.insert(IDLE.into());
        assert!(!same_settings(&held, &other));
        assert!(!same_settings(&other, &held));
        let mut seen = held.clone();
        seen.dismissed_seen.insert(id(A), 3);
        assert!(!same_settings(&held, &seen));
        assert!(!same_settings(&seen, &held));
    }

    #[test]
    fn a_dismissal_is_not_sent_to_an_acting_machine_below_dismissed_since() {
        let (_dir, coordinator) = alone();
        for (speaks, blocked) in [(BEFORE, Some(BEFORE)), (DISMISSED_SINCE, None)] {
            lock(&coordinator.speaks).insert(id(B), speaks);
            for edit in [dismiss(IDLE, true), dismiss(IDLE, false)] {
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::default()),
                    blocked,
                    "{edit:?}"
                );
            }
        }
        let acting = id(B);
        assert_eq!(
            passed_on_refusal(&SettingKey::Dismissed(IDLE.into()), acting, BEFORE),
            format!(
                "cannot pass a dismissed card setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE}: dismissed card settings need protocol \
                     {DISMISSED_SINCE}"
            )
        );
    }

    #[test]
    fn only_a_card_key_of_a_kind_and_what_it_is_about_is_dismissed() {
        for card in [IDLE, "setting_overwritten:dismissed:factory_idle:one@4.x"] {
            for dismissed in [true, false] {
                let edit = dismiss(card, dismissed);
                assert_eq!(judged(&edit), Ok(edit.clone()), "{card}");
            }
        }
        let longest = format!("run_stuck:{}", "x".repeat(DISMISSED_CARD_MAX - 10));
        assert!(judged(&dismiss(&longest, true)).is_ok());
        for bad in [
            "".to_owned(),
            "factory_idle".to_owned(),
            "factory_idle:".to_owned(),
            ":one".to_owned(),
            "Factory Idle:one".to_owned(),
            "factory_idle:one\ntwo".to_owned(),
            format!("{longest}x"),
        ] {
            let refusal = judged(&dismiss(&bad, true)).unwrap_err();
            assert_eq!(refusal.field, Some("card"), "{bad:?} {refusal:?}");
            assert_eq!(
                refusal.why,
                format!(
                    "takes no card by that key: a key is a kind, a colon and what the card is \
                         about, at most {DISMISSED_CARD_MAX} bytes"
                )
            );
        }
    }

    #[tokio::test]
    async fn a_dismissed_card_is_still_held_when_the_store_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("foundry.db");
        let settings = numbered(&base(), &dismiss(IDLE, true), id(A));
        Store::open(&path)
            .unwrap()
            .apply_settings(settings.clone())
            .unwrap();
        let held = Store::open(&path).unwrap().settings().unwrap();
        assert_eq!(held.dismissed, cards(&[IDLE]));
    }
}

mod lesson_setting;

mod accounts;

mod council {
    use foundry_proto::messages::COUNCIL_SETTINGS_SINCE;
    use foundry_proto::settings::{CouncilSeat, CouncilSettings, Family};

    use super::*;

    const BEFORE_COUNCIL: u16 = COUNCIL_SETTINGS_SINCE - 1;

    fn council(model: &str) -> CouncilSettings {
        CouncilSettings::default().with(
            foundry_proto::settings::CouncilLens::Intent,
            CouncilSeat {
                agent: None,
                codex: None,
                model: Some(model.to_owned()),
                effort: Some("high".to_owned()),
                account: None,
            },
        )
    }

    fn set(settings: CouncilSettings) -> Edit {
        Edit::SetCouncil {
            settings,
            keeps: foundry_proto::settings::KeptCouncil::default(),
        }
    }

    fn held() -> SharedSettings {
        numbered(&base(), &set(council("opus")), id(A))
    }

    #[test]
    fn a_copy_from_before_the_council_leaves_the_council_held_here_as_it_is() {
        let held = held();
        assert_eq!(held.council, council("opus"));
        let mut copy = held.for_protocol(BEFORE_COUNCIL);
        assert_ne!(copy, held);
        assert!(copy.council.is_default());
        keep_family(&held, &mut copy, Family::Council);
        assert_eq!(copy, held);
        assert_eq!(
            with_copy(&held, BEFORE_COUNCIL, held.for_protocol(BEFORE_COUNCIL)),
            held
        );

        let theirs = numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_COUNCIL);
        let out = with_copy(&held, BEFORE_COUNCIL, theirs);
        assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
        assert_eq!(out.council, held.council);
        assert_eq!(out.council_seen, held.council_seen);
        let key = StampKey::Setting(SettingKey::Council);
        assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
    }

    #[test]
    fn put_carries_the_council_and_none_puts_back_the_default() {
        let stamp = Stamp { seq: 1, by: id(A) };
        let key = StampKey::Setting(SettingKey::Council);
        let mut settings = base();
        crate::coordinator::put(
            &mut settings,
            &key,
            Some(Value::Setting(SettingValue::Council(council("opus")))),
            stamp,
        );
        assert_eq!(settings.council, council("opus"));
        crate::coordinator::put(&mut settings, &key, None, stamp);
        assert!(settings.council.is_default(), "{:?}", settings.council);
    }

    #[test]
    fn a_council_with_no_stamp_is_kept_by_a_merge() {
        let mut unstamped = base();
        unstamped.council = council("opus");
        let out = merged(&unstamped, &base());
        assert_eq!(out.council, council("opus"));
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }

    #[test]
    fn a_merge_that_changes_only_the_council_takes_a_new_seq() {
        for unseen_stamp in [false, true] {
            let mut other = base();
            other.seq = 7;
            if unseen_stamp {
                other.stamps.insert(
                    StampKey::Setting(SettingKey::Director),
                    Stamp { seq: 3, by: id(A) },
                );
                assert_ne!(
                    &family_seen(&other, Family::Director),
                    other.seen_of(Family::Director)
                );
            }
            let mut unstamped = other.clone();
            unstamped.council = council("opus");
            let out = merged(&unstamped, &other);
            assert_eq!(out.council, council("opus"), "{unseen_stamp}");
            assert_eq!(out.seq, 8, "{unseen_stamp}");
        }
    }

    #[test]
    fn copies_that_differ_only_in_the_council_or_its_seen_are_not_the_same_settings() {
        let held = base();
        let mut other_council = held.clone();
        other_council.council = council("opus");
        assert!(!same_settings(&held, &other_council));
        assert!(!same_settings(&other_council, &held));
        let mut other_seen = held.clone();
        other_seen.council_seen.insert(id(A), 3);
        assert!(!same_settings(&held, &other_seen));
        assert!(!same_settings(&other_seen, &held));
        assert!(same_settings(&held, &held.clone()));
    }

    #[test]
    fn a_split_that_sets_the_council_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item()
    {
        let start = base();
        let a = numbered(&start, &set(council("opus")), id(A));
        let b = numbered(
            &numbered(&start, &set_project(1, "one"), id(B)),
            &set(council("sonnet")),
            id(B),
        );
        let out = merged(&a, &b);
        assert_eq!(out.council, council("sonnet"));
        assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
        assert_eq!(
            out.overwritten[&SettingKey::Council],
            Overwritten {
                kept: Some(SettingValue::Council(council("sonnet"))),
                lost: Some(SettingValue::Council(council("opus"))),
                lost_stamp: Stamp { seq: 2, by: id(A) },
            }
        );
    }

    #[test]
    fn the_family_names_council_and_the_constant_when_the_acting_machine_is_older() {
        let text = older(BEFORE_COUNCIL);
        assert!(text.contains("council"), "{text}");
        assert!(text.contains("a council setting"), "{text}");
        assert!(
            text.contains(&format!("protocol {COUNCIL_SETTINGS_SINCE}")),
            "{text}"
        );
    }

    #[test]
    fn a_forwarded_council_edit_is_refused_with_its_name_and_protocol() {
        let acting = id(B);
        assert_eq!(
            passed_on_refusal(&SettingKey::Council, acting, BEFORE_COUNCIL),
            format!(
                "cannot pass a council setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE_COUNCIL}: council settings need protocol \
                     {COUNCIL_SETTINGS_SINCE}"
            )
        );
    }
}

mod away;

mod director {
    use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;
    use foundry_proto::settings::{
        AnswersPerIssue, DirectorSettings, Family, NeedsInfoMode, StuckRetryMode,
    };

    use super::*;

    const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;

    fn director(answers: u8, paused: bool) -> DirectorSettings {
        DirectorSettings::new(
            NeedsInfoMode::Off,
            StuckRetryMode::Off,
            AnswersPerIssue::new(answers).unwrap(),
            paused,
            foundry_proto::settings::DisputedFindingMode::Off,
        )
    }

    fn set(settings: DirectorSettings) -> Edit {
        Edit::SetDirector {
            settings,
            fields: Vec::new(),
        }
    }

    fn later() -> serde_json::Value {
        serde_json::json!({
            "needs_info": "ask",
            "stuck_retry": "draft",
            "answers_per_issue": 9,
            "paused": false,
            "budget": 4,
        })
    }

    fn read(json: &serde_json::Value) -> DirectorSettings {
        serde_json::from_value(json.clone()).unwrap()
    }

    fn written(settings: &SharedSettings) -> serde_json::Value {
        serde_json::to_value(&settings.director).unwrap()
    }

    fn held() -> SharedSettings {
        numbered(&base(), &set(director(3, true)), id(A))
    }

    #[test]
    fn a_copy_from_before_the_director_leaves_the_director_held_here_as_it_is() {
        let held = held();
        assert_eq!(held.director, director(3, true));
        let mut copy = held.for_protocol(BEFORE_DIRECTOR);
        assert_ne!(copy, held);
        assert!(copy.director.is_default());
        keep_family(&held, &mut copy, Family::Director);
        assert_eq!(copy, held);
        assert_eq!(
            with_copy(&held, BEFORE_DIRECTOR, held.for_protocol(BEFORE_DIRECTOR)),
            held
        );

        let theirs = numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_DIRECTOR);
        let out = with_copy(&held, BEFORE_DIRECTOR, theirs);
        assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
        assert_eq!(out.director, held.director);
        assert_eq!(out.director_seen, held.director_seen);
        let key = StampKey::Setting(SettingKey::Director);
        assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
    }

    #[test]
    fn put_carries_the_director_setting_and_none_puts_back_the_default() {
        let stamp = Stamp { seq: 1, by: id(A) };
        let key = StampKey::Setting(SettingKey::Director);
        let mut settings = base();
        crate::coordinator::put(
            &mut settings,
            &key,
            Some(Value::Setting(SettingValue::Director(director(4, true)))),
            stamp,
        );
        assert_eq!(settings.director, director(4, true));
        crate::coordinator::put(&mut settings, &key, None, stamp);
        assert!(settings.director.is_default(), "{:?}", settings.director);
    }

    #[test]
    fn a_split_that_sets_the_director_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item()
    {
        let start = base();
        let a = numbered(&start, &set(director(3, true)), id(A));
        let b = numbered(
            &numbered(&start, &set_project(1, "one"), id(B)),
            &set(director(5, false)),
            id(B),
        );
        let out = merged(&a, &b);
        assert_eq!(out.director, director(5, false));
        assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
        assert_eq!(
            out.overwritten[&SettingKey::Director],
            Overwritten {
                kept: Some(SettingValue::Director(director(5, false))),
                lost: Some(SettingValue::Director(director(3, true))),
                lost_stamp: Stamp { seq: 2, by: id(A) },
            }
        );
    }

    #[test]
    fn a_split_whose_later_side_saved_back_to_the_defaults_reads_the_defaults() {
        let start = base();
        let a = numbered(&start, &set(director(3, true)), id(A));
        let b = numbered(
            &numbered(&start, &set_project(1, "one"), id(B)),
            &set(DirectorSettings::default()),
            id(B),
        );
        let out = merged(&a, &b);
        assert!(out.director.is_default(), "{:?}", out.director);
        assert_eq!(
            out.overwritten[&SettingKey::Director],
            Overwritten {
                kept: None,
                lost: Some(SettingValue::Director(director(3, true))),
                lost_stamp: Stamp { seq: 2, by: id(A) },
            }
        );

        let paused_later = numbered(
            &numbered(&start, &set_project(1, "one"), id(A)),
            &set(director(1, true)),
            id(A),
        );
        let cleared = numbered(&start, &set(DirectorSettings::default()), id(B));
        let out = merged(&paused_later, &cleared);
        assert_eq!(out.director, director(1, true));
    }

    #[test]
    fn a_director_from_a_later_build_passes_through_every_merge_as_it_was_sent() {
        let sent = later();
        let held = numbered(&base(), &set(read(&sent)), id(A));
        assert!(held.director.has_unread());
        assert_eq!(written(&held), sent);

        for protocol in [DIRECTOR_SETTINGS_SINCE, BEFORE_DIRECTOR] {
            let mut copy = held.for_protocol(protocol);
            keep_family(&held, &mut copy, Family::Director);
            assert!(copy.director.has_unread(), "{protocol}");
            assert_eq!(written(&copy), sent, "{protocol}");
            let out = with_copy(&held, protocol, held.for_protocol(protocol));
            assert!(out.director.has_unread(), "{protocol}");
            assert_eq!(written(&out), sent, "{protocol}");
        }

        let peer = numbered(&held, &set_project(1, "one"), id(B));
        let out = merged(&held, &peer);
        assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
        assert!(out.director.has_unread());
        assert_eq!(written(&out), sent);

        let stamp = Stamp { seq: 9, by: id(B) };
        let key = StampKey::Setting(SettingKey::Director);
        let mut put_here = base();
        crate::coordinator::put(
            &mut put_here,
            &key,
            Some(Value::Setting(SettingValue::Director(read(&sent)))),
            stamp,
        );
        assert_eq!(written(&put_here), sent);

        let start = base();
        let ours = numbered(
            &numbered(&start, &set_project(2, "two"), id(A)),
            &set(read(&sent)),
            id(A),
        );
        let theirs = numbered(&start, &set(director(2, false)), id(B));
        let out = merged(&ours, &theirs);
        assert!(out.director.has_unread());
        assert_eq!(written(&out), sent);
        match &out.overwritten[&SettingKey::Director].kept {
            Some(SettingValue::Director(kept)) => {
                assert_eq!(serde_json::to_value(kept).unwrap(), sent);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn the_acting_machine_puts_only_the_named_fields_on_the_director_it_holds() {
        let (_dir, coordinator) = alone();
        let sent = later();
        coordinator.edit(set(read(&sent))).await.unwrap();

        let stale = DirectorSettings::new(
            NeedsInfoMode::Off,
            StuckRetryMode::Off,
            AnswersPerIssue::new(1).unwrap(),
            true,
            foundry_proto::settings::DisputedFindingMode::Off,
        );
        coordinator
            .edit(Edit::SetDirector {
                settings: stale.clone(),
                fields: vec!["paused".to_owned()],
            })
            .await
            .unwrap();
        let held = lock(&coordinator.store).settings().unwrap();
        let mut paused = sent.clone();
        paused["paused"] = true.into();
        assert!(held.director.has_unread());
        assert_eq!(written(&held), paused);

        coordinator
            .edit(Edit::SetDirector {
                settings: stale,
                fields: vec!["answers_per_issue".to_owned()],
            })
            .await
            .unwrap();
        let held = lock(&coordinator.store).settings().unwrap();
        paused["answers_per_issue"] = 1.into();
        assert_eq!(written(&held), paused);
    }
}
