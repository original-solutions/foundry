use super::*;
use crate::factory::worker::{HostPlace, HostState};
use foundry_proto::factory::RunOnHost;

const REFUSED: &str = "the Vims profile does not hold the factory-build skill";
const QUOTA: &str = "QUOTA_EXCEEDED: the quota is spent";

fn on_vims() -> Rig {
    let mut rig = Rig::new();
    super::overflow::overflowing(&mut rig);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    rig
}

fn finishing_on_vims() -> Rig {
    let mut rig = Rig::new();
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    rig.project
        .finishing
        .insert(RunId::new(REPO, 9, 1).unwrap(), HostKind::Vims);
    rig
}

fn left_for_no_machine(report: &PassReport, issue: u64) -> bool {
    waiting_reason(report, issue).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED))
}

fn waits(why: &str) -> Option<HostState> {
    Some(HostState {
        waits: Some(why.into()),
        ..HostState::default()
    })
}

fn place(waits_on: Option<&str>) -> HostPlace {
    HostPlace {
        workspace: "fac/5-1".into(),
        waits_on: waits_on.map(str::to_owned),
        rested: false,
        slotless: false,
        excused: Vec::new(),
        power: None,
        workspaces: Vec::new(),
    }
}

fn live(rig: &Rig, issue: u64, state: State) -> RunId {
    let run = rig.run_in(issue, 1, state);
    if state == State::PrOpen {
        for step in ["build-session-ended", "build-archiving", "build-archived"] {
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged { step: step.into() },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }
    }
    rig.hub.issue(issue, &[state.label()]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    run
}

fn claim_writes(rig: &Rig) -> usize {
    rig.hub
        .writes()
        .iter()
        .filter(|w| w.contains("foundry:claim"))
        .count()
}

#[test]
fn a_condition_that_fails_rules_vims_out_and_leaves_the_issue_in_ready() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    rig.worker.inner.on_host_state(Some(HostState {
        refused: Some(REFUSED.into()),
        ..HostState::default()
    }));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(claim_writes(&rig), 0);
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(rig.status().idle, None);
    assert!(rig.book.waiting_pass(project_id()).is_some());
}

#[test]
fn a_step_that_waits_on_a_refusal_rules_vims_out_and_keeps_a_ready_issue_in_ready_with_no_comment()
{
    let mut rig = on_vims();
    rig.hub.ready(5);
    rig.worker.inner.on_host_state(waits(QUOTA));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(rig.book.waiting_pass(project_id()).is_some());
}

#[test]
fn a_claim_waits_when_the_host_has_no_room_for_its_machine() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    let no_room =
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";
    rig.worker.inner.on_room(Err(no_room.into()));
    let report = rig.pass();
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert!(rig.book.waiting_pass(project_id()).is_some());
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
}

#[test]
fn a_fleet_project_asks_its_worker_for_no_room() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.worker.inner.on_room(Err("no".into()));
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
}

#[test]
fn factory_idle_is_raised_with_vims_s_reason_on_the_third_pass_of_a_wait_and_not_the_second() {
    let mut rig = finishing_on_vims();
    rig.worker.inner.on_host_state(waits(QUOTA));
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    let idle = rig.status().idle.expect("idle on the third pass");
    assert!(idle.contains(QUOTA) && idle.contains("3 passes"), "{idle}");
    rig.worker.inner.on_host_state(None);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.worker.inner.on_host_state(waits(QUOTA));
    rig.pass();
    rig.pass();
    assert_eq!(rig.status().idle, None);
}

#[test]
fn the_pass_that_claims_on_vims_is_the_first_pass_of_the_wait_its_create_meets() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    rig.worker.inner.on_host_state_after_create(HostState {
        waits: Some(QUOTA.into()),
        ..HostState::default()
    });
    let report = rig.pass();
    let [run] = report.claimed.as_slice() else {
        panic!("one claim on Vims: {report:?}");
    };
    assert_eq!(rig.status().idle, None);
    rig.project.finishing.insert(run.clone(), HostKind::Vims);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    let idle = rig
        .status()
        .idle
        .expect("idle on the third pass of the wait");
    assert!(idle.contains(QUOTA) && idle.contains("3 passes"), "{idle}");
}

#[test]
fn three_passes_that_could_not_ask_vims_raise_idle_though_its_sign_in_answered() {
    let mut rig = finishing_on_vims();
    rig.worker.inner.on_host_state(Some(HostState {
        unasked: Some("Vims did not answer `templates show`".into()),
        ..HostState::default()
    }));
    rig.pass();
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    let idle = rig.status().idle.expect("idle on the third pass");
    assert!(
        idle.contains("Vims has not answered for 3 passes"),
        "{idle}"
    );
    rig.worker.inner.on_host_state(None);
    rig.pass();
    assert_eq!(rig.status().idle, None);
}

#[test]
fn a_run_seen_finished_is_told_to_the_worker_once() {
    let mut rig = on_vims();
    let run = rig.run_in(4, 1, State::Building);
    rig.ledger
        .write(
            &run,
            &Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.pass();
    rig.pass();
    assert_eq!(rig.worker.inner.ended_runs(), [run]);
}

#[test]
fn three_passes_on_which_vims_could_not_be_reached_raise_idle_and_two_do_not() {
    let mut rig = finishing_on_vims();
    rig.host_online = Some(false);
    rig.pass();
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    let idle = rig.status().idle.expect("idle on the third pass");
    assert!(
        idle.contains("Vims has not answered for 3 passes"),
        "{idle}"
    );
    rig.host_online = Some(true);
    rig.pass();
    assert_eq!(rig.status().idle, None);
}

#[test]
fn a_run_whose_create_was_refused_holds_no_slot_and_takes_one_to_send_it_again() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = live(&rig, 5, State::Triage);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&run, slotless);
    rig.pass();
    assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
    assert_eq!(rig.book.runs_free(1), 1);
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(!live.holds_slot, "{live:?}");
}

#[test]
fn a_slotless_run_is_not_granted_a_slot_when_none_is_free() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 0);
    let run = live(&rig, 5, State::Triage);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&run, slotless);
    rig.pass();
    assert!(rig.worker.inner.grants().is_empty());
}

#[test]
fn a_run_with_a_workspace_holds_its_slot_and_is_granted_nothing() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = live(&rig, 5, State::Building);
    rig.worker.inner.on_host_place(&run, place(None));
    rig.pass();
    assert!(rig.worker.inner.grants().is_empty());
    assert_eq!(rig.book.runs_free(1), 0);
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(live.holds_slot, "{live:?}");
}

#[test]
fn a_vims_gate_that_waits_for_room_leaves_the_gate_slot_to_a_fleet_project() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_gates = 1);
    let run = live(&rig, 5, State::Building);
    let sha = "1111111111111111111111111111111111111111";
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: format!("gate-requested 1 1 {sha} {sha} vims"),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.worker.inner.on_host_place(&run, place(None));
    rig.worker.inner.on_room(Err("no room".into()));
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(!live.holds_gate, "{live:?}");
    let fleet = rig.book.ticket(other_project());
    assert!(rig.book.begin(fleet, Held::default()));
    assert!(
        rig.book.take_gate(fleet, 1, None),
        "the fleet project's gate takes the one slot"
    );
}

fn a_vims_gate_requested(rig: &mut Rig) -> RunId {
    let run = super::following_a_building_run::building_with_report(rig);
    let sha = "1111111111111111111111111111111111111111";
    let cause = Cause::new(CauseStep::Start, "test");
    rig.ledger
        .write(
            &run,
            &Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
            &cause,
        )
        .unwrap();
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: format!("gate-requested 1 1 {sha} {sha} vims"),
            },
            &cause,
        )
        .unwrap();
    run
}

#[test]
fn a_vims_gate_that_waits_on_its_pause_past_the_time_limit_makes_the_run_stuck() {
    use crate::factory::messages::TIME_LIMIT;
    use crate::wall::system_ms;
    const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
    let mut rig = on_vims();
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    let run = a_vims_gate_requested(&mut rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
        "the build workspace's pause is under way".into(),
    )));
    let report = rig.pass();
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, said)| said)
        .collect();
    assert_eq!(said, [&format!("stuck: {TIME_LIMIT}")], "{:?}", report.runs);
}

#[test]
fn a_vims_gate_with_room_takes_the_gate_slot_when_it_is_made_or_waits_for_one() {
    use crate::factory::runs::gating::NO_GATE_SLOT;
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_gates = 1);
    a_vims_gate_requested(&mut rig);
    let report = rig.pass();
    assert_eq!(
        rig.creates().len(),
        1,
        "the gate is made: {:?}",
        report.runs
    );
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_gates = 1);
    let run_b = a_vims_gate_requested(&mut rig);
    let fleet = rig.book.ticket(other_project());
    assert!(rig.book.begin(
        fleet,
        Held {
            gates: 1,
            ..Held::default()
        }
    ));
    let report = rig.pass();
    assert!(rig.creates().is_empty(), "{:?}", report.runs);
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run_b)
        .map(|(_, said)| said)
        .collect();
    assert!(said.iter().any(|s| s.contains(NO_GATE_SLOT)), "{said:?}");
}

#[test]
fn room_goes_to_a_wake_then_a_gate_then_the_rest_in_the_order_of_a_pass() {
    let mut rig = on_vims();
    let building = live(&rig, 1, State::Building);
    let gating = live(&rig, 2, State::Building);
    rig.ledger
        .write(
            &gating,
            &Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let rested = live(&rig, 3, State::Building);
    let both = live(&rig, 4, State::Building);
    rig.ledger
        .write(
            &both,
            &Event::StepChanged {
                step: format!("gate-requested 1 1 {SHA} {SHA2} vims"),
            },
            &Cause::new(CauseStep::Gate, "test"),
        )
        .unwrap();
    for run in [&rested, &both] {
        let mut at_rest = place(None);
        at_rest.rested = true;
        rig.worker.inner.on_host_place(run, at_rest);
    }
    let report = rig.pass();
    let order: Vec<RunId> = report.runs.iter().map(|(run, _)| run.clone()).collect();
    assert_eq!(order, [rested, gating, both, building], "{:?}", report.runs);
}

#[test]
fn the_slot_taken_for_a_retry_that_stays_held_is_given_back_in_the_same_pass() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let first = live(&rig, 5, State::Triage);
    let second = live(&rig, 6, State::Triage);
    for run in [&first, &second] {
        let mut slotless = place(Some(QUOTA));
        slotless.slotless = true;
        rig.worker.inner.on_host_place(run, slotless);
    }
    rig.pass();
    assert_eq!(rig.worker.inner.grants(), [first.clone(), second.clone()]);
    assert_eq!(rig.worker.inner.revokes(), [first, second]);
}

#[test]
fn the_slot_of_a_retry_that_was_sent_stays_taken() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let first = live(&rig, 5, State::Triage);
    let second = live(&rig, 6, State::Triage);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&first, slotless.clone());
    rig.worker.inner.on_host_place(&second, slotless);
    rig.worker.inner.on_place_after_grant(&first, place(None));
    rig.pass();
    assert_eq!(rig.worker.inner.grants(), [first]);
}

#[test]
fn a_claim_whose_create_is_refused_stops_the_next_claim_of_the_pass() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    rig.hub.ready(6);
    rig.worker.inner.on_host_state_after_create(HostState {
        waits: Some(QUOTA.into()),
        ..HostState::default()
    });
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
    assert!(left_for_no_machine(&report, 6), "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_feedback_retry_gives_its_slot_to_a_claim_unless_it_was_sent() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = live(&rig, 5, State::PrOpen);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&run, slotless.clone());
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = live(&rig, 5, State::PrOpen);
    rig.worker.inner.on_host_place(&run, slotless);
    rig.worker.inner.on_place_after_grant(&run, place(None));
    rig.hub.ready(6);
    rig.pass();
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_feedback_round_whose_create_was_refused_is_granted_a_slot_to_send_it_again() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = live(&rig, 5, State::PrOpen);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&run, slotless);
    rig.pass();
    assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
    assert_eq!(
        rig.book.runs_free(1),
        1,
        "the unsent retry gave its slot back"
    );
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 0);
    let run = live(&rig, 5, State::PrOpen);
    let mut slotless = place(Some(QUOTA));
    slotless.slotless = true;
    rig.worker.inner.on_host_place(&run, slotless);
    rig.pass();
    assert!(rig.worker.inner.grants().is_empty());
}

#[test]
fn a_vims_run_shows_where_it_is_and_what_it_waits_on() {
    let mut rig = on_vims();
    let run = live(&rig, 5, State::Building);
    rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert_eq!(
        live.host,
        Some(RunOnHost {
            kind: HostKind::Vims,
            workspace: "fac/5-1".into(),
            unreachable: false,
            waits_on: Some(QUOTA.into()),
            power: None,
            workspaces: Vec::new(),
        })
    );
    rig.host_online = Some(false);
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(live.host.as_ref().is_some_and(|host| host.unreachable));
}

fn two_hours_in(rig: &mut Rig) -> RunId {
    use crate::wall::system_ms;
    const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    let run = super::following_a_building_run::building_with_report(rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    run
}

#[test]
fn a_wait_the_host_excuses_is_left_out_of_the_time_limit() {
    use crate::factory::messages::TIME_LIMIT;
    use crate::wall::system_ms;
    const HOUR_MS: u64 = 60 * 60 * 1000;
    let said = |report: &PassReport, run: &RunId| -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .collect()
    };
    let mut rig = on_vims();
    let run = two_hours_in(&mut rig);
    let mut waited = place(Some(QUOTA));
    let now = system_ms();
    waited.excused = vec![(now - HOUR_MS, now)];
    rig.worker.inner.on_host_place(&run, waited);
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let within = said(&report, &run);
    assert!(
        !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
        "{report:?}"
    );
    let runs = rig.status().runs;
    assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
    assert!(
        (59..=61).contains(&runs[0].minutes_used),
        "{}",
        runs[0].minutes_used
    );
    let mut rig = on_vims();
    let run = two_hours_in(&mut rig);
    rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
    let report = rig.pass();
    assert_eq!(
        said(&report, &run),
        [format!("stuck: {TIME_LIMIT}")],
        "{report:?}"
    );
}

#[test]
fn an_hour_excused_in_the_host_run_record_keeps_a_restarted_holder_s_run_under_the_time_limit() {
    use crate::factory::messages::TIME_LIMIT;
    use crate::factory::vims::worker::{Scope, VimsState, VimsWorker};
    use crate::wall::system_ms;
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostRun, HostRunBody, VimsOptions, VimsRun,
    };
    const HOUR_MS: u64 = 60 * 60 * 1000;
    let restarted = |rig: &Rig| {
        let store = rig.store.clone();
        *rig.worker.place_from.lock().unwrap() = Some(Box::new(move |run: &RunId| {
            let tracker = Hiding::new(Hub::new(), Arc::new(|text: &str| text.to_string()));
            let guard = AlwaysHeld(1);
            let scope = Scope {
                me: me(),
                repo: REPO.into(),
                project: project_id(),
                login: "tomkaczocha".into(),
                options: VimsOptions {
                    template: "widgets".into(),
                    gate_template: String::new(),
                },
                hide: Arc::new(|text: &str| text.to_string()),
            };
            let state: Arc<VimsState> = Arc::default();
            let worker = VimsWorker::read(None, state, &store, &guard, &tracker, scope).unwrap();
            HostWorker::host_place(&worker, run)
        }));
    };
    let said = |report: &PassReport, run: &RunId| -> Vec<String> {
        report
            .runs
            .iter()
            .filter(|(r, _)| r == run)
            .map(|(_, said)| said.clone())
            .collect()
    };
    let mut rig = on_vims();
    let run = two_hours_in(&mut rig);
    let now = system_ms();
    {
        let mut store = rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version,
            body: FactoryBody::HostRun(HostRun {
                run: run.clone(),
                generation: 1,
                body: HostRunBody::Vims(VimsRun {
                    workspaces: Vec::new(),
                    excused: vec![(now - HOUR_MS, now)],
                    turn_mode: Default::default(),
                    placed_by: None,
                }),
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }
    restarted(&rig);
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let within = said(&report, &run);
    assert!(
        !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
        "{report:?}"
    );
    let runs = rig.status().runs;
    assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
    assert!(
        (59..=61).contains(&runs[0].minutes_used),
        "{}",
        runs[0].minutes_used
    );
    let mut rig = on_vims();
    let run = two_hours_in(&mut rig);
    restarted(&rig);
    let report = rig.pass();
    assert_eq!(
        said(&report, &run),
        [format!("stuck: {TIME_LIMIT}")],
        "{report:?}"
    );
}

#[test]
fn a_triage_run_whose_vims_create_cannot_go_ahead_shows_why_on_its_host() {
    use crate::factory::vims::worker::{Scope, VimsState, VimsWorker};
    use crate::factory::vims::{FakeVims, Reply, Vims};
    use crate::factory::worker::{CreateWorkspace, Target};
    use crate::workspaces::{Checkout, FactoryTag, Setup};
    use foundry_proto::factory::VimsOptions;
    const WHY: &str = "looking up the create of the build workspace: \
             Vims refused it: INVALID_ARGUMENT: idempotencyKey is invalid";
    let mut rig = on_vims();
    let run = live(&rig, 5, State::Triage);
    let state: Arc<VimsState> = Arc::default();
    let worker_on = {
        let store = rig.store.clone();
        let state = state.clone();
        move |vims: Option<Arc<dyn Vims>>, run: &RunId| {
            let tracker = Hiding::new(Hub::new(), Arc::new(|text: &str| text.to_string()));
            let guard = AlwaysHeld(1);
            let scope = Scope {
                me: me(),
                repo: REPO.into(),
                project: project_id(),
                login: LOGIN.into(),
                options: VimsOptions {
                    template: "widgets".into(),
                    gate_template: String::new(),
                },
                hide: Arc::new(|text: &str| text.to_string()),
            };
            let calls = vims.is_some();
            let worker =
                VimsWorker::read(vims, state.clone(), &store, &guard, &tracker, scope).unwrap();
            let request = CreateWorkspace {
                project: project_id(),
                name: "fac/5-1".into(),
                checkout: Checkout::NewBranch {
                    base: "main".into(),
                    branch: Some("fac/5-1".into()),
                },
                setup: Setup::Own,
                tag: FactoryTag {
                    project: project_id(),
                    run: run.to_string(),
                },
                turn_mode: Default::default(),
                login: None,
            };
            let created = calls.then(|| worker.create(Target::Host(HostKind::Vims), request));
            (created, HostWorker::host_place(&worker, run))
        }
    };
    let fake = Arc::new(FakeVims::new());
    fake.on(
        "operation list",
        Reply::refused("INVALID_ARGUMENT", "idempotencyKey is invalid"),
    );
    let (created, _) = worker_on(Some(fake), &run);
    assert!(created.is_some_and(|c| c.is_err()));
    *rig.worker.place_from.lock().unwrap() =
        Some(Box::new(move |run: &RunId| worker_on(None, run).1));
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    let host = live.host.as_ref().expect("a place on the host");
    assert_eq!(host.waits_on.as_deref(), Some(WHY));
}

#[test]
fn a_fleet_run_has_no_place_on_a_host() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Building);
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert_eq!(live.host, None);
}
