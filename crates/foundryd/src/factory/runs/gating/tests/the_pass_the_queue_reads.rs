use super::council::{Flow, begin, passed};
use super::review_sessions::review_session::{Flow as Gated, result};
use super::*;
use crate::factory::config::Review;
use crate::factory::runs::gating::{GatePass, passed_by};
use crate::factory::worker::ReviewState;

const NEEDS: &str = "criterion: It works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\nreason: needs a person: a person opens the page\n";

fn councilled() -> Flow {
    let mut flow = begin(Review::Council);
    assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: 12 });
    flow
}

fn gated(receipt: &str) -> Gated {
    let mut flow = Gated::ci();
    flow.started_with(receipt);
    let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
    assert_eq!(step, GateStep::Passed { pr: 12 });
    flow
}

fn of(flow: &Gated, review: Review) -> GatePass {
    passed_by(&flow.rig.events(&flow.run), review).unwrap()
}

#[test]
fn a_council_that_passed_the_head_is_the_review_only_where_the_council_is_configured() {
    let flow = councilled();
    let events = flow.rig.events(&flow.run);
    let reviewed = |review| passed_by(&events, review).unwrap().reviewed;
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
fn the_pass_names_its_attempt_and_its_head() {
    let pass = of(&gated(NEEDS), Review::ReviewGate);
    assert_eq!(pass.head, HEAD);
    assert_eq!(pass.attempt, 1);
}

#[test]
fn a_run_that_is_not_at_its_open_pull_request_has_no_pass() {
    let mut flow = begin(Review::Council);
    flow.started();
    let events = flow.rig.events(&flow.run);
    assert_eq!(passed_by(&events, Review::Council), None);
}
