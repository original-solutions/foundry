use super::following_a_building_run::building_with_report_on;
use super::*;

fn two_projects() -> (Rig, Rig) {
    let mut x = Rig::new();
    x.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    let mut y = Rig::new();
    y.project.id = other_project();
    y.shared = x.shared.clone();
    y.book = x.book.clone();
    (x, y)
}

fn reported_view(load: f64) -> StoreView {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1).with(|s| s.load_per_core = load))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Idle).at(2))
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .build()
}

fn said(report: &PassReport, run: &RunId) -> String {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, s)| s.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn waiting_gate(x: &mut Rig) -> RunId {
    let run = building_with_report_on(
        x,
        sample(builder_machine(), 1).with(|s| s.load_per_core = 5.0),
    );
    x.finishes_with_pull_12();
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said(&report, &run);
    assert!(said.contains("gate: Waiting"), "{said}");
    assert!(
        said.contains("waiting for room, 1 of 1 in the gate queue"),
        "{said}"
    );
    run
}

fn queued_steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .filter(|e| e.event == "step_changed")
        .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
        .filter(|step| step.starts_with("gate-queued "))
        .collect()
}

fn reviewing_fleet() -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                review: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
        .build()
}

fn gate_session_placed_on_the_builder(x: &mut Rig, name: &str) -> RunId {
    let run = building_with_report_on(x, sample(builder_machine(), 0));
    let write = |step: String| {
        x.ledger
            .write(
                &run,
                &Event::StepChanged { step },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    };
    write(format!(
        "gate-session-requested 1 1 {SHA} {SHA2} {}",
        builder_machine()
    ));
    let ticket = x.book.ticket(project_id());
    let placed = super::book::Queueing {
        book: &x.book,
        ticket,
        pass: 1,
    };
    let on = crate::factory::placing::GateRoom::place(
        &placed,
        &reviewing_fleet(),
        &x.shared,
        LOGIN.into(),
        crate::factory::placing::Need::GateSession,
        &run,
        name,
    );
    assert_eq!(on, Ok(builder_machine()));
    run
}

fn builder_taken_by_a_gate_session(name_of: impl Fn(&RunId) -> String) -> Vec<u64> {
    let (mut x, mut y) = two_projects();
    x.shared.limits.insert(builder_machine(), limits(1));
    y.shared = x.shared.clone();
    let run = RunId::new(REPO, 5, 1).unwrap();
    gate_session_placed_on_the_builder(&mut x, &name_of(&run));
    x.pass();
    y.view = reviewing_fleet();
    y.hub.ready(7);
    y.pass();
    y.claimed_issues()
}

#[test]
fn a_ci_gate_session_holds_its_machine_s_last_session_from_another_project_s_claim() {
    assert_eq!(
        builder_taken_by_a_gate_session(|run| crate::factory::gate::name(run, 1)),
        Vec::<u64>::new()
    );
}

#[test]
fn the_control_a_hold_under_another_name_is_dropped_and_the_claim_goes_through() {
    assert_eq!(
        builder_taken_by_a_gate_session(|_| "fac/other".into()),
        vec![7]
    );
}

#[test]
fn a_waiting_gate_is_placed_on_the_freed_machine_before_another_project_s_claim() {
    let (mut x, mut y) = two_projects();
    let run = waiting_gate(&mut x);
    y.view = fleet();
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    assert_eq!(
        waiting_reason(&theirs, 7).as_deref(),
        Some("waiting behind 1 gate(s)"),
        "{theirs:?}"
    );
    x.view = reported_view(0.1);
    x.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x6a7))));
    let ours = x.pass();
    assert!(
        gating::gate_running(&x.ledger.read(&run).unwrap()),
        "{ours:?}"
    );
    assert!(x.book.queued().is_empty(), "{:?}", x.book.queued());
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_waiting_gate_records_its_place_once_per_attempt() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    let again = x.pass();
    assert!(
        said(&again, &run).contains("1 of 1 in the gate queue"),
        "{again:?}"
    );
    let steps = queued_steps(&x, &run);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert!(steps[0].starts_with("gate-queued 1 gate "), "{steps:?}");
}

#[test]
fn after_a_restart_the_queue_comes_back_in_order_from_the_steps() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    let before = x.book.queued();
    let restarted = Book::default();
    seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
    assert_eq!(restarted.queued(), before);
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].0, run);
    let ms: u64 = queued_steps(&x, &run)[0]
        .rsplit(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(before[0].1, ms);
}

#[test]
fn a_stopped_run_leaves_the_queue() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    assert_eq!(x.book.queued().len(), 1);
    x.ledger
        .write(
            &run,
            &Event::StopRequested {
                by: "operator".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let report = x.pass();
    assert!(x.book.queued().is_empty(), "{report:?}");
}

#[test]
fn a_gate_placed_or_moved_leaves_the_queue_until_its_next_attempt_waits() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    let write = |step: String| {
        x.ledger
            .write(
                &run,
                &Event::StepChanged { step },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    };
    write(format!(
        "gate-requested 1 1 {SHA} {SHA2} {}",
        builder_machine()
    ));
    assert_eq!(gating::queued(&x.ledger.read(&run).unwrap()), None);
    write("gate-queued 2 review 500".into());
    assert_eq!(
        gating::queued(&x.ledger.read(&run).unwrap()),
        Some((2, crate::factory::ledger::steps::QueuedKind::Review, 500))
    );
    write(format!("gate-head-moved 2 {SHA2}"));
    assert_eq!(gating::queued(&x.ledger.read(&run).unwrap()), None);
    let restarted = Book::default();
    seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
    assert!(restarted.queued().is_empty(), "{:?}", restarted.queued());
}

#[test]
fn a_run_that_is_stuck_is_not_seeded_into_the_queue_after_a_restart() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    x.ledger
        .write(
            &run,
            &Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    assert!(gating::queued(&x.ledger.read(&run).unwrap()).is_some());
    let restarted = Book::default();
    seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
    assert!(restarted.queued().is_empty(), "{:?}", restarted.queued());
}

#[test]
fn a_gate_that_waits_again_in_its_attempt_records_a_new_step_and_goes_to_the_back() {
    let (mut x, _) = two_projects();
    let run = waiting_gate(&mut x);
    let write = |step: String| {
        x.ledger
            .write(
                &run,
                &Event::StepChanged { step },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    };
    write(format!(
        "gate-requested 1 1 {SHA} {SHA2} {}",
        builder_machine()
    ));
    write("gate-could-not-run 1 1 1 1 the create was refused".into());
    x.book.leave(x.book.ticket(project_id()), &run);
    let mut said_waiting = false;
    for _ in 0..6 {
        let report = x.pass();
        said_waiting = said(&report, &run).contains("gate: Waiting");
        if said_waiting {
            break;
        }
    }
    assert!(said_waiting);
    let steps = queued_steps(&x, &run);
    assert_eq!(steps.len(), 2, "{steps:?}");
    let ms = |step: &String| step.rsplit(' ').next().unwrap().parse::<u64>().unwrap();
    assert!(ms(&steps[1]) >= ms(&steps[0]), "{steps:?}");
    assert!(steps[1].starts_with("gate-queued 1 gate "), "{steps:?}");
}

#[test]
fn a_second_gate_behind_the_first_says_its_place_in_the_gate_queue() {
    let (mut x, mut y) = two_projects();
    let first = waiting_gate(&mut x);
    let run = building_with_report_on(
        &mut y,
        sample(builder_machine(), 1).with(|s| s.load_per_core = 5.0),
    );
    y.finishes_with_pull_12();
    let theirs = y.pass();
    let said_theirs = said(&theirs, &run);
    assert!(
        said_theirs.contains("waiting for room, 2 of 2 in the gate queue"),
        "{said_theirs} {theirs:?}"
    );
    let ours = x.pass();
    let said_ours = said(&ours, &first);
    assert!(
        said_ours.contains("waiting for room, 1 of 2 in the gate queue"),
        "{said_ours}"
    );
}
