use foundry_proto::ids::SkillId;
use foundry_proto::settings::Skill;

use super::*;

const MIB: u64 = 1024 * 1024;

fn kid(n: u128) -> SkillId {
    SkillId(uuid::Uuid::from_u128(n))
}

fn digest(c: char) -> String {
    c.to_string().repeat(64)
}

fn skill(n: u128, name: &str, c: char) -> Skill {
    Skill {
        id: kid(n),
        name: name.into(),
        description: format!("what {name} does"),
        digest: digest(c),
        size: 1000,
        files: 3,
    }
}

fn put(skill: Skill) -> Edit {
    Edit::PutSkill { skill }
}

fn remove(n: u128) -> Edit {
    Edit::RemoveSkill { id: kid(n) }
}

fn key(n: u128) -> SettingKey {
    SettingKey::Skill(kid(n))
}

fn holding(skills: &[(Skill, Stamp)]) -> SharedSettings {
    let mut held = base();
    for (skill, stamp) in skills {
        held.skills.insert(skill.id, skill.clone());
        held.stamps
            .insert(StampKey::Setting(SettingKey::Skill(skill.id)), *stamp);
    }
    held
}

fn stamped(skill: Skill) -> (Skill, Stamp) {
    (skill, Stamp { seq: 1, by: id(A) })
}

fn facts(protocols: &[(u128, u16)]) -> Facts {
    Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: 0,
        vims: None,
        sender_speaks: None,
    }
}

fn all_at_the_floor() -> Facts {
    facts(&[(A, MIN_PROTOCOL), (B, MIN_PROTOCOL)])
}

fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    match breaks(&store, held, edit, facts).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal.why),
        Verdict::Ask(_) => panic!("asked Vims about a skill"),
        Verdict::Removes { .. } => panic!("took an account out of disabled for a skill"),
    }
}

fn refused(held: &SharedSettings, edit: &Edit) -> String {
    judged(held, edit, &all_at_the_floor()).unwrap_err()
}

#[test]
fn a_refused_put_names_the_rule_and_never_repeats_what_the_skill_holds() {
    let secret = "sk-ant-secret0123";
    let held = holding(&[stamped(skill(7, "fine", 'b'))]);
    let leaky = [
        Skill {
            name: format!("Bad {secret}"),
            ..skill(1, "fine", 'a')
        },
        Skill {
            description: format!("{secret} ").repeat(100),
            ..skill(1, "fine", 'a')
        },
        Skill {
            description: format!("token {secret}"),
            digest: format!("{secret}!"),
            ..skill(1, "fine", 'a')
        },
        Skill {
            description: format!("token {secret}"),
            size: 10 * MIB + 1,
            ..skill(1, "fine", 'a')
        },
        Skill {
            description: format!("token {secret}"),
            files: 0,
            ..skill(1, "fine", 'a')
        },
    ];
    for asked in leaky {
        let why = refused(&held, &put(asked.clone()));
        assert!(why.contains("skill"), "{why}");
        assert!(!why.contains(secret), "{why}");
    }
    let mut removed = holding(&[]);
    removed
        .stamps
        .insert(StampKey::Setting(key(1)), Stamp { seq: 1, by: id(A) });
    let again = Skill {
        description: format!("token {secret}"),
        ..skill(1, "again", 'a')
    };
    let why = refused(&removed, &put(again));
    assert!(!why.contains(secret), "{why}");
}

#[test]
fn a_removal_of_a_held_skill_holds() {
    let held = holding(&[stamped(skill(1, "fine", 'a'))]);
    assert_eq!(
        judged(&held, &remove(1), &all_at_the_floor()),
        Ok(remove(1))
    );
}

#[test]
fn a_remove_of_a_skill_this_copy_does_not_hold_is_refused() {
    let held = holding(&[]);
    assert!(refused(&held, &remove(1)).contains("skill"));
    let mut gone = holding(&[stamped(skill(1, "fine", 'a'))]);
    gone.skills.clear();
    assert!(judged(&gone, &remove(1), &all_at_the_floor()).is_err());
}

#[test]
fn a_remove_passes_with_a_listed_peer_at_the_floor_or_unknown() {
    let held = holding(&[stamped(skill(1, "fine", 'a'))]);
    for protocols in [all_at_the_floor(), facts(&[(A, MIN_PROTOCOL)]), facts(&[])] {
        assert_eq!(judged(&held, &remove(1), &protocols), Ok(remove(1)));
    }
}

#[test]
fn a_skill_edit_is_numbered_and_raises_only_the_skill_seen() {
    let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    assert_eq!(held.skills[&kid(1)], skill(1, "fine", 'a'));
    assert_eq!(
        held.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 2, by: id(A) }
    );
    assert_eq!(*held.skill_seen, [(id(A), 2)].into());
    assert!(held.host_seen.is_empty() && held.schedule_seen.is_empty());
    let held = numbered(&held, &set_host(5), id(B));
    let held = numbered(&held, &remove(1), id(B));
    assert!(held.skills.is_empty());
    assert_eq!(
        held.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 4, by: id(B) }
    );
    assert_eq!(*held.skill_seen, [(id(A), 2), (id(B), 4)].into());
    assert_eq!(*held.host_seen, [(id(B), 3)].into());
}

#[test]
fn the_higher_stamp_keeps_its_whole_value_in_either_order() {
    let start = holding(&[]);
    let a = numbered(&start, &put(skill(1, "fine", 'a')), id(A));
    let b = numbered(
        &numbered(&a, &set_host(1), id(B)),
        &put(skill(1, "fine", 'b')),
        id(B),
    );
    let out = merged(&a, &b);
    assert_eq!(out.skills[&kid(1)], skill(1, "fine", 'b'));
    assert_eq!(
        out.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 4, by: id(B) }
    );
    assert!(out.overwritten.is_empty());
}

#[test]
fn two_sides_that_put_one_skill_unseen_by_each_other_raise_an_item() {
    let start = holding(&[]);
    let a = numbered(&start, &put(skill(1, "one", 'a')), id(A));
    let b = numbered(&start, &put(skill(1, "two", 'b')), id(B));
    let out = merged(&a, &b);
    assert_eq!(out.skills[&kid(1)].name, "one");
    assert_eq!(
        out.overwritten,
        [(
            key(1),
            Overwritten {
                kept: Some(SettingValue::Skill(skill(1, "one", 'a'))),
                lost: Some(SettingValue::Skill(skill(1, "two", 'b'))),
                lost_stamp: Stamp { seq: 2, by: id(B) },
            }
        )]
        .into()
    );
    let mut covered = b.clone();
    covered.skill_seen.insert(id(A), 2);
    assert!(merged(&a, &covered).overwritten.is_empty());
}

#[test]
fn a_removed_skill_stays_removed_whatever_the_stamps() {
    let start = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    let removed = numbered(&start, &remove(1), id(A));
    let far = numbered(&start, &put(skill(1, "fine", 'b')), id(B));
    let far = numbered(&far, &put(skill(1, "fine", 'c')), id(B));
    assert!(far.stamps[&StampKey::Setting(key(1))] > removed.stamps[&StampKey::Setting(key(1))]);
    let out = merged(&removed, &far);
    assert!(out.skills.is_empty(), "{out:?}");
    assert_eq!(
        out.stamps[&StampKey::Setting(key(1))],
        removed.stamps[&StampKey::Setting(key(1))]
    );
}

#[test]
fn two_removals_keep_the_higher_stamp() {
    let start = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    let a = numbered(&start, &remove(1), id(A));
    let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
    let out = merged(&a, &b);
    assert!(out.skills.is_empty());
    assert_eq!(
        out.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 4, by: id(B) }
    );
}

#[test]
fn a_skill_absent_with_no_removed_stamp_is_not_a_removal() {
    let a = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    let out = merged(&a, &holding(&[]));
    assert_eq!(out.skills[&kid(1)], skill(1, "fine", 'a'));
}

#[test]
fn a_skill_key_is_judged_by_the_skill_seen_and_not_by_the_other_seen_maps() {
    let side = |by: u128, name: &str| {
        let mut side = numbered(&holding(&[]), &put(skill(1, name, 'a')), id(by));
        side.seen = [(id(A), 2), (id(B), 2)].into();
        *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
        *side.host_seen = [(id(A), 2), (id(B), 2)].into();
        *side.schedule_seen = [(id(A), 2), (id(B), 2)].into();
        side
    };
    let out = merged(&side(A, "one"), &side(B, "two"));
    assert_eq!(out.overwritten.len(), 1);
}

#[test]
fn a_copy_whose_skill_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
    let mut held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    held.skill_seen.clear();
    let out = merge(&held, &holding(&[]));
    assert_eq!(out.seq, held.seq, "{out:?}");
    assert_eq!(*out.skill_seen, [(id(A), 2)].into());
}

#[tokio::test]
async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_skill_seen() {
    let (_dir, coordinator) = alone();
    let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
    theirs.skill_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), MIN_PROTOCOL, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(*after.skill_seen, [(id(A), 2), (id(9), 40)].into());
}

#[test]
fn a_skill_edit_is_sent_to_an_acting_machine_at_the_floor() {
    let (_dir, coordinator) = alone();
    let dismiss = Edit::Dismiss { setting: key(1) };
    lock(&coordinator.speaks).insert(id(B), MIN_PROTOCOL);
    for edit in [put(skill(1, "fine", 'a')), remove(1), dismiss] {
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Default::default()),
            None,
            "{edit:?}"
        );
    }
}

#[test]
fn put_drops_a_skill_whose_id_is_not_its_keys() {
    let stamp = Stamp { seq: 1, by: id(A) };
    let wrong = StampKey::Setting(key(1));
    let value = || Some(Value::Setting(SettingValue::Skill(skill(2, "other", 'b'))));
    let mut settings = base();
    crate::coordinator::put(&mut settings, &wrong, value(), stamp);
    assert!(settings.skills.is_empty());
    let mut settings = holding(&[stamped(skill(1, "one", 'a'))]);
    crate::coordinator::put(&mut settings, &wrong, value(), stamp);
    assert!(settings.skills.is_empty());
}
