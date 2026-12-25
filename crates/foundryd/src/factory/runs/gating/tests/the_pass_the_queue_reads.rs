use super::council::{Flow, NEXT, begin, one_small_change, passed};
use super::review_sessions::review_session::{Flow as Gated, result};
use super::*;
use crate::factory::config::Review;
use crate::factory::council::FileFact;
use crate::factory::receipt::NeedsPerson;
use crate::factory::runs::gating::{GatePass, gate_pass, reviewed_files};
use crate::factory::worker::ReviewState;

const NEEDS: &str = "criterion: It works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\nreason: needs a person: a person opens the page\n";

fn councilled() -> Flow {
    let mut flow = begin(Review::Council);
    assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: 12 });
    flow
}

fn recorded_with(facts: &str) -> Vec<RunEvent> {
    let flow = councilled();
    let mut events = flow.rig.events(&flow.run);
    let good = format!("\"{}\"", one_small_change());
    let mut changed = 0;
    for event in &mut events {
        let Some(step) = event.data["step"].as_str() else {
            continue;
        };
        if step.contains(&good) {
            changed += 1;
            event.data["step"] = step.replace(&good, facts).into();
        }
    }
    assert_eq!(changed, 1);
    events
}

fn gated(receipt: &str) -> Gated {
    let mut flow = Gated::ci();
    flow.started_with(receipt);
    let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
    assert_eq!(step, GateStep::Passed { pr: 12 });
    flow
}

fn of(flow: &Gated, review: Review) -> GatePass {
    gate_pass(&flow.rig.events(&flow.run), review).unwrap()
}

#[test]
fn the_files_are_those_the_passing_council_read() {
    let flow = councilled();
    let events = flow.rig.events(&flow.run);
    let files = reviewed_files(&events, 1, HEAD).unwrap();
    assert_eq!(
        files,
        [FileFact {
            old_path: "src/lib.rs".into(),
            new_path: "src/lib.rs".into(),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
            status: 'M',
            additions: Some(3),
            deletions: Some(1),
        }]
    );
    assert_eq!(reviewed_files(&events, 1, NEXT), None);
    assert_eq!(reviewed_files(&events, 2, HEAD), None);
    assert_eq!(reviewed_files(&[], 1, HEAD), None);
}

#[test]
fn files_that_were_not_recorded_or_cannot_be_read_are_not_an_empty_list() {
    for facts in ["null", "\"3a31\""] {
        let events = recorded_with(facts);
        assert!(
            gate_pass(&events, Review::Council).unwrap().reviewed,
            "{facts}"
        );
        assert_eq!(reviewed_files(&events, 1, HEAD), None, "{facts}");
    }
}

#[test]
fn a_council_that_passed_the_head_is_the_review_only_where_the_council_is_configured() {
    let flow = councilled();
    let events = flow.rig.events(&flow.run);
    let reviewed = |review| gate_pass(&events, review).unwrap().reviewed;
    assert!(reviewed(Review::Council));
    assert!(!reviewed(Review::ReviewGate));
    assert!(!reviewed(Review::Shadow));
    assert!(!reviewed(Review::Off));
}

#[test]
fn review_gate_is_the_review_with_a_shadow_and_without_one() {
    let flow = gated(NEEDS);
    assert!(of(&flow, Review::ReviewGate).reviewed);
    assert!(of(&flow, Review::Shadow).reviewed);
    assert!(!of(&flow, Review::Council).reviewed);
}

#[test]
fn the_pass_names_its_head_and_what_a_person_must_still_check() {
    let pass = of(&gated(NEEDS), Review::ReviewGate);
    assert_eq!(pass.head, HEAD);
    assert_eq!(pass.attempt, 1);
    assert_eq!(
        pass.needs_person,
        Some(vec![NeedsPerson {
            criterion: "It works.".into(),
            what: "a person opens the page".into(),
        }])
    );
    let nothing = gated(super::gate_sessions::gate_session_in_ci::PASSING);
    assert_eq!(
        of(&nothing, Review::ReviewGate).needs_person,
        Some(Vec::new())
    );
}

#[test]
fn a_receipt_that_cannot_be_read_is_not_one_that_needs_nobody() {
    let flow = gated(NEEDS);
    flow.rig
        .step(&flow.run, "gate-receipt-needs-person 1 not json");
    assert_eq!(of(&flow, Review::ReviewGate).needs_person, None);
}

#[test]
fn a_run_that_is_not_at_its_open_pull_request_has_no_pass() {
    let mut flow = begin(Review::Council);
    flow.started();
    let events = flow.rig.events(&flow.run);
    assert_eq!(gate_pass(&events, Review::Council), None);
}
