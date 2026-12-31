use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::messages::TIME_LIMIT;
use crate::wall::system_ms;

const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;

fn write(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn requested_two_hours_ago(rig: &mut Rig, target: &str) -> RunId {
    two_hours_ago(rig, target, false)
}

fn two_hours_ago(rig: &mut Rig, target: &str, queued_again: bool) -> RunId {
    let ms = system_ms() - TWO_HOURS_MS;
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || ms));
    let run = building_with_report(rig);
    write(
        rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    for step in [
        format!("gate-queued 1 gate {ms}"),
        format!("gate-requested 1 1 {SHA} {SHA} {target}"),
    ] {
        write(rig, &run, Event::StepChanged { step });
    }
    if queued_again {
        let step = format!("gate-queued 1 gate {ms}");
        write(rig, &run, Event::StepChanged { step });
    }
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    run
}

fn goes_stuck_for_the_time_limit(rig: &mut Rig, run: &RunId) {
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = report.runs.iter().find(|(id, _)| id == run);
    assert_eq!(
        said.map(|(_, said)| said.clone()),
        Some(format!("stuck: {TIME_LIMIT}")),
        "{report:?}"
    );
    let events = rig.ledger.read(run).unwrap();
    assert_eq!(events.last().unwrap().event, "finished");
}

#[test]
fn a_fleet_gate_that_never_reaches_its_checkout_goes_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    let run = requested_two_hours_ago(&mut rig, &builder_machine().to_string());
    goes_stuck_for_the_time_limit(&mut rig, &run);
}

#[test]
fn a_host_gate_that_is_never_made_goes_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    let run = requested_two_hours_ago(&mut rig, "vims");
    rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
        "the build workspace's pause is under way".into(),
    )));
    goes_stuck_for_the_time_limit(&mut rig, &run);
}

fn host_rig() -> Rig {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig
}

fn within_the_limit(rig: &mut Rig, run: &RunId) {
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = report.runs.iter().find(|(id, _)| id == run);
    assert!(
        said.is_some_and(|(_, said)| said.contains("Waiting")),
        "{report:?}"
    );
    let events = rig.ledger.read(run).unwrap();
    assert!(events.iter().all(|event| event.event != "finished"));
}

fn within_the_limit_two_hours_ago(rig: &mut Rig, run: &RunId) {
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    within_the_limit(rig, run);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
}

#[test]
fn a_host_gate_whose_slot_came_free_goes_stuck_while_its_host_keeps_it_waiting() {
    let pausing = |rig: &Rig| {
        rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
            "the build workspace's pause is under way".into(),
        )));
    };
    let no_room = |rig: &Rig| {
        for _ in 0..4 {
            rig.worker.inner.on_room(Err("no room".into()));
        }
    };
    let waits: [&dyn Fn(&Rig); 2] = [&pausing, &no_room];
    for wait in waits {
        let mut rig = host_rig();
        let run = two_hours_ago(&mut rig, "vims", true);
        wait(&rig);
        within_the_limit_two_hours_ago(&mut rig, &run);
        goes_stuck_for_the_time_limit(&mut rig, &run);
    }
}

#[test]
fn a_host_gate_that_no_gate_slot_is_free_for_is_not_stuck() {
    let mut rig = host_rig();
    rig.fleet_settings(|f| f.max_gates = 0);
    let run = two_hours_ago(&mut rig, "vims", true);
    within_the_limit_two_hours_ago(&mut rig, &run);
    within_the_limit(&mut rig, &run);
}
