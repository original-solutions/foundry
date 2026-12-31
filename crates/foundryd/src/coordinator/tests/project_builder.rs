use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::{ALLOWED_MACHINES_SINCE, BUILDER_SINCE};

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BELOW: u16 = BUILDER_SINCE - 1;

fn with(builder: &str) -> ProjectFactory {
    ProjectFactory {
        builder: builder.into(),
        ..factory(&["builder"], "", "boss")
    }
}

fn off(factory: ProjectFactory) -> ProjectFactory {
    ProjectFactory {
        on: false,
        ..factory
    }
}

fn paused(factory: ProjectFactory) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..factory
    }
}

fn edit_of(factory: ProjectFactory) -> Edit {
    keeping(KeptFactory::default(), factory)
}

fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps,
    }
}

fn held() -> SharedSettings {
    numbered(&base(), &edit_of(with("moonlight")), id(A))
}

fn as_an_older_build_holds(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BELOW);
    for factory in copy.project_factory.values_mut() {
        if !factory.builder.is_empty() {
            factory.builder.clear();
            factory.on = false;
            factory.follows.on = false;
        }
    }
    copy
}

fn of(settings: &SharedSettings) -> &ProjectFactory {
    &settings.project_factory[&portal().id]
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
fn a_builder_is_not_saved_while_a_listed_machine_is_below_builder_since_or_unknown() {
    let name = base().machine_name(id(B));
    for protocols in [&[(A, BUILDER_SINCE), (B, BELOW)][..], &[]] {
        for before in [base(), held()] {
            let edit = edit_of(with("starlight"));
            let refusal = judged(&before, &edit, &facts(protocols)).unwrap_err();
            assert_eq!(refusal.why, format!("Waits for {name} to update."));
            assert_eq!(refusal.field, Some(field::BUILDER));
        }
    }
    let all = facts(&[(B, BUILDER_SINCE)]);
    assert_eq!(judged(&base(), &edit_of(with("moonlight")), &all), Ok(()));
}

#[test]
fn a_builder_left_as_it_is_or_cleared_is_saved_beside_an_older_machine() {
    let older = facts(&[(B, BELOW)]);
    for factory in [paused(with("moonlight")), with("")] {
        assert_eq!(judged(&held(), &edit_of(factory), &older), Ok(()));
    }
}

#[test]
fn a_builder_the_skills_hub_would_not_name_is_refused() {
    let all = facts(&[(B, BUILDER_SINCE)]);
    for name in ["Moonlight", "a b", "../up", "-x", &"m".repeat(65)] {
        let refusal = judged(&base(), &edit_of(with(name)), &all).unwrap_err();
        assert_eq!(refusal.field, Some(field::BUILDER), "{name}");
    }
}

#[test]
fn only_an_edit_an_older_acting_machine_would_lose_is_not_sent_to_it() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BELOW);
    let held = held();
    let ask = |factory: ProjectFactory| {
        let edit = edit_of(factory);
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
    };
    assert_eq!(ask(paused(with("moonlight"))), None);
    assert_eq!(ask(with("starlight")), Some(BELOW));
    assert_eq!(ask(with("")), Some(BELOW));
    assert_eq!(ask(off(with("moonlight"))), Some(BELOW));
    lock(&coordinator.speaks).insert(id(B), BUILDER_SINCE);
    assert_eq!(ask(with("starlight")), None);
}

#[tokio::test]
async fn a_save_of_a_builder_while_an_older_machine_acts_is_refused_and_says_what_it_needs() {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BELOW).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, BUILDER_SINCE);
        }
        let made = coordinator
            .edit_from(
                from,
                Instant::now(),
                EditId::random(),
                edit_of(with("moonlight")),
            )
            .await;
        let Err(CoordinatorError::Refused { reason, .. }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        let says = format!(
            "cannot pass a project's build workflow on to {acting}, the acting coordinator, \
             which speaks protocol {BELOW}: a project's build workflow needs protocol \
             {BUILDER_SINCE}"
        );
        assert!(reason.ends_with(&says), "{reason}");
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(with("moonlight")),
        )
        .await
        .unwrap();
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    coordinator
        .edit_from(Some(peer), Instant::now(), EditId::random(), sent)
        .await
        .unwrap();
    of(&coordinator.held().await.unwrap()).clone()
}

#[tokio::test]
async fn an_edit_from_an_older_machine_keeps_the_builder_and_that_the_factory_is_on() {
    for speaks in [BELOW, ALLOWED_MACHINES_SINCE] {
        let stored = taken_from(Some(speaks), edit_of(paused(off(with(""))))).await;
        assert_eq!(stored, paused(with("moonlight")), "{speaks}");
    }
    for speaks in [Some(BUILDER_SINCE), None] {
        let stored = taken_from(speaks, edit_of(paused(off(with(""))))).await;
        assert_eq!(stored, paused(off(with(""))), "{speaks:?}");
    }
}

#[tokio::test]
async fn an_edit_that_leaves_out_the_builder_keeps_the_held_one_and_its_own_switch() {
    let keeps = KeptFactory {
        builder: true,
        ..KeptFactory::default()
    };
    let sent = keeping(keeps, off(with("")));
    let stored = taken_from(Some(BUILDER_SINCE), sent).await;
    assert_eq!(stored, off(with("moonlight")));
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_builder_and_the_switch_and_takes_the_rest() {
    let held = held();
    let edit = edit_of(paused(off(with(""))));
    let older = numbered(&as_an_older_build_holds(&held), &edit, id(B));
    let speaks = BTreeMap::from([(id(A), BUILDER_SINCE), (id(B), BELOW)]);
    let (out, refused) = with_copy_among(&held, BELOW, older.clone(), &speaks);
    assert_eq!(of(&out), &paused(with("moonlight")));
    assert_eq!(out.seq, older.seq);
    assert!(refused.is_empty(), "{refused:?}");
    let newer = numbered(&held, &edit, id(B));
    let out = with_copy(&held, BUILDER_SINCE, newer);
    assert_eq!(of(&out), &paused(off(with(""))));
}

#[test]
fn a_followed_switch_comes_back_with_the_builder() {
    let following = ProjectFactory {
        follows: Follows {
            on: true,
            ..Follows::default()
        },
        ..with("moonlight")
    };
    let held = numbered(&base(), &edit_of(following.clone()), id(A));
    let out = with_copy(&held, BELOW, as_an_older_build_holds(&held));
    assert_eq!(of(&out), &following);
}

#[test]
fn a_builder_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    for speaks in [BELOW, ALLOWED_MACHINES_SINCE] {
        let through = as_an_older_build_holds(&at_a);
        let (lost, _) = with_copy_among(&base(), speaks, through, &BTreeMap::new());
        assert_eq!(of(&lost), &off(with("")), "{speaks}");
        for out in [
            with_copy(&lost, BUILDER_SINCE, at_a.clone()),
            with_copy(&at_a, BUILDER_SINCE, lost.clone()),
        ] {
            assert_eq!(of(&out), &with("moonlight"), "{speaks}");
            assert!(out.overwritten.is_empty(), "{speaks}");
        }
    }
}

#[test]
fn a_builder_cleared_or_a_factory_turned_off_later_stays_so() {
    let at_a = held();
    for later in [with(""), off(with("moonlight")), off(with(""))] {
        let now = numbered(&at_a, &edit_of(later.clone()), id(A));
        for out in [
            with_copy(&now, BUILDER_SINCE, at_a.clone()),
            with_copy(&at_a, BUILDER_SINCE, now.clone()),
        ] {
            assert_eq!(of(&out), &later);
        }
    }
}

#[test]
fn an_upgraded_machine_that_dropped_the_builder_takes_it_back_under_its_own_later_edit() {
    let at_a = held();
    let dropped = as_an_older_build_holds(&at_a);
    let upgraded = numbered(&dropped, &edit_of(paused(off(with("")))), id(B));
    for out in [
        with_copy(&at_a, BUILDER_SINCE, upgraded.clone()),
        with_copy(&upgraded, BUILDER_SINCE, at_a.clone()),
    ] {
        assert_eq!(of(&out), &paused(with("moonlight")));
    }
}
