use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;

use super::*;

pub(super) const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;

pub(super) fn portal() -> Project {
    project(7, "portal")
}

pub(super) fn factory(logins: &[&str], arbiter: &str, director: &str) -> ProjectFactory {
    ProjectFactory {
        on: !logins.is_empty(),
        logins: logins.iter().map(|login| (*login).to_owned()).collect(),
        arbiter: arbiter.into(),
        director: director.into(),
        ..ProjectFactory::default()
    }
}

pub(super) fn edit_of(factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a project's Director login on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: the Director login needs protocol \
                 {DIRECTOR_SETTINGS_SINCE}"
    )
}

#[test]
fn an_edit_naming_a_director_is_not_sent_to_an_acting_machine_below_director_settings_since() {
    let (_dir, coordinator) = alone();
    let held = Held::default();
    let naming = edit_of(factory(&["builder"], "", "boss"));
    let blank = edit_of(factory(&["builder"], "", ""));
    lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
    assert_eq!(
        coordinator.uncarried(id(B), &naming, held),
        Some(BEFORE_DIRECTOR)
    );
    assert_eq!(coordinator.uncarried(id(B), &blank, held), None);
    lock(&coordinator.speaks).insert(id(B), DIRECTOR_SETTINGS_SINCE);
    assert_eq!(coordinator.uncarried(id(B), &naming, held), None);
}

#[test]
fn an_edit_naming_a_director_held_back_is_refused_with_the_older_peer_text_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    let edit = edit_of(factory(&["builder"], "", "boss"));
    for forwarded in [true, false] {
        let error =
            coordinator.held_back(&edit, id(B), BEFORE_DIRECTOR, forwarded, Held::default());
        let CoordinatorError::Refused { reason, field } = error else {
            panic!("{error:?}");
        };
        assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
        assert!(
            reason.ends_with(&refusal_text(id(B), BEFORE_DIRECTOR)),
            "{reason}"
        );
        assert!(!reason.contains("boss"), "{reason}");
        assert_eq!(field, None);
    }
}

#[test]
fn an_edit_with_no_director_is_held_back_by_nothing_the_director_adds() {
    let (_dir, coordinator) = alone();
    let edit = edit_of(factory(&["builder"], "", ""));
    let plain = coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, Held::default());
    assert!(
        matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
        "{plain:?}"
    );
    assert_eq!(
        passed_on_refusal_of(&edit, id(B), BEFORE_DIRECTOR, Held::default()),
        passed_on_refusal(
            &SettingKey::ProjectFactory(portal().id),
            id(B),
            BEFORE_DIRECTOR
        )
    );
}

async fn taken_from(
    speaks: Option<u16>,
    held: ProjectFactory,
    sent: ProjectFactory,
) -> (Result<Stamp, CoordinatorError>, ProjectFactory) {
    let (_dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), edit_of(held))
        .await
        .unwrap();
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    let made = coordinator
        .edit_from(Some(peer), Instant::now(), EditId::random(), edit_of(sent))
        .await;
    let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
    (made, stored)
}

fn refused(made: Result<Stamp, CoordinatorError>) -> (String, Option<String>) {
    match made {
        Err(CoordinatorError::Conflict { reason, field, .. }) => (reason, field),
        other => panic!("not a rule refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_factory_edit_taken_from_a_peer_below_director_settings_since_keeps_the_held_director() {
    let held = factory(&["builder"], "judge", "boss");
    let mut sent = factory(&["builder"], "judge", "");
    sent.paused = true;
    let (made, stored) = taken_from(Some(BEFORE_DIRECTOR), held, sent).await;
    made.unwrap();
    assert!(stored.paused);
    assert_eq!(stored.director, "boss");
}

#[tokio::test]
async fn a_factory_edit_taken_from_a_peer_at_director_settings_since_or_of_no_known_protocol_sets_what_it_says()
 {
    for speaks in [Some(DIRECTOR_SETTINGS_SINCE), None] {
        let held = factory(&["builder"], "", "boss");
        let (made, stored) = taken_from(speaks, held, factory(&["builder"], "", "")).await;
        made.unwrap();
        assert_eq!(stored.director, "", "{speaks:?}");
    }
}

#[tokio::test]
async fn a_kept_director_equal_to_one_of_the_edits_logins_in_any_case_is_refused_naming_director() {
    for logins in [&["builder", "BOSS"][..], &["Boss"][..]] {
        let held = factory(&["builder"], "", "boss");
        let (made, stored) =
            taken_from(Some(BEFORE_DIRECTOR), held.clone(), factory(logins, "", "")).await;
        let (reason, field) = refused(made);
        assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
        assert!(
            reason.contains(&DIRECTOR_SETTINGS_SINCE.to_string()),
            "{reason}"
        );
        assert!(
            reason.contains("one of the project's GitHub logins"),
            "{reason}"
        );
        assert_eq!(stored, held);
    }
}

#[tokio::test]
async fn a_kept_director_equal_to_the_default_login_the_edit_took_is_refused_naming_director() {
    let held = factory(&[], "", "coord-bot");
    let (made, stored) = taken_from(
        Some(BEFORE_DIRECTOR),
        held.clone(),
        factory(&["Coord-Bot"], "", ""),
    )
    .await;
    let (reason, field) = refused(made);
    assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
    assert_eq!(stored, held);
}

#[tokio::test]
async fn a_kept_director_equal_to_the_edits_arbiter_in_any_case_is_kept() {
    let held = factory(&["builder"], "judge", "boss");
    let (made, stored) = taken_from(
        Some(BEFORE_DIRECTOR),
        held,
        factory(&["builder"], "Boss", ""),
    )
    .await;
    made.unwrap();
    assert_eq!(stored.director, "boss");
}

#[tokio::test]
async fn a_factory_edit_from_a_peer_below_director_settings_since_with_no_director_held_goes_as_it_was_sent()
 {
    let sent = factory(&["boss"], "judge", "");
    let (made, stored) =
        taken_from(Some(BEFORE_DIRECTOR), factory(&[], "", ""), sent.clone()).await;
    made.unwrap();
    assert_eq!(stored, sent);
}

#[tokio::test]
async fn numbering_an_edit_from_a_machine_below_director_settings_since_keeps_the_director_held_then()
 {
    let (_dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(factory(&["builder"], "", "newboss")),
        )
        .await
        .unwrap();
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
    let stale = edit_of(factory(&["builder"], "", "oldboss"));
    coordinator
        .number_with(Some(EditId::random()), Some(older), &stale, &mut None)
        .await
        .map_err(|_| "not numbered")
        .unwrap();
    let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
    assert_eq!(stored.director, "newboss");
}

#[tokio::test]
async fn numbering_an_edit_from_a_machine_below_director_settings_since_refuses_a_clash_with_the_director_held_then()
 {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let held = factory(&["builder"], "", "newboss");
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(held.clone()),
        )
        .await
        .unwrap();
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
    let stale = edit_of(factory(&["NewBoss"], "", "oldboss"));
    let numbered = coordinator
        .number_with(Some(EditId::random()), Some(older), &stale, &mut None)
        .await;
    let Err(Unnumbered::Breaks(refusal)) = numbered else {
        panic!("not refused by a rule");
    };
    assert_eq!(refusal.field, Some(field::DIRECTOR), "{}", refusal.why);
    let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
    assert_eq!(stored, held);
}

pub(super) async fn acting_peer(
    speaks: u16,
) -> (tempfile::TempDir, Arc<Coordinator>, MachineId, Conn) {
    let (dir, coordinator) = alone();
    let acting = MachineId::random();
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 1,
            projects: vec![portal()],
            priority: vec![acting, coordinator.me],
            project_factory: BTreeMap::from([(portal().id, factory(&["builder"], "", "boss"))]),
            ..SharedSettings::default()
        })
        .unwrap();
    lock(&coordinator.speaks).insert(acting, speaks);
    let (here, there) = Conn::pair();
    let peers = coordinator.peers.clone();
    tokio::spawn(async move { peers.accept(here).await });
    for message in [
        foundry_proto::messages::PeerMessage::Hello {
            protocol: speaks,
            machine: acting,
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        },
        foundry_proto::messages::PeerMessage::Records {
            protocol: speaks,
            records: Vec::new(),
        },
    ] {
        there
            .send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    let until = Instant::now() + Duration::from_secs(5);
    while !coordinator.peers.online().contains(&acting) {
        assert!(
            Instant::now() < until,
            "the acting machine is never heard from"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (dir, coordinator, acting, there)
}

pub(super) fn sent_edits(there: &mut Conn) -> Vec<Edit> {
    let mut edits = Vec::new();
    while let Ok(text) = there.recv.try_recv() {
        if let Ok(foundry_proto::messages::PeerMessage::Edit { edit, .. }) =
            serde_json::from_str(&text)
        {
            edits.push(edit);
        }
    }
    edits
}

#[tokio::test]
async fn a_save_naming_a_director_while_a_machine_below_director_settings_since_acts_is_refused_and_never_sent()
 {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_DIRECTOR).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, DIRECTOR_SETTINGS_SINCE);
        }
        let made = coordinator
            .edit_from(
                from,
                Instant::now(),
                EditId::random(),
                edit_of(factory(&["builder"], "", "newboss")),
            )
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        assert!(
            reason.ends_with(&refusal_text(acting, BEFORE_DIRECTOR)),
            "{reason}"
        );
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

#[tokio::test]
async fn a_clash_with_the_kept_director_while_another_machine_acts_is_refused_and_never_sent() {
    let (_dir, coordinator, _acting, mut there) = acting_peer(DIRECTOR_SETTINGS_SINCE).await;
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
    let made = coordinator
        .edit_from(
            Some(older),
            Instant::now(),
            EditId::random(),
            edit_of(factory(&["BOSS"], "", "")),
        )
        .await;
    let (reason, field) = refused(made);
    assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
    assert!(sent_edits(&mut there).is_empty());
}

#[tokio::test]
async fn a_clash_with_the_kept_director_of_an_id_sent_on_before_is_not_refused_here() {
    let (_dir, coordinator, acting, mut there) = acting_peer(DIRECTOR_SETTINGS_SINCE).await;
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
    let id = EditId::random();
    {
        let mut known = coordinator.known();
        let known = known.entry(id).or_default();
        known.sent_to.insert(acting);
        known.ended = Some(Instant::now());
    }
    let made = coordinator
        .edit_from(
            Some(older),
            Instant::now() - KEEP_FORWARDED,
            id,
            edit_of(factory(&["BOSS"], "", "")),
        )
        .await;
    assert!(
        matches!(made, Err(CoordinatorError::Unsettled { from, .. }) if from == older),
        "{made:?}"
    );
    assert!(sent_edits(&mut there).is_empty());
}

#[tokio::test]
async fn an_edit_from_a_machine_below_director_settings_since_goes_on_with_the_director_kept() {
    let (_dir, coordinator, _acting, mut there) = acting_peer(DIRECTOR_SETTINGS_SINCE).await;
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
    let mut sent = factory(&["builder"], "", "");
    sent.paused = true;
    let running = Arc::clone(&coordinator);
    let task = tokio::spawn(async move {
        running
            .edit_from(Some(older), Instant::now(), EditId::random(), edit_of(sent))
            .await
    });
    let until = Instant::now() + Duration::from_secs(5);
    let edit = loop {
        if let Some(edit) = sent_edits(&mut there).pop() {
            break edit;
        }
        assert!(Instant::now() < until, "the edit was never sent on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    task.abort();
    let Edit::SetProjectFactory { factory, .. } = edit else {
        panic!("{edit:?}");
    };
    assert!(factory.paused);
    assert_eq!(factory.director, "boss");
}
