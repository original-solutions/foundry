use super::*;

pub(super) fn building_with_report(rig: &mut Rig) -> RunId {
    building_with_report_on(rig, sample(builder_machine(), 1))
}

pub(super) fn building_with_report_on(rig: &mut Rig, builder: Record<MachineSample>) -> RunId {
    let run = rig.run_in(5, 1, State::Building);
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let cause = Cause::new(CauseStep::Start, "test");
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: format!("workspace-created {workspace}"),
            },
            &cause,
        )
        .unwrap();
    rig.ledger
        .write(
            &run,
            &Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: None,
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Issue 5".into()),
            },
            &cause,
        )
        .unwrap();
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(builder)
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
        .build();
    rig.hub.issue(5, &["factory:building"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    run
}

#[test]
fn a_session_that_reports_its_pull_request_has_its_gate_started_in_the_same_pass() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    let report = rig.pass();
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, s)| s)
        .collect();
    assert!(
        said.iter().any(|s| s.contains("gate")),
        "the gate step ran for the run: {report:?}"
    );
}

#[test]
fn a_building_run_is_gating_in_its_status_once_its_session_reports_its_pull_request() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    rig.pass();
    let status = rig.status();
    let live = status.runs.iter().find(|r| r.run == run);
    let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
    assert_eq!(
        live.step, "building",
        "the label stays building through the gate"
    );
    assert!(live.gating, "{live:?}");
    assert_eq!(
        live.pr_url.as_deref(),
        Some(format!("https://github.com/{REPO}/pull/12").as_str()),
        "a live run names the pull request its session reported"
    );
}

#[test]
fn a_run_whose_gate_sent_it_back_is_no_longer_gating_and_still_names_its_pull_request() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    rig.pass();
    let gating = |rig: &Rig| {
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run).cloned();
        live.unwrap_or_else(|| panic!("the run is live: {status:?}"))
    };
    assert!(gating(&rig).gating, "the report puts it at its gate");
    rig.ledger
        .write(
            &run,
            &Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
            &Cause::new(CauseStep::Gate, "test"),
        )
        .unwrap();
    rig.pass();
    let live = gating(&rig);
    assert_eq!(live.step, "building");
    assert!(
        !live.gating,
        "the session fixes what the gate sent back: {live:?}"
    );
    assert_eq!(
        live.pr_url.as_deref(),
        Some(format!("https://github.com/{REPO}/pull/12").as_str()),
        "the pull request it reported stays named"
    );
}

#[test]
fn a_run_whose_pull_request_is_open_carries_its_issue_title_in_its_status() {
    let mut rig = Rig::new();
    rig.hub.issue(7, &["factory:pr-open"]);
    rig.hub
        .edit(7, |issue| issue.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(7, 1, State::PrOpen);
    rig.pass();
    let status = rig.status();
    let live = status.runs.iter().find(|r| r.run == run);
    let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
    assert_eq!(live.step, "pr-open");
    assert_eq!(live.title, "Issue 7");
}

#[test]
fn a_run_still_in_triage_is_not_gating_in_its_status() {
    let mut rig = Rig::new();
    rig.hub.issue(3, &["factory:triage"]);
    rig.hub
        .edit(3, |issue| issue.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(3, 1, State::Triage);
    rig.pass();
    let status = rig.status();
    let live = status.runs.iter().find(|r| r.run == run);
    let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
    assert_eq!(live.step, "triage");
    assert!(!live.gating, "{live:?}");
}
