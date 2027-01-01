use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::HostRun;
use serde_json::json;

use crate::factory::vims::Vims;
use crate::factory::vims::admission::{AskKind, RoomAsk};
use crate::factory::vims::fake::{FakeVims, Reply, real};

use super::tests::alone;

const RUN: &str = "rawphp__softfac__8__1";
const AT: Duration = Duration::from_secs(1_000);

fn wake_key() -> String {
    format!("foundry:{RUN}:build:start:1:1")
}

fn wake() -> RoomAsk {
    RoomAsk {
        key: wake_key(),
        kind: AskKind::Wake,
        vcpu: 4,
    }
}

fn record(attempts: serde_json::Value) -> HostRun {
    serde_json::from_value(json!({
        "run": RUN,
        "generation": 1,
        "kind": "vims",
        "workspaces": [{
            "role": "build",
            "source": "s",
            "commit": "c",
            "attempts": attempts,
            "vims_id": "wsp_1",
            "vcpu": 4,
        }],
    }))
    .unwrap()
}

fn on_workspace(run: &str, id: &str, attempts: serde_json::Value) -> HostRun {
    let mut held = record(attempts);
    held.run = run.parse().unwrap();
    let foundry_proto::factory::HostRunBody::Vims(body) = &mut held.body;
    body.workspaces[0].vims_id = Some(id.to_owned());
    held
}

fn listing(fake: &FakeVims, state: &str, reason: &str) {
    fake.on(
        "ls",
        Reply::ok(real::list(&[("wsp_1", "w", state, reason)])),
    );
}

fn lists(fake: &FakeVims) -> usize {
    fake.calls().iter().filter(|c| c.command() == "ls").count()
}

#[test]
fn the_acting_coordinator_holds_an_ask_and_a_later_call_sees_the_grant_of_its_pass() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let first = coordinator.room(wake());
    assert!(!first.granted);
    listing(&fake, "paused", "AUTO_SLEEP");
    let vims: Arc<dyn Vims> = fake.clone();
    let given = coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 8, AT);
    assert_eq!(given.len(), 1);
    assert_eq!(lists(&fake), 1, "one listing a pass");
    assert!(coordinator.room(wake()).granted);
}

#[test]
fn a_coordinator_with_nothing_asked_lists_nothing() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    assert!(coordinator.grant_room(&[], Some(&*vims), 8, AT).is_empty());
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
}

#[test]
fn a_sent_grant_is_settled_by_its_key_and_then_counts_by_the_workspaces_power() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(wake());
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
    assert!(coordinator.room(wake()).granted);
    let sent = [record(json!({ "create": 1, "start:1": 1 }))];
    let claim = || RoomAsk {
        key: "claim".into(),
        kind: AskKind::Claim,
        vcpu: 4,
    };
    let later = AT + Duration::from_secs(61);
    coordinator.room(claim());
    listing(&fake, "paused", "AUTO_SLEEP");
    fake.on(
        "operation list",
        Reply::ok(r#"[{"id":"op_1","status":"running"}]"#),
    );
    assert!(
        coordinator
            .grant_room(&sent, Some(&*vims), 4, later)
            .is_empty(),
        "the start is under way while the listing shows the workspace asleep"
    );
    coordinator.room(claim());
    listing(&fake, "paused", "AUTO_SLEEP");
    fake.on(
        "operation list",
        Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
    );
    assert!(
        coordinator
            .grant_room(&sent, Some(&*vims), 4, later + Duration::from_secs(10))
            .is_empty(),
        "the listing was read before the start was seen done, so it still counts"
    );
    coordinator.room(claim());
    listing(&fake, "paused", "AUTO_SLEEP");
    let keys: HashSet<String> = coordinator
        .grant_room(&sent, Some(&*vims), 4, later + Duration::from_secs(20))
        .into_iter()
        .map(|g| g.key)
        .collect();
    assert_eq!(keys, ["claim".to_owned()].into());
}

#[test]
fn a_start_settled_by_its_key_counts_as_running_until_a_listing_gives_its_power() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(wake());
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
    assert!(coordinator.room(wake()).granted);
    let sent = [record(json!({ "create": 1, "start:1": 1 }))];
    let later = AT + Duration::from_secs(61);
    coordinator.room(claim());
    listing(&fake, "paused", "AUTO_SLEEP");
    fake.on(
        "operation list",
        Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
    );
    assert!(
        coordinator
            .grant_room(&sent, Some(&*vims), 4, later)
            .is_empty()
    );
    for pass in 1..=3 {
        fake.on("ls", Reply::exit(1, "", "boom"));
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(
                    &sent,
                    Some(&*vims),
                    4,
                    later + Duration::from_secs(10 * pass)
                )
                .is_empty(),
            "pass {pass}: no listing has shown the woken workspace's power"
        );
    }
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.room(claim());
    assert_eq!(
        granted_keys(coordinator.grant_room(
            &sent,
            Some(&*vims),
            4,
            later + Duration::from_secs(40)
        )),
        ["claim"],
        "a listing shows it paused again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_after_the_vcpu_limit_is_lowered_is_held_to_it_before_the_next_pass() {
    use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
    use foundry_proto::settings::SharedSettings;
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    listing(&fake, "paused", "AUTO_SLEEP");
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(claim());
    assert_eq!(
        granted_keys(coordinator.grant_room(&[], Some(&*vims), 8, AT)),
        ["claim"]
    );
    let mut settings = SharedSettings {
        seq: 1,
        ..SharedSettings::default()
    };
    settings.host.insert(
        HostKind::Vims,
        HostSettings::Vims(VimsSettings {
            vcpu_limit: 4,
            ..VimsSettings::default()
        }),
    );
    coordinator
        .store
        .lock()
        .unwrap()
        .apply_settings(settings)
        .unwrap();
    let second = RoomAsk {
        key: "claim:2".into(),
        kind: AskKind::Claim,
        vcpu: 4,
    };
    let reply = coordinator.room_now(second).await.unwrap();
    assert!(!reply.granted, "{reply:?}");
    assert!(
        reply
            .reason
            .as_deref()
            .is_some_and(|why| why.contains("4 of 4")),
        "{reply:?}"
    );
}

struct DropsWhileListing {
    fake: Arc<FakeVims>,
    coordinator: Arc<super::Coordinator>,
}

impl Vims for DropsWhileListing {
    fn call(
        &self,
        call: &crate::factory::vims::Call,
    ) -> Result<String, crate::factory::vims::VimsError> {
        if call.command() == "ls" {
            self.coordinator.drop_room();
        }
        self.fake.call(call)
    }
}

#[test]
fn a_book_dropped_while_its_pass_lists_takes_nothing_that_pass_counted() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    listing(&fake, "paused", "AUTO_SLEEP");
    let vims = DropsWhileListing {
        fake,
        coordinator: coordinator.clone(),
    };
    coordinator.room(wake());
    assert!(
        coordinator
            .grant_room(&[record(json!({ "create": 1 }))], Some(&vims), 4, AT)
            .is_empty()
    );
    assert!(
        !coordinator.room(claim()).granted,
        "a dropped book holds no count to grant from at once"
    );
}

fn claim() -> RoomAsk {
    RoomAsk {
        key: "claim".into(),
        kind: AskKind::Claim,
        vcpu: 4,
    }
}

fn granted_keys(given: Vec<crate::factory::vims::admission::Grant>) -> Vec<String> {
    given.into_iter().map(|g| g.key).collect()
}

#[test]
fn a_new_coordinator_counts_a_start_under_way_that_another_granted() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    let records = [record(json!({ "create": 1, "start:1": 1 }))];
    fake.when(
        "operation list",
        "start:1",
        Reply::ok(r#"[{"id":"op_s","status":"running"}]"#),
    );
    fake.when(
        "operation list",
        "create",
        Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
    );
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.room(claim());
    assert!(
        coordinator
            .grant_room(&records, Some(&*vims), 4, AT)
            .is_empty(),
        "the start under way counts whatever the listing says"
    );
}

#[test]
fn a_call_whose_lookup_fails_is_settled_by_a_listing_that_shows_it_running() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    let records = [record(json!({ "create": 1, "start:1": 1 }))];
    for _ in 0..10 {
        fake.on("operation list", Reply::exit(1, "", "boom"));
    }
    listing(&fake, "running", "");
    coordinator.room(claim());
    assert!(
        coordinator
            .grant_room(&records, Some(&*vims), 4, AT)
            .is_empty()
    );
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.room(claim());
    assert_eq!(
        granted_keys(coordinator.grant_room(
            &records,
            Some(&*vims),
            4,
            AT + Duration::from_secs(10)
        )),
        ["claim"],
        "settled once seen running, it counts by its power"
    );
}

#[test]
fn a_create_vims_never_took_counts_only_while_this_coordinator_granted_it() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    let mut unmade = record(json!({ "create": 1 }));
    let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
    body.workspaces[0].vims_id = None;
    let create = format!("foundry:{RUN}:build:create:1");
    for _ in 0..10 {
        fake.on("operation list", Reply::ok("[]"));
        fake.on("ls", Reply::ok(real::list(&[])));
    }
    coordinator.room(RoomAsk {
        key: create.clone(),
        kind: AskKind::Claim,
        vcpu: 4,
    });
    coordinator.grant_room(&[], Some(&*vims), 4, AT);
    coordinator.room(claim());
    assert!(
        coordinator
            .grant_room(
                std::slice::from_ref(&unmade),
                Some(&*vims),
                4,
                AT + Duration::from_secs(10)
            )
            .is_empty(),
        "a create it granted, not yet taken, is under way"
    );
    let (_dir, fresh) = alone();
    fresh.room(claim());
    assert_eq!(
        granted_keys(fresh.grant_room(&[unmade], Some(&*vims), 4, AT)),
        ["claim"],
        "a create no grant here names and Vims never took counts nothing"
    );
}

#[test]
fn a_grant_whose_call_the_record_has_moved_past_holds_no_room() {
    let (_dir, coordinator) = alone();
    let create = |attempt: u32| {
        let mut made = record(json!({ "create": attempt }));
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut made.body;
        body.workspaces[0].vims_id = None;
        made
    };
    coordinator.room(RoomAsk {
        key: format!("foundry:{RUN}:build:create:1"),
        kind: AskKind::Claim,
        vcpu: 4,
    });
    coordinator.grant_room(&[], None, 4, AT);
    assert!(
        coordinator
            .room(RoomAsk {
                key: format!("foundry:{RUN}:build:create:1"),
                kind: AskKind::Claim,
                vcpu: 4,
            })
            .granted
    );
    coordinator.grant_room(&[create(1)], None, 4, AT + Duration::from_secs(10));
    coordinator.room(claim());
    assert_eq!(
        granted_keys(coordinator.grant_room(&[create(2)], None, 8, AT + Duration::from_secs(20))),
        ["claim"],
        "the refused create/1 was moved on to create/2, so its grant holds nothing \
             and create/2, with no Vims id, holds 4 of 8"
    );
    let why = coordinator
        .room(RoomAsk {
            key: "another".into(),
            kind: AskKind::Claim,
            vcpu: 4,
        })
        .reason
        .unwrap_or_default();
    assert!(why.contains("8 of 8"), "{why}");
}

#[test]
fn a_create_another_granted_counts_while_vims_makes_it_and_until_its_record_names_it() {
    let mut unmade = record(json!({ "create": 1 }));
    let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
    body.workspaces[0].vims_id = None;
    for (state, counts) in [("running", true), ("succeeded", true), ("failed", false)] {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        fake.on(
            "operation list",
            Reply::ok(format!(r#"[{{"id":"op_c","status":"{state}"}}]"#)),
        );
        fake.on("ls", Reply::ok(real::list(&[])));
        coordinator.room(claim());
        let given = coordinator.grant_room(std::slice::from_ref(&unmade), Some(&*vims), 4, AT);
        assert_eq!(given.is_empty(), counts, "{state}");
    }
}

#[test]
fn a_call_whose_lookup_fails_counts_and_its_own_step_is_answered_granted() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    let records = [record(json!({ "create": 1, "start:1": 1 }))];
    fake.when("operation list", "start:1", Reply::exit(1, "", "boom"));
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.room(claim());
    assert!(
        coordinator
            .grant_room(&records, Some(&*vims), 4, AT)
            .is_empty(),
        "a start that cannot be looked up counts"
    );
    assert!(
        coordinator.room(wake()).granted,
        "the step whose call is counted is not held behind itself"
    );
}

#[test]
fn an_idle_book_forgets_its_count_so_a_first_ask_after_it_waits_for_a_pass() {
    let (_dir, coordinator) = alone();
    coordinator.room(wake());
    coordinator.grant_room(&[], None, 8, AT);
    coordinator.drop_room();
    coordinator.grant_room(&[], None, 8, AT + Duration::from_secs(10));
    coordinator.room(wake());
    let (_dir, idle) = alone();
    idle.room(claim());
    idle.grant_room(&[], None, 8, AT);
    assert!(idle.room(claim()).granted);
    idle.grant_room(&[], None, 8, AT + Duration::from_secs(200));
    idle.grant_room(&[], None, 8, AT + Duration::from_secs(400));
    assert!(
        !idle.room(wake()).granted,
        "after an idle spell the old count grants nothing at once"
    );
}

#[test]
fn a_start_whose_power_the_failing_listing_cannot_give_is_looked_up_and_counts() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    listing(&fake, "paused", "AUTO_SLEEP");
    fake.on("ls", Reply::exit(1, "", "boom"));
    fake.when(
        "operation list",
        "start:1",
        Reply::ok(r#"[{"id":"op_s","status":"running"}]"#),
    );
    coordinator.room(RoomAsk {
        key: "big".into(),
        kind: AskKind::Wake,
        vcpu: 16,
    });
    coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
    coordinator.grant_room(
        &[record(json!({ "create": 1, "start:1": 1 }))],
        Some(&*vims),
        4,
        AT + Duration::from_secs(10),
    );
    assert!(
        !coordinator.room(claim()).granted,
        "the start under way counts though the listing failed and last showed it asleep"
    );
}

#[test]
fn an_operation_in_a_state_not_known_is_not_settled() {
    let (_dir, coordinator) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    let records = [record(json!({ "create": 1, "start:1": 1 }))];
    fake.when(
        "operation list",
        "start:1",
        Reply::ok(r#"[{"id":"op_s","status":"provisioning"}]"#),
    );
    fake.when(
        "operation list",
        "create",
        Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
    );
    listing(&fake, "paused", "AUTO_SLEEP");
    coordinator.room(claim());
    assert!(
        coordinator
            .grant_room(&records, Some(&*vims), 4, AT)
            .is_empty()
    );
}

#[test]
fn a_coordinator_with_no_vims_token_says_so_when_room_is_short() {
    let (_dir, coordinator) = alone();
    coordinator.room(claim());
    coordinator.grant_room(&[record(json!({ "create": 1 }))], None, 4, AT);
    let why = coordinator.room(claim()).reason.unwrap();
    assert!(why.contains("no Vims token"), "{why}");
}

#[test]
fn a_record_with_no_vcpu_is_sized_by_its_projects_template_else_at_the_limit() {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::{Project, SharedSettings};
    let (_dir, coordinator) = alone();
    let project = ProjectId(uuid::Uuid::from_u128(7));
    let mut settings = SharedSettings {
        seq: 1,
        ..SharedSettings::default()
    };
    settings.projects.push(Project {
        id: project,
        name: "softfac".into(),
        repo: "rawphp/softfac".into(),
        login: None,
    });
    settings.project_host.insert(
        project,
        ProjectHost {
            on: true,
            paused: false,
            login: "tom".into(),
            options: HostOptions::Vims(VimsOptions {
                template: "widgets".into(),
                gate_template: String::new(),
            }),
        },
    );
    coordinator
        .store
        .lock()
        .unwrap()
        .apply_settings(settings)
        .unwrap();
    let mut bare = record(json!({ "create": 1 }));
    let foundry_proto::factory::HostRunBody::Vims(body) = &mut bare.body;
    body.workspaces[0].vcpu = None;
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    for _ in 0..10 {
        fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
        );
    }
    fake.on(
        "templates show",
        Reply::ok(real::template("widgets", Some("golden:abc"), &[], Some(8))),
    );
    listing(&fake, "running", "");
    coordinator.room(claim());
    assert_eq!(
        granted_keys(coordinator.grant_room(std::slice::from_ref(&bare), Some(&*vims), 12, AT)),
        ["claim"],
        "8 of the template, and 4 more fit in 12"
    );
    let (_dir, unread) = alone();
    let fake = Arc::new(FakeVims::new());
    let vims: Arc<dyn Vims> = fake.clone();
    for _ in 0..10 {
        fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
        );
    }
    listing(&fake, "running", "");
    unread.room(claim());
    assert!(
        unread.grant_room(&[bare], Some(&*vims), 12, AT).is_empty(),
        "a size no template gives counts at the limit"
    );
}

#[test]
fn starts_written_before_their_asks_that_no_lookup_confirms_are_granted_only_while_the_count_fits()
{
    let (running, first, second) = (
        "rawphp__softfac__1__1",
        "rawphp__softfac__2__1",
        "rawphp__softfac__3__1",
    );
    let records = [
        on_workspace(running, "wsp_r", json!({ "create": 1 })),
        on_workspace(first, "wsp_a", json!({ "create": 1, "start:1": 1 })),
        on_workspace(second, "wsp_b", json!({ "create": 1, "start:1": 1 })),
    ];
    let wake = |run: &str| RoomAsk {
        key: format!("foundry:{run}:build:start:1:1"),
        kind: AskKind::Wake,
        vcpu: 4,
    };
    for (limit, wakes, token) in [(8, 0, true), (12, 2, true), (8, 0, false), (12, 2, false)] {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        for _ in 0..10 {
            fake.on("operation list", Reply::exit(1, "", "boom"));
        }
        fake.on(
            "ls",
            Reply::ok(real::list(&[
                ("wsp_r", "r", "running", ""),
                ("wsp_a", "a", "paused", "AUTO_SLEEP"),
                ("wsp_b", "b", "paused", "AUTO_SLEEP"),
            ])),
        );
        coordinator.room(wake(first));
        coordinator.room(wake(second));
        coordinator.grant_room(&records, token.then_some(&*vims), limit, AT);
        let granted = [first, second]
            .into_iter()
            .filter(|run| coordinator.room(wake(run)).granted)
            .count();
        assert_eq!(
            granted, wakes,
            "4 run and both starts may be under way: 12 of {limit}, token {token}"
        );
    }
}

#[test]
fn with_no_vims_token_every_workspace_counts_as_running_with_or_without_its_unconfirmed_start() {
    let (running, first, second) = (
        "rawphp__softfac__1__1",
        "rawphp__softfac__2__1",
        "rawphp__softfac__3__1",
    );
    let started = [
        on_workspace(running, "wsp_r", json!({ "create": 1 })),
        on_workspace(first, "wsp_a", json!({ "create": 1, "start:1": 1 })),
        on_workspace(second, "wsp_b", json!({ "create": 1, "start:1": 1 })),
    ];
    let unstarted = [
        on_workspace(running, "wsp_r", json!({ "create": 1 })),
        on_workspace(first, "wsp_a", json!({ "create": 1 })),
        on_workspace(second, "wsp_b", json!({ "create": 1 })),
    ];
    let wake = |run: &str| RoomAsk {
        key: format!("foundry:{run}:build:start:1:1"),
        kind: AskKind::Wake,
        vcpu: 4,
    };
    for records in [&started, &unstarted] {
        let (_dir, coordinator) = alone();
        coordinator.room(wake(first));
        coordinator.room(claim());
        for pass in 0..3 {
            let now = AT + Duration::from_secs(10 * pass);
            coordinator.grant_room(records, None, 8, now);
            let why = coordinator.room(wake(first)).reason.unwrap_or_default();
            assert!(why.contains("12 of 8"), "pass {pass}: {why}");
            assert!(why.contains("no Vims token"), "pass {pass}: {why}");
            assert!(!coordinator.room(claim()).granted, "pass {pass}");
        }
    }
}

#[test]
fn with_no_vims_token_a_create_with_no_vims_id_counts_past_its_grant_until_the_record_holds_the_id()
{
    let (_dir, coordinator) = alone();
    let create = || RoomAsk {
        key: format!("foundry:{RUN}:build:create:1"),
        kind: AskKind::ManualCreate,
        vcpu: 4,
    };
    assert!(!coordinator.room(create()).granted);
    assert_eq!(
        granted_keys(coordinator.grant_room(&[], None, 4, AT)),
        [create().key]
    );
    assert!(coordinator.room(create()).granted);
    let mut unmade = record(json!({ "create": 1 }));
    let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
    body.workspaces[0].vims_id = None;
    let made = record(json!({ "create": 1 }));
    for (records, after) in [(&unmade, 61), (&unmade, 121), (&made, 181)] {
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(
                    std::slice::from_ref(records),
                    None,
                    4,
                    AT + Duration::from_secs(after)
                )
                .is_empty(),
            "{after} s after its grant"
        );
        let why = coordinator.room(claim()).reason.unwrap_or_default();
        assert!(why.contains("4 of 4"), "{after} s: {why}");
        assert!(why.contains("no Vims token"), "{after} s: {why}");
    }
}

#[test]
fn an_unsized_gate_is_sized_by_its_projects_gate_template_else_its_template() {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::{Project, SharedSettings};
    for (gate_template, claims) in [("gates", 0), ("", 1)] {
        let (_dir, coordinator) = alone();
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let mut settings = SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        };
        settings.projects.push(Project {
            id: project,
            name: "softfac".into(),
            repo: "rawphp/softfac".into(),
            login: None,
        });
        settings.project_host.insert(
            project,
            ProjectHost {
                on: true,
                paused: false,
                login: "tom".into(),
                options: HostOptions::Vims(VimsOptions {
                    template: "widgets".into(),
                    gate_template: gate_template.into(),
                }),
            },
        );
        coordinator
            .store
            .lock()
            .unwrap()
            .apply_settings(settings)
            .unwrap();
        let mut gate: HostRun = serde_json::from_value(json!({
            "run": RUN,
            "generation": 1,
            "kind": "vims",
            "workspaces": [{
                "role": "g1",
                "source": "s",
                "commit": "c",
                "attempts": { "create": 1 },
                "vims_id": "wsp_1",
            }],
        }))
        .unwrap();
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut gate.body;
        assert_eq!(body.workspaces[0].vcpu, None);
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        for _ in 0..10 {
            fake.on(
                "operation list",
                Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
            );
        }
        fake.when(
            "templates show",
            "gates",
            Reply::ok(real::template("gates", Some("golden:g"), &[], Some(16))),
        );
        fake.when(
            "templates show",
            "widgets",
            Reply::ok(real::template("widgets", Some("golden:w"), &[], Some(4))),
        );
        listing(&fake, "running", "");
        coordinator.room(claim());
        assert_eq!(
            coordinator
                .grant_room(std::slice::from_ref(&gate), Some(&*vims), 19, AT)
                .len(),
            claims,
            "gate_template {gate_template:?}: 16 and 4 do not fit in 19, 4 and 4 do"
        );
    }
}

#[test]
fn a_project_is_found_for_a_run_whatever_the_case_or_form_of_its_repo() {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions, WorkspaceRole};
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::{Project, SharedSettings};
    for repo in ["https://github.com/RawPHP/Softfac.git", "RawPHP/Softfac"] {
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let mut settings = SharedSettings::default();
        settings.projects.push(Project {
            id: project,
            name: "softfac".into(),
            repo: repo.into(),
            login: None,
        });
        settings.project_host.insert(
            project,
            ProjectHost {
                on: true,
                paused: false,
                login: "tom".into(),
                options: HostOptions::Vims(VimsOptions {
                    template: "widgets".into(),
                    gate_template: String::new(),
                }),
            },
        );
        assert_eq!(
            super::template_of(&settings, "rawphp/softfac", WorkspaceRole::Build).as_deref(),
            Some("widgets"),
            "{repo}"
        );
    }
}

#[test]
fn the_settled_keys_kept_are_only_those_the_records_still_hold() {
    let (_dir, coordinator) = alone();
    let create = format!("foundry:{RUN}:build:create:1");
    coordinator.room(claim());
    coordinator.grant_room(&[record(json!({ "create": 1 }))], None, 8, AT);
    assert!(
        coordinator
            .grants
            .lock()
            .unwrap()
            .known_settled()
            .contains(&create)
    );
    coordinator.grant_room(&[], None, 8, AT + Duration::from_secs(10));
    assert!(
        coordinator
            .grants
            .lock()
            .unwrap()
            .known_settled()
            .is_empty()
    );
}

#[test]
fn a_coordinator_that_stops_acting_drops_its_asks_and_grants() {
    let (_dir, coordinator) = alone();
    coordinator.room(wake());
    coordinator.grant_room(&[], None, 8, AT);
    assert!(coordinator.room(wake()).granted);
    coordinator.drop_room();
    assert!(!coordinator.room(wake()).granted);
    assert!(
        coordinator
            .grant_room(&[], None, 8, AT + Duration::from_secs(10))
            .len()
            == 1,
        "asked again, it is granted once"
    );
    assert!(coordinator.room(wake()).granted);
}

mod idle_book {
    use std::sync::Arc;
    use std::time::Duration;

    use crate::factory::vims::Vims;
    use crate::factory::vims::admission::{ASK_KEPT, AskKind, RoomAsk};
    use crate::factory::vims::fake::FakeVims;

    use super::super::tests::alone;
    use super::{AT, claim, granted_keys, listing, lists};

    #[test]
    fn a_claim_asked_after_an_idle_pass_is_granted_in_the_next_pass_with_room() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(claim());
        listing(&fake, "paused", "AUTO_SLEEP");
        assert_eq!(
            granted_keys(coordinator.grant_room(&[], Some(&*vims), 8, AT - ASK_KEPT)),
            ["claim"]
        );
        listing(&fake, "paused", "AUTO_SLEEP");
        assert!(coordinator.grant_room(&[], Some(&*vims), 8, AT).is_empty());
        assert!(
            crate::lock::lock(&coordinator.grants).idle(),
            "the pass at AT let the unread grant go"
        );
        let listed = lists(&fake);
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 8, AT + Duration::from_secs(200))
                .is_empty()
        );
        assert_eq!(lists(&fake), listed, "an idle book lists nothing");
        let next = RoomAsk {
            key: "claim:2".into(),
            kind: AskKind::Claim,
            vcpu: 4,
        };
        assert!(!coordinator.room(next).granted);
        listing(&fake, "paused", "AUTO_SLEEP");
        assert_eq!(
            granted_keys(coordinator.grant_room(
                &[],
                Some(&*vims),
                8,
                AT + Duration::from_secs(210)
            )),
            ["claim:2"],
            "the ask is kept from the pass after the idle one"
        );
    }
}
