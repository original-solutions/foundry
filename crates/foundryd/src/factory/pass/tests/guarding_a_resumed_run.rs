use foundry_proto::factory::{
    HeldResume, HeldResumeState, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState,
};
use foundry_proto::ids::SessionId;

use super::*;
use crate::factory::ledger::testing::put_resume_ask;

fn ask_for(rig: &Rig, run: &RunId, state: ResumeState) {
    rig.worker
        .inner
        .on_resume_session(Err(crate::factory::worker::ResumeRefused::Unreachable(
            "no answer".into(),
        )));
    put_resume_ask(
        &rig.ledger,
        me(),
        1,
        ResumeAsk {
            run: run.clone(),
            generation: 1,
            session: SessionId::random(),
            asked_by: ResumeAsker::Card { machine: me() },
            message: None,
            state,
            used: Vec::new(),
            public_reason: false,
        },
    );
}

fn stuck_mid_stop(rig: &Rig) -> RunId {
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(5, 1, State::Stuck);
    rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
    run
}

fn reconciled(report: &PassReport, run: &RunId) -> bool {
    report
        .runs
        .iter()
        .any(|(r, said)| r == run && said.starts_with("reconcile:"))
}

#[test]
fn a_run_whose_ask_is_starting_is_not_reconciled() {
    let mut rig = Rig::new();
    let run = stuck_mid_stop(&rig);
    rig.hub.edit(5, |i| i.labels = vec!["factory:stuck".into()]);
    ask_for(&rig, &run, ResumeState::Starting);
    let report = rig.pass();
    assert!(!reconciled(&report, &run), "{report:?}");
}

fn failed_ask(rig: &Rig, run: &RunId, state: ResumeState) {
    ask_for(rig, run, state);
}

fn card_reason(rig: &mut Rig, run: &RunId) -> String {
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    rig.status()
        .held_up
        .into_iter()
        .find(|held| held.run == *run)
        .unwrap_or_else(|| panic!("{run} is not held up"))
        .reason
}

#[test]
fn the_card_reason_of_a_run_whose_ask_failed_says_to_set_ready() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
    failed_ask(
        &rig,
        &run,
        ResumeState::Failed {
            cause: ResumeFailure::Gone,
            reason: Some("The conversation is gone.".into()),
        },
    );
    assert_eq!(
        card_reason(&mut rig, &run),
        crate::factory::messages::resume_failed("gone", "The conversation is gone.")
    );
}

#[test]
fn the_card_reason_of_a_run_whose_ask_is_deleted_or_starting_is_its_own() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
    let own = card_reason(&mut rig, &run);
    failed_ask(&rig, &run, ResumeState::Starting);
    assert_eq!(card_reason(&mut rig, &run), own);
    failed_ask(&rig, &run, ResumeState::Deleted);
    assert_eq!(card_reason(&mut rig, &run), own);
}

fn card_resume(rig: &mut Rig, run: &RunId) -> Option<HeldResume> {
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    rig.status()
        .held_up
        .into_iter()
        .find(|held| held.run == *run)
        .unwrap_or_else(|| panic!("{run} is not held up"))
        .resume
}

#[test]
fn the_card_of_a_stuck_run_carries_its_ask_state_and_version() {
    for (state, shown) in [
        (ResumeState::Starting, HeldResumeState::Starting),
        (
            ResumeState::Failed {
                cause: ResumeFailure::Gone,
                reason: None,
            },
            HeldResumeState::Failed,
        ),
    ] {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run =
            super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
        ask_for(&rig, &run, state);
        let version = rig
            .ledger
            .resume_asks()
            .read(&run)
            .unwrap()
            .expect("the ask is stored")
            .version;
        assert_eq!(
            card_resume(&mut rig, &run),
            Some(HeldResume {
                state: shown,
                version
            })
        );
    }
}

#[test]
fn the_card_of_a_stuck_run_with_no_live_ask_carries_no_resume() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = super::the_held_up_runs_of_the_status::held_up_run(&rig, 5, 1, State::Stuck, "one");
    assert_eq!(card_resume(&mut rig, &run), None);
    ask_for(&rig, &run, ResumeState::Deleted);
    assert_eq!(card_resume(&mut rig, &run), None);
}

#[test]
fn a_run_whose_ask_is_deleted_is_reconciled() {
    let mut rig = Rig::new();
    let run = stuck_mid_stop(&rig);
    ask_for(&rig, &run, ResumeState::Deleted);
    let report = rig.pass();
    assert!(reconciled(&report, &run), "{report:?}");
}
