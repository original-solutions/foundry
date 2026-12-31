use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, FactoryRecord, ManualWorkspace, Power};
use foundry_proto::ids::{ProjectId, WorkspaceId};

use super::tests::alone;
use super::*;
use crate::factory::vims::admission::{AskKind, RoomAsk};
use crate::factory::vims::fake::{FakeVims, Reply, real};
use crate::factory::vims::relay::keys::{WorkspaceStep, workspace_key};

const AT: Duration = Duration::from_secs(1_000);

fn workspace(n: u128) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(n))
}

fn manual(n: u128, vims_id: Option<&str>) -> ManualWorkspace {
    ManualWorkspace {
        workspace: workspace(n),
        owner: MachineId(uuid::Uuid::nil()),
        vims_id: vims_id.map(str::to_owned),
        name: "fix".into(),
        project: ProjectId(uuid::Uuid::from_u128(5)),
        branch: "fix".into(),
        source: "golden:abc".into(),
        vcpu: Some(4),
        power: Power::Unknown,
        created: None,
        setup_failed: false,
        removal_asked: false,
        removed: false,
    }
}

fn write(coordinator: &Coordinator, held: ManualWorkspace) {
    let me = coordinator.me;
    let mut store = lock(&coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    store
        .apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::ManualWorkspace(ManualWorkspace { owner: me, ..held }),
            },
            me,
        )
        .unwrap();
}

fn ask() -> RoomAsk {
    RoomAsk {
        key: workspace_key(workspace(9), &WorkspaceStep::Create, 1),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    }
}

fn granted(held: Option<ManualWorkspace>, state: &str, reason: &str) -> bool {
    let (_dir, coordinator) = alone();
    if let Some(held) = held {
        write(&coordinator, held);
    }
    let fake = Arc::new(FakeVims::new());
    fake.on(
        "ls",
        Reply::ok(real::list(&[("wsp_1", "w", state, reason)])),
    );
    let vims: Arc<dyn Vims> = fake;
    coordinator.room(ask());
    coordinator
        .grant_room(&[], Some(&*vims), 4, AT)
        .iter()
        .any(|grant| grant.key == ask().key)
}

#[test]
fn a_running_manual_workspace_leaves_no_room_for_a_create_past_the_limit() {
    assert!(granted(None, "ready", "READY"));
    assert!(!granted(Some(manual(1, Some("wsp_1"))), "ready", "READY"));
}

#[test]
fn an_asleep_manual_workspace_does_not_count() {
    assert!(granted(
        Some(manual(1, Some("wsp_1"))),
        "paused",
        "AUTO_SLEEP"
    ));
}

#[test]
fn a_removed_manual_workspace_does_not_count() {
    let removed = ManualWorkspace {
        removed: true,
        ..manual(1, Some("wsp_1"))
    };
    assert!(granted(Some(removed), "ready", "READY"));
}

#[test]
fn a_manual_workspace_missing_from_the_listing_counts_as_stopped() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, Some("wsp_gone")));
    let fake = Arc::new(FakeVims::new());
    fake.on(
        "ls",
        Reply::ok(real::list(&[("wsp_1", "w", "ready", "READY")])),
    );
    let vims: Arc<dyn Vims> = fake;
    coordinator.room(ask());
    assert!(
        coordinator
            .grant_room(&[], Some(&*vims), 4, AT)
            .iter()
            .any(|grant| grant.key == ask().key)
    );
}

#[test]
fn a_manual_create_vims_has_taken_but_the_record_has_no_id_for_counts_by_its_call() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = Arc::new(FakeVims::new());
    fake.on("ls", Reply::ok(real::list(&[])));
    for _ in 0..2 {
        fake.when(
            "operation list",
            &workspace_key(workspace(1), &WorkspaceStep::Create, 1),
            Reply::ok(r#"[{"id":"op_1","status":"running"}]"#),
        );
    }
    let vims: Arc<dyn Vims> = fake;
    coordinator.room(ask());
    assert!(
        coordinator
            .grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(120))
            .is_empty()
    );
}

fn create_key(n: u128, attempt: u32) -> String {
    workspace_key(workspace(n), &WorkspaceStep::Create, attempt)
}

fn refused_op() -> Reply {
    Reply::ok(r#"[{"id":"op_r","status":"refused"}]"#)
}

fn running_op() -> Reply {
    Reply::ok(r#"[{"id":"op_2","status":"running"}]"#)
}

fn fake_with_listing() -> Arc<FakeVims> {
    let fake = Arc::new(FakeVims::new());
    fake.on("ls", Reply::ok(real::list(&[])));
    fake
}

fn passes(coordinator: &Coordinator, fake: &Arc<FakeVims>, at: Duration) -> bool {
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(ask());
    coordinator
        .grant_room(&[], Some(&*vims), 4, at)
        .iter()
        .any(|grant| grant.key == ask().key)
}

#[test]
fn a_refused_first_attempt_and_a_running_second_still_block_an_ask_at_the_limit() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), refused_op());
    fake.when("operation list", &create_key(1, 2), running_op());
    fake.when("operation list", &create_key(1, 2), running_op());
    assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
}

#[test]
fn a_refused_attempt_with_nothing_after_it_pins_no_room() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), refused_op());
    assert!(passes(&coordinator, &fake, AT + Duration::from_secs(120)));
}

#[test]
fn a_running_manual_workspace_a_peer_owns_counts() {
    let (_dir, coordinator) = alone();
    let peer = MachineId(uuid::Uuid::from_u128(77));
    let held = ManualWorkspace {
        owner: peer,
        ..manual(1, Some("wsp_1"))
    };
    lock(&coordinator.store)
        .apply_factory(
            &FactoryRecord {
                owner: peer,
                version: 1,
                body: FactoryBody::ManualWorkspace(held),
            },
            peer,
        )
        .unwrap();
    let fake = Arc::new(FakeVims::new());
    fake.on(
        "ls",
        Reply::ok(real::list(&[("wsp_1", "w", "ready", "READY")])),
    );
    assert!(!passes(&coordinator, &fake, AT));
}

#[test]
fn a_record_with_no_id_whose_create_succeeded_still_counts() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when(
        "operation list",
        &create_key(1, 1),
        Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
    );
    fake.when(
        "operation list",
        &create_key(1, 1),
        Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
    );
    assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
}

#[test]
fn a_granted_second_attempt_stays_counted_when_the_first_attempts_listing_is_empty() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(RoomAsk {
        key: create_key(1, 2),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    });
    coordinator.grant_room(&[], Some(&*vims), 4, AT);
    coordinator.room(ask());
    let later = AT + Duration::from_secs(120);
    assert!(
        coordinator
            .grant_room(&[], Some(&*vims), 4, later)
            .iter()
            .all(|grant| grant.key != ask().key)
    );
}

#[test]
fn a_refused_attempt_listed_beside_a_workspace_entry_with_nothing_after_it_pins_no_room() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when(
        "operation list",
        &create_key(1, 1),
        Reply::ok(r#"[{"id":"op_r","status":"refused"},{"id":"wsp_1","status":"ready"}]"#),
    );
    assert!(passes(&coordinator, &fake, AT + Duration::from_secs(120)));
}

fn list_calls(fake: &FakeVims, key: &str) -> usize {
    fake.calls()
        .iter()
        .filter(|call| call.command() == "operation list" && call.argv().contains(&key.to_owned()))
        .count()
}

#[test]
fn a_read_grant_for_the_second_attempt_past_the_lapse_still_blocks_an_ask() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
    fake.when("operation list", &create_key(1, 2), running_op());
    let vims: Arc<dyn Vims> = fake.clone();
    let second = RoomAsk {
        key: create_key(1, 2),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    };
    coordinator.room(second.clone());
    assert!(!coordinator.grant_room(&[], Some(&*vims), 4, AT).is_empty());
    assert!(coordinator.room(second).granted);
    let later = AT + Duration::from_secs(120);
    fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
    fake.when("operation list", &create_key(1, 2), running_op());
    coordinator.room(ask());
    assert!(
        coordinator
            .grant_room(&[], Some(&*vims), 4, later)
            .iter()
            .all(|grant| grant.key != ask().key)
    );
}

#[test]
fn attempts_found_refused_are_not_listed_again_on_the_next_pass() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    for attempt in 1..=3 {
        fake.when("operation list", &create_key(1, attempt), refused_op());
    }
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(ask());
    coordinator.grant_room(&[], Some(&*vims), 4, AT);
    fake.on("ls", Reply::ok(real::list(&[])));
    coordinator.room(RoomAsk {
        key: create_key(9, 1),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    });
    coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(5));
    for attempt in 1..=3 {
        assert_eq!(list_calls(&fake, &create_key(1, attempt)), 1, "{attempt}");
    }
}

#[test]
fn a_live_attempt_stops_the_probe() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), refused_op());
    fake.when("operation list", &create_key(1, 2), running_op());
    fake.when("operation list", &create_key(1, 2), running_op());
    assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    assert_eq!(list_calls(&fake, &create_key(1, 3)), 0);
}

#[test]
fn a_record_whose_create_lookup_errors_still_counts() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    for _ in 0..3 {
        fake.when(
            "operation list",
            &create_key(1, 1),
            Reply::exit(1, "", "boom"),
        );
    }
    assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
}

fn listed_keys(fake: &FakeVims) -> std::collections::HashSet<String> {
    fake.calls()
        .iter()
        .filter(|call| call.command() == "operation list")
        .flat_map(|call| call.argv())
        .filter(|arg| arg.starts_with("foundry:"))
        .collect()
}

fn create_ask(n: u128, attempt: u32) -> RoomAsk {
    RoomAsk {
        key: create_key(n, attempt),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    }
}

#[test]
fn a_second_attempt_handed_over_from_a_standing_grant_stays_counted_past_the_lapse() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    for _ in 0..2 {
        fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
    }
    fake.when("operation list", &create_key(1, 2), running_op());
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(create_ask(1, 1));
    coordinator.grant_room(&[], Some(&*vims), 4, AT);
    assert!(coordinator.room(create_ask(1, 2)).granted);
    coordinator.room(ask());
    let later = AT + Duration::from_secs(120);
    assert!(
        coordinator
            .grant_room(&[], Some(&*vims), 4, later)
            .iter()
            .all(|grant| grant.key != ask().key)
    );
}

#[test]
fn a_cold_coordinator_with_a_held_ask_at_a_high_attempt_probes_at_most_the_cap() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    for attempt in 1..200 {
        fake.when("operation list", &create_key(1, attempt), refused_op());
    }
    for _ in 0..2 {
        fake.when("operation list", &create_key(1, 200), running_op());
    }
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(create_ask(1, 200));
    coordinator.room(ask());
    let granted = coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(120));
    assert!(listed_keys(&fake).len() <= MOST_PROBES as usize);
    assert!(granted.iter().all(|grant| grant.key != ask().key));
}

#[test]
fn forty_refused_attempts_are_probed_over_several_passes_within_the_cap_each() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    for attempt in 1..=40 {
        fake.when("operation list", &create_key(1, attempt), refused_op());
    }
    let vims: Arc<dyn Vims> = fake.clone();
    let mut seen = 0;
    for pass in 0..8 {
        fake.on("ls", Reply::ok(real::list(&[])));
        coordinator.room(ask());
        coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(pass * 5));
        let now = listed_keys(&fake).len();
        assert!(
            now - seen <= MOST_PROBES as usize,
            "pass {pass}: {}",
            now - seen
        );
        seen = now;
    }
    assert!(seen >= 40);
}

#[test]
fn granted_attempts_below_the_probe_start_are_dropped() {
    let (_dir, coordinator) = alone();
    write(&coordinator, manual(1, None));
    let fake = fake_with_listing();
    fake.when("operation list", &create_key(1, 1), refused_op());
    fake.when("operation list", &create_key(1, 2), refused_op());
    fake.when("operation list", &create_key(1, 3), running_op());
    fake.when("operation list", &create_key(1, 3), running_op());
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(create_ask(1, 1));
    coordinator.room(create_ask(1, 2));
    coordinator.room(create_ask(1, 3));
    coordinator.grant_room(&[], Some(&*vims), 4, AT);
    coordinator.room(ask());
    coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(5));
    let memory = lock(&coordinator.creates);
    let first = memory.first[&workspace(1)];
    assert!(first >= 3);
    assert!(
        memory
            .granted
            .get(&workspace(1))
            .into_iter()
            .flatten()
            .all(|a| *a >= first)
    );
}
