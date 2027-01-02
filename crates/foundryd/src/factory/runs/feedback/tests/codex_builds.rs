use super::*;
use crate::factory::runs::recorded_decision;
use crate::factory::worker::Call;
use foundry_proto::factory::{AccountStatus, AgentCan, Provider};

fn on_shared() -> SharedSettings {
    let mut shared = shared();
    first_codex_key(&mut shared);
    shared
}

fn go(world: &World) -> FeedbackStep {
    advance(
        &world.rig.ctx(),
        &world.run,
        &on_shared(),
        &mut slots(1),
        &mut Reserved::default(),
    )
    .unwrap()
}

fn machine(can: bool) -> FleetViewBuilder {
    fleet()
        .held(
            m1(),
            holds_codex(AgentCan {
                can,
                why: None,
                account_only: false,
            }),
        )
        .account(codex_key(m1(), AccountStatus::Ready))
}

fn asked_of(early: &[&str]) -> World {
    let world = World::after(early);
    world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
    world
}

fn workspace_ready(world: &mut World, fleet: FleetViewBuilder) {
    world.rig.view = fleet
        .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
            w.branch = BRANCH.into();
            w.setup = Some(setup_terminal());
        }))
        .terminal(terminal_record(TerminalState::Exited, Some(0)))
        .build();
}

fn started_with(world: &World) -> Vec<(String, String)> {
    world
        .rig
        .worker
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::StartSession { model, effort, .. } => Some((model, effort)),
            _ => None,
        })
        .collect()
}

fn last_launch(events: &[RunEvent]) -> (String, String) {
    let launched = events
        .iter()
        .rfind(|event| event.event == "session_launched")
        .unwrap();
    let text = |value: &serde_json::Value| value.as_str().unwrap().to_owned();
    assert_eq!(launched.data["model_options"][0]["id"], "effort");
    (
        text(&launched.data["model"]),
        text(&launched.data["model_options"][0]["value"]),
    )
}

#[test]
fn a_round_of_a_codex_run_starts_on_codex_after_settings_leave_it() {
    let mut world = asked_of(&[ON_CODEX]);
    assert_eq!(world.rig.settings.fleet.codex, None);
    world.rig.view = machine(true).build();
    assert!(matches!(go(&world), FeedbackStep::Decided { .. }));
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(go(&world), FeedbackStep::Preparing(Wait::Workspace));
    workspace_ready(&mut world, machine(true));
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(go(&world), FeedbackStep::Started { .. }));
    assert_eq!(
        started_with(&world),
        [("gpt-5.5-codex".to_owned(), "medium".to_owned())]
    );
    assert_eq!(world.rig.worker.started_providers(), [Provider::Codex]);
    let launched = last_launch(&world.events());
    assert_eq!(launched, ("gpt-5.5-codex".to_owned(), "medium".to_owned()));
}

mod a_chatgpt_plan_pays {
    use super::*;
    use foundry_proto::factory::{AccountKind, AccountRecord};

    fn on_a_plan(status: AccountStatus) -> FleetViewBuilder {
        fleet()
            .held(
                m1(),
                holds_codex(AgentCan {
                    can: true,
                    why: None,
                    account_only: false,
                }),
            )
            .account(AccountRecord {
                kind: AccountKind::Subscription,
                ..codex_key(m1(), status)
            })
    }

    #[test]
    fn a_round_starts_on_a_ready_plan() {
        let mut world = asked_of(&[ON_CODEX]);
        world.rig.view = on_a_plan(AccountStatus::Ready).build();
        assert!(matches!(go(&world), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(go(&world), FeedbackStep::Preparing(Wait::Workspace));
        workspace_ready(&mut world, on_a_plan(AccountStatus::Ready));
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(go(&world), FeedbackStep::Started { .. }));
        assert_eq!(world.rig.worker.started_providers(), [Provider::Codex]);
    }

    #[test]
    fn a_round_waits_on_a_failed_plan_and_names_it() {
        let mut world = asked_of(&[ON_CODEX]);
        world.rig.view = on_a_plan(AccountStatus::Failed).build();
        match go(&world) {
            FeedbackStep::Waiting { reason } => {
                assert!(reason.contains("main is Failed"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
        assert!(world.rig.worker.started_providers().is_empty());
    }
}

#[test]
fn a_round_of_a_codex_run_waits_when_no_machine_can_build_on_codex() {
    let mut world = asked_of(&[ON_CODEX]);
    world.rig.view = machine(false).build();
    match go(&world) {
        FeedbackStep::Waiting { reason } => assert!(
            reason.contains("mac has not reported that it can run a Codex build."),
            "{reason}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(world.rig.worker.started_providers().is_empty());
}

#[test]
fn a_round_of_a_claude_run_stays_on_claude_after_settings_turn_to_codex() {
    let mut world = asked_of(&[]);
    world.rig.settings.fleet.codex = Some(codex_choice());
    world.rig.view = machine(false).build();
    assert!(matches!(go(&world), FeedbackStep::Decided { .. }));
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(go(&world), FeedbackStep::Preparing(Wait::Workspace));
    workspace_ready(&mut world, machine(false));
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(go(&world), FeedbackStep::Started { .. }));
    assert_eq!(world.rig.worker.started_providers(), [Provider::Claude]);
    assert_eq!(
        started_with(&world)[0].1,
        world.rig.settings.fleet.effort.clone()
    );
}

#[test]
fn a_refused_round_on_codex_ends_with_the_workers_sentence_and_no_second_start() {
    let refusal = "No Codex account is on mac.";
    let mut world = asked_of(&[ON_CODEX]);
    world.rig.view = machine(true).build();
    go(&world);
    world.rig.worker.on_create(Ok(fresh()));
    go(&world);
    workspace_ready(&mut world, machine(true));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Failed(refusal.into())));
    assert!(matches!(go(&world), FeedbackStep::Stuck { .. }));
    assert_eq!(world.rig.worker.started_providers(), [Provider::Codex]);
    assert_eq!(world.labels(), ["factory:stuck"]);
    let stuck = world
        .events()
        .into_iter()
        .find(|event| event.event == "stuck")
        .unwrap();
    assert_eq!(stuck.data["reason"], refusal);
    let seen = world.rig.ctx().seen(&world.run).unwrap();
    let decision = recorded_decision(&world.run, &seen)
        .unwrap()
        .expect("a stuck-stop decision");
    assert_eq!(decision.code, StuckCode::FeedbackLaunchFailed);
    assert!(!world.comments().last().unwrap().contains(refusal));
}

fn resumed_once_then_asked() -> World {
    let rig = Rig::on_fake();
    let run = run_id(1);
    started(&rig, &run, "main");
    rig.step(&run, ON_CODEX);
    let again = WorkspaceId(uuid::Uuid::from_u128(0xa12));
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: None,
            branch: Some(BRANCH.into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    rig.step(&run, &format!("resume-machine 1 {}", m1()));
    rig.step(&run, "resume-requested 1 fac/8-1-r1");
    rig.step(&run, &format!("resume-workspace 1 {again}"));
    rig.step(&run, "resume-sending 1");
    rig.write(
        &run,
        Event::SessionLaunched {
            thread_id: SessionId(uuid::Uuid::from_u128(0x5e6)).to_string(),
            worktree: Some(again.to_string()),
            branch: Some(BRANCH.into()),
            model_instance: None,
            model: Some("gpt-5.5-codex".into()),
            model_options: None,
            resumed_from: Some(ResumedFrom {
                run: run.to_string(),
                branch: BRANCH.into(),
            }),
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        },
    );
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    passed_gate(&rig, &run);
    rig.moved(&run, State::Building, State::PrOpen);
    rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
    let world = World::of(rig, run);
    world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
    world
}

#[test]
fn a_round_after_a_resume_of_a_codex_run_starts_on_the_model_and_effort_the_run_started_with() {
    let mut world = resumed_once_then_asked();
    assert_eq!(world.rig.settings.fleet.codex, None);
    world.rig.view = machine(true).build();
    assert!(matches!(go(&world), FeedbackStep::Decided { .. }));
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(go(&world), FeedbackStep::Preparing(Wait::Workspace));
    workspace_ready(&mut world, machine(true));
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(go(&world), FeedbackStep::Started { .. }));
    assert_eq!(
        started_with(&world),
        [("gpt-5.5-codex".to_owned(), "medium".to_owned())]
    );
    assert_eq!(world.rig.worker.started_providers(), [Provider::Codex]);
}
