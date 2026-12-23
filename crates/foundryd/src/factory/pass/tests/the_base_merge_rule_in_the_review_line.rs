use super::following_a_building_run::building_with_report;
use super::one_machine_s_session_limit_across_projects::{builder_at, session_5};
use super::*;
use crate::factory::github::Gh;

const RULE: &str = "Merge the base branch only when your branch conflicts with it, when a required check failed because of a change on it, or when you need code that landed there, not each time it moves. Check for a conflict once, just before you report. After a merge, compile and run only the tests that cover the files the merge conflicted in and the files you changed. This replaces any rule in the skill to merge whenever the base moves.";

struct RedCheck(Arc<Hub>);

impl Gh for RedCheck {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if !args.iter().any(|arg| arg.contains("/check-runs")) {
            return self.0.gh(args);
        }
        Ok(serde_json::json!([{
            "name": "ci",
            "status": "completed",
            "conclusion": "failure",
            "html_url": null,
        }])
        .to_string())
    }

    fn label_writes(&self, repo: &str) -> u64 {
        self.0.label_writes(repo)
    }
}

fn started(rig: &Rig) -> Vec<String> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::StartSession { first, .. } => first.body,
            _ => None,
        })
        .collect()
}

#[test]
fn a_claimed_issue_s_first_message_has_it_once_and_only_with_review_on() {
    for on in [true, false] {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review_gate: {on}\n");
        rig.worker.inner.on_start_session(Ok(session_5()));
        rig.view = builder_at(3, 0, true);
        rig.hub.ready(5);
        let report = rig.pass();
        let sent = started(&rig);
        assert_eq!(sent.len(), 1, "{report:?}");
        assert_eq!(
            sent[0].matches(RULE).count(),
            usize::from(on),
            "{}",
            sent[0]
        );
    }
}

fn builder_view() -> crate::factory::worker::FleetViewBuilder {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
}

fn ended_session_shown() -> StoreView {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    builder_view()
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(
            session_record(
                builder_machine(),
                session,
                workspace,
                SessionState::Finished,
            )
            .at(3),
        )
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

fn resume_workspace_shown() -> StoreView {
    let setup = TerminalId(uuid::Uuid::from_u128(0x5e9));
    builder_view()
        .workspace(
            workspace_record(builder_machine(), resume_workspace(), "fac/5-1-r1").with(|w| {
                w.branch = "fac/5-1".into();
                w.setup = Some(setup);
            }),
        )
        .terminal(Record {
            owner: builder_machine(),
            version: 1,
            deleted: false,
            body: foundry_proto::record::Terminal {
                id: setup,
                workspace: resume_workspace(),
                state: TerminalState::Exited,
                exit_code: Some(0),
            },
        })
        .build()
}

fn resume_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x5e8))
}

#[test]
fn a_red_required_check_sent_to_a_resumed_session_has_it_once() {
    let mut rig = Rig::new();
    rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n  required_checks: [ci]\n");
    rig.tracker = Hiding::new(
        Arc::new(RedCheck(rig.hub.clone())),
        Arc::new(|text: &str| text.to_string()),
    );
    let run = building_with_report(&mut rig);
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    let gate = Cause::new(CauseStep::Gate, "gate-passed").attempt(1);
    for event in [
        Event::StepChanged {
            step: "turn-read 1".into(),
        },
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
        Event::StepChanged {
            step: format!("gate-passed {SHA} 1"),
        },
    ] {
        rig.ledger.write(&run, &event, &gate).unwrap();
    }
    rig.worker.inner.on_create(Ok(resume_workspace()));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0x5e7))));
    rig.view = ended_session_shown();
    let mut reports = vec![rig.pass()];
    rig.view = builder_view().build();
    reports.push(rig.pass());
    rig.view = resume_workspace_shown();
    reports.push(rig.pass());
    let sent = started(&rig);
    assert_eq!(sent.len(), 1, "{reports:?}");
    assert!(
        sent[0].contains(crate::factory::messages::GATE_FAILED_AFTER_END),
        "{}",
        sent[0]
    );
    assert!(
        sent[0].contains("A required check did not pass on commit"),
        "{}",
        sent[0]
    );
    assert_eq!(sent[0].matches(RULE).count(), 1, "{}", sent[0]);
}
