use std::time::Duration;

use super::a_reported_pull_request_cut_off_at_work::gated;
use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::messages::TIME_LIMIT;
use crate::factory::runs::progress::UNREACHABLE_FOR;
use crate::wall::system_ms;

const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;

struct Acted {
    said: String,
    written: Vec<String>,
}

fn acted(rig: &mut Rig, run: &RunId) -> Acted {
    let before = rig.ledger.read(run).unwrap().len();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = report
        .runs
        .iter()
        .find(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"));
    let written = rig.ledger.read(run).unwrap()[before..]
        .iter()
        .map(|event| match event.data["step"].as_str() {
            Some(step) => format!(
                "{} {}",
                event.event,
                step.split_whitespace().next().unwrap_or_default()
            ),
            None => event.event.clone(),
        })
        .collect();
    Acted { said, written }
}

fn write(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn step(rig: &Rig, run: &RunId, text: &str) {
    write(rig, run, Event::StepChanged { step: text.into() });
}

fn launched(rig: &Rig, run: &RunId) {
    write(
        rig,
        run,
        Event::SessionLaunched {
            thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
            worktree: None,
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        },
    );
}

fn live(rig: &Rig, issue: u64, state: State) -> RunId {
    let run = rig.run_in(issue, 1, state);
    rig.hub.issue(issue, &[state.label()]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    run
}

fn two_hours_ago(rig: &mut Rig, make: impl FnOnce(&mut Rig) -> RunId) -> RunId {
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    let run = make(rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    run
}

fn cut_off(rig: &mut Rig, span: Duration) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.view = StoreView::builder()
        .online(me())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .workspace(workspace_record(
            builder_machine(),
            WorkspaceId(uuid::Uuid::from_u128(0x6a7)),
            "fac/5-1-g1",
        ))
        .session(
            session_record(
                builder_machine(),
                session,
                workspace,
                SessionState::Unreachable,
            )
            .at(3),
        )
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts: 2,
            question: false,
        })
        .unreachable(builder_machine(), span)
        .build();
}

fn reported(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    rig.finishes_with_pull_12();
    run
}

fn stop_asked_for(rig: &Rig, run: &RunId) {
    write(
        rig,
        run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
}

fn acts(rig: &mut Rig, run: &RunId, said: &str, written: &[&str]) {
    let acted = acted(rig, run);
    assert!(
        acted.said.starts_with(said),
        "said {:?}, not {said:?}",
        acted.said
    );
    assert_eq!(acted.written, written, "said {:?}", acted.said);
}

fn gate_requested_at_a_host(rig: &mut Rig) -> RunId {
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    let run = building_with_report(rig);
    let sha = "1111111111111111111111111111111111111111";
    write(
        rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    step(rig, &run, &format!("gate-requested 1 1 {sha} {sha} vims"));
    run
}

pub(super) fn interrupted_with_its_resume_owed(rig: &mut Rig, pr_reported: bool) -> RunId {
    let run = if pr_reported {
        gated(rig)
    } else {
        building_with_report(rig)
    };
    cut_off(rig, UNREACHABLE_FOR);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    rig.view = fleet();
    run
}

fn a_gate_made_on_the_builder(rig: &Rig, run: &RunId) {
    write(
        rig,
        run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    step(
        rig,
        run,
        &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
    );
    step(
        rig,
        run,
        &format!(
            "gate-created 1 {}",
            WorkspaceId(uuid::Uuid::from_u128(0x6a7))
        ),
    );
    write(
        rig,
        run,
        Event::GateCheckout {
            attempt: 1,
            dir: "fac/5-1-g1".into(),
            sha: SHA.into(),
            base_sha: SHA.into(),
        },
    );
}

const STUCK_PATH: [&str; 6] = [
    "step_changed stuck-stop",
    "step_changed resume-by-comment",
    "step_changed stuck-commenting",
    "stuck",
    "state_changed",
    "finished",
];

#[test]
fn a_gate_in_flight_the_resume_step_does_not_take_is_the_gate_s() {
    let mut rig = Rig::new();
    let run = gated(&mut rig);
    acts(&mut rig, &run, "gate: ", &["step_changed gate-unseen"]);
}

#[test]
fn a_gate_in_flight_whose_session_s_machine_is_cut_off_for_15_minutes_is_the_resume_s() {
    let mut rig = Rig::new();
    let run = gated(&mut rig);
    cut_off(&mut rig, UNREACHABLE_FOR);
    acts(
        &mut rig,
        &run,
        "resume: ",
        &[
            "step_changed gate-could-not-run",
            "session_interrupted",
            "step_changed resume-archiving",
            "step_changed resume-archive-asked",
        ],
    );
}

#[test]
fn a_gate_at_a_host_not_yet_made_past_the_time_limit_is_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_requested_at_a_host);
    rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
        "the build workspace's pause is under way".into(),
    )));
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
}

fn gate_session_open(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    let sha = "1111111111111111111111111111111111111111";
    write(
        rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    step(rig, &run, &format!("ci-waiting 1 {sha} 1 0 main"));
    step(
        rig,
        &run,
        &format!("gate-session-requested 1 1 {sha} {sha} {}", me()),
    );
    step(
        rig,
        &run,
        &format!(
            "gate-created 1 {}",
            WorkspaceId(uuid::Uuid::from_u128(0x6a7)).0
        ),
    );
    step(
        rig,
        &run,
        &format!(
            "gate-session-started 1 {}",
            SessionId(uuid::Uuid::from_u128(0x6e1))
        ),
    );
    gate_session_shown(rig, Some(SessionState::Working));
    run
}

fn gate_session_shown(rig: &mut Rig, state: Option<SessionState>) {
    gate_session_shown_by(rig, state, vec![]);
}

fn gate_session_shown_by(rig: &mut Rig, state: Option<SessionState>, unheard: Vec<ProjectId>) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let gate = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), builder_held())
        .held(
            me(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                unheard,
                ..Default::default()
            },
        )
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .workspace(workspace_record(me(), gate, "fac/5-1-g1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Idle).at(2));
    if let Some(state) = state {
        view = view.session(session_record(
            me(),
            SessionId(uuid::Uuid::from_u128(0x6e1)),
            gate,
            state,
        ));
    }
    rig.view = view
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .build();
}

fn gate_session_ends(rig: &Rig) -> usize {
    rig.worker
        .inner
        .calls()
        .iter()
        .filter(|call| {
            **call
                == Call::EndSessions {
                    workspace: WorkspaceId(uuid::Uuid::from_u128(0x6a7)),
                }
        })
        .count()
}

#[test]
fn a_gate_session_open_past_the_time_limit_is_stuck_for_the_time_limit_and_keeps_its_workspace() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_session_open);
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    let archived: Vec<_> = rig
        .worker
        .inner
        .calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Archive { .. }))
        .collect();
    assert!(
            archived
                .iter()
                .all(|call| !matches!(call, Call::Archive { workspace } if *workspace == WorkspaceId(uuid::Uuid::from_u128(0x6a7)))),
            "{archived:?}"
        );
    assert_eq!(gate_session_ends(&rig), 1);
}

#[test]
fn a_gate_session_end_that_fails_at_the_time_limit_is_asked_again_before_the_run_is_stuck() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_session_open);
    rig.worker
        .inner
        .on_end_sessions(Err(WorkerError::Unreachable("away".into())));
    let report = rig.pass();
    assert_eq!(gate_session_ends(&rig), 1);
    assert!(
        rig.ledger
            .read(&run)
            .unwrap()
            .iter()
            .all(|event| event.event != "finished"),
        "{report:?}"
    );
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    assert_eq!(gate_session_ends(&rig), 2);
}

#[test]
fn a_gate_session_on_an_unreachable_machine_does_not_hold_up_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_session_open);
    gate_session_shown(&mut rig, Some(SessionState::Unreachable));
    rig.worker
        .inner
        .on_end_sessions(Err(WorkerError::Unreachable("away".into())));
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    assert_eq!(gate_session_ends(&rig), 1);
}

#[test]
fn a_gate_session_the_fleet_does_not_show_is_asked_to_end_at_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_session_open);
    gate_session_shown(&mut rig, None);
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    assert_eq!(gate_session_ends(&rig), 1);
}

fn sessions_asked_for(rig: &Rig) -> usize {
    rig.worker
        .inner
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::StartGateSession { .. }))
        .count()
}

fn gate_session_reviewing_the_head(rig: &mut Rig, run: &RunId) {
    rig.hub.lock().config =
        format!("{CONFIG}  review_gate: true\n  gate_in_ci: true\n  required_checks: [test]\n");
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    rig.hub.edit(5, |issue| {
        issue.body = "Do it.\n\n## Acceptance criteria\n\n- [ ] It works.\n".into()
    });
    write(
        rig,
        run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    for text in [
        "turn-read 1".to_owned(),
        format!("ci-waiting 1 {SHA} 1 0 main"),
        format!(
            "gate-session-requested 1 1 {SHA} main {} [\"It works.\"]",
            me()
        ),
        format!(
            "gate-created 1 {}",
            WorkspaceId(uuid::Uuid::from_u128(0x6a7))
        ),
        format!(
            "gate-session-started 1 {}",
            SessionId(uuid::Uuid::from_u128(0x6e1))
        ),
    ] {
        step(rig, run, &text);
    }
    gate_session_shown(rig, Some(SessionState::Working));
}

#[test]
fn a_gate_session_that_waits_for_its_machine_to_hear_leaves_the_only_gate_slot_to_another_run() {
    use crate::factory::runs::gating::NO_GATE_SLOT;
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_gates = 1);
    let run = building_with_report(&mut rig);
    gate_session_reviewing_the_head(&mut rig, &run);
    let other = rig.book.ticket(other_project());
    assert!(rig.book.begin(other, Held::default()));
    rig.pass();
    assert!(!rig.book.take_gate(other, 1, None), "the gate runs");

    gate_session_shown_by(&mut rig, Some(SessionState::Failed), vec![project_id()]);
    let starts = sessions_asked_for(&rig);
    rig.pass();
    assert!(
        rig.book.take_gate(other, 1, None),
        "the pass the wait begins"
    );
    rig.book.give_gate(other);
    rig.pass();
    assert!(rig.book.take_gate(other, 1, None), "the pass after it");

    gate_session_shown(&mut rig, Some(SessionState::Failed));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0x6e2))));
    let report = rig.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains(NO_GATE_SLOT)),
        "{:?}",
        report.runs
    );
    assert_eq!(sessions_asked_for(&rig), starts);

    rig.book.give_gate(other);
    rig.pass();
    assert_eq!(sessions_asked_for(&rig), starts + 1);
    assert!(!rig.book.take_gate(other, 1, None), "the gate runs again");
}

#[test]
fn a_gate_session_whose_machine_hears_again_keeps_its_place_ahead_of_a_later_gate() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_gates = 1);
    let run = building_with_report(&mut rig);
    gate_session_reviewing_the_head(&mut rig, &run);
    let other = rig.book.ticket(other_project());
    assert!(rig.book.begin(other, Held::default()));
    rig.pass();
    gate_session_shown_by(&mut rig, Some(SessionState::Failed), vec![project_id()]);
    rig.pass();
    let later = RunId::new(REPO, 6, 1).unwrap();
    assert!(rig.book.take_gate(other, 1, Some(&later)));

    gate_session_shown(&mut rig, Some(SessionState::Failed));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0x6e2))));
    let starts = sessions_asked_for(&rig);
    rig.pass();
    assert_eq!(sessions_asked_for(&rig), starts, "no slot is free");

    rig.book.give_gate(other);
    assert!(
        !rig.book.take_gate(other, 1, Some(&later)),
        "the gate that waited is ahead"
    );
    rig.pass();
    assert_eq!(sessions_asked_for(&rig), starts + 1);
}

#[test]
fn a_gate_that_joined_the_queue_while_a_machine_did_not_hear_starts_after_the_one_that_waited() {
    use crate::factory::placing::GateRoom as _;
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_gates = 1);
    let run = building_with_report(&mut rig);
    gate_session_reviewing_the_head(&mut rig, &run);
    let other = rig.book.ticket(other_project());
    assert!(rig.book.begin(other, Held::default()));
    rig.pass();
    gate_session_shown_by(&mut rig, Some(SessionState::Failed), vec![project_id()]);
    rig.pass();
    let waited_since =
        crate::factory::runs::activity::live_activity(&rig.ledger.read(&run).unwrap())
            .1
            .unwrap();
    assert!(rig.book.take_gate(other, 1, None), "a third gate runs");
    let later = RunId::new(REPO, 6, 1).unwrap();
    super::book::Queueing {
        book: &rig.book,
        ticket: other,
        pass: 1,
    }
    .wait(crate::factory::placing::GateWait {
        run: &later,
        attempt: 1,
        need: crate::factory::placing::Need::Gate,
        room: false,
        login: LOGIN,
        since: Some(waited_since + 1),
        now: waited_since + 1,
        provider: foundry_proto::factory::Provider::Claude,
        floor: crate::factory::placing::Floor::Any,
    });

    gate_session_shown(&mut rig, Some(SessionState::Failed));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0x6e2))));
    let starts = sessions_asked_for(&rig);
    rig.pass();
    assert_eq!(sessions_asked_for(&rig), starts, "no slot is free");
    assert_eq!(
        rig.book.queued(),
        [
            (run.clone(), waited_since, false),
            (later.clone(), waited_since + 1, false)
        ]
    );

    rig.book.give_gate(other);
    assert!(
        !rig.book.take_gate(other, 1, Some(&later)),
        "the gate that waited is ahead"
    );
    rig.pass();
    assert_eq!(sessions_asked_for(&rig), starts + 1);
}

#[test]
fn a_gate_session_the_time_limit_stops_gives_back_its_gate_slot() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, gate_session_open);
    let gates = |rig: &Rig| {
        Pass::holding(
            &known_of(&rig.ledger, REPO).unwrap(),
            project_id(),
            None,
            None,
            0,
            0,
            BTreeSet::new(),
        )
        .gates
    };
    assert_eq!(gates(&rig), 1);
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
    assert_eq!(gates(&rig), 0);
}

#[test]
fn a_stop_asked_for_while_building_is_stuck_stopped_by_hand() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Building);
    stop_asked_for(&rig, &run);
    acts(&mut rig, &run, "stuck: stopped by hand", &STUCK_PATH);
}

#[test]
fn a_stop_asked_for_while_building_whose_issue_a_person_closed_is_the_stop_s() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Building);
    stop_asked_for(&rig, &run);
    rig.hub.close_after("issue view 5", 1, 5);
    acts(&mut rig, &run, "stop: ", &["finished"]);
}

#[test]
fn a_stop_asked_for_while_stuck_is_stuck_stopped_by_hand() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Stuck);
    step(
        &rig,
        &run,
        "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}",
    );
    stop_asked_for(&rig, &run);
    acts(&mut rig, &run, "stuck: stopped by hand", &["finished"]);
}

#[test]
fn a_stop_asked_for_while_the_gate_holds_the_run_is_the_gate_s() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Building);
    write(
        &rig,
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    step(&rig, &run, &format!("gate-passed {SHA} 1"));
    stop_asked_for(&rig, &run);
    acts(&mut rig, &run, "gate: ", &[]);
}

#[test]
fn a_run_in_triage_past_the_time_limit_with_no_gate_is_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, |rig| live(rig, 5, State::Triage));
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
}

#[test]
fn a_run_building_past_the_time_limit_with_no_gate_is_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, building_with_report);
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
}

#[test]
fn a_made_gate_in_flight_past_the_time_limit_is_the_gate_s() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, building_with_report);
    a_gate_made_on_the_builder(&rig, &run);
    acts(&mut rig, &run, "gate: ", &["step_changed gate-unseen"]);
}

#[test]
fn a_run_with_no_state_yet_past_the_time_limit_is_stuck_for_the_time_limit() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, |rig| {
        let run = rig.run_in(5, 1, State::Ready);
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        run
    });
    acts(&mut rig, &run, &format!("stuck: {TIME_LIMIT}"), &STUCK_PATH);
}

#[test]
fn an_interruption_whose_resume_is_owed_is_the_resume_s() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig, false);
    rig.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
    acts(
        &mut rig,
        &run,
        "resume: ",
        &[
            "step_changed resume-machine",
            "step_changed resume-requested",
            "step_changed resume-workspace",
        ],
    );
}

#[test]
fn an_interruption_whose_resume_is_owed_with_no_machine_free_waits_for_a_machine() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig, false);
    rig.shared.limits.insert(builder_machine(), limits(0));
    acts(&mut rig, &run, "the resume waits for a machine: ", &[]);
}

#[test]
fn an_interruption_since_its_pull_request_was_reported_is_the_resume_s() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig, true);
    rig.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
    acts(
        &mut rig,
        &run,
        "resume: ",
        &[
            "step_changed resume-machine",
            "step_changed resume-requested",
            "step_changed resume-workspace",
        ],
    );
}

#[test]
fn an_interruption_since_its_pull_request_was_reported_with_no_machine_free_waits_for_a_machine() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig, true);
    rig.shared.limits.insert(builder_machine(), limits(0));
    acts(&mut rig, &run, "the resume waits for a machine: ", &[]);
}

#[test]
fn a_run_whose_end_is_wound_up_is_the_reconcile_s() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.hub.edit(5, |issue| issue.closed = true);
    for _ in 0..4 {
        rig.worker
            .inner
            .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
    }
    acts(
        &mut rig,
        &run,
        "reconcile: ",
        &[
            "step_changed reconcile-session-ended",
            "step_changed reconcile-archiving",
        ],
    );
}

#[test]
fn a_run_in_triage_a_feedback_round_owns_is_carried_by_the_round() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Triage);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["a".into()],
            left: vec![],
            message: "fix it".into(),
        },
    );
    launched(&rig, &run);
    acts(&mut rig, &run, "the feedback round carries it", &[]);
}

#[test]
fn a_run_in_triage_is_the_start_s() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Triage);
    acts(
        &mut rig,
        &run,
        "start: ",
        &[
            "step_changed launch-model",
            "step_changed workspace-requested",
            "step_changed workspace-created",
        ],
    );
}

#[test]
fn a_run_with_no_state_yet_is_the_start_s() {
    let mut rig = Rig::new();
    let run = rig.run_in(5, 1, State::Ready);
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    acts(
        &mut rig,
        &run,
        "start: ",
        &[
            "state_changed",
            "step_changed launch-model",
            "step_changed workspace-requested",
            "step_changed workspace-created",
        ],
    );
}

#[test]
fn a_building_run_is_the_build_s() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.worker.inner.on_turn(Ok(TurnText {
        message: "Still at it.".into(),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_send(Ok(2));
    acts(
        &mut rig,
        &run,
        "build: ",
        &[
            "step_changed result-line-reminding",
            "step_changed send-intent",
            "step_changed send-typed",
            "step_changed turn-read",
            "step_changed result-line-reminded",
        ],
    );
}

#[test]
fn a_building_run_ready_for_its_gate_is_the_build_s_then_the_gate_s() {
    let mut rig = Rig::new();
    let run = reported(&mut rig);
    let acted = acted(&mut rig, &run);
    assert!(
        acted.said.starts_with("build: ReadyForGate") && acted.said.contains("; gate: "),
        "{:?}",
        acted.said
    );
    assert_eq!(
        acted.written,
        [
            "pr_opened",
            "step_changed turn-read",
            "step_changed gate-requested",
            "step_changed gate-created",
            "gate_checkout",
        ],
        "{:?}",
        acted.said
    );
}

#[test]
fn a_run_in_needs_info_is_the_build_s() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::NeedsInfo);
    acts(&mut rig, &run, "build: ", &["finished"]);
}

#[test]
fn a_stuck_run_with_no_stuck_event_is_skipped_by_the_build_s() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Stuck);
    acts(&mut rig, &run, "build: Skipped", &[]);
}

#[test]
fn a_stuck_path_cut_short_is_finished_by_the_build_s() {
    let mut rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    write(
        &rig,
        &run,
        Event::Stuck {
            reason: "The issue names no file to change.".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    write(
        &rig,
        &run,
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
    );
    rig.hub.issue(5, &[State::Stuck.label()]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    acts(&mut rig, &run, "build: Stuck", &["finished"]);
}

#[test]
fn a_run_in_any_other_state_is_left_in_its_label() {
    let mut rig = Rig::new();
    let run = live(&rig, 5, State::Triage);
    write(
        &rig,
        &run,
        Event::StateChanged {
            from: State::Triage,
            to: State::Ready,
        },
    );
    acts(&mut rig, &run, "left in factory:ready", &[]);
}

mod review_session {
    use super::*;

    fn review_session_open(rig: &mut Rig) -> RunId {
        rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n");
        let run = gate_session_open(rig);
        review_session_requested(rig, &run);
        step(rig, &run, "review-session-started 2");
        gate_session_shown(rig, Some(SessionState::Finished));
        run
    }

    fn review_session_requested(rig: &mut Rig, run: &RunId) {
        step(rig, run, "gate-receipt-passed 1");
        rig.ledger
            .write(
                run,
                &Event::StepChanged {
                    step: format!("gate-passed {SHA} 1"),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
        step(
            rig,
            run,
            &format!(
                "review-session-requested 1 2 {SHA} {} {}",
                me(),
                WorkspaceId(uuid::Uuid::from_u128(0x6a7)).0
            ),
        );
    }

    #[test]
    fn a_review_that_waits_for_its_machine_to_hear_past_the_time_limit_is_the_gate_s() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, building_with_report);
        gate_session_reviewing_the_head(&mut rig, &run);
        rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n");
        review_session_requested(&mut rig, &run);
        gate_session_shown_by(&mut rig, Some(SessionState::Finished), vec![project_id()]);
        for written in [&["step_changed machine-waiting"][..], &[]] {
            acts(
                &mut rig,
                &run,
                "gate: Waiting { reason: \"waiting for its machine",
                written,
            );
        }
    }

    #[test]
    fn a_review_session_open_past_the_time_limit_is_not_stuck_for_the_time_limit() {
        let mut rig = Rig::new();
        let run = two_hours_ago(&mut rig, review_session_open);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        let report = rig.pass();
        let events = rig.ledger.read(&run).unwrap();
        assert!(
            events.iter().all(|event| event.event != "finished"),
            "{report:?}"
        );
        assert!(
            report
                .runs
                .iter()
                .all(|(_, said)| !said.contains(TIME_LIMIT)),
            "{report:?}"
        );
        assert_eq!(gate_session_ends(&rig), 0);
    }
}

mod run_notes_and_gate_detail {
    use super::*;

    #[test]
    fn a_resume_that_waits_for_a_machine_puts_its_wait_on_the_live_run() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig, false);
        rig.shared.limits.insert(builder_machine(), limits(0));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let note = rig
            .status()
            .runs
            .into_iter()
            .find(|live| live.run == run)
            .and_then(|live| live.note)
            .unwrap_or_default();
        assert!(
            note.starts_with("the resume waits for a machine: "),
            "{note}"
        );
    }
}

mod the_council_gate {
    use super::*;
    use crate::factory::github::Gh;
    use crate::factory::ledger::steps::CouncilKind;
    use crate::factory::ledger::steps::Step;
    use foundry_proto::settings::CouncilGate;

    const OLDER: &str = "1111111111111111111111111111111111111111";

    struct GreenCheck(Arc<Hub>);

    impl Gh for GreenCheck {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if !args.iter().any(|arg| arg.contains("/check-runs")) {
                return self.0.gh(args);
            }
            Ok(serde_json::json!([{
                "name": "test",
                "status": "completed",
                "conclusion": "success",
                "html_url": null,
                "app_id": 15368,
            }])
            .to_string())
        }

        fn label_writes(&self, repo: &str) -> u64 {
            self.0.label_writes(repo)
        }
    }

    fn left_with_a_finding(council: bool, feedback: bool) -> (Rig, RunId) {
        let mut rig = Rig::new();
        let run = building_with_report(&mut rig);
        rig.hub.lock().config =
            format!("{CONFIG}  review_gate: true\n  gate_in_ci: true\n  required_checks: [test]\n");
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        write(
            &rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(&rig, &run, "turn-read 1");
        let left = if council {
            vec![
                Step::CouncilFinding {
                    pr: 12,
                    kind: CouncilKind::Review,
                    id: "c1".into(),
                    head: OLDER.into(),
                    site: None,
                    text: "the retry never ends".into(),
                },
                Step::CouncilSaved {
                    pr: 12,
                    kind: CouncilKind::Review,
                    review: 1,
                    head: OLDER.into(),
                    base: "0".repeat(40),
                    clean: false,
                    open: vec!["c1".into()],
                    closed: vec![],
                    settled: vec![],
                },
            ]
        } else {
            vec![Step::ReviewSaved {
                k: 1,
                status: "open".into(),
                round: 1,
                score: "3".into(),
                head: OLDER.into(),
                blockers: 1,
                actions: 0,
                settled: 0,
                comment: format!("https://github.com/{REPO}/pull/12#issuecomment-1"),
                ids: vec!["f1".into()],
            }]
        };
        for left in left {
            step(&rig, &run, &left.to_string());
        }
        rig.hub.edit(5, |issue| {
            issue.body = "Do it.\n\n## Acceptance criteria\n\n- [ ] It works.\n".into()
        });
        rig.tracker = Hiding::new(
            Arc::new(GreenCheck(rig.hub.clone())),
            Arc::new(|text: &str| text.to_string()),
        );
        if feedback {
            a_feedback_round_ends(&rig, &run);
        }
        council_ready(&mut rig, feedback, None);
        (rig, run)
    }

    fn built_in(feedback: bool) -> (WorkspaceId, SessionId) {
        let of = |n| uuid::Uuid::from_u128(n);
        if feedback {
            (WorkspaceId(of(0x59)), SessionId(of(0x5a)))
        } else {
            (WorkspaceId(of(0x55)), SessionId(of(0x56)))
        }
    }

    fn a_feedback_round_ends(rig: &Rig, run: &RunId) {
        let (workspace, session) = built_in(true);
        let moved = |from, to| Event::StateChanged { from, to };
        let asked = || Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["review:11".into()],
            left: vec![],
            message: "Fix it".into(),
        };
        for event in [
            moved(State::Building, State::PrOpen),
            asked(),
            moved(State::PrOpen, State::Building),
            asked(),
        ] {
            write(rig, run, event);
        }
        step(rig, run, &format!("feedback-workspace 1 {workspace}"));
        write(
            rig,
            run,
            Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: Some(workspace.to_string()),
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: Some(crate::factory::ledger::events::ResumedFrom {
                    branch: "fac/5-1".into(),
                    run: run.to_string(),
                }),
                base: Some("main".into()),
                title: Some("Issue 5".into()),
            },
        );
        write(
            rig,
            run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(rig, run, "turn-read 1");
    }

    fn council_ready(rig: &mut Rig, feedback: bool, gate: Option<WorkspaceId>) {
        let (workspace, session) = built_in(feedback);
        let mut view = StoreView::builder()
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(
                builder_machine(),
                MachineHeld {
                    review: true,
                    ..builder_held()
                },
            )
            .speaks(
                builder_machine(),
                foundry_proto::messages::COUNCIL_GATE_SINCE,
            )
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle).at(2),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            });
        if let Some(gate) = gate {
            view = view.workspace(workspace_record(builder_machine(), gate, "fac/5-1-g1"));
        }
        rig.view = view.build();
    }

    fn follows(rig: &mut Rig, gate: CouncilGate) {
        rig.project_settings(|factory| {
            factory.on = true;
            factory.council_gate = Some(gate);
        });
        let mut stored = rig.shared.clone();
        stored.seq = 1;
        stored.limits.remove(&me());
        rig.store.lock().unwrap().apply_settings(stored).unwrap();
    }

    fn steps(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter_map(|event| Some(event.data["step"].as_str()?.to_owned()))
            .collect()
    }

    fn passes(rig: &mut Rig) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    fn gate_passes(rig: &mut Rig, run: &RunId, feedback: bool) {
        passes(rig);
        let gate = steps(rig, run)
            .iter()
            .find_map(|step| step.strip_prefix("gate-created 1 ")?.parse().ok())
            .map(WorkspaceId)
            .unwrap_or_else(|| panic!("no gate session: {:#?}", steps(rig, run)));
        step(rig, run, "gate-receipt-passed 1");
        rig.ledger
            .write(
                run,
                &Event::StepChanged {
                    step: format!("gate-passed {SHA} 1"),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
        council_ready(rig, feedback, Some(gate));
    }

    fn reviewed_by_the_council(rig: &Rig, run: &RunId) -> bool {
        let steps = steps(rig, run);
        let asked = |start: &str| steps.iter().any(|step| step.starts_with(start));
        let council = asked("council-requested ");
        let review_gate = asked("review-session-requested ");
        assert_ne!(council, review_gate, "one reviewer is asked: {steps:#?}");
        council
    }

    fn stays_with_its_reviewer(feedback: bool) {
        for (council, gate) in [(true, CouncilGate::Off), (false, CouncilGate::Decides)] {
            let (mut rig, run) = left_with_a_finding(council, feedback);
            follows(&mut rig, gate);
            gate_passes(&mut rig, &run, feedback);
            passes(&mut rig);
            assert_eq!(
                reviewed_by_the_council(&rig, &run),
                council,
                "{gate:?}: {:#?}",
                steps(&rig, &run)
            );
        }
    }

    #[test]
    fn a_pull_request_with_an_open_finding_gets_its_next_review_from_the_same_reviewer() {
        stays_with_its_reviewer(false);
    }

    #[test]
    fn a_finding_left_open_before_a_feedback_round_keeps_its_reviewer_after_the_round() {
        stays_with_its_reviewer(true);
    }
}
