use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::runs::progress::Seen;
use crate::wall::system_ms;

#[test]
fn minutes_used_adds_the_stretch_under_way_to_the_worked_time() {
    const MINUTE: u64 = 60_000;
    let seen = Seen {
        worked_ms: 10 * MINUTE,
        working_since: Some(1_000),
        ..Seen::default()
    };
    let now = 1_000 + 120 * MINUTE;
    assert_eq!(minutes_used(&seen, now, &[]), 130);
    let idle = Seen {
        worked_ms: 10 * MINUTE,
        ..Seen::default()
    };
    assert_eq!(minutes_used(&idle, now, &[]), 10);
    let two_hours = Seen {
        working_since: Some(5_000),
        ..Seen::default()
    };
    assert_eq!(minutes_used(&two_hours, 5_000 + 120 * MINUTE, &[]), 120);
    assert_eq!(
        minutes_used(&two_hours, 1_000, &[]),
        0,
        "a clock behind counts 0"
    );
}

#[test]
fn a_run_building_for_an_hour_with_no_event_since_shows_about_an_hour() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:building"]);
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
    building_with_report(&mut rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.status().runs;
    assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
    assert!(
        (59..=61).contains(&runs[0].minutes_used),
        "{}",
        runs[0].minutes_used
    );
}

mod server_error_retry {
    use super::*;

    #[test]
    fn a_wait_for_a_server_error_retry_is_left_out_of_the_minutes_used() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
        let run = building_with_report(&mut rig);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - 30 * 60 * 1000));
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: "server-error-retry 7 of 12 turn 1".into(),
                },
                &Cause::new(CauseStep::Advance, "test"),
            )
            .unwrap();
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
        assert!(
            (29..=31).contains(&runs[0].minutes_used),
            "{}",
            runs[0].minutes_used
        );
    }
}

mod sandbox_wait {
    use super::*;

    #[test]
    fn a_wait_for_the_sandbox_is_left_out_of_the_minutes_used() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
        let run = building_with_report(&mut rig);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - 10 * 60 * 1000));
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: "sandbox-waiting".into(),
                },
                &Cause::new(CauseStep::Advance, "test"),
            )
            .unwrap();
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
        assert!(
            (49..=51).contains(&runs[0].minutes_used),
            "{}",
            runs[0].minutes_used
        );
    }
}

#[test]
fn a_review_send_back_spends_no_gate_retry_in_the_live_run() {
    for (kind, used) in [("review", 0), ("command", 1)] {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = building_with_report(&mut rig);
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::StepChanged {
                step: format!("gate-failing 1 {kind}"),
            },
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let runs = rig.status().runs;
        let live = runs.iter().find(|r| r.run == run).expect("the run is live");
        assert_eq!(live.gate_retries_used, used, "{kind}");
        assert_eq!(live.gate_attempt, Some(2), "{kind}");
    }
}

#[test]
fn the_runs_that_hold_a_slot_are_as_many_as_the_book_was_given() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 5);
    rig.hub.issue(3, &["factory:building"]);
    rig.run_in(3, 1, State::Building);
    building_with_report(&mut rig);
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.status().runs;
    let slots = runs.iter().filter(|r| r.holds_slot).count();
    let gates = runs.iter().filter(|r| r.holds_gate).count();
    let held = rig
        .book
        .lock()
        .held
        .get(&project_id())
        .map(|h| (h.runs, h.gates))
        .expect("the book holds the project");
    assert_eq!(slots, 2, "{runs:?}");
    assert_eq!(slots as u32, held.0, "{runs:?}");
    assert_eq!(gates as u32, held.1, "{runs:?}");
}

#[test]
fn a_run_whose_gate_is_running_holds_a_gate_and_no_run_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 5);
    rig.hub.issue(3, &["factory:building"]);
    rig.run_in(3, 1, State::Building);
    let run = super::a_reported_pull_request_cut_off_at_work::gated(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.status().runs;
    let gated = runs.iter().find(|r| r.run == run).expect("the gated run");
    assert!(gated.holds_gate && !gated.holds_slot, "{gated:?}");
    let plain = runs.iter().find(|r| r.run != run).expect("the plain run");
    assert!(plain.holds_slot && !plain.holds_gate, "{plain:?}");
    let held = rig
        .book
        .lock()
        .held
        .get(&project_id())
        .map(|h| (h.runs, h.gates))
        .unwrap();
    assert_eq!(held, (1, 1));
}

#[test]
fn a_live_run_in_pr_open_is_listed_and_holds_nothing() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 5);
    rig.hub.issue(3, &["factory:pr-open"]);
    let open = rig.run_in(3, 1, State::PrOpen);
    rig.hub.issue(5, &["factory:building"]);
    building_with_report(&mut rig);
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.status().runs;
    let listed = runs
        .iter()
        .find(|r| r.run == open)
        .expect("the pr-open run");
    assert_eq!(listed.step, "pr-open", "{listed:?}");
    assert!(!listed.holds_slot && !listed.holds_gate, "{listed:?}");
    let building = runs
        .iter()
        .find(|r| r.run != open)
        .expect("the building run");
    assert!(building.holds_slot, "{building:?}");
    let held = rig.book.lock().held.get(&project_id()).map(|h| h.runs);
    assert_eq!(held, Some(1), "{runs:?}");
}
