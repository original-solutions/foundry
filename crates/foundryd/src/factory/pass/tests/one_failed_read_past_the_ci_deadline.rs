use super::following_a_building_run::building_with_report;
use super::*;

const PULL: &str = "pr view";
const SEARCH: &str = "search(type: ISSUE";
const BASE_TIP: &str = "/git/ref/heads/main";
const ALWAYS: usize = 1_000;

fn waiting_past_the_deadline() -> (Rig, RunId) {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.hub.lock().config =
        format!("{CONFIG}  review_gate: true\n  gate_in_ci: true\n  required_checks: [test]\n");
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    rig.hub.edit(5, |issue| {
        issue.body = "Do it.\n\n## Acceptance criteria\n\n- [ ] It works.\n".into()
    });
    let gate = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
    let gate_session = SessionId(uuid::Uuid::from_u128(0x6e1));
    let opened = Event::PrOpened {
        pr: 12,
        url: format!("https://github.com/{REPO}/pull/12"),
    };
    let steps = [
        "turn-read 1".to_owned(),
        format!("ci-waiting 1 {SHA} 1 0 main"),
        format!(
            "gate-session-requested 1 1 {SHA} main {} [\"It works.\"]",
            me()
        ),
        format!("gate-created 1 {gate}"),
        format!("gate-session-started 1 {gate_session}"),
    ];
    let cause = Cause::new(CauseStep::Start, "test");
    for event in std::iter::once(opened).chain(steps.map(|step| Event::StepChanged { step })) {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let held = MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        sandbox: Some(true),
        ..Default::default()
    };
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), held.clone())
        .held(me(), held)
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .workspace(workspace_record(me(), gate, "fac/5-1-g1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Idle).at(2))
        .session(session_record(
            me(),
            gate_session,
            gate,
            SessionState::Working,
        ))
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .build();
    rig.clock.advance(Duration::from_secs(40 * 60));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(pull_reads(&rig) > 0);
    assert!(!ended(&rig, &run));
    (rig, run)
}

fn pull_reads(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|call| call.join(" ").contains(PULL))
        .count()
}

fn ended(rig: &Rig, run: &RunId) -> bool {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .any(|event| ["stuck", "finished"].contains(&event.event.as_str()))
}

fn minute(rig: &mut Rig) -> PassReport {
    rig.clock.advance(Duration::from_secs(60));
    rig.pass()
}

fn reads_the_pull_request_and_fails(rig: &mut Rig) {
    let read = pull_reads(rig);
    rig.hub.fail(PULL, 1);
    let report = minute(rig);
    assert!(report.failed.is_some(), "{report:?}");
    assert_eq!(pull_reads(rig), read + 1);
}

#[track_caller]
fn two_lone_failures_leave_the_run_waiting(early: impl Fn(&mut Rig)) {
    let (mut rig, run) = waiting_past_the_deadline();
    reads_the_pull_request_and_fails(&mut rig);
    assert!(!ended(&rig, &run));
    let read = pull_reads(&rig);
    for _ in 0..6 {
        early(&mut rig);
    }
    assert_eq!(pull_reads(&rig), read);
    reads_the_pull_request_and_fails(&mut rig);
    assert!(!ended(&rig, &run));
    let report = minute(&mut rig);
    assert_eq!(report.failed, None, "{report:?}");
    assert!(!ended(&rig, &run));
}

fn ends_at(rig: &mut Rig, needle: &str) {
    rig.hub.fail(needle, 1);
    let report = minute(rig);
    assert!(report.failed.is_some(), "{report:?}");
}

#[test]
fn passes_that_end_at_the_issue_search_start_the_5_minutes_again() {
    two_lone_failures_leave_the_run_waiting(|rig| ends_at(rig, SEARCH));
}

#[test]
fn passes_that_end_at_the_config_read_start_the_5_minutes_again() {
    two_lone_failures_leave_the_run_waiting(|rig| ends_at(rig, BASE_TIP));
}

#[test]
fn passes_without_the_lease_start_the_5_minutes_again() {
    two_lone_failures_leave_the_run_waiting(|rig| {
        let held = std::mem::replace(&mut rig.guard, Box::new(Lost));
        minute(rig);
        rig.guard = held;
    });
}

#[test]
fn passes_that_could_not_begin_start_the_5_minutes_again() {
    two_lone_failures_leave_the_run_waiting(|rig| {
        rig.clock.advance(Duration::from_secs(60));
        rig.with_world(|world, memo| fail(world, memo, "no store".into()));
    });
}

#[test]
fn a_read_that_fails_on_every_pass_for_5_minutes_ends_the_run_naming_it() {
    let (mut rig, run) = waiting_past_the_deadline();
    rig.hub.fail(PULL, ALWAYS);
    for _ in 0..5 {
        let report = minute(&mut rig);
        assert!(report.failed.is_some(), "{report:?}");
        assert!(!ended(&rig, &run));
    }
    minute(&mut rig);
    let events = rig.ledger.read(&run).unwrap();
    let stuck = events
        .iter()
        .find(|event| event.event == "stuck")
        .unwrap_or_else(|| panic!("{events:?}"));
    let said = format!("{stuck:?}");
    assert!(said.contains("checks-timed-out"), "{said}");
    assert!(
        said.contains("the pull request could not be read within 30 minutes"),
        "{said}"
    );
}
