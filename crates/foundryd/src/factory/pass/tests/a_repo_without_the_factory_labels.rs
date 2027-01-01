use super::*;

fn only_ready_exists(rig: &Rig) {
    rig.hub.lock().missing_labels = State::ALL
        .iter()
        .filter(|state| **state != State::Ready)
        .map(|state| state.label().to_owned())
        .collect();
}

fn calls_with(rig: &Rig, needle: &str) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|call| call.join(" ").contains(needle))
        .count()
}

#[test]
fn its_first_ready_issue_is_claimed_and_gets_the_triage_label() {
    let mut rig = Rig::new();
    only_ready_exists(&rig);
    rig.hub.ready(5);

    let report = rig.pass();

    assert_eq!(report.failed, None);
    assert_eq!(rig.claimed_issues(), vec![5]);
    assert_eq!(rig.hub.labels(5), ["factory:triage"]);
}

#[test]
fn a_project_with_no_issue_gets_every_label_so_a_person_can_pick_ready() {
    let mut rig = Rig::new();
    rig.hub.lock().missing_labels = State::ALL.iter().map(|s| s.label().to_owned()).collect();

    rig.pass();

    assert!(rig.hub.lock().missing_labels.is_empty());
}

#[test]
fn labels_that_cannot_be_made_end_the_pass_and_leave_the_issue_ready_for_the_next() {
    let mut rig = Rig::new();
    only_ready_exists(&rig);
    rig.hub.ready(5);
    rig.hub.lock().failures.push(("label create".into(), 1));

    let report = rig.pass();

    assert!(report.failed.unwrap().contains("injected failure"));
    assert_eq!(rig.hub.labels(5), ["factory:ready"]);
    assert!(rig.claimed_issues().is_empty());

    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn the_labels_are_read_once_and_not_on_each_pass() {
    let mut rig = Rig::new();
    rig.pass();
    rig.pass();

    assert_eq!(calls_with(&rig, "/labels?per_page=100"), 1);
    assert_eq!(calls_with(&rig, "label create"), 0);
}
