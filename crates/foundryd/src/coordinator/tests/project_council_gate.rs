use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::{COUNCIL_GATE_SINCE, COUNCIL_MEMBERS_SINCE};
use foundry_proto::settings::CouncilGate;

use super::director_login_older::{factory, portal};
use super::*;

const BEFORE_GATE: u16 = COUNCIL_MEMBERS_SINCE - 1;
const OFF: Option<CouncilGate> = Some(CouncilGate::Off);

fn gated(council_gate: Option<CouncilGate>) -> ProjectFactory {
    ProjectFactory {
        council_gate,
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(council_gate: Option<CouncilGate>) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..gated(council_gate)
    }
}

fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps,
    }
}

fn edit_of(factory: ProjectFactory) -> Edit {
    keeping(KeptFactory::default(), factory)
}

fn held() -> SharedSettings {
    numbered(&base(), &edit_of(gated(OFF)), id(A))
}

fn without_gate(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE_GATE);
    for factory in copy.project_factory.values_mut() {
        factory.council_gate = None;
    }
    copy
}

fn gate_of(settings: &SharedSettings) -> Option<CouncilGate> {
    settings.project_factory[&portal().id].council_gate
}

#[test]
fn only_an_edit_that_changes_the_held_gate_is_not_sent_to_an_acting_machine_too_old_for_it() {
    let (_dir, coordinator) = alone();
    let held = held();
    let ask = |edit: Edit, speaks: u16| {
        lock(&coordinator.speaks).insert(id(B), speaks);
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
    };
    assert_eq!(ask(edit_of(paused(OFF)), BEFORE_GATE), None);
    assert_eq!(ask(edit_of(paused(None)), BEFORE_GATE), Some(BEFORE_GATE));
    assert_eq!(ask(edit_of(paused(None)), COUNCIL_MEMBERS_SINCE), None);
    let edit = edit_of(gated(None));
    let error = coordinator.held_back(&edit, id(B), BEFORE_GATE, false, Held::of(&held, &edit));
    let expected = format!(
        "cannot pass a project's review gate on to {}, the acting coordinator, which speaks \
         protocol {BEFORE_GATE}: a project's review gate needs protocol {COUNCIL_MEMBERS_SINCE}",
        id(B)
    );
    assert!(error.to_string().ends_with(&expected), "{error}");
}

#[test]
fn turning_a_projects_gate_on_is_not_sent_to_an_acting_machine_that_only_holds_it() {
    let (_dir, coordinator) = alone();
    let held = held();
    let ask = |edit: &Edit, speaks: u16| {
        lock(&coordinator.speaks).insert(id(B), speaks);
        coordinator.uncarried(id(B), edit, Held::of(&held, edit))
    };
    for gate in [CouncilGate::Advises, CouncilGate::Decides] {
        let edit = edit_of(gated(Some(gate)));
        assert_eq!(
            ask(&edit, COUNCIL_MEMBERS_SINCE),
            Some(COUNCIL_MEMBERS_SINCE)
        );
        assert_eq!(ask(&edit, COUNCIL_GATE_SINCE), None);
        let held = Held::of(&held, &edit);
        let said = coordinator
            .held_back(&edit, id(B), COUNCIL_MEMBERS_SINCE, false, held)
            .to_string();
        let expected = format!("a project's review gate needs protocol {COUNCIL_GATE_SINCE}");
        assert!(said.ends_with(&expected), "{said}");
    }
}

async fn taken_from(speaks: u16, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let store = |from, edit| coordinator.edit_from(from, Instant::now(), EditId::random(), edit);
    store(None, edit_of(gated(OFF))).await.unwrap();
    let peer = MachineId::random();
    lock(&coordinator.speaks).insert(peer, speaks);
    store(Some(peer), sent).await.unwrap();
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn an_edit_that_cannot_name_the_gate_or_leaves_it_out_keeps_the_held_one() {
    let left_out = KeptFactory {
        council_gate: true,
        ..KeptFactory::default()
    };
    for (speaks, sent, stored) in [
        (BEFORE_GATE, edit_of(paused(None)), OFF),
        (COUNCIL_MEMBERS_SINCE, keeping(left_out, paused(None)), OFF),
        (COUNCIL_MEMBERS_SINCE, edit_of(paused(None)), None),
    ] {
        assert_eq!(taken_from(speaks, sent).await, paused(stored), "{speaks}");
    }
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_gate_and_takes_the_rest() {
    let held = held();
    let older = numbered(&without_gate(&held), &edit_of(paused(None)), id(B));
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BEFORE_GATE)]);
    let (out, refused) = with_copy_among(&held, BEFORE_GATE, older, &speaks);
    assert_eq!(out.project_factory[&portal().id], paused(OFF));
    assert!(refused.is_empty(), "{refused:?}");
    let newer = numbered(&held, &edit_of(paused(None)), id(B));
    let out = with_copy(&held, COUNCIL_MEMBERS_SINCE, newer);
    assert_eq!(out.project_factory[&portal().id], paused(None));
}

#[test]
fn a_gate_a_newer_machine_cleared_does_not_come_back_through_an_older_one() {
    let stale = held();
    let cleared = numbered(&stale, &edit_of(gated(None)), id(A));
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE)]);
    let (at_c, refused) = with_copy_among(&stale, BEFORE_GATE, without_gate(&cleared), &speaks);
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
    for out in [
        with_copy(&at_c, COUNCIL_MEMBERS_SINCE, cleared.clone()),
        with_copy(&cleared, COUNCIL_MEMBERS_SINCE, at_c),
    ] {
        assert_eq!(gate_of(&out), None);
    }
}

#[test]
fn a_gate_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    let (lost, refused) =
        with_copy_among(&base(), BEFORE_GATE, without_gate(&at_a), &BTreeMap::new());
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(gate_of(&lost), None);
    for out in [
        with_copy(&lost, COUNCIL_MEMBERS_SINCE, at_a.clone()),
        with_copy(&at_a, COUNCIL_MEMBERS_SINCE, lost.clone()),
    ] {
        assert_eq!(gate_of(&out), OFF);
    }
}

#[test]
fn a_refused_project_passed_between_it_and_an_older_machine_stops_changing() {
    let project = SettingKey::ProjectFactory(portal().id);
    let stale = held();
    let cleared = numbered(&stale, &edit_of(gated(None)), id(A));
    let relayed = without_gate(&cleared);
    let speaks = BTreeMap::from([(id(A), COUNCIL_MEMBERS_SINCE), (id(B), BEFORE_GATE)]);
    for mut at_b in [
        relayed.clone(),
        numbered(&relayed, &edit_of(paused(None)), id(B)),
    ] {
        let mut at_c = stale.clone();
        let mut seqs = Vec::new();
        for _ in 0..20 {
            let (next, refused) = with_copy_among(&at_c, BEFORE_GATE, at_b.clone(), &speaks);
            assert_eq!(refused, BTreeSet::from([project.clone()]));
            at_c = next;
            at_b = merged(&at_b, &without_gate(&at_c));
            seqs.push((at_c.seq, at_b.seq));
        }
        assert!(seqs[2..].iter().all(|seq| *seq == seqs[2]), "{seqs:?}");
        assert_eq!(at_c.project_factory[&portal().id], gated(OFF));
        let linked = with_copy(&at_c, COUNCIL_MEMBERS_SINCE, cleared.clone());
        assert_eq!(gate_of(&linked), None);
        assert!(linked.seq > at_c.seq);
    }
}
