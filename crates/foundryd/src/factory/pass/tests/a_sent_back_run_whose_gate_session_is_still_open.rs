use super::following_a_building_run::building_with_report;
use super::*;

const COMMENT: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";

fn gate_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x6a7))
}

fn gate_session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x6e1))
}

fn step(rig: &Rig, run: &RunId, text: &str) {
    rig.ledger
        .write(
            run,
            &Event::StepChanged { step: text.into() },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
}

fn lines(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter(|event| event.event == "step_changed")
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .collect()
}

fn show_idle_at_turn_two(rig: &mut Rig) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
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
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Idle).at(3))
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 2,
            prompts: 2,
            question: false,
        })
        .workspace(workspace_record(
            builder_machine(),
            gate_workspace(),
            "fac/5-1-g1",
        ))
        .session(session_record(
            builder_machine(),
            gate_session(),
            gate_workspace(),
            SessionState::Finished,
        ))
        .build();
}

fn wedged(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    rig.ledger
        .write(
            &run,
            &Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let machine = builder_machine();
    let gate = gate_workspace();
    for text in [
        "turn-read 1".to_owned(),
        format!("gate-session-requested 1 1 {SHA} main {machine} [\"It works.\"]"),
        format!("gate-created 1 {gate}"),
        format!("gate-session-started 1 {}", gate_session()),
        "gate-receipt-passed 1".to_owned(),
        format!("gate-passed {SHA} 16"),
        format!("review-session-requested 1 2 {SHA} {machine} {gate}"),
        "review-session-started 2".to_owned(),
        "gate-ended 2 10".to_owned(),
        "gate-archived 2".to_owned(),
        format!("review-saved 2 open 1 3 {SHA} 1 0 0 {COMMENT}"),
        "gate-failing 1 review".to_owned(),
        "gate-sending 1 1".to_owned(),
        "send-intent gate-failure 1 1 50".to_owned(),
        "send-typed gate-failure 1 1".to_owned(),
    ] {
        step(rig, &run, &text);
    }
    rig.ledger
        .write(
            &run,
            &Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    show_idle_at_turn_two(rig);
    for _ in 0..2 {
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
    }
    assert!(gating::gate_running(&rig.ledger.read(&run).unwrap()));
    run
}

#[test]
fn the_gate_workspace_is_archived_and_the_next_pass_reads_the_sessions_next_turn() {
    let mut rig = Rig::new();
    let run = wedged(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let after_archive = lines(&rig, &run);
    assert!(
        after_archive.iter().any(|l| l == "gate-archived 1"),
        "{after_archive:?}"
    );
    assert!(
        !after_archive.iter().any(|l| l == "turn-read 2"),
        "{after_archive:?}"
    );
    assert!(rig.worker.inner.calls().contains(&Call::Archive {
        workspace: gate_workspace()
    }));
    assert!(!gating::gate_running(&rig.ledger.read(&run).unwrap()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let read = lines(&rig, &run);
    assert!(
        read.iter().any(|l| l == "turn-read 2"),
        "{read:?} {report:?}"
    );
}
