use super::*;
use crate::factory::runs::testing::{ON_CODEX, codex_choice, first_codex_key};
use foundry_proto::factory::Provider;

fn resumed_with(before: Vec<Event>, codex: bool) -> (Rig, RunId) {
    let mut rig = Rig::new();
    first_codex_key(&mut rig.shared);
    if codex {
        rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    }
    let run = stuck_after_a_pull_request_with(&rig, 7, before);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    (rig, next_run(&run))
}

fn launch_steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .filter(|step| step.starts_with("launch-"))
        .collect()
}

fn on_codex() -> Vec<Event> {
    vec![Event::StepChanged {
        step: ON_CODEX.into(),
    }]
}

#[test]
fn a_resumed_codex_run_keeps_its_agent_in_the_new_attempts_ledger_alone() {
    let (rig, next) = resumed_with(on_codex(), false);
    assert_eq!(rig.worker.inner.started_providers(), [Provider::Codex]);
    assert_eq!(launch_steps(&rig, &next), [ON_CODEX]);
}

#[test]
fn a_resumed_claude_run_stays_on_claude_after_settings_turn_to_codex() {
    let (rig, next) = resumed_with(Vec::new(), true);
    assert_eq!(rig.worker.inner.started_providers(), [Provider::Claude]);
    assert_eq!(launch_steps(&rig, &next), Vec::<String>::new());
}
