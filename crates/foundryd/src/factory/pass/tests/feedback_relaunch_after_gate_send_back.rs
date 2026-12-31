use super::*;
use crate::factory::runs::progress::pending_relaunch;

#[test]
fn a_feedback_relaunched_run_sent_back_by_the_gate_advances_on_turn_two() {
    let mut rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let feedback_workspace = WorkspaceId(uuid::Uuid::from_u128(0x59));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let feedback_session = SessionId(uuid::Uuid::from_u128(0x5a));
    let gate_workspace = WorkspaceId(uuid::Uuid::from_u128(0x6b7));
    let cause = Cause::new(CauseStep::Start, "test");
    let write = |event: &Event| {
        rig.ledger.write(&run, event, &cause).unwrap();
    };
    write(&Event::StepChanged {
        step: format!("workspace-created {workspace}"),
    });
    write(&Event::SessionLaunched {
        thread_id: session.to_string(),
        worktree: Some(workspace.to_string()),
        branch: Some("fac/5-1".into()),
        model_instance: None,
        model: None,
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: Some("Issue 5".into()),
    });
    write(&Event::PrOpened {
        pr: 12,
        url: format!("https://github.com/{REPO}/pull/12"),
    });
    write(&Event::StateChanged {
        from: State::Building,
        to: State::PrOpen,
    });
    write(&Event::FeedbackRelaunching {
        n: 1,
        branch: "fac/5-1".into(),
        items: vec!["review:11".into()],
        left: vec![],
        message: "Fix it".into(),
    });
    write(&Event::StateChanged {
        from: State::PrOpen,
        to: State::Building,
    });
    write(&Event::FeedbackRelaunching {
        n: 1,
        branch: "fac/5-1".into(),
        items: vec!["review:11".into()],
        left: vec![],
        message: "Fix it".into(),
    });
    write(&Event::StepChanged {
        step: format!("feedback-workspace 1 {feedback_workspace}"),
    });
    write(&Event::SessionLaunched {
        thread_id: feedback_session.to_string(),
        worktree: Some(feedback_workspace.to_string()),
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
    });
    write(&Event::PrOpened {
        pr: 12,
        url: format!("https://github.com/{REPO}/pull/12"),
    });
    write(&Event::StepChanged {
        step: "turn-read 1".into(),
    });
    write(&Event::StepChanged {
        step: "gate-sending 2 1".into(),
    });
    write(&Event::GateSentBack {
        attempt: 2,
        run_ordinal: 1,
    });

    let events = rig.ledger.read(&run).unwrap();
    let seen = read_progress(&events);
    assert_eq!(pending_relaunch(&seen), None);
    assert!(!relaunching(&seen, &events));

    rig.hub.issue(5, &["factory:building"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(
            builder_machine(),
            feedback_workspace,
            "fac/5-1-f1",
        ))
        .session(
            session_record(
                builder_machine(),
                feedback_session,
                feedback_workspace,
                SessionState::Idle,
            )
            .at(5),
        )
        .turn(SessionTurn {
            session: feedback_session,
            workspace: feedback_workspace,
            project: project_id(),
            turn: 2,
            prompts: 2,
            question: false,
        })
        .build();
    rig.worker.inner.on_turn(Ok(TurnText {
        message: format!("Fixed.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
        question: None,
        api_error: None,
    }));
    rig.worker.inner.on_create(Ok(gate_workspace));

    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");

    let status = rig.status();
    let listed = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("the building run");
    assert!(!listed.relaunching, "{listed:?}");

    let lines: Vec<String> = rig
        .ledger
        .read(&run)
        .unwrap()
        .iter()
        .map(|event| match event.data["step"].as_str() {
            Some(step) if event.event == "step_changed" => step.to_owned(),
            _ => event.event.clone(),
        })
        .collect();
    assert!(lines.iter().any(|line| line == "turn-read 2"), "{lines:?}");
    assert_eq!(
        lines.iter().filter(|line| *line == "pr_opened").count(),
        3,
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("gate-requested ")),
        "{lines:?}"
    );
}
