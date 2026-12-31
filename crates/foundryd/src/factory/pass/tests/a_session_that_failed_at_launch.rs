use std::time::Duration;

use super::*;
use crate::factory::runs::progress::UNREACHABLE_FOR;

fn workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x614))
}

fn session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x6140))
}

fn stranded(rig: &mut Rig) -> RunId {
    let run = RunId::new(REPO, 5, 1).unwrap();
    let start = Cause::new(CauseStep::Start, "test");
    let write = |event: Event, cause: &Cause| {
        rig.ledger.write(&run, &event, cause).unwrap();
    };
    let step = |text: String| Event::StepChanged { step: text };
    write(step(format!("approved {LABELED_AT}")), &start);
    write(
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        &start,
    );
    write(
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        &start,
    );
    write(step("launch-model opus".into()), &start);
    write(step("workspace-requested fac/5-1".into()), &start);
    write(step(format!("workspace-created {}", workspace())), &start);
    write(step("approval-rechecked".into()), &start);
    write(step("launch-sending".into()), &start);
    write(
        Event::SessionLaunched {
            thread_id: session().to_string(),
            worktree: Some(workspace().to_string()),
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Issue 5".into()),
        },
        &start,
    );
    write(
        Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
        &Cause::new(CauseStep::Start, "session-started"),
    );
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), builder_held())
        .workspace(
            workspace_record(builder_machine(), workspace(), "fac/5-1")
                .at(4)
                .gone(),
        )
        .session(
            session_record(
                builder_machine(),
                session(),
                workspace(),
                SessionState::Failed,
            )
            .at(3),
        )
        .build();
    rig.hub.issue(5, &["factory:building"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    run
}

fn holding(rig: &Rig, run: &RunId) -> bool {
    rig.ledger
        .runs(REPO)
        .unwrap()
        .iter()
        .any(|info| info.id == *run && holds_slot(info))
}

fn finished(rig: &Rig, run: &RunId) -> bool {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .any(|event| event.event == "finished")
}

fn stuck_code(rig: &Rig, run: &RunId) -> Option<serde_json::Value> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .find(|event| event.event == "stuck")
        .and_then(|event| event.cause)
        .map(|cause| cause["reason"].clone())
}

fn passes(rig: &mut Rig, run: &RunId) -> Vec<String> {
    let mut said = Vec::new();
    let mut waited = Duration::ZERO;
    loop {
        let report = rig.pass();
        said.extend(
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, s)| s.clone()),
        );
        if finished(rig, run) || waited >= UNREACHABLE_FOR {
            return said;
        }
        rig.clock.advance(Duration::from_secs(60));
        waited += Duration::from_secs(60);
    }
}

#[test]
fn goes_stuck_within_15_minutes_whatever_the_probe_answers_and_lets_its_slot_go() {
    let answers: [(&str, Option<WorkerError>); 4] = [
        ("a turn the owner has", None),
        (
            "never written",
            Some(WorkerError::NotWritten("turn 1 will not be written".into())),
        ),
        (
            "failed",
            Some(WorkerError::Failed(
                "the owner runs an older Foundry".into(),
            )),
        ),
        (
            "unreachable",
            Some(WorkerError::Unreachable("timed out".into())),
        ),
    ];
    for (case, answer) in answers {
        let mut rig = Rig::new();
        let run = stranded(&mut rig);
        assert!(holding(&rig, &run), "{case}");
        for _ in 0..=UNREACHABLE_FOR.as_secs() / 60 + 1 {
            rig.worker.inner.on_turn(match &answer {
                None => Ok(TurnText {
                    message: String::new(),
                    question: None,
                    api_error: None,
                }),
                Some(error) => Err(error.clone()),
            });
        }
        let said = passes(&mut rig, &run);
        assert!(finished(&rig, &run), "{case}: {said:?}");
        assert!(!holding(&rig, &run), "{case}: {said:?}");
        assert_eq!(
            stuck_code(&rig, &run),
            Some(serde_json::Value::from("session-failed-at-launch")),
            "{case}: {said:?}"
        );
        assert_eq!(rig.hub.labels(5), ["factory:stuck"], "{case}");
        assert!(
            !rig.ledger
                .read(&run)
                .unwrap()
                .iter()
                .any(|event| event.event == "session_interrupted"),
            "{case}: no resume is spent"
        );
    }
}
