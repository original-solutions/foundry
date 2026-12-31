use foundry_proto::ids::LensId;
use foundry_proto::messages::{COUNCIL_GATE_SINCE, COUNCIL_MEMBERS_SINCE};
use foundry_proto::settings::{
    AddedLens, CouncilGate, CouncilLens, CouncilSeat, CouncilSettings, KeptCouncil, LensSeat,
};

use super::*;

const BELOW_MEMBERS: u16 = COUNCIL_MEMBERS_SINCE - 1;
const BELOW_GATE: u16 = COUNCIL_GATE_SINCE - 1;
const RUNS_OLDER: &str = "m1 runs an older Foundry, which cannot run a council with members or \
                          added lenses. Update it, or remove it from the fleet, then try again.";
const CANNOT_TELL: &str = "Foundry cannot tell yet whether m1 can run a council with members or \
                           added lenses. Bring it online, or remove it from the fleet, then try \
                           again.";

fn runs_older(what: &str) -> String {
    RUNS_OLDER.replace("a council with members or added lenses", what)
}

fn cannot_tell(what: &str) -> String {
    CANNOT_TELL.replace("a council with members or added lenses", what)
}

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

fn on_account(model: &str, account: &str) -> CouncilSettings {
    let seat = CouncilSeat {
        account: Some(IdentityKey::new("acme", account)),
        ..member(model)
    };
    CouncilSettings::default().with(CouncilLens::Intent, seat)
}

fn gated(gate: CouncilGate) -> CouncilSettings {
    let mut council = CouncilSettings::default();
    council.gate = gate;
    council
}

fn project_gated(council_gate: Option<CouncilGate>) -> Edit {
    let factory = ProjectFactory {
        council_gate,
        ..ProjectFactory::default()
    };
    let project = super::super::director_login_older::portal().id;
    Edit::SetProjectFactory {
        project,
        factory,
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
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
            let answer = said(made(&coordinator, None, set(council.clone())).await);
            assert_eq!(answer, sentence, "{council:?}");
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
    let edit = set(decides);
    assert_eq!(ask(&edit, BELOW_GATE), Some(BELOW_GATE));
    assert_eq!(ask(&edit, COUNCIL_GATE_SINCE), None);
    let held = Held::of(&settings, &edit);
    let said = coordinator
        .held_back(&edit, id(B), BELOW_GATE, false, held)
        .to_string();
    let expected = format!(
        "cannot pass the council's gate, a seat on an added lens or an account on to {}, the \
         acting coordinator, which speaks protocol {BELOW_GATE}: they need protocol \
         {COUNCIL_GATE_SINCE}",
        id(B)
    );
    assert!(said.ends_with(&expected), "{said}");
    for council in [members(&["opus"]), members(&[]), lenses()] {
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
    let (_dir, coordinator) = acting_here(base(), Some(COUNCIL_GATE_SINCE));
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
    copy.council = CouncilSettings::of(copy.council.seats().to_vec()).without_accounts();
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
fn a_council_a_newer_machine_changed_waits_for_it_when_an_older_one_passes_it_on() {
    let stale = numbered(&base(), &set(full()), id(A));
    let mut changed = members(&["haiku"]);
    changed.gate = CouncilGate::Advises;
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE)]);
    for council in [seats("opus"), changed, on_account("opus", "tom")] {
        let newer = numbered(&stale, &set(council.clone()), id(A));
        let (at_c, refused) =
            with_copy_among(&stale, BELOW_MEMBERS, without_extras(&newer), &speaks);
        assert_eq!(refused, BTreeSet::from([SettingKey::Council]));
        assert_eq!(at_c.council, stale.council);
        let key = StampKey::Setting(SettingKey::Council);
        assert_eq!(at_c.stamps.get(&key), stale.stamps.get(&key));
        assert_eq!(at_c.council_seen, stale.council_seen);
        for out in [
            with_copy(&at_c, COUNCIL_MEMBERS_SINCE, newer.clone()),
            with_copy(&newer, COUNCIL_MEMBERS_SINCE, at_c),
        ] {
            assert_eq!(out.council, council);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }
    }
}

#[test]
fn a_council_changed_by_a_machine_of_unknown_protocol_is_refused_while_extras_are_held() {
    for council in [full(), on_account("opus", "tom")] {
        let held = numbered(&base(), &set(council.clone()), id(A));
        let relayed = numbered(&without_extras(&held), &set(seats("haiku")), id(B));
        let (out, refused) = with_copy_among(&held, BELOW_MEMBERS, relayed, &BTreeMap::new());
        assert_eq!(refused, BTreeSet::from([SettingKey::Council]));
        assert_eq!(out.council, council);
    }
}

#[test]
fn an_overwritten_side_of_unknown_protocol_refuses_the_whole_council() {
    let held = numbered(&base(), &set(full()), id(A));
    let mut relayed = without_extras(&held);
    let lost_stamp = Stamp {
        seq: held.seq + 1,
        by: id(B),
    };
    relayed.overwritten.insert(
        SettingKey::Council,
        Overwritten {
            kept: Some(SettingValue::Council(relayed.council.clone())),
            lost: Some(SettingValue::Council(seats("haiku"))),
            lost_stamp,
        },
    );
    let stamp = Stamp {
        seq: held.seq + 2,
        by: id(A),
    };
    relayed
        .stamps
        .insert(StampKey::Overwritten(SettingKey::Council), stamp);
    relayed.seq = stamp.seq;
    let (out, refused) = with_copy_among(&held, BELOW_MEMBERS, relayed, &BTreeMap::new());
    assert_eq!(refused, BTreeSet::from([SettingKey::Council]));
    assert_eq!(out.council, held.council);
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
}

#[test]
fn a_seat_an_older_machine_did_not_change_keeps_its_account() {
    let council = on_account("opus", "tom").with(CouncilLens::Correctness, member("sonnet"));
    let held = numbered(&base(), &set(council.clone()), id(A));
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BELOW_MEMBERS)]);
    let plain = council.clone().without_accounts();
    for (edited, expected) in [
        (
            plain
                .clone()
                .with(CouncilLens::Correctness, member("haiku")),
            council
                .clone()
                .with(CouncilLens::Correctness, member("haiku")),
        ),
        (
            plain.clone().with(CouncilLens::Intent, member("haiku")),
            plain.with(CouncilLens::Intent, member("haiku")),
        ),
    ] {
        let older = numbered(&without_extras(&held), &set(edited), id(B));
        let (out, refused) = with_copy_among(&held, BELOW_MEMBERS, older, &speaks);
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(out.council, expected);
    }
}

#[tokio::test]
async fn an_older_machines_save_keeps_the_account_of_a_seat_it_did_not_change() {
    let held = on_account("opus", "tom");
    let (_dir, coordinator) = acting_here(stored(held.clone()), Some(BELOW_MEMBERS));
    lock(&coordinator.speaks).insert(id(B), BELOW_MEMBERS);
    let sent = seats("opus").with(CouncilLens::Correctness, member("haiku"));
    made(&coordinator, Some(id(B)), set(sent)).await.unwrap();
    let expected = held.with(CouncilLens::Correctness, member("haiku"));
    assert_eq!(council_of(&coordinator).await, expected);
}

#[tokio::test]
async fn an_account_or_a_set_gate_is_refused_while_a_listed_machine_is_too_old_for_it() {
    let project = super::super::director_login_older::portal();
    let with_project = SharedSettings {
        projects: vec![project],
        ..base()
    };
    let member_on = {
        let mut council = members(&["opus", "sonnet"]);
        council.members[0].account = Some(IdentityKey::new("acme", "tom"));
        council
    };
    let added = lenses();
    let on_added = added.clone().with_seats(vec![LensSeat {
        lens: CouncilLens::Added(added.lenses[0].id),
        seat: member("opus"),
    }]);
    for (edit, cleared, what) in [
        (
            set(member_on),
            set(CouncilSettings::default()),
            "a council with an account on a member",
        ),
        (
            set(on_added),
            set(CouncilSettings::default()),
            "a council with a seat on an added lens",
        ),
        (
            set(on_account("opus", "tom")),
            set(seats("opus")),
            "a council with an account on a seat",
        ),
        (
            set(gated(CouncilGate::Advises)),
            set(gated(CouncilGate::Off)),
            "the council's review gate",
        ),
        (
            project_gated(Some(CouncilGate::Decides)),
            project_gated(Some(CouncilGate::Off)),
            "a project's review gate",
        ),
    ] {
        for (other, sentence) in [
            (Some(BELOW_GATE), runs_older(what)),
            (None, cannot_tell(what)),
        ] {
            let (_dir, coordinator) = acting_here(with_project.clone(), other);
            let answer = said(made(&coordinator, None, edit.clone()).await);
            assert_eq!(answer, sentence, "{edit:?}");
            made(&coordinator, None, cleared.clone()).await.unwrap();
        }
        let (_dir, coordinator) = acting_here(with_project.clone(), Some(COUNCIL_GATE_SINCE));
        made(&coordinator, None, edit.clone()).await.unwrap();
        for (protocol, listed) in [
            (Some(BELOW_GATE), false),
            (None, false),
            (Some(COUNCIL_GATE_SINCE), true),
        ] {
            let held = coordinator.held().await.unwrap();
            let (_dir, coordinator) = acting_here(held, Some(COUNCIL_GATE_SINCE));
            assert_eq!(lists(&coordinator, protocol).await, listed, "{edit:?}");
        }
        let held = coordinator.held().await.unwrap();
        let (_dir, coordinator) = acting_here(held, Some(BELOW_GATE));
        made(&coordinator, None, edit).await.unwrap();
        made(&coordinator, None, cleared).await.unwrap();
    }
}

#[tokio::test]
async fn a_change_to_a_seats_account_is_not_passed_to_an_older_acting_machine() {
    let settings = stored(on_account("opus", "tom"));
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    let ask = |edit: &Edit, speaks: u16| {
        lock(&coordinator.speaks).insert(id(B), speaks);
        coordinator.uncarried(id(B), edit, Held::of(&settings, edit))
    };
    for (council, needs) in [
        (on_account("opus", "sam"), COUNCIL_GATE_SINCE),
        (seats("opus"), COUNCIL_MEMBERS_SINCE),
    ] {
        let edit = set(council.clone());
        assert_eq!(ask(&edit, needs - 1), Some(needs - 1), "{edit:?}");
        assert_eq!(ask(&edit, needs), None, "{edit:?}");
        let keeps = KeptCouncil {
            seats: true,
            ..KeptCouncil::default()
        };
        assert_eq!(ask(&keeping(council, keeps), BELOW_MEMBERS), None);
    }
    let elsewhere = on_account("opus", "tom").with(CouncilLens::Correctness, member("haiku"));
    assert_eq!(ask(&set(elsewhere), BELOW_MEMBERS), None);
}

#[tokio::test]
async fn saving_members_alone_keeps_the_seats_held_now() {
    let (_dir, coordinator) = acting_here(stored(seats("haiku")), Some(COUNCIL_MEMBERS_SINCE));
    let mut stale = seats("opus");
    stale.members = vec![member("sonnet")];
    let keeps = KeptCouncil {
        seats: true,
        lenses: true,
        gate: true,
        ..KeptCouncil::default()
    };
    made(&coordinator, None, keeping(stale, keeps))
        .await
        .unwrap();
    let mut expected = seats("haiku");
    expected.members = vec![member("sonnet")];
    assert_eq!(council_of(&coordinator).await, expected);
}

#[test]
fn extras_lost_on_the_way_through_an_older_machine_come_back_with_the_same_change() {
    for council in [
        full(),
        members(&["opus"]),
        lenses(),
        gated(CouncilGate::Advises),
        on_account("opus", "tom"),
    ] {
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

#[test]
fn an_overwritten_item_an_older_machine_passes_back_gets_each_sides_own_extras() {
    let mut held = numbered(&base(), &set(on_account("opus", "tom")), id(A));
    held.council.members = members(&["opus"]).members;
    held.council.lenses = lenses().lenses;
    let mut lost = on_account("sonnet", "ann");
    lost.members = members(&["haiku", "sonnet"]).members;
    lost.lenses = lenses().lenses;
    lost.gate = CouncilGate::Advises;
    let stamp = |by| Stamp {
        seq: held.seq,
        by: id(by),
    };
    let (kept_stamp, lost_stamp) = (stamp(A), stamp(B));
    let mut kept = held.council.clone();
    kept.gate = CouncilGate::Decides;
    held.overwritten.insert(
        SettingKey::Council,
        Overwritten {
            kept: Some(SettingValue::Council(kept)),
            lost: Some(SettingValue::Council(lost)),
            lost_stamp,
        },
    );
    held.stamps
        .insert(StampKey::Overwritten(SettingKey::Council), kept_stamp);
    let mut older = without_extras(&held);
    let item = older.overwritten.get_mut(&SettingKey::Council).unwrap();
    for side in [&mut item.kept, &mut item.lost] {
        let Some(SettingValue::Council(council)) = side else {
            panic!("not a council: {side:?}");
        };
        *council = CouncilSettings::of(council.seats().to_vec()).without_accounts();
    }
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BELOW_MEMBERS)]);
    let (out, refused) = with_copy_among(&held, BELOW_MEMBERS, older, &speaks);
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(out, held);
}

mod a_refused_council_settles {
    use super::*;

    fn passed_back_and_forth(
        mut at_c: SharedSettings,
        mut at_b: SharedSettings,
    ) -> (SharedSettings, SharedSettings) {
        let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BELOW_MEMBERS)]);
        let mut seqs = Vec::new();
        for _ in 0..20 {
            let (next, refused) = with_copy_among(&at_c, BELOW_MEMBERS, at_b.clone(), &speaks);
            assert_eq!(refused, BTreeSet::from([SettingKey::Council]));
            at_c = next;
            at_b = merged(&at_b, &without_extras(&at_c));
            seqs.push((at_c.seq, at_b.seq));
        }
        assert!(seqs[2..].iter().all(|seq| *seq == seqs[2]), "{seqs:?}");
        (at_c, at_b)
    }

    #[test]
    fn copies_passed_between_it_and_an_older_machine_stop_changing() {
        let stale = numbered(&base(), &set(seats("opus")), id(A));
        let at_a = numbered(&stale, &set(seats("haiku")), id(A));
        let relayed = without_extras(&at_a);
        for (at_b, max_runs) in [
            (relayed.clone(), None),
            (numbered(&relayed, &set_factory(7), id(B)), Some(7)),
        ] {
            let (at_c, at_b) = passed_back_and_forth(stale.clone(), at_b);
            assert_eq!(at_c.council, seats("opus"));
            assert_eq!(at_b.council, seats("haiku"));
            assert_eq!(at_c.factory, max_runs.map(factory_settings));
            let linked = with_copy(&at_c, COUNCIL_MEMBERS_SINCE, at_a.clone());
            assert_eq!(linked.council, seats("haiku"));
            assert_eq!(linked.factory, at_c.factory);
            assert!(linked.overwritten.is_empty(), "{:?}", linked.overwritten);
            assert!(linked.seq > at_c.seq);
        }
    }

    #[test]
    fn a_refusal_that_changes_nothing_leaves_the_held_number_and_any_other_takes_its_own() {
        let stale = numbered(&base(), &set(seats("opus")), id(A));
        let relayed = without_extras(&numbered(&stale, &set(seats("haiku")), id(A)));
        let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE)]);
        let (first, _) = with_copy_among(&stale, BELOW_MEMBERS, relayed.clone(), &speaks);
        assert_ne!(first.seen, stale.seen);
        assert_eq!(first.seq, relayed.seq + 1);
        let later = SharedSettings {
            seq: first.seq + 5,
            ..relayed
        };
        let (again, _) = with_copy_among(&first, BELOW_MEMBERS, later, &speaks);
        assert_eq!(again, first);
    }
}
