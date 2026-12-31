use foundry_proto::factory::ProjectFactory;
use foundry_proto::ids::ConnectionId;
use foundry_proto::messages::TRACKERS_SINCE;
use foundry_proto::tracker::{Tickets, TrackerConnection, TrackerPerson, TrackerScope};

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BEFORE: u16 = TRACKERS_SINCE - 1;

fn person(id: &str) -> TrackerPerson {
    TrackerPerson {
        id: id.into(),
        name: format!("Name of {id}"),
    }
}

fn connection(tickets: Tickets) -> TrackerConnection {
    TrackerConnection {
        address: "https://acme.atlassian.net".into(),
        scope: TrackerScope {
            id: "10001".into(),
            name: "Portal".into(),
        },
        prefix: "PORT".into(),
        id: ConnectionId(uuid::Uuid::from_u128(77)),
        person: person("connected"),
        tickets,
    }
}

fn people(ids: &[&str]) -> Tickets {
    Tickets::People {
        people: ids.iter().map(|id| person(id)).collect(),
    }
}

fn fed_by(tracker: Option<TrackerConnection>) -> ProjectFactory {
    ProjectFactory {
        tracker,
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(tracker: Option<TrackerConnection>) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..fed_by(tracker)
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

fn whole(tracker: Option<TrackerConnection>) -> Edit {
    naming(&[ProjectFactory::TRACKER], fed_by(tracker))
}

fn tickets_only(tracker: TrackerConnection) -> Edit {
    naming(&[ProjectFactory::TRACKER_TICKETS], fed_by(Some(tracker)))
}

fn held() -> SharedSettings {
    numbered(&base(), &whole(Some(connection(Tickets::Me))), id(A))
}

fn without_tracker(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE);
    for factory in copy.project_factory.values_mut() {
        factory.tracker = None;
    }
    copy.tracker_stamps.clear();
    copy
}

fn tracker_of(settings: &SharedSettings) -> Option<TrackerConnection> {
    settings.project_factory[&portal().id].tracker.clone()
}

fn refusal_text(acting: MachineId) -> String {
    format!(
        "cannot pass a project's tracker on to {acting}, the acting coordinator, which speaks \
         protocol {BEFORE}: a project's tracker needs protocol {TRACKERS_SINCE}"
    )
}

#[test]
fn only_an_edit_that_changes_the_tracker_is_held_back_from_an_acting_machine_too_old_for_it() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE);
    let held = held();
    let ask = |edit: Edit| coordinator.uncarried(id(B), &edit, Held::of(&held, &edit));
    let same = connection(Tickets::Me);
    let wider = connection(Tickets::Everyone);
    assert_eq!(ask(naming(&[], paused(None))), None);
    assert_eq!(ask(naming(&[], paused(Some(wider.clone())))), None);
    assert_eq!(ask(whole(Some(same.clone()))), None);
    assert_eq!(ask(tickets_only(same)), None);
    assert_eq!(ask(whole(None)), Some(BEFORE));
    assert_eq!(ask(whole(Some(wider.clone()))), Some(BEFORE));
    assert_eq!(ask(tickets_only(wider.clone())), Some(BEFORE));
    let gone = TrackerConnection {
        id: ConnectionId(uuid::Uuid::from_u128(78)),
        ..wider.clone()
    };
    assert_eq!(ask(tickets_only(gone)), Some(BEFORE));
    lock(&coordinator.speaks).insert(id(B), TRACKERS_SINCE);
    assert_eq!(ask(tickets_only(wider)), None);
}

#[tokio::test]
async fn a_save_of_a_tracker_while_an_older_machine_acts_is_refused_and_says_what_it_needs() {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, TRACKERS_SINCE);
        }
        let sent = whole(Some(connection(Tickets::Me)));
        let made = coordinator
            .edit_from(from, Instant::now(), EditId::random(), sent)
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        assert!(reason.ends_with(&refusal_text(acting)), "{reason}");
        assert!(!reason.contains("acme"), "{reason}");
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

async fn take(coordinator: &Arc<Coordinator>, edit: Edit) -> Result<Stamp, CoordinatorError> {
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), edit)
        .await
}

async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let first = whole(Some(connection(people(&["ada"]))));
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), first)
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
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn a_save_that_names_no_tracker_keeps_the_held_one_and_takes_the_rest() {
    let kept = paused(Some(connection(people(&["ada"]))));
    for sent in [None, Some(connection(Tickets::Everyone))] {
        for speaks in [None, Some(BEFORE), Some(TRACKERS_SINCE)] {
            let stored = taken_from(speaks, naming(&[], paused(sent.clone()))).await;
            assert_eq!(stored, kept, "{speaks:?}");
        }
    }
}

#[tokio::test]
async fn an_edit_an_older_machine_passed_on_without_the_value_it_names_removes_no_tracker() {
    for name in [ProjectFactory::TRACKER, ProjectFactory::TRACKER_TICKETS] {
        let stored = taken_from(Some(BEFORE), naming(&[name], paused(None))).await;
        let kept = paused(Some(connection(people(&["ada"]))));
        assert_eq!(stored, kept, "{name}");
    }
    let removed = taken_from(
        Some(TRACKERS_SINCE),
        naming(&[ProjectFactory::TRACKER], paused(None)),
    );
    assert_eq!(removed.await.tracker, None);
}

#[tokio::test]
async fn a_change_of_people_keeps_the_connection_it_was_made_for() {
    let sent = TrackerConnection {
        address: "https://other.example".into(),
        person: person("someone"),
        ..connection(people(&["ada", "grace"]))
    };
    let stored = taken_from(Some(TRACKERS_SINCE), tickets_only(sent.clone())).await;
    assert_eq!(stored.tracker, Some(connection(people(&["ada", "grace"]))));
}

#[tokio::test]
async fn whose_tickets_for_a_connection_the_project_no_longer_has_is_refused_not_dropped() {
    let before = [None, Some(connection(people(&["ada"])))];
    for stored in before {
        let (_dir, coordinator) = alone_with(&[portal()]);
        take(&coordinator, whole(stored.clone())).await.unwrap();
        let gone = TrackerConnection {
            id: ConnectionId(uuid::Uuid::from_u128(78)),
            ..connection(Tickets::Me)
        };
        let made = take(&coordinator, tickets_only(gone)).await;
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{stored:?}: {made:?}");
        };
        assert!(reason.contains("load it again"), "{reason}");
        assert_eq!(field.as_deref(), Some("tracker"));
        let now = coordinator.held().await.unwrap();
        assert_eq!(tracker_of(&now), stored);
    }
}

#[tokio::test]
async fn a_choice_only_a_later_build_knows_stops_no_other_save_and_can_be_replaced() {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let later = whole(Some(connection(Tickets::Unknown)));
    let store = coordinator.held().await.unwrap();
    let me = coordinator.me;
    lock(&coordinator.store)
        .apply_settings(numbered(&store, &later, me))
        .unwrap();

    take(&coordinator, naming(&[], paused(None))).await.unwrap();
    let now = coordinator.held().await.unwrap();
    assert!(now.project_factory[&portal().id].paused);
    assert_eq!(tracker_of(&now), Some(connection(Tickets::Unknown)));

    take(&coordinator, tickets_only(connection(Tickets::Me)))
        .await
        .unwrap();
    let now = coordinator.held().await.unwrap();
    assert_eq!(tracker_of(&now), Some(connection(Tickets::Me)));
}

#[tokio::test]
async fn a_tracker_with_no_plain_https_address_or_no_ids_is_refused_without_repeating_it() {
    let at = |address: &str| TrackerConnection {
        address: address.into(),
        ..connection(Tickets::Me)
    };
    let blank = TrackerConnection {
        person: person(" "),
        ..connection(Tickets::Me)
    };
    let prefixed = TrackerConnection {
        prefix: "s3cret".into(),
        ..connection(Tickets::Me)
    };
    let sent = [
        (at("http://acme.example"), "address"),
        (at("s3cret"), "address"),
        (at("https://tom:s3cret@acme.example"), "address"),
        (at("https://s3cret@acme.example"), "address"),
        (at("https://:s3cret@acme.example"), "address"),
        (at("https://acme.example/?token=s3cret"), "address"),
        (at("https://acme.example/#s3cret"), "address"),
        (prefixed, "key prefix"),
        (blank, "connected person"),
        (connection(people(&["ada", ""])), "chosen people"),
        (connection(Tickets::Unknown), "whose tickets"),
    ];
    for (tracker, named) in sent {
        let (_dir, coordinator) = alone_with(&[portal()]);
        let made = coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                whole(Some(tracker.clone())),
            )
            .await;
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{tracker:?}: {made:?}");
        };
        assert!(reason.contains(named), "{named}: {reason}");
        assert!(!reason.contains("s3cret"), "{reason}");
        assert_eq!(field.as_deref(), Some("tracker"));
        let stored = coordinator.held().await.unwrap();
        assert!(!stored.project_factory.contains_key(&portal().id));
    }
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_tracker_and_takes_the_rest() {
    let held = held();
    let older = numbered(&without_tracker(&held), &naming(&[], paused(None)), id(B));
    let speaks = BTreeMap::from([(id(A), TRACKERS_SINCE), (id(B), BEFORE)]);
    let (out, refused) = with_copy_among(&held, BEFORE, older.clone(), &speaks);
    assert_eq!(out.seq, older.seq);
    assert_eq!(
        out.project_factory[&portal().id],
        paused(Some(connection(Tickets::Me)))
    );
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn copies_passed_to_and_from_a_machine_too_old_for_a_tracker_keep_their_number() {
    let held = held();
    let (mut newer, mut older) = (held.clone(), without_tracker(&held));
    for exchange in 0..5 {
        older = without_tracker(&merge(&older, &without_tracker(&newer)));
        newer = with_copy(&newer, BEFORE, older.clone());
        assert_eq!(newer, held, "exchange {exchange}");
        assert_eq!(older.seq, held.seq, "exchange {exchange}");
    }
}

#[test]
fn a_narrower_choice_is_not_lost_when_an_older_machine_passes_the_copy_on() {
    let stale = numbered(&base(), &whole(Some(connection(Tickets::Everyone))), id(A));
    let at_a = numbered(&stale, &whole(Some(connection(Tickets::Me))), id(A));
    let (at_c, refused) = with_copy_among(&stale, BEFORE, without_tracker(&at_a), &BTreeMap::new());
    assert_eq!(tracker_of(&at_c), Some(connection(Tickets::Everyone)));
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
    for out in [
        with_copy(&at_c, TRACKERS_SINCE, at_a.clone()),
        with_copy(&at_a, TRACKERS_SINCE, at_c),
    ] {
        assert_eq!(tracker_of(&out), Some(connection(Tickets::Me)));
    }
}

#[test]
fn a_tracker_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    let (lost, refused) =
        with_copy_among(&base(), BEFORE, without_tracker(&at_a), &BTreeMap::new());
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(tracker_of(&lost), None);
    for out in [
        with_copy(&lost, TRACKERS_SINCE, at_a.clone()),
        with_copy(&at_a, TRACKERS_SINCE, lost.clone()),
    ] {
        assert_eq!(tracker_of(&out), Some(connection(Tickets::Me)));
    }
    let removed = numbered(&at_a, &whole(None), id(A));
    for out in [
        with_copy(&removed, TRACKERS_SINCE, at_a.clone()),
        with_copy(&at_a, TRACKERS_SINCE, removed.clone()),
    ] {
        assert_eq!(tracker_of(&out), None);
    }
}

fn met(a: &SharedSettings, b: &SharedSettings) -> [SharedSettings; 2] {
    [
        with_copy(a, TRACKERS_SINCE, b.clone()),
        with_copy(b, TRACKERS_SINCE, a.clone()),
    ]
}

fn unpaused(tracker: Option<TrackerConnection>) -> Edit {
    naming(&[], fed_by(tracker))
}

#[test]
fn a_tracker_an_older_build_dropped_comes_back_after_a_later_save_of_the_project() {
    let at_a = held();
    let dropped = without_tracker(&at_a);
    let saved = numbered(&dropped, &naming(&[], paused(None)), id(B));
    for out in met(&at_a, &saved) {
        assert_eq!(
            out.project_factory[&portal().id],
            paused(Some(connection(Tickets::Me)))
        );
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
    let moved = numbered(&saved, &whole(None), id(B));
    for out in met(&at_a, &moved) {
        assert_eq!(tracker_of(&out), Some(connection(Tickets::Me)));
    }
    let removed = numbered(&met(&at_a, &saved)[0], &whole(None), id(B));
    for out in met(&at_a, &removed) {
        assert_eq!(tracker_of(&out), None);
    }
}

#[test]
fn a_narrower_choice_outlives_later_saves_that_left_the_tracker_alone() {
    let wide = Some(connection(Tickets::Everyone));
    let apart = numbered(&base(), &whole(wide.clone()), id(A));
    let narrowed = numbered(&apart, &tickets_only(connection(Tickets::Me)), id(A));
    let resumed = numbered(&apart, &naming(&[], paused(wide.clone())), id(B));
    let resumed = numbered(&resumed, &unpaused(wide.clone()), id(B));
    let resumed = numbered(&resumed, &naming(&[], paused(wide)), id(B));
    for out in met(&narrowed, &resumed) {
        assert_eq!(
            out.project_factory[&portal().id],
            paused(Some(connection(Tickets::Me)))
        );
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        let Some(SettingValue::ProjectFactory(lost)) = &item.lost else {
            panic!("{item:?}");
        };
        assert_eq!(*lost, fed_by(Some(connection(Tickets::Me))));
    }
}

#[test]
fn two_choices_made_apart_keep_the_later_one_and_show_the_other_as_lost() {
    let apart = held();
    let first = numbered(&apart, &tickets_only(connection(people(&["ada"]))), id(A));
    let first = numbered(&first, &naming(&[], paused(tracker_of(&first))), id(A));
    let first = numbered(&first, &unpaused(tracker_of(&first)), id(A));
    let first = numbered(&first, &naming(&[], paused(tracker_of(&first))), id(A));
    let second = numbered(&apart, &naming(&[], paused(tracker_of(&apart))), id(B));
    let second = numbered(&second, &tickets_only(connection(people(&["bob"]))), id(B));
    for out in met(&first, &second) {
        assert_eq!(tracker_of(&out), Some(connection(people(&["bob"]))));
        assert!(out.project_factory[&portal().id].paused);
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        let Some(SettingValue::ProjectFactory(lost)) = &item.lost else {
            panic!("{item:?}");
        };
        assert_eq!(lost.tracker, Some(connection(people(&["ada"]))));
    }
}
