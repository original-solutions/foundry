use super::a_reported_pull_request_cut_off_at_work::gated;
use super::*;

const FAIL_TAIL: &str =
    "$ cargo test\nthread panicked: boom\nsetup failed: cargo test exited 101\n";

fn gate_terminal() -> TerminalId {
    TerminalId(uuid::Uuid::from_u128(0x6a8))
}

fn show(rig: &mut Rig, state: SessionState, turn: u64, version: u64, gate_exit: Option<i32>) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, state).at(version))
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn,
            prompts: turn,
            question: false,
        });
    if let Some(code) = gate_exit {
        let gate = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
        view = view
            .workspace(
                workspace_record(builder_machine(), gate, "fac/5-1-g1").with(|w| {
                    w.branch = String::new();
                    w.setup = Some(gate_terminal());
                }),
            )
            .terminal(Record {
                owner: builder_machine(),
                version: 1,
                deleted: false,
                body: foundry_proto::record::Terminal {
                    id: gate_terminal(),
                    workspace: gate,
                    state: TerminalState::Exited,
                    exit_code: Some(code),
                },
            });
    }
    rig.view = view.build();
}

fn lines(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .map(|event| match event.data["step"].as_str() {
            Some(step) if event.event == "step_changed" => step.to_owned(),
            _ => event.event.clone(),
        })
        .collect()
}

fn at(lines: &[String], line: &str) -> usize {
    lines
        .iter()
        .position(|l| l == line)
        .unwrap_or_else(|| panic!("no {line} in {lines:?}"))
}

fn sent_back_lost(rig: &mut Rig) -> RunId {
    let run = gated(rig);
    show(rig, SessionState::Idle, 1, 3, Some(101));
    rig.worker.inner.on_tail(Ok(FAIL_TAIL.into()));
    rig.worker.inner.on_send(Err(SendRefused::Failed {
        reason: "message 1 is queued and not typed yet".into(),
        prompts: Some(1),
    }));
    let report = rig.pass();
    let said = format!("{report:?}");
    assert!(said.contains("queued and not typed yet"), "{said}");
    let sent = lines(rig, &run);
    assert!(sent.iter().any(|l| l == "gate-sending 1 1"), "{sent:?}");
    assert!(!sent.iter().any(|l| l == "gate_sent_back"), "{sent:?}");
    show(rig, SessionState::Working, 1, 4, None);
    rig.pass();
    assert!(!lines(rig, &run).iter().any(|l| l == "turn-read 2"));
    run
}

fn done_at_turn_two(rig: &mut Rig, state: SessionState) {
    show(rig, state, 2, 5, None);
    for _ in 0..2 {
        rig.worker.inner.on_turn(Ok(TurnText {
            message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
            question: None,
            api_error: None,
        }));
    }
    rig.worker
        .inner
        .on_send(Err(SendRefused::CountRose { now: 2 }));
    rig.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x6b7))));
}

fn gated_again(rig: &mut Rig, run: &RunId) -> Vec<String> {
    for _ in 0..3 {
        rig.pass();
        let lines = lines(rig, run);
        if lines.iter().any(|l| l.starts_with("gate-requested 2 ")) {
            return lines;
        }
    }
    panic!("attempt 2 was never gated: {:?}", lines(rig, run));
}

#[test]
fn an_idle_sessions_next_report_is_read_after_the_send_back_and_goes_to_the_gate() {
    let mut rig = Rig::new();
    let run = sent_back_lost(&mut rig);
    done_at_turn_two(&mut rig, SessionState::Idle);
    let lines = gated_again(&mut rig, &run);
    assert!(
        at(&lines, "gate_sent_back") < at(&lines, "turn-read 2"),
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| *l == "pr_opened").count(),
        2,
        "{lines:?}"
    );
}

#[test]
fn a_failed_sessions_unfinished_turn_goes_to_resume_after_the_send_is_recorded_taken() {
    let mut rig = Rig::new();
    let run = sent_back_lost(&mut rig);
    show(&mut rig, SessionState::Failed, 2, 5, None);
    for _ in 0..3 {
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still working on the failing test.".into(),
            question: None,
            api_error: None,
        }));
    }
    for _ in 0..3 {
        rig.pass();
        if lines(&rig, &run).iter().any(|l| l == "session_interrupted") {
            break;
        }
    }
    let lines = lines(&rig, &run);
    assert!(
        at(&lines, "gate_sent_back") < at(&lines, "session_interrupted"),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("gate-requested 2 ")),
        "{lines:?}"
    );
}

#[test]
fn a_finished_sessions_last_report_is_read_after_the_send_is_recorded_taken() {
    let mut rig = Rig::new();
    let run = sent_back_lost(&mut rig);
    done_at_turn_two(&mut rig, SessionState::Finished);
    let lines = gated_again(&mut rig, &run);
    assert!(
        at(&lines, "gate_sent_back") < at(&lines, "turn-read 2"),
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| *l == "pr_opened").count(),
        2,
        "{lines:?}"
    );
}
