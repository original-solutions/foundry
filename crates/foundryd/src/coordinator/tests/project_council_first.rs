use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::COUNCIL_FIRST_SINCE;

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BEFORE: u16 = COUNCIL_FIRST_SINCE - 1;
const SAVED: &str =
    "Waits for m1 to update before portal can have its council asked before answering.";

fn with(council_first: bool) -> ProjectFactory {
    ProjectFactory {
        council_first,
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(council_first: bool) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..with(council_first)
    }
}

fn naming(fields: &[&str], factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: fields.iter().map(|field| (*field).to_owned()).collect(),
        keeps: KeptFactory::default(),
    }
}

fn turned(on: bool) -> Edit {
    naming(&[ProjectFactory::COUNCIL_FIRST], with(on))
}

fn fleet() -> SharedSettings {
    SharedSettings {
        projects: vec![portal()],
        ..base()
    }
}

fn held() -> SharedSettings {
    numbered(&fleet(), &turned(true), id(A))
}

fn without_the_switch(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE);
    for factory in copy.project_factory.values_mut() {
        factory.council_first = false;
    }
    copy
}

fn is_on(settings: &SharedSettings) -> bool {
    settings.project_factory[&portal().id].council_first
}

fn judged(
    held: &SharedSettings,
    edit: &Edit,
    protocols: &[(u128, u16)],
) -> Result<(), (String, Option<&'static str>)> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    let facts = Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: 0,
        vims: None,
        sender_speaks: None,
    };
    match breaks(&store, held, edit, &facts).unwrap() {
        Verdict::Holds(_) => Ok(()),
        Verdict::Breaks(refusal) => Err((refusal.why, refusal.field)),
        Verdict::Ask(_) | Verdict::Removes { .. } => panic!("asked for more"),
    }
}

#[test]
fn the_switch_is_not_turned_on_while_a_listed_machine_is_too_old_or_unknown() {
    for protocols in [&[(B, BEFORE)][..], &[]] {
        let refused = judged(&fleet(), &turned(true), protocols).unwrap_err();
        assert_eq!(refused, (SAVED.to_owned(), Some("council_first")));
    }
    let current = [(B, COUNCIL_FIRST_SINCE)];
    assert_eq!(judged(&fleet(), &turned(true), &current), Ok(()));
}

#[test]
fn a_switch_left_as_it_is_or_turned_off_is_saved_beside_an_older_machine() {
    for (before, edit) in [
        (held(), turned(true)),
        (held(), turned(false)),
        (held(), naming(&[], paused(false))),
        (fleet(), naming(&[], paused(true))),
    ] {
        assert_eq!(judged(&before, &edit, &[(B, BEFORE)]), Ok(()), "{edit:?}");
    }
}

#[test]
fn only_an_edit_that_turns_the_switch_is_held_back_from_an_acting_machine_too_old_for_it() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE);
    let held = held();
    let ask = |edit: Edit| coordinator.uncarried(id(B), &edit, Held::of(&held, &edit));
    assert_eq!(ask(naming(&[], paused(false))), None);
    assert_eq!(ask(turned(true)), None);
    assert_eq!(ask(turned(false)), Some(BEFORE));
    lock(&coordinator.speaks).insert(id(B), COUNCIL_FIRST_SINCE);
    assert_eq!(ask(turned(false)), None);
}

#[tokio::test]
async fn turning_it_while_an_older_machine_acts_is_refused_and_says_what_it_needs() {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, COUNCIL_FIRST_SINCE);
        }
        let made = coordinator
            .edit_from(from, Instant::now(), EditId::random(), turned(true))
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        let needs = format!(
            "cannot pass a project's Ask Council before answering on to {acting}, the acting \
             coordinator, which speaks protocol {BEFORE}: that switch needs protocol \
             {COUNCIL_FIRST_SINCE}"
        );
        assert!(reason.ends_with(&needs), "{reason}");
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    for (from, edit) in [(None, turned(true)), (Some(peer), sent)] {
        coordinator
            .edit_from(from, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn a_save_that_leaves_the_switch_out_keeps_it_and_only_off_clears_it() {
    let named = [ProjectFactory::COUNCIL_FIRST];
    for (speaks, fields, kept) in [
        (Some(COUNCIL_FIRST_SINCE), &[][..], true),
        (Some(COUNCIL_FIRST_SINCE), &named[..], false),
        (Some(BEFORE), &[][..], true),
        (Some(BEFORE), &named[..], true),
    ] {
        let taken = taken_from(speaks, naming(fields, paused(false))).await;
        assert_eq!(taken, paused(kept), "{speaks:?} {fields:?}");
    }
}

fn listing(protocol: Option<u16>) -> Edit {
    Edit::SetMachine {
        machine: Machine {
            id: id(0x77),
            name: "studio-mac".into(),
            address: "100.64.0.7".into(),
            key: Hex::default(),
        },
        protocol,
    }
}

#[tokio::test]
async fn a_machine_too_old_for_the_switch_is_not_listed_while_a_project_has_it_on() {
    let older = "studio-mac runs an older Foundry. Update it, then add it again.";
    for (on, protocol, listed) in [
        (true, Some(BEFORE), false),
        (true, None, false),
        (true, Some(COUNCIL_FIRST_SINCE), true),
        (false, Some(BEFORE), true),
    ] {
        let (_dir, coordinator) = alone_with(&[portal()]);
        let take = |edit| coordinator.edit_from(None, Instant::now(), EditId::random(), edit);
        take(turned(true)).await.unwrap();
        take(turned(on)).await.unwrap();
        match take(listing(protocol)).await {
            Ok(_) => assert!(listed, "{protocol:?} {on}"),
            Err(error) => {
                assert!(!listed, "{protocol:?} {on}: {error}");
                assert!(error.to_string().ends_with(older), "{error}");
            }
        }
    }
}

#[tokio::test]
async fn a_removed_projects_switch_keeps_no_older_machine_out() {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let take = |edit| coordinator.edit_from(None, Instant::now(), EditId::random(), edit);
    take(turned(true)).await.unwrap();
    take(listing(Some(BEFORE))).await.unwrap_err();
    take(Edit::RemoveProject { id: portal().id }).await.unwrap();
    take(listing(Some(BEFORE))).await.unwrap();
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_switch_and_takes_the_rest() {
    let held = held();
    let older = numbered(
        &without_the_switch(&held),
        &naming(&[], paused(false)),
        id(B),
    );
    let speaks = BTreeMap::from([(id(A), COUNCIL_FIRST_SINCE), (id(B), BEFORE)]);
    let (out, refused) = with_copy_among(&held, BEFORE, older.clone(), &speaks);
    assert_eq!(out.seq, older.seq);
    assert_eq!(out.project_factory[&portal().id], paused(true));
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn a_switch_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    let (lost, _) = with_copy_among(
        &fleet(),
        BEFORE,
        without_the_switch(&at_a),
        &BTreeMap::new(),
    );
    assert!(!is_on(&lost));
    for out in [
        with_copy(&lost, COUNCIL_FIRST_SINCE, at_a.clone()),
        with_copy(&at_a, COUNCIL_FIRST_SINCE, lost.clone()),
    ] {
        assert!(is_on(&out));
    }
}

#[test]
fn a_switch_turned_off_later_stays_off() {
    let at_a = held();
    let off = numbered(&at_a, &turned(false), id(B));
    for out in [
        with_copy(&at_a, COUNCIL_FIRST_SINCE, off.clone()),
        with_copy(&off, COUNCIL_FIRST_SINCE, at_a.clone()),
    ] {
        assert!(!is_on(&out));
    }
}

#[test]
fn copies_passed_to_and_from_a_machine_too_old_for_the_switch_keep_their_number() {
    let held = held();
    let (mut newer, mut older) = (held.clone(), without_the_switch(&held));
    for exchange in 0..5 {
        older = without_the_switch(&merge(&older, &without_the_switch(&newer)));
        newer = with_copy(&newer, BEFORE, older.clone());
        assert_eq!(newer, held, "exchange {exchange}");
        assert_eq!(older.seq, held.seq, "exchange {exchange}");
    }
}
