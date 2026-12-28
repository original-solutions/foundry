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
        .held(m1(), holds_codex(AgentCan { can, why: None }))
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
    let refusal = "Codex factory work needs an OpenAI API key or an endpoint on mac.";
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
