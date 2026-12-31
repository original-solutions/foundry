use super::*;
use crate::factory::runs::progress::UNREACHABLE_FOR;
use crate::factory::worker::Lost;

fn gone_for(span: std::time::Duration) -> StoreView {
    StoreView::builder()
        .unreachable(machine(), span)
        .workspace(workspace_record(machine(), workspace(), BRANCH))
        .session(session_record(
            machine(),
            session(),
            workspace(),
            SessionState::Unreachable,
        ))
        .build()
}

fn gone() -> StoreView {
    gone_for(UNREACHABLE_FOR)
}

fn shown_live() -> StoreView {
    StoreView::builder()
        .online(machine())
        .workspace(workspace_record(machine(), workspace(), BRANCH))
        .session(session_record(
            machine(),
            session(),
            workspace(),
            SessionState::Idle,
        ))
        .build()
}

fn launch_sent_unrecorded() -> (Rig, RunId, Arc<AtomicU64>) {
    let (rig, cell) = timed();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.step(&run, &format!("workspace-created {WORKSPACE}"));
    rig.step(&run, "approval-rechecked");
    rig.step(&run, "launch-sending");
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
    (rig, run, cell)
}

#[test]
fn a_launch_sent_and_not_recorded_is_stopped_at_the_time_limit_and_its_sessions_ended() {
    let (rig, run, cell) = launch_sent_unrecorded();
    clock_to(&cell, 10 * LIMIT_MS);
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Stopped { .. }
    ));
    assert!(calls(&rig).contains(&ended_workspace()));
    assert!(rig.finished(&run));
}

#[test]
fn a_launch_sent_and_not_recorded_within_the_time_limit_is_left_running() {
    let (rig, run, cell) = launch_sent_unrecorded();
    clock_to(&cell, LIMIT_MS / 2);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    assert_eq!(calls(&rig), vec![]);
}

#[test]
fn the_time_limit_on_a_machine_gone_past_the_wait_ends_no_session_and_finishes() {
    let (mut rig, run, cell) = timed_built();
    rig.view = gone();
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(calls(&rig), vec![]);
    assert!(rig.finished(&run));
}

#[test]
fn the_time_limit_on_a_machine_away_less_than_the_wait_still_ends_the_session() {
    let (mut rig, run, cell) = timed_built();
    rig.view = gone_for(UNREACHABLE_FOR - std::time::Duration::from_secs(1));
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(calls(&rig), vec![ended_workspace()]);
}

#[test]
fn a_run_abandoned_on_a_machine_gone_past_the_wait_ends_no_session_and_finishes() {
    let (mut rig, run) = built();
    rig.view = gone();
    let seen = rig.ctx().seen(&run).unwrap();
    abandon(&rig.ctx(), &run, &seen, CauseStep::Advance).unwrap();
    assert_eq!(calls(&rig), vec![]);
    assert!(rig.finished(&run));
}

#[test]
fn a_run_ended_by_its_own_merge_on_a_machine_gone_past_the_wait_ends_no_session() {
    let (mut rig, run) = built();
    rig.view = gone();
    let seen = rig.ctx().seen(&run).unwrap();
    let pull = crate::factory::github::PullRequest {
        number: 12,
        is_draft: false,
        open: false,
        merged: true,
        head_ref: BRANCH.into(),
        cross_repository: false,
        base_ref: "main".into(),
        head_sha: SHA.into(),
        mergeable: crate::factory::github::Mergeable::Mergeable,
        merge_state: crate::factory::github::MergeState::Clean,
        created_at: "2026-12-01T00:00:00Z".into(),
    };
    end_own_merge(&rig.ctx(), &run, &seen, CauseStep::Advance, &pull).unwrap();
    assert_eq!(calls(&rig), vec![]);
    assert!(rig.finished(&run));
}

#[test]
fn needs_info_on_a_machine_gone_past_the_wait_ends_and_archives_nothing_and_finishes() {
    let (mut rig, run) = built();
    rig.view = gone();
    let seen = rig.ctx().seen(&run).unwrap();
    let at = progress_from(&run, CauseStep::Advance, &seen, State::Building);
    end_needs_info(&rig.ctx(), &at).unwrap();
    assert_eq!(calls(&rig), vec![]);
    assert!(rig.finished(&run));
}

fn triage_past_the_limit(labels: &[&str], assignees: &[&str]) -> (Rig, RunId, Arc<AtomicU64>) {
    let (mut rig, cell) = timed();
    let run = in_triage(&mut rig, labels, assignees);
    clock_to(&cell, LIMIT_MS + 1);
    (rig, run, cell)
}

fn in_triage(rig: &mut Rig, labels: &[&str], assignees: &[&str]) -> RunId {
    let run = run_id(1);
    started_with(rig, &run, launch(Some(BRANCH), None, Some("main")));
    start_the_session(rig);
    rig.view = shown_live();
    rig.sim.set_labels(labels);
    rig.sim.set_assignees(assignees);
    run
}

fn wound_up_with_nothing_written(rig: &Rig, run: &RunId, cell: &AtomicU64) {
    assert_eq!(limit(rig, run, cell), LimitStep::Abandoned);
    no_writes(rig);
    wound_up_leaving_the_issue(rig, run);
}

fn wound_up_with_only_its_own_assignment_taken_off(rig: &Rig, run: &RunId, cell: &AtomicU64) {
    assert_eq!(limit(rig, run, cell), LimitStep::Abandoned);
    let writes = rig.sim.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0].contains(&format!("--remove-assignee {LOGIN}")),
        "{writes:?}"
    );
    assert!(!rig.sim.assignees().iter().any(|login| login == LOGIN));
    wound_up_leaving_the_issue(rig, run);
}

fn wound_up_leaving_the_issue(rig: &Rig, run: &RunId) {
    assert!(rig.sim.comments().is_empty());
    assert_eq!(calls(rig), vec![ended_workspace(), archived()]);
    assert!(rig.finished(run));
    assert!(!rig.names(run).contains(&"stuck".to_string()));
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_lost_its_claim_label_is_wound_up() {
    for labels in [&[][..], &["factory:proposed"][..], &["factory:stuck"][..]] {
        let (rig, run, cell) = triage_past_the_limit(labels, &[LOGIN]);
        wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
        assert_eq!(rig.sim.labels(), labels);
    }
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_was_given_to_someone_else_is_wound_up() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &["someone"]);
    wound_up_with_nothing_written(&rig, &run, &cell);
    assert_eq!(rig.sim.labels(), ["factory:triage"]);
    let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[LOGIN, "someone"]);
    wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
    assert_eq!(rig.sim.assignees(), vec!["someone"]);
    assert_eq!(rig.sim.labels(), ["factory:triage"]);
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_lost_its_label_on_a_gone_machine_ends_nothing() {
    let (mut rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
    rig.view = gone();
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
    let writes = rig.sim.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0].contains(&format!("--remove-assignee {LOGIN}")),
        "{writes:?}"
    );
    assert_eq!(calls(&rig), vec![]);
    assert!(rig.finished(&run));
}

#[test]
fn a_triage_run_past_the_limit_that_still_holds_its_claim_goes_stuck() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[LOGIN]);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_cannot_be_read_still_goes_stuck() {
    let (rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
    rig.sim
        .fail("number,title,body,labels,assignees", usize::MAX);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert!(rig.finished(&run));
    assert!(rig.names(&run).contains(&"stuck".to_string()));
}

#[test]
fn a_lost_lease_stops_a_triage_run_past_the_limit_whose_issue_cannot_be_read() {
    let (mut rig, run, cell) = triage_past_the_limit(&[], &[LOGIN]);
    rig.sim
        .fail("number,title,body,labels,assignees", usize::MAX);
    let before = rig.names(&run);
    rig.guard = Box::new(Lost);
    assert!(matches!(
        try_limit(&rig, &run, &cell),
        Err(RunError::LeaseLost(_))
    ));
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.names(&run), before);
    assert!(!rig.finished(&run));
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_a_person_closed_is_abandoned_not_wound_up() {
    for labels in [&[][..], &["factory:triage"][..]] {
        let (mut rig, run, cell) = triage_past_the_limit(labels, &[LOGIN, "someone"]);
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned, "{labels:?}");
        no_writes(&rig);
        assert!(rig.finished(&run));
        let reason = last_event(&rig, &run)
            .cause
            .and_then(|cause| cause.get("reason").cloned());
        assert!(
            !matches!(
                reason.as_ref().and_then(|r| r.as_str()),
                Some("label-removed" | "assignee-changed")
            ),
            "{labels:?} {reason:?}"
        );
    }
}

#[test]
fn a_triage_run_past_the_limit_whose_claim_label_sits_beside_another_goes_stuck() {
    for labels in [
        &["factory:triage", "factory:proposed"][..],
        &["factory:triage", "factory:building"][..],
    ] {
        let (rig, run, cell) = triage_past_the_limit(labels, &[LOGIN]);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{labels:?}");
        assert!(rig.names(&run).contains(&"stuck".to_string()), "{labels:?}");
    }
}

#[test]
fn a_reported_pull_request_resumed_and_unread_is_not_handed_to_the_gate() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.step(&run, "turn-read 1");
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: Some(1),
            branch: None,
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    rig.step(&run, "interruption-sent 1");
    rig.step(&run, "result-line-reminding 2");
    rig.step(&run, "turn-read 2");
    show(&mut rig, SessionState::Idle, 2, 2);
    let before = rig.events(&run).len();
    let step = pass(&rig, &run);
    assert_eq!(step, BuildStep::Running);
    assert_eq!(rig.events(&run).len(), before);
}

#[test]
fn a_passed_run_whose_owed_send_left_the_session_waiting_is_not_handed_to_the_gate() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.step(&run, "turn-read 1");
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 5,
        },
    );
    rig.step(&run, &format!("gate-passed {SHA} 1"));
    rig.step(&run, "gate-sending 1 1");
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(seen.pass.is_some() && seen.owed_send().is_some());
    show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
    say(&rig, "Which one?");
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Stuck {
            reason: SESSION_WAITING.into()
        }
    );
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.finished(&run));
}

#[test]
fn a_passed_run_whose_owed_send_finds_the_session_not_waiting_is_still_the_gates() {
    for state in [Some(SessionState::Idle), Some(SessionState::Working), None] {
        let (mut rig, run) = built();
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        rig.step(&run, "turn-read 1");
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 5,
            },
        );
        rig.step(&run, &format!("gate-passed {SHA} 1"));
        rig.step(&run, "gate-sending 1 1");
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(seen.pass.is_some() && seen.owed_send().is_some());
        match state {
            Some(state) => show_with(&mut rig, state, 1, 1, false),
            None => rig.view = StoreView::builder().online(rig.machine).build(),
        }
        let before = rig.events(&run);
        assert_eq!(
            pass(&rig, &run),
            BuildStep::ReadyForGate {
                pr: 12,
                url: URL12.into()
            },
            "{state:?}"
        );
        assert_eq!(rig.events(&run), before, "{state:?}");
        no_writes(&rig);
    }
}

#[test]
fn a_passed_run_with_no_owed_send_is_still_the_gates_while_the_session_waits() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 5,
        },
    );
    rig.step(&run, &format!("gate-passed {SHA} 1"));
    show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
    assert_eq!(
        pass(&rig, &run),
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into()
        }
    );
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_was_put_back_to_ready_is_wound_up() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:ready"], &[]);
    wound_up_with_nothing_written(&rig, &run, &cell);
    assert_eq!(rig.sim.labels(), ["factory:ready"]);
}

#[test]
fn a_triage_run_past_the_limit_put_back_to_ready_still_assigned_to_the_factory_is_unassigned() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:ready"], &[LOGIN]);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
    let writes = rig.sim.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0].contains(&format!("--remove-assignee {LOGIN}")),
        "{writes:?}"
    );
    assert!(rig.sim.assignees().is_empty());
    assert_eq!(rig.sim.labels(), ["factory:ready"]);
    assert!(rig.finished(&run));
}

#[test]
fn a_triage_run_past_the_limit_whose_issue_moved_to_building_goes_stuck() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:building"], &[LOGIN]);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

#[test]
fn a_triage_run_past_the_limit_with_its_claim_label_and_no_assignee_goes_stuck() {
    let (rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[]);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

#[test]
fn a_triage_run_past_the_limit_assigned_to_two_logins_of_the_project_goes_stuck() {
    let (mut rig, run, cell) = triage_past_the_limit(&["factory:triage"], &[LOGIN, "second"]);
    rig.project.logins = vec![LOGIN.into(), "second".into()];
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

fn claimed_past_the_limit(labels: &[&str]) -> (Rig, RunId, Arc<AtomicU64>) {
    let (mut rig, cell) = timed();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.step(&run, &format!("workspace-created {WORKSPACE}"));
    rig.step(&run, "launch-sending");
    rig.view = shown_live();
    rig.sim.set_labels(labels);
    rig.sim.set_assignees(&[LOGIN]);
    clock_to(&cell, 10 * LIMIT_MS);
    (rig, run, cell)
}

#[test]
fn a_run_with_no_state_past_the_limit_whose_issue_lost_its_claim_label_is_wound_up() {
    let (rig, run, cell) = claimed_past_the_limit(&[]);
    assert_eq!(rig.ctx().seen(&run).unwrap().state, None);
    wound_up_with_only_its_own_assignment_taken_off(&rig, &run, &cell);
}

#[test]
fn a_run_with_no_state_past_the_limit_whose_issue_is_at_ready_is_wound_up_and_stays_ready() {
    let (rig, run, cell) = claimed_past_the_limit(&["factory:ready"]);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
    let writes = rig.sim.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0].contains(&format!("--remove-assignee {LOGIN}")),
        "{writes:?}"
    );
    assert!(rig.sim.comments().is_empty());
    assert_eq!(rig.sim.labels(), ["factory:ready"]);
    assert!(rig.finished(&run));
    assert!(!rig.names(&run).contains(&"stuck".to_string()));
}

#[test]
fn a_run_with_no_state_past_the_limit_that_still_holds_its_claim_goes_stuck() {
    let (rig, run, cell) = claimed_past_the_limit(&["factory:triage"]);
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Stopped { .. }
    ));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

#[test]
fn a_lost_lease_on_a_machine_gone_past_the_wait_finishes_nothing() {
    let (mut rig, run) = built();
    rig.view = gone();
    rig.guard = Box::new(Lost);
    let before = rig.names(&run);
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(matches!(
        abandon(&rig.ctx(), &run, &seen, CauseStep::Advance),
        Err(RunError::LeaseLost(_))
    ));
    let at = progress_from(&run, CauseStep::Advance, &seen, State::Building);
    assert!(matches!(
        end_needs_info(&rig.ctx(), &at),
        Err(RunError::LeaseLost(_))
    ));
    assert_eq!(rig.names(&run), before);
    assert!(!rig.finished(&run));
}

#[test]
fn a_lost_lease_stops_an_orphaned_triage_run_from_being_wound_up() {
    let mut rig = Rig::new();
    let run = in_triage(&mut rig, &[], &[LOGIN]);
    let before = rig.names(&run);
    let seen = rig.ctx().seen(&run).unwrap();
    let detail = issue_detail(&rig);
    rig.guard = Box::new(Lost);
    assert!(matches!(
        wind_up_orphaned(
            &rig.ctx(),
            &run,
            &seen,
            CauseStep::Pass,
            &StuckCode::LabelRemoved,
            &detail
        ),
        Err(RunError::LeaseLost(_))
    ));
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.names(&run), before);
}

fn issue_detail(rig: &Rig) -> crate::factory::github::IssueDetail {
    rig.ctx()
        .tracker()
        .unwrap()
        .issue(rig.ctx().repo(), ISSUE.into())
        .unwrap()
}

#[test]
fn a_lost_lease_stops_an_orphaned_run_with_no_session_from_being_finished() {
    let mut rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.sim.set_labels(&[]);
    let before = rig.names(&run);
    let seen = rig.ctx().seen(&run).unwrap();
    let detail = issue_detail(&rig);
    rig.guard = Box::new(Lost);
    assert!(matches!(
        wind_up_orphaned(
            &rig.ctx(),
            &run,
            &seen,
            CauseStep::Start,
            &StuckCode::LabelRemoved,
            &detail
        ),
        Err(RunError::LeaseLost(_))
    ));
    assert!(!rig.finished(&run));
    assert_eq!(rig.names(&run), before);
}

#[test]
fn a_reminder_is_not_held_back_by_a_forward_the_prompt_count_has_passed() {
    let (mut rig, run) = built();
    rig.step(&run, "send-intent forward-comment 77 1");
    show(&mut rig, SessionState::Idle, 1, 2);
    say(&rig, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig).len(), 1);
    let typed = rig
        .steps(&run)
        .iter()
        .filter(|step| *step == "send-typed forward-comment 77")
        .count();
    assert_eq!(typed, 1, "{:?}", rig.steps(&run));
}
