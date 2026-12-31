use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};

use super::*;

fn vims_project(world: &mut World, login: &str) -> ProjectId {
    let project = world.factory_project(false);
    world.settings.project_factory.remove(&project);
    host(world, project, true, login);
    project
}

fn host(world: &mut World, project: ProjectId, on: bool, login: &str) {
    world.settings.project_host.insert(
        project,
        ProjectHost {
            on,
            paused: false,
            login: login.into(),
            options: HostOptions::Vims(VimsOptions::default()),
        },
    );
    world.settings.seq += 1;
    world.settings.stamps.insert(
        StampKey::Setting(SettingKey::ProjectHost(project)),
        Stamp {
            seq: world.settings.seq,
            by: world.me,
        },
    );
}

fn kinds_of(world: &World) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = factory_items_of(world)
        .into_iter()
        .map(|i| i.kind)
        .collect();
    kinds.sort_by_key(|k| k.to_string());
    kinds
}

#[test]
fn a_vims_project_raises_every_factory_item_of_its_believed_status() {
    let mut world = World::new();
    let project = vims_project(&mut world, "octocat");
    world.status(world.peer, busy_status(project, 3));
    let mut expected = FACTORY_KINDS.to_vec();
    expected.sort_by_key(|k| k.to_string());
    assert_eq!(kinds_of(&world), expected, "{:?}", world.items());
}

#[test]
fn a_vims_project_switched_off_raises_no_factory_item() {
    let mut world = World::new();
    let project = vims_project(&mut world, "octocat");
    host(&mut world, project, false, "octocat");
    world.status(world.peer, busy_status(project, 3));
    assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
}

#[tokio::test]
async fn retrying_a_stuck_vims_run_acts_as_the_host_login_beside_a_switched_off_fleet_entry() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::new(Some(tracker));
    let (served, id) = served_holding(
        Some(retrier.clone()),
        held_up(12, HeldUpKind::Stuck, "no"),
        |_, settings| {
            let project = settings.projects[0].id;
            let fleet = settings.project_factory.get_mut(&project).unwrap();
            fleet.on = false;
            fleet.logins = vec!["octocat".into()];
            settings.project_host.insert(
                project,
                ProjectHost {
                    on: true,
                    paused: false,
                    login: "hubot".into(),
                    options: HostOptions::Vims(VimsOptions::default()),
                },
            );
        },
    )
    .await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(*retrier.asked.lock().unwrap(), ["hubot"]);
}

#[tokio::test]
async fn retrying_a_stuck_run_with_both_switches_on_acts_as_the_fleet_login() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::new(Some(tracker));
    let (served, id) = served_holding(
        Some(retrier.clone()),
        held_up(12, HeldUpKind::Stuck, "no"),
        |_, settings| {
            let project = settings.projects[0].id;
            let fleet = settings.project_factory.get_mut(&project).unwrap();
            fleet.on = true;
            fleet.logins = vec!["octocat".into()];
            settings.project_host.insert(
                project,
                ProjectHost {
                    on: true,
                    paused: false,
                    login: "hubot".into(),
                    options: HostOptions::Vims(VimsOptions::default()),
                },
            );
        },
    )
    .await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
}

#[test]
fn editing_the_switched_off_host_entry_of_a_fleet_project_keeps_its_quiet_count() {
    let mut world = World::new();
    let project = world.factory_project(true);
    host(&mut world, project, false, "octocat");
    let clock = world.keep_freshness();
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(9 * MINUTE);
    host(&mut world, project, false, "hubot");
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
}

#[test]
fn editing_the_switched_off_fleet_entry_of_a_vims_project_keeps_its_quiet_count() {
    let mut world = World::new();
    let project = world.factory_project(false);
    host(&mut world, project, true, "octocat");
    let clock = world.keep_freshness();
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(9 * MINUTE);
    world.turn(project, false);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
}

fn lease_unknown(project: ProjectId, reason: &str) -> FactoryStatus {
    let mut status = not_holding(
        project,
        NotHolding::NoToken {
            login: String::new(),
        },
    );
    status.not_holding = None;
    status.idle = Some(reason.into());
    status
}

#[test]
fn a_not_holding_status_with_an_idle_reason_and_no_cause_raises_factory_idle_at_once() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world.status(
        world.me,
        lease_unknown(project, "the lease could not be read"),
    );
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0]
            .what
            .ends_with("is idle: the lease could not be read"),
        "{}",
        items[0].what
    );
    assert_eq!(items[0].machine, world.me);
    assert_eq!(items[0].project, Some(project));
}

#[test]
fn a_vims_project_not_holding_with_an_idle_reason_raises_factory_idle_at_once() {
    let mut world = World::new();
    let project = vims_project(&mut world, "octocat");
    world.status(world.me, lease_unknown(project, "no Vims credit left"));
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0].what.contains("no Vims credit left"),
        "{}",
        items[0].what
    );
}

#[test]
fn the_quiet_alert_includes_the_status_idle_reason() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    let mut status = not_holding(
        project,
        NotHolding::HeldBy {
            machine: world.peer,
            generation: 4,
        },
    );
    status.idle = Some("gh failed three passes running".into());
    world.status(world.me, status);
    world.freshness().received(&world.statuses[&project][0].1);
    clock.advance(9 * MINUTE);
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(MINUTE);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0].what.contains("no word for 10 minutes"),
        "{}",
        items[0].what
    );
    assert!(
        items[0]
            .what
            .ends_with(": its status says: gh failed three passes running"),
        "{}",
        items[0].what
    );
}

#[test]
fn the_quiet_alert_hides_a_password_in_the_status_idle_reason() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    let mut status = not_holding(
        project,
        NotHolding::HeldBy {
            machine: world.peer,
            generation: 4,
        },
    );
    status.idle = Some("git fetch https://tom:hunter2@github.com/o/foundry.git failed".into());
    world.status(world.me, status);
    world.freshness().received(&world.statuses[&project][0].1);
    clock.advance(10 * MINUTE);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    let json = serde_json::to_string(&items[0]).unwrap();
    assert!(!json.contains("hunter2"), "{json}");
    assert!(
        items[0].what.contains(": its status says: "),
        "{}",
        items[0].what
    );
    assert!(
        items[0].what.contains("***@github.com"),
        "{}",
        items[0].what
    );
}

#[test]
fn gate_infra_and_foreign_claim_carry_their_project_and_foreign_claim_its_issue() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world.status(world.peer, busy_status(project, 3));
    let infra = world.of(Kind::GateInfra);
    assert_eq!(infra.len(), 1, "{infra:?}");
    assert_eq!(infra[0].project, Some(project));
    let foreign = world.of(Kind::ForeignClaim);
    assert_eq!(foreign.len(), 1, "{foreign:?}");
    assert_eq!(foreign[0].project, Some(project));
    assert_eq!(
        foreign[0].issue_url.as_deref(),
        Some("https://github.com/o/foundry/issues/21")
    );
}

#[test]
fn foreign_claim_of_a_project_off_github_has_its_project_and_no_issue_url() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world
        .settings
        .projects
        .iter_mut()
        .find(|p| p.id == project)
        .unwrap()
        .repo = "https://example.com/o/foundry.git".into();
    world.status(world.peer, busy_status(project, 3));
    let foreign = world.of(Kind::ForeignClaim);
    assert_eq!(foreign.len(), 1, "{foreign:?}");
    assert_eq!(foreign[0].project, Some(project));
    assert_eq!(foreign[0].issue_url, None);
}

#[test]
fn a_host_switch_turned_on_after_the_start_counts_ten_minutes_from_the_switch() {
    let mut world = World::new();
    let project = vims_project(&mut world, "octocat");
    host(&mut world, project, false, "octocat");
    let clock = world.keep_freshness();
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(60 * MINUTE);
    host(&mut world, project, true, "octocat");
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(9 * MINUTE);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
}
