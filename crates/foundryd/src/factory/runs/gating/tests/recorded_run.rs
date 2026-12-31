use super::*;
use crate::factory::runs::building::{self, BuildStep};
use crate::factory::runs::start::{self, ClaimOutcome, StartStep, Wait};
use crate::sessions::turns::TurnText;

const RECORDED: &str = include_str!("../../../../../tests/fixtures/runner/played_run.json");

fn workspaces(rig: &Rig) -> Vec<Value> {
    rig.worker
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Create { request, .. } => Some(serde_json::to_value(request).unwrap()),
            _ => None,
        })
        .collect()
}

fn played() -> Value {
    let mut rig = Rig::new();
    let hub = install(&mut rig);
    rig.sim.set_pull(
        12,
        SimPull {
            state: "OPEN",
            draft: true,
            head: BRANCH.into(),
            base: "main".into(),
            cross: false,
        },
    );
    rig.worker.on_create(Ok(workspace()));
    rig.worker.on_start_session(Ok(session()));
    let run = match start::claim(
        &rig.ctx(),
        &shared(),
        ISSUE.into(),
        Target::Machine(rig.machine),
    )
    .unwrap()
    {
        ClaimOutcome::Claimed { run } => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        start::advance(&rig.ctx(), &run, &shared()).unwrap(),
        StartStep::Waiting(Wait::Workspace)
    );
    rig.view = StoreView::builder()
        .online(rig.machine)
        .workspace(workspace_record(rig.machine, workspace(), BRANCH))
        .build();
    assert_eq!(
        start::advance(&rig.ctx(), &run, &shared()).unwrap(),
        StartStep::Started { session: session() }
    );
    show(&mut rig, &run, SessionState::Idle, 1, &[]);
    rig.worker.on_turn(Ok(TurnText {
        message: format!("Built.\nFACTORY-DONE: {URL12}"),
        question: None,
        api_error: None,
    }));
    let built = building::advance(&rig.ctx(), &run).unwrap();
    assert!(matches!(built, BuildStep::ReadyForGate { .. }), "{built:?}");
    let passed = gated(&mut rig, &run, 0, PASS_TAIL);
    assert!(matches!(passed, GateStep::Passed { .. }), "{passed:?}");
    drop(hub);
    json!({
        "run": run,
        "ledger": rig.events(&run),
        "workspaces": workspaces(&rig),
        "writes": rig.sim.writes(),
        "comments": rig.sim.comments(),
    })
}

#[test]
fn a_github_run_played_whole_writes_the_ledger_branches_and_comments_recorded() {
    let played = format!("{}\n", serde_json::to_string_pretty(&played()).unwrap());
    if std::env::var_os("FOUNDRY_BLESS").is_some_and(|bless| bless == "1") {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/runner/played_run.json");
        std::fs::write(path, &played).unwrap();
        return;
    }
    assert_eq!(played, RECORDED);
}
