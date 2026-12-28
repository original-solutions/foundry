use super::council;
use super::gate_sessions::gate_session_in_ci::{gsession, on, starts};
use super::review_sessions::review_session::Flow;
use super::*;
use crate::factory::config::Review;
use crate::factory::runs::testing::codex_choice;
use foundry_proto::factory::{FactorySettings, Provider};

fn fleets(rig: &Rig) -> (String, String) {
    (
        rig.settings.fleet.model.clone(),
        rig.settings.fleet.effort.clone(),
    )
}

#[test]
fn a_gate_session_starts_on_the_fleets_model_and_effort_while_builds_are_on_codex() {
    let (mut rig, run, _hub) = on();
    rig.settings.fleet.codex = Some(codex_choice());
    rig.worker.on_create(Ok(gate_ws(1)));
    rig.worker.on_start_session(Ok(gsession(1)));
    assert_eq!(go(&rig, &run), GateStep::Running);
    let started: Vec<(String, String)> = starts(&rig)
        .into_iter()
        .map(|call| match call {
            Call::StartGateSession { model, effort, .. } => (model, effort),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(started, [fleets(&rig)]);
}

#[test]
fn a_review_session_starts_on_the_fleets_model_and_effort_while_builds_are_on_codex() {
    let mut flow = Flow::ci();
    flow.rig.settings.fleet.codex = Some(codex_choice());
    flow.started();
    let started: Vec<(String, String)> = flow
        .rig
        .worker
        .review_starts()
        .into_iter()
        .map(|start| (start.model, start.effort))
        .collect();
    assert_eq!(started, [fleets(&flow.rig)]);
}

#[test]
fn a_council_seat_with_no_model_starts_on_the_fleets_model_and_effort_while_builds_are_on_codex() {
    let mut flow = council::begin(Review::Council);
    flow.settings.factory = Some(FactorySettings {
        model: "sonnet".into(),
        effort: "low".into(),
        codex: Some(codex_choice()),
        ..FactorySettings::default()
    });
    flow.started();
    let starts = flow.rig.worker.council_starts();
    assert_eq!(starts.len(), 1);
    for seat in &starts[0].seats {
        assert_eq!(
            (seat.provider, seat.model.as_str(), seat.effort.as_str()),
            (Provider::Claude, "sonnet", "low"),
            "{:?}",
            seat.lens
        );
    }
}
