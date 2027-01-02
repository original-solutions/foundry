use super::*;
use crate::factory::worker::Lost;

const RED: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
const NAMES: &str = "macos-check (timed_out, https://github.com/o/r/actions/runs/7/job/9); \
                     web tests (failure, https://github.com/o/r/actions/runs/8/job/2)";

fn ask_by(world: &World, by: CauseStep) -> ConflictsAsk {
    let guard = world.rig.guard.as_ref();
    ask_to_fix_checks(&world.rig.ledger, guard, &world.run, by, RED, NAMES).unwrap()
}

fn ask(world: &World) -> ConflictsAsk {
    ask_by(world, CauseStep::Operator)
}

fn message(world: &World) -> String {
    let decisions = world.decisions();
    decisions.last().unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_request_starts_a_round_that_names_each_check_its_result_its_link_and_the_commit() {
    for by in [CauseStep::Operator, CauseStep::Pass] {
        let mut world = World::new();
        assert_eq!(ask_by(&world, by), ConflictsAsk::Recorded);
        assert_eq!(
            world.steps_of("queue-sent-back"),
            [format!("queue-sent-back {RED} checks {NAMES}")]
        );
        assert_eq!(world.round(), round_session());
        let told = message(&world);
        assert!(told.contains(NAMES), "{told}");
        assert!(told.contains(&format!("commit {RED}")), "{told}");
        assert!(!told.contains("merge queue tested"), "{told}");
        assert!(!told.contains("on top of"), "{told}");
        assert_eq!(world.starts().len(), 1);
    }
}

#[test]
fn a_second_request_while_the_first_is_pending_or_under_way_writes_nothing() {
    let mut world = World::new();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    let count = world.count();
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert_eq!(world.count(), count);
    world.round();
    let count = world.count();
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert_eq!(world.count(), count);
}

#[test]
fn a_request_replaces_a_conflict_round_that_waits_and_that_no_person_asked_for() {
    let world = World::new();
    let waits = ask_to_resolve_conflicts(
        &world.rig.ledger,
        world.rig.guard.as_ref(),
        &world.run,
        CauseStep::Pass,
    );
    assert_eq!(waits.unwrap(), ConflictsAsk::Recorded);
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert!(message(&world).contains(NAMES));
}

#[test]
fn a_request_cut_off_after_its_first_step_is_finished_by_the_next_one() {
    let world = World::new();
    world
        .rig
        .step(&world.run, &format!("queue-sent-back {RED} checks {NAMES}"));
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert_eq!(world.steps_of("queue-sent-back").len(), 1);
    assert_eq!(world.steps_of("resolve-conflicts-asked").len(), 1);
}

#[test]
fn a_request_for_a_run_not_waiting_or_with_its_lease_lost_writes_nothing() {
    let rig = Rig::on_fake();
    let run = run_id(1);
    started(&rig, &run, "main");
    let building = World::of(rig, run);
    let count = building.count();
    assert_eq!(ask(&building), ConflictsAsk::NotWaiting);
    assert_eq!(building.count(), count);

    let world = World::new();
    let count = world.count();
    let by = CauseStep::Operator;
    let error =
        ask_to_fix_checks(&world.rig.ledger, &Lost, &world.run, by, RED, NAMES).unwrap_err();
    assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
    assert_eq!(world.count(), count);
}

#[test]
fn only_rounds_no_person_asked_for_are_counted() {
    let world = World::new();
    for (n, by, counted) in [
        (1, CauseStep::Pass, 1),
        (2, CauseStep::Operator, 1),
        (3, CauseStep::Pass, 2),
    ] {
        assert_eq!(ask_by(&world, by), ConflictsAsk::Recorded);
        assert_eq!(checks_rounds_unasked(&world.events()), counted);
        world.rig.write(
            &world.run,
            Event::FeedbackRelaunching {
                n,
                branch: BRANCH.into(),
                items: vec![CONFLICTS_ITEM.into()],
                left: vec![],
                message: "earlier".into(),
            },
        );
        world.rig.moved(&world.run, State::PrOpen, State::Building);
        world.rig.write(
            &world.run,
            Event::SessionLaunched {
                thread_id: round_session().to_string(),
                worktree: Some(fresh().to_string()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
        world.rig.moved(&world.run, State::Building, State::PrOpen);
    }
}
