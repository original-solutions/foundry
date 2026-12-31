use foundry_proto::factory::HostKind;
use foundry_proto::ids::ProjectId;
use foundry_proto::record::Workspace;

use super::*;
use crate::factory::worker::{HostSource, HostedView};

struct Host {
    online: bool,
    workspaces: Vec<Record<Workspace>>,
}

impl Host {
    fn up() -> Self {
        Host {
            online: true,
            workspaces: Vec::new(),
        }
    }
}

impl HostSource for Host {
    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        self.workspaces
            .iter()
            .filter(|record| record.body.project == project && record.body.name == name)
            .collect()
    }

    fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        None
    }

    fn online(&self) -> bool {
        self.online
    }

    fn unreachable_for(&self) -> Duration {
        Duration::ZERO
    }
}

fn on_host<'a>(world: &'a World, view: &'a HostedView<'a>) -> RunContext<'a> {
    RunContext {
        calls: Calls::new(
            &world.rig.tracker,
            &world.rig.worker,
            world.rig.guard.as_ref(),
        ),
        view,
        ledger: &world.rig.ledger,
        project: &world.rig.project,
        config: &world.rig.config,
        settings: &world.rig.settings,
        clock: &world.rig.clock,
        snapshot: world.rig.snapshot.clone(),
        reads: world.rig.reads.clone(),
        director: world.rig.ledger.director_records(),
    }
}

fn on_vims(world: &World, host: &Host) -> Result<FeedbackStep, RunError> {
    let view = HostedView {
        fleet: &world.rig.view,
        host: Some((HostKind::Vims, host)),
    };
    advance(
        &on_host(world, &view),
        &world.run,
        &shared(),
        &mut slots(1),
        &mut Reserved::default(),
    )
}

fn vims_world() -> World {
    let mut world = World::after_at(&[], &Target::Host(HostKind::Vims));
    world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
    world.rig.project.host = Some(HostKind::Vims);
    world
}

fn round_in_setup() -> World {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world
}

fn machine_gone_view() -> StoreView {
    StoreView::builder()
        .unreachable(m1(), UNREACHABLE_FOR)
        .sample(sample(m1(), 0))
        .held(
            m1(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
            w.branch = BRANCH.into();
            w.setup = Some(setup_terminal());
        }))
        .terminal(terminal_record(TerminalState::Exited, Some(0)))
        .build()
}

fn sends(world: &World) -> usize {
    world
        .rig
        .worker
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Send { .. }))
        .count()
}

fn ended_sessions(world: &World) -> bool {
    world
        .rig
        .worker
        .calls()
        .iter()
        .any(|call| matches!(call, Call::EndSessions { .. }))
}

#[test]
fn a_reported_pull_request_is_sent_instructor_comments_until_its_gate_is_asked_for() {
    let world = forwarding();
    instructor_activity(&world);
    reported(&world);
    allow(&world, 2);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(sends(&world), 1);
    assert_eq!(forwarded_ids(&world), ["101"]);
    assert!(!world.seen().pr_reported);
}

#[test]
fn a_running_gate_holds_instructor_comments_back() {
    let world = forwarding();
    instructor_activity(&world);
    world.rig.step(
        &world.run,
        &format!("gate-requested 1 1 {HEAD} {HEAD} {}", Target::Machine(m1())),
    );
    allow(&world, 2);
    assert_eq!(forward_in(&world), skipped(Skip::NotBuilding));
    assert_eq!(sends(&world), 0);
}

fn a_failed_send_of_comment_101(world: &World) {
    script(world, vec![bare_comment("101", "tom", "one")], None);
    world.rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: None,
    }));
    assert!(forward(&world.ctx(), &world.run).is_err());
    assert_eq!(pending_send(&world.seen(), ""), Some("forward-comment 101"));
}

#[test]
fn a_pending_send_of_a_deleted_comment_that_never_landed_is_settled_refused() {
    let world = forwarding();
    a_failed_send_of_comment_101(&world);
    script(&world, vec![bare_comment("102", "tom", "two")], None);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forwarded_ids(&world), ["102"]);
    assert!(
        world
            .steps()
            .contains(&"send-refused forward-comment 101".to_owned())
    );
    assert_eq!(pending_send(&world.seen(), ""), None);
}

#[test]
fn a_pending_send_of_a_deleted_comment_the_session_counted_is_settled_typed() {
    let mut world = forwarding();
    a_failed_send_of_comment_101(&world);
    world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
    script(&world, vec![bare_comment("102", "tom", "two")], None);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forwarded_ids(&world), ["101", "102"]);
    assert!(
        world
            .steps()
            .contains(&"send-typed forward-comment 101".to_owned())
    );
    assert_eq!(pending_send(&world.seen(), ""), None);
}

fn settled_refused(world: &World) -> bool {
    world
        .steps()
        .contains(&"send-refused forward-comment 101".to_owned())
        && pending_send(&world.seen(), "").is_none()
}

#[test]
fn a_pending_send_is_settled_when_the_run_stops_taking_comments() {
    for held in ["pr", "gate", "send-back"] {
        let world = forwarding();
        a_failed_send_of_comment_101(&world);
        match held {
            "pr" => world.rig.write(
                &world.run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            ),
            "gate" => world.rig.step(
                &world.run,
                &format!("gate-requested 1 1 {HEAD} {HEAD} {}", Target::Machine(m1())),
            ),
            _ => world.rig.step(&world.run, "gate-sending 1 1"),
        }
        assert!(forward_in(&world).skipped.is_some(), "{held}");
        assert!(settled_refused(&world), "{held}: {:?}", world.steps());
        assert_eq!(sends(&world), 1, "{held}");
    }
}

#[test]
fn a_pending_send_the_session_counted_is_forwarded_when_the_run_stops_taking_comments() {
    let mut world = forwarding();
    a_failed_send_of_comment_101(&world);
    world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
    world.rig.write(
        &world.run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    assert!(forward_in(&world).skipped.is_some());
    assert_eq!(forwarded_ids(&world), ["101"]);
    assert!(world.seen().forwarded.contains("101"));
    assert_eq!(pending_send(&world.seen(), ""), None);
}

#[test]
fn a_reported_pull_request_waits_a_pass_for_the_cut_send_it_settled() {
    let world = forwarding();
    a_failed_send_of_comment_101(&world);
    world.rig.write(
        &world.run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );

    let settled = forward_in(&world);

    assert!(settled.holds_the_gate(), "{settled:?}");
    assert!(world.seen().pr_reported);
    assert_eq!(sends(&world), 1);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forwarded_ids(&world), ["101"]);
    assert!(!world.seen().pr_reported);
}

#[test]
fn a_pending_send_of_a_deleted_comment_is_settled_when_nothing_else_is_queued() {
    let world = forwarding();
    a_failed_send_of_comment_101(&world);
    script(&world, Vec::new(), None);
    assert_eq!(forward_in(&world), outcome(0, false));
    assert!(settled_refused(&world), "{:?}", world.steps());
}

#[test]
fn a_pending_send_is_settled_while_the_issue_activity_is_held() {
    let mut world = forwarding();
    world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    a_failed_send_of_comment_101(&world);
    world
        .ctx()
        .reads()
        .keep_activity(&world.run, UPDATED, world.ctx().clock.now());
    script(&world, Vec::new(), None);
    assert_eq!(forward_in(&world), outcome(0, false));
    assert!(settled_refused(&world), "{:?}", world.steps());
}

#[test]
fn a_pending_send_of_another_kind_is_left_to_its_owner() {
    let world = forwarding();
    world
        .rig
        .step(&world.run, "send-intent result-line-reminder 1 1");
    script(&world, vec![bare_comment("102", "tom", "two")], None);
    allow(&world, 1);
    let _ = forward(&world.ctx(), &world.run);
    assert!(
        !world
            .steps()
            .iter()
            .any(|step| step.starts_with("send-refused result-line-reminder"))
    );
    assert_eq!(
        pending_send(&world.seen(), ""),
        Some("result-line-reminder 1")
    );
    assert_eq!(sends(&world), 0);
}

#[test]
fn a_retry_refused_after_the_session_counted_it_drops_nothing() {
    let mut world = forwarding();
    a_failed_send_of_comment_101(&world);
    world.rig.view = building_view(SessionState::Idle, Some((1, 2)));
    script(&world, vec![bare_comment("101", "tom", "one")], None);
    world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
    allow(&world, 1);
    let _ = forward(&world.ctx(), &world.run);
    assert!(
        world.steps_of("comment-dropped").is_empty(),
        "{:?}",
        world.steps()
    );
}

#[test]
fn a_pending_send_whose_retry_is_refused_does_not_hold_the_next_comment() {
    let world = forwarding();
    a_failed_send_of_comment_101(&world);
    script(
        &world,
        vec![
            bare_comment("101", "tom", "one"),
            bare_comment("102", "tom", "two"),
        ],
        None,
    );
    world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forwarded_ids(&world), ["102"]);
    assert_eq!(pending_send(&world.seen(), ""), None);
}

#[test]
fn a_closed_issue_ends_a_round_whose_machine_is_gone() {
    let mut world = round_in_setup();
    world.rig.view = machine_gone_view();
    world
        .rig
        .worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    world.set_closed(true);
    assert_eq!(world.try_go().unwrap(), FeedbackStep::Abandoned);
    assert!(world.rig.finished(&world.run));
    assert!(!ended_sessions(&world));
}

#[test]
fn a_merge_ends_a_round_whose_machine_is_gone() {
    for closed in [false, true] {
        let mut world = round_in_setup();
        world.rig.view = machine_gone_view();
        world
            .rig
            .worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        world
            .rig
            .fake
            .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
        world.set_closed(closed);
        assert_eq!(world.try_go().unwrap(), FeedbackStep::Ended, "{closed}");
        assert!(world.rig.finished(&world.run), "{closed}");
        assert!(!ended_sessions(&world), "{closed}");
    }
}

#[test]
fn a_failed_setup_goes_stuck_when_the_round_machine_is_gone() {
    let mut world = round_in_setup();
    world.rig.view = machine_gone_view();
    world
        .rig
        .worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    world.rig.step(
        &world.run,
        &format!(
            "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
            StuckCode::FeedbackSetupFailed
        ),
    );
    assert!(matches!(
        world.try_go().unwrap(),
        FeedbackStep::Stuck { .. }
    ));
    assert!(!ended_sessions(&world));
}

#[test]
fn a_failed_setup_ends_the_round_session_while_the_round_machine_answers() {
    let world = round_in_setup();
    world.rig.step(
        &world.run,
        &format!(
            "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
            StuckCode::FeedbackSetupFailed
        ),
    );
    assert!(matches!(
        world.try_go().unwrap(),
        FeedbackStep::Stuck { .. }
    ));
    assert!(
        world
            .rig
            .worker
            .calls()
            .contains(&Call::EndSessions { workspace: fresh() })
    );
}

#[test]
fn a_round_that_failed_in_setup_leaves_its_feedback_for_the_next_run() {
    let world = round_in_setup();
    let decided = world.seen().feedback_sent;
    assert!(!decided.is_empty());
    world.rig.step(
        &world.run,
        &format!(
            "stuck-stop {{\"code\":\"{}\",\"stop\":{{\"reason\":\"the setup failed\"}}}}",
            StuckCode::FeedbackSetupFailed
        ),
    );
    assert!(matches!(
        world.try_go().unwrap(),
        FeedbackStep::Stuck { .. }
    ));
    let Some(Event::FeedbackLeft { items, .. }) = left_for_the_next_run(&world.seen()) else {
        panic!("nothing is left for the next run");
    };
    assert_eq!(std::collections::BTreeSet::from_iter(items), decided);
}

#[test]
fn a_project_on_a_host_places_its_round_on_the_host() {
    let world = vims_world();
    world.rig.worker.takes_hosts().on_create(Ok(fresh()));
    let host = Host::up();
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    assert!(
        world
            .steps()
            .contains(&"feedback-machine 1 vims".to_owned())
    );
    on_vims(&world, &host).unwrap();
    assert!(
        world
            .steps()
            .contains(&format!("feedback-workspace 1 {}", fresh()))
    );
    assert!(world.rig.worker.calls().iter().any(|call| matches!(
        call,
        Call::Create {
            target: Target::Host(HostKind::Vims),
            ..
        }
    )));
}

#[test]
fn a_round_whose_host_workspace_is_archived_is_placed_on_the_host_again() {
    let mut world = vims_world();
    world.rig.worker.takes_hosts().on_create(Ok(fresh()));
    let host = Host::up();
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    on_vims(&world, &host).unwrap();
    world.rig.view = StoreView::builder()
        .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").gone())
        .build();
    assert_eq!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Preparing(Wait::Workspace)
    );
    assert_eq!(
        world.steps_of("feedback-machine"),
        [
            "feedback-machine 1 vims",
            "feedback-machine-given-up 1 vims",
            "feedback-machine 1 vims"
        ]
    );
}

mod each_run_on_its_own_host {
    use super::*;

    fn create_targets(world: &World) -> Vec<Target> {
        world
            .creates()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, .. } => Some(target),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_vims_run_takes_its_feedback_round_on_vims_with_the_projects_vims_switch_off() {
        let mut world = vims_world();
        world.rig.project.host = None;
        world.rig.worker.takes_hosts();
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        assert_eq!(
            world.steps_of("feedback-machine"),
            ["feedback-machine 1 vims"]
        );
        on_vims(&world, &Host::up()).unwrap();
        assert_eq!(create_targets(&world), [Target::Host(HostKind::Vims)]);
    }

    #[test]
    fn a_vims_run_s_round_given_up_is_placed_on_vims_again_with_the_switch_off() {
        let mut world = vims_world();
        world.rig.worker.takes_hosts().on_create(Ok(fresh()));
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        world.rig.project.host = None;
        on_vims(&world, &Host::up()).unwrap();
        world.rig.view = StoreView::builder()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").gone())
            .build();
        on_vims(&world, &Host::up()).unwrap();
        assert_eq!(
            world.steps_of("feedback-machine"),
            [
                "feedback-machine 1 vims",
                "feedback-machine-given-up 1 vims",
                "feedback-machine 1 vims"
            ]
        );
    }

    #[test]
    fn a_fleet_run_of_a_project_on_vims_takes_its_feedback_round_on_a_fleet_machine() {
        let mut world = World::reviewed();
        world.rig.project.host = Some(HostKind::Vims);
        world.rig.worker.takes_hosts();
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        assert_eq!(
            world.steps_of("feedback-machine"),
            [format!("feedback-machine 1 {}", m1())]
        );
        assert!(world.rig.worker.rooms().is_empty());
    }
}

mod each_run_as_its_own_hosts_login {
    use super::*;

    const HOST_LOGIN: &str = "vims-login";

    fn decided_message(world: &World) -> String {
        world.decisions()[0]["message"]
            .as_str()
            .expect("a decision carries its message")
            .to_owned()
    }

    struct SetUp(Vec<Record<Workspace>>);

    impl HostSource for SetUp {
        fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
            self.0
                .iter()
                .filter(|record| record.body.project == project && record.body.name == name)
                .collect()
        }

        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            Some((TerminalState::Exited, Some(0)))
        }

        fn online(&self) -> bool {
            true
        }

        fn unreachable_for(&self) -> Duration {
            Duration::ZERO
        }
    }

    fn started_as(world: &World) -> String {
        let host = SetUp(vec![workspace_record(m1(), fresh(), "fac/8-1-f1").with(
            |w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            },
        )]);
        world.rig.worker.on_start_session(Ok(round_session()));
        let view = HostedView {
            fleet: &world.rig.view,
            host: Some((HostKind::Vims, &host)),
        };
        for _ in 0..4 {
            let step = advance(
                &on_host(world, &view),
                &world.run,
                &shared(),
                &mut slots(1),
                &mut Reserved::default(),
            );
            if matches!(step, Ok(FeedbackStep::Started { .. })) {
                break;
            }
        }
        match &world.starts()[..] {
            [Call::StartSession { login, .. }] => login.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_vims_runs_feedback_round_starts_its_session_as_the_hosts_login() {
        let mut world = vims_world();
        world.rig.project.host_login = Some(HOST_LOGIN.into());
        world.rig.worker.takes_hosts();
        assert_eq!(started_as(&world), HOST_LOGIN);
    }

    #[test]
    fn a_vims_runs_feedback_round_starts_its_session_as_the_hosts_login_after_a_logins_edit_with_the_host_off()
     {
        let mut world = vims_world();
        world.rig.project.host = None;
        world.rig.project.fleet_login = "edited".into();
        world.rig.project.logins = vec!["edited".into()];
        world.rig.project.host_login = Some(HOST_LOGIN.into());
        world.rig.worker.takes_hosts();
        assert_eq!(started_as(&world), HOST_LOGIN);
    }

    #[test]
    fn a_vims_runs_feedback_round_acts_as_the_hosts_login() {
        let mut world = vims_world();
        world.rig.project.host_login = Some(HOST_LOGIN.into());
        world.rig.worker.takes_hosts();
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        let message = decided_message(&world);
        assert!(message.contains(&messages::token_sentence(HOST_LOGIN)));
        assert!(!message.contains(&messages::token_sentence(LOGIN)));
    }

    #[test]
    fn a_vims_runs_feedback_round_acts_as_the_hosts_login_after_a_logins_edit_with_the_host_off() {
        let mut world = vims_world();
        world.rig.project.host = None;
        world.rig.project.fleet_login = "edited".into();
        world.rig.project.logins = vec!["edited".into()];
        world.rig.project.host_login = Some(HOST_LOGIN.into());
        world.rig.worker.takes_hosts();
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        assert!(decided_message(&world).contains(&messages::token_sentence(HOST_LOGIN)));
    }

    #[test]
    fn a_fleet_runs_feedback_round_keeps_the_fleets_login() {
        let mut world = World::reviewed();
        world.rig.project.host = Some(HostKind::Vims);
        world.rig.project.host_login = Some(HOST_LOGIN.into());
        world.rig.worker.takes_hosts();
        assert!(matches!(
            on_vims(&world, &Host::up()).unwrap(),
            FeedbackStep::Decided { .. }
        ));
        let message = decided_message(&world);
        assert!(message.contains(&messages::token_sentence(LOGIN)));
        assert!(!message.contains(&messages::token_sentence(HOST_LOGIN)));
    }
}

#[test]
fn a_project_on_a_host_needs_no_fleet_machine_and_asks_the_host_for_room_once() {
    let mut world = vims_world();
    world.rig.view = StoreView::builder().build();
    assert!(matches!(
        on_vims(&world, &Host::up()).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    assert_eq!(world.rig.worker.rooms().len(), 1);
}

#[test]
fn a_round_that_waited_for_room_on_its_host_asks_the_host_once_when_it_starts() {
    let world = vims_world();
    let host = Host::up();
    world.rig.worker.on_room(Err("no room".into()));
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Waiting { .. }
    ));
    assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
    let asked = world.rig.worker.rooms().len();
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    assert_eq!(world.rig.worker.rooms().len(), asked + 1);
}

#[test]
fn a_round_on_a_host_takes_the_set_up_workspace_of_its_name_and_creates_none() {
    let world = vims_world();
    let host = Host {
        online: true,
        workspaces: vec![workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
            w.branch = BRANCH.into();
            w.setup = Some(setup_terminal());
        })],
    };
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    on_vims(&world, &host).unwrap();
    assert!(
        world
            .steps()
            .contains(&format!("feedback-workspace 1 {}", fresh()))
    );
    assert!(
        !world
            .rig
            .worker
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Create { .. }))
    );
}

#[test]
fn a_round_waits_while_its_host_is_offline_or_full() {
    let world = vims_world();
    let offline = Host {
        online: false,
        workspaces: Vec::new(),
    };
    assert!(matches!(
        on_vims(&world, &offline).unwrap(),
        FeedbackStep::Waiting { .. }
    ));
    assert!(world.steps_of("feedback-machine").is_empty());
    let full = vims_world();
    full.rig.worker.on_room(Err("no room".into()));
    full.rig.worker.on_room(Err("no room".into()));
    assert!(matches!(
        on_vims(&full, &Host::up()).unwrap(),
        FeedbackStep::Waiting { .. }
    ));
    assert!(full.steps_of("feedback-machine").is_empty());
}

#[test]
fn a_retried_end_of_sessions_records_its_step_once() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Unreachable("down".into())));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    assert!(world.try_go().is_err());
    for _ in 0..2 {
        world
            .rig
            .worker
            .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
        assert!(world.try_go().is_err());
    }
    assert_eq!(world.steps_of("feedback-ending-sessions").len(), 1);
}

#[test]
fn an_archived_round_workspace_is_given_up_then_stuck_once_tries_are_spent() {
    let mut world = round_in_setup();
    let workspaces = [
        fresh(),
        WorkspaceId(uuid::Uuid::from_u128(0xf2)),
        WorkspaceId(uuid::Uuid::from_u128(0xf3)),
    ];
    for (at, workspace) in workspaces.iter().enumerate() {
        if at > 0 {
            world.rig.worker.on_create(Ok(*workspace));
            world.rig.view = fleet().build();
            assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace), "{at}");
        }
        world.rig.view = fleet()
            .workspace(workspace_record(m1(), *workspace, "fac/8-1-f1").gone())
            .build();
        let step = world.go();
        if at + 1 < workspaces.len() {
            assert_eq!(step, FeedbackStep::Preparing(Wait::Workspace), "{at}");
            assert_eq!(
                world.steps_of("feedback-machine-given-up 1").len(),
                at + 1,
                "{at}"
            );
        } else {
            assert!(matches!(step, FeedbackStep::Stuck { .. }), "{step:?}");
        }
    }
}

#[test]
fn a_round_on_a_host_waits_while_the_coordinator_lacks_its_run_s_skill() {
    let mut world = vims_world();
    world.rig.step(&world.run, "builder acme-build");
    world.rig.worker.takes_hosts().on_create(Ok(fresh()));
    let host = Host::up();
    let step = on_vims(&world, &host).unwrap();
    let FeedbackStep::Waiting { reason } = step else {
        panic!("{step:?}");
    };
    assert!(
        reason.contains("the machine that starts its Vims builds has no acme-build skill"),
        "{reason}"
    );
    assert!(world.rig.worker.rooms().is_empty());
    assert!(world.steps_of("feedback-machine").is_empty());

    let coordinator = world.rig.ledger.me();
    world.rig.view = StoreView::builder()
        .held(
            coordinator,
            MachineHeld {
                hub: Some(vec![foundry_proto::factory::HubSkill {
                    name: "acme-build".into(),
                    description: String::new(),
                    alias: None,
                }]),
                ..Default::default()
            },
        )
        .build();
    assert!(matches!(
        on_vims(&world, &host).unwrap(),
        FeedbackStep::Decided { .. }
    ));
    assert_eq!(
        world.steps_of("feedback-machine"),
        ["feedback-machine 1 vims"]
    );
}
