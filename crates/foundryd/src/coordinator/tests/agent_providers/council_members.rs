use foundry_proto::ids::LensId;
use foundry_proto::messages::COUNCIL_MEMBERS_SINCE;
use foundry_proto::settings::{
    AddedLens, CouncilGate, CouncilLens, CouncilSeat, CouncilSettings, KeptCouncil, LensSeat,
};

use super::*;

const BELOW_MEMBERS: u16 = COUNCIL_MEMBERS_SINCE - 1;
const RUNS_OLDER: &str = "m1 runs an older Foundry, which cannot run a council with members or \
                          added lenses. Update it, or remove it from the fleet, then try again.";
const CANNOT_TELL: &str = "Foundry cannot tell yet whether m1 can run a council with members or \
                           added lenses. Bring it online, or remove it from the fleet, then try \
                           again.";

fn member(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.into()),
        ..CouncilSeat::default()
    }
}

fn members(models: &[&str]) -> CouncilSettings {
    let mut council = CouncilSettings::default();
    council.members = models.iter().map(|model| member(model)).collect();
    council
}

fn lens(id: LensId) -> AddedLens {
    AddedLens {
        id,
        name: "Accessibility".into(),
        question: "Can everyone use it?".into(),
    }
}

fn lenses() -> CouncilSettings {
    let mut council = CouncilSettings::default();
    council.lenses = vec![lens(LensId::random())];
    council
}

fn seats(model: &str) -> CouncilSettings {
    CouncilSettings::default().with(CouncilLens::Intent, member(model))
}

fn set(settings: CouncilSettings) -> Edit {
    keeping(settings, KeptCouncil::default())
}

fn keeping(settings: CouncilSettings, keeps: KeptCouncil) -> Edit {
    Edit::SetCouncil { settings, keeps }
}

fn stored(council: CouncilSettings) -> SharedSettings {
    SharedSettings { council, ..base() }
}

async fn council_of(coordinator: &Coordinator) -> CouncilSettings {
    coordinator.held().await.unwrap().council
}

#[tokio::test]
async fn members_and_added_lenses_are_refused_while_a_listed_machine_is_too_old_for_them() {
    for council in [members(&["opus", "sonnet"]), lenses()] {
        for (other, sentence) in [(Some(BELOW_MEMBERS), RUNS_OLDER), (None, CANNOT_TELL)] {
            let (_dir, coordinator) = acting_here(base(), other);
            for from in [None, Some(id(B))] {
                if from.is_some() {
                    lock(&coordinator.speaks).insert(id(B), COUNCIL_MEMBERS_SINCE);
                }
                let answer = said(made(&coordinator, from, set(council.clone())).await);
                assert_eq!(answer, sentence, "{council:?}");
            }
            assert!(council_of(&coordinator).await.is_default());
        }
        let (_dir, coordinator) = acting_here(base(), Some(COUNCIL_MEMBERS_SINCE));
        made(&coordinator, None, set(council.clone()))
            .await
            .unwrap();
        assert_eq!(council_of(&coordinator).await, council);
    }
}

#[tokio::test]
async fn changing_stored_members_or_lenses_is_refused_the_same_way_and_clearing_them_is_taken() {
    for (held, changed) in [
        (members(&["opus", "sonnet"]), members(&["opus"])),
        (lenses(), lenses()),
    ] {
        let (_dir, coordinator) = acting_here(stored(held.clone()), Some(BELOW_MEMBERS));
        assert_eq!(
            said(made(&coordinator, None, set(changed)).await),
            RUNS_OLDER
        );
        assert_eq!(council_of(&coordinator).await, held);
        made(&coordinator, None, set(seats("opus"))).await.unwrap();
        assert_eq!(council_of(&coordinator).await, seats("opus"));
    }
}

#[tokio::test]
async fn saving_seats_alone_is_taken_in_every_fleet_and_keeps_the_members_and_lenses() {
    let mut held = members(&["opus", "sonnet"]);
    held.lenses = lenses().lenses;
    let keeps = KeptCouncil {
        members: true,
        lenses: true,
        gate: true,
        ..KeptCouncil::default()
    };
    for other in [Some(BELOW_MEMBERS), Some(COUNCIL_MEMBERS_SINCE), None] {
        let (_dir, coordinator) = acting_here(stored(held.clone()), other);
        made(&coordinator, None, keeping(seats("opus"), keeps))
            .await
            .unwrap();
        let expected = held.clone().with(CouncilLens::Intent, member("opus"));
        assert_eq!(council_of(&coordinator).await, expected);
    }
}

#[tokio::test]
async fn an_older_machines_save_keeps_what_it_cannot_name_and_a_newer_ones_clears_it() {
    let held = members(&["opus", "sonnet"]);
    for (speaks, expected) in [
        (
            BELOW_MEMBERS,
            held.clone().with(CouncilLens::Intent, member("opus")),
        ),
        (COUNCIL_MEMBERS_SINCE, seats("opus")),
    ] {
        let (_dir, coordinator) = acting_here(stored(held.clone()), Some(speaks));
        lock(&coordinator.speaks).insert(id(B), speaks);
        made(&coordinator, Some(id(B)), set(seats("opus")))
            .await
            .unwrap();
        assert_eq!(council_of(&coordinator).await, expected, "{speaks}");
    }
}

#[tokio::test]
async fn a_machine_too_old_for_members_or_added_lenses_is_not_listed_while_either_is_stored() {
    for council in [members(&["opus"]), lenses()] {
        for (protocol, listed) in [
            (Some(BELOW_MEMBERS), false),
            (None, false),
            (Some(COUNCIL_MEMBERS_SINCE), true),
        ] {
            let (_dir, coordinator) =
                acting_here(stored(council.clone()), Some(COUNCIL_MEMBERS_SINCE));
            assert_eq!(
                lists(&coordinator, protocol).await,
                listed,
                "{protocol:?} {council:?}"
            );
        }
    }
    let (_dir, coordinator) = acting_here(stored(seats("opus")), Some(BELOW_MEMBERS));
    assert!(lists(&coordinator, Some(BELOW_MEMBERS)).await);
}

#[tokio::test]
async fn a_change_to_the_members_lenses_or_gate_is_not_passed_to_an_older_acting_machine() {
    let settings = stored(members(&["opus", "sonnet"]));
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    let ask = |edit: &Edit, speaks: u16| {
        lock(&coordinator.speaks).insert(id(B), speaks);
        coordinator.uncarried(id(B), edit, Held::of(&settings, edit))
    };
    let mut decides = settings.council.clone();
    decides.gate = CouncilGate::Decides;
    for council in [members(&["opus"]), members(&[]), lenses(), decides] {
        let edit = set(council);
        assert_eq!(ask(&edit, BELOW_MEMBERS), Some(BELOW_MEMBERS), "{edit:?}");
        assert_eq!(ask(&edit, COUNCIL_MEMBERS_SINCE), None, "{edit:?}");
        let error = coordinator.held_back(
            &edit,
            id(B),
            BELOW_MEMBERS,
            false,
            Held::of(&settings, &edit),
        );
        let said = error.to_string();
        let expected = format!(
            "cannot pass the council's members, added lenses and gate on to {}, the acting \
             coordinator, which speaks protocol {BELOW_MEMBERS}: they need protocol \
             {COUNCIL_MEMBERS_SINCE}",
            id(B)
        );
        assert!(said.ends_with(&expected), "{said}");
    }
    let same = set(settings
        .council
        .clone()
        .with(CouncilLens::Intent, member("haiku")));
    let kept = keeping(
        seats("haiku"),
        KeptCouncil {
            members: true,
            lenses: true,
            gate: true,
            ..KeptCouncil::default()
        },
    );
    for edit in [same, kept] {
        assert_eq!(ask(&edit, BELOW_MEMBERS), None, "{edit:?}");
    }
}

#[tokio::test]
async fn a_seat_on_a_lens_the_council_does_not_hold_is_refused() {
    let (_dir, coordinator) = acting_here(base(), Some(COUNCIL_MEMBERS_SINCE));
    let held = lens(LensId::random());
    let on = |id: LensId| LensSeat {
        lens: CouncilLens::Added(id),
        seat: CouncilSeat::default(),
    };
    let with = |seat: LensSeat| {
        let mut council = CouncilSettings::default();
        council.lenses = vec![held.clone()];
        council.with_seats(vec![seat])
    };
    let answer = said(made(&coordinator, None, set(with(on(LensId::random())))).await);
    assert!(
        answer.ends_with("has a seat on a lens the council does not hold"),
        "{answer}"
    );
    made(&coordinator, None, set(with(on(held.id))))
        .await
        .unwrap();
}

fn full() -> CouncilSettings {
    let mut council = members(&["opus", "sonnet"]);
    council.lenses = lenses().lenses;
    council.gate = CouncilGate::Advises;
    council
}

fn without_extras(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BELOW_MEMBERS);
    copy.council = CouncilSettings::of(copy.council.seats().to_vec());
    copy
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_extras_and_takes_the_seats() {
    let held = numbered(&base(), &set(full()), id(A));
    let older = numbered(&without_extras(&held), &set(seats("haiku")), id(B));
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BELOW_MEMBERS)]);
    let (out, refused) = with_copy_among(&held, BELOW_MEMBERS, older, &speaks);
    assert!(refused.is_empty(), "{refused:?}");
    let expected = held
        .council
        .clone()
        .with(CouncilLens::Intent, member("haiku"));
    assert_eq!(out.council, expected);
    let newer = numbered(&held, &set(seats("haiku")), id(B));
    let out = with_copy(&held, COUNCIL_MEMBERS_SINCE, newer);
    assert_eq!(out.council, seats("haiku"));
}

#[test]
fn members_a_newer_machine_cleared_do_not_come_back_through_an_older_one() {
    let stale = numbered(&base(), &set(full()), id(A));
    let cleared = numbered(&stale, &set(seats("opus")), id(A));
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE)]);
    let (_, refused) = with_copy_among(&stale, BELOW_MEMBERS, without_extras(&cleared), &speaks);
    assert_eq!(refused, BTreeSet::from([SettingKey::Council]));
}

#[test]
fn extras_lost_on_the_way_through_an_older_machine_come_back_with_the_same_change() {
    let mut gated = seats("opus");
    gated.gate = CouncilGate::Advises;
    for council in [full(), members(&["opus"]), lenses(), gated] {
        let at_a = numbered(&base(), &set(council.clone()), id(A));
        let sent = without_extras(&at_a);
        let (lost, refused) = with_copy_among(&base(), BELOW_MEMBERS, sent, &BTreeMap::new());
        assert!(refused.is_empty(), "{refused:?}");
        assert_ne!(lost.council, council);
        for out in [
            with_copy(&lost, COUNCIL_MEMBERS_SINCE, at_a.clone()),
            with_copy(&at_a, COUNCIL_MEMBERS_SINCE, lost.clone()),
        ] {
            assert_eq!(out.council, council);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }
    }
}

#[test]
fn each_side_of_an_overwritten_council_from_an_older_machine_takes_the_held_extras() {
    let held = numbered(&base(), &set(full()), id(A));
    let mut older = without_extras(&held);
    older.seq = held.seq + 1;
    let stamp = Stamp {
        seq: older.seq,
        by: id(B),
    };
    older
        .stamps
        .insert(StampKey::Overwritten(SettingKey::Council), stamp);
    older.overwritten.insert(
        SettingKey::Council,
        Overwritten {
            kept: Some(SettingValue::Council(seats("haiku"))),
            lost: Some(SettingValue::Council(seats("sonnet"))),
            lost_stamp: stamp,
        },
    );
    older.seen.insert(id(B), older.seq);
    older.council_seen.insert(id(B), older.seq);
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BELOW_MEMBERS)]);
    let (out, _) = with_copy_among(&held, BELOW_MEMBERS, older, &speaks);
    let item = &out.overwritten[&SettingKey::Council];
    let with = |model| {
        Some(SettingValue::Council(
            held.council
                .clone()
                .with(CouncilLens::Intent, member(model)),
        ))
    };
    assert_eq!(item.kept, with("haiku"));
    assert_eq!(item.lost, with("sonnet"));
}
