use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::pass_reviewed;
use super::*;

const ISSUE: u64 = 5;

fn gate_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x6a7))
}

fn build_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa0))
}

struct Left {
    session_ended: bool,
    gate_archived: bool,
}

const CLEAN: Left = Left {
    session_ended: true,
    gate_archived: true,
};

fn write(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn note(rig: &Rig, run: &RunId, text: &str) {
    write(rig, run, Event::StepChanged { step: text.into() });
}

fn pr_open(rig: &mut Rig, left: &Left) -> RunId {
    let run = RunId::new(REPO, ISSUE, 1).unwrap();
    let moved = |rig: &Rig, from, to| write(rig, &run, Event::StateChanged { from, to });
    note(rig, &run, &format!("approved {LABELED_AT}"));
    write(
        rig,
        &run,
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    moved(rig, State::Ready, State::Triage);
    note(rig, &run, "launch-model opus");
    note(rig, &run, &format!("workspace-requested fac/{ISSUE}-1"));
    note(
        rig,
        &run,
        &format!("workspace-created {}", build_workspace()),
    );
    note(rig, &run, "approval-rechecked");
    write(
        rig,
        &run,
        Event::SessionLaunched {
            thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
            worktree: Some(build_workspace().to_string()),
            branch: Some(format!("fac/{ISSUE}-1")),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        },
    );
    moved(rig, State::Triage, State::Building);
    write(
        rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    note(
        rig,
        &run,
        &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
    );
    note(rig, &run, &format!("gate-created 1 {}", gate_workspace()));
    write(
        rig,
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    note(rig, &run, &format!("gate-passed {SHA} 1"));
    if left.gate_archived {
        note(rig, &run, "gate-archiving 1");
        note(rig, &run, "gate-archived 1");
    }
    if left.session_ended {
        note(rig, &run, "build-session-ended");
    }
    for text in ["build-archiving", "build-archived", "gate-results-posted"] {
        note(rig, &run, text);
    }
    moved(rig, State::Building, State::PrOpen);
    rig.hub.issue(ISSUE, &["factory:pr-open"]);
    rig.hub.edit(ISSUE, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.lock().pulls.insert(12, format!("fac/{ISSUE}-1"));
    run
}

fn steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter(|event| event.event == "step_changed")
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .collect()
}

fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .collect()
}

#[test]
fn a_pr_open_run_whose_gate_workspace_is_held_has_it_archived_by_one_pass() {
    let mut rig = Rig::new();
    let run = pr_open(
        &mut rig,
        &Left {
            session_ended: true,
            gate_archived: false,
        },
    );
    assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let steps = steps(&rig, &run);
    assert!(steps.iter().any(|s| s == "gate-archived 1"), "{steps:?}");
    assert!(rig.worker.inner.calls().contains(&Call::Archive {
        workspace: gate_workspace()
    }));
    assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
}

#[test]
fn a_pr_open_run_whose_build_session_was_not_ended_has_it_ended_by_one_pass() {
    let mut rig = Rig::new();
    let run = pr_open(
        &mut rig,
        &Left {
            session_ended: false,
            gate_archived: true,
        },
    );
    assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let steps = steps(&rig, &run);
    assert!(
        steps.iter().any(|s| s == "build-session-ended"),
        "{steps:?} {report:?}"
    );
    assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
}

#[test]
fn a_cleaned_up_pr_open_run_reaches_the_feedback_path_and_no_gating_step() {
    let mut rig = Rig::new();
    let run = pr_open(&mut rig, &CLEAN);
    assert!(!gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    let before = steps(&rig, &run);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.iter().any(|s| s.starts_with("feedback: ")), "{said:?}");
    assert!(!said.iter().any(|s| s.contains("gate: ")), "{said:?}");
    let after = steps(&rig, &run);
    assert!(
        !after[before.len()..]
            .iter()
            .any(|s| s.starts_with("gate-") || s.starts_with("build-session-")),
        "{after:?}"
    );
}

#[test]
fn a_pr_open_run_with_a_feedback_round_pending_is_not_handed_to_the_gate() {
    let mut rig = Rig::new();
    let run = pr_open(
        &mut rig,
        &Left {
            session_ended: true,
            gate_archived: false,
        },
    );
    write(
        &rig,
        &run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: format!("fac/{ISSUE}-1"),
            items: vec!["a".into()],
            left: vec![],
            message: "fix it".into(),
        },
    );
    let events = rig.ledger.read(&run).unwrap();
    assert!(gating::pr_open_unfinished(&events));
    assert!(feedback::round_pending(&events));
    let report = pass_reviewed(&mut rig);
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.iter().any(|s| s.starts_with("feedback: ")), "{said:?}");
    assert!(!said.iter().any(|s| s.contains("gate: ")), "{said:?}");
    let steps = steps(&rig, &run);
    assert!(!steps.iter().any(|s| s == "gate-archived 1"), "{steps:?}");
}
