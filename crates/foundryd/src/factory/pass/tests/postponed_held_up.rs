use super::director::{DIRECTOR, LEFT_LABEL, Stop, directed, drafting, record, state_of, stopped};
use super::the_held_up_runs_of_the_status::held_up_run;
use super::*;

fn held(rig: &Rig) -> Vec<RunId> {
    rig.status().held_up.into_iter().map(|h| h.run).collect()
}

#[test]
fn a_needs_info_run_whose_issue_is_postponed_is_not_held_up() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:needs-info", "postponed"]);
    held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
    rig.hub.issue(6, &["factory:needs-info", "Postponed"]);
    held_up_run(&rig, 6, 1, State::NeedsInfo, "Which login?");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(held(&rig).is_empty(), "{:?}", held(&rig));
}

#[test]
fn a_stuck_run_whose_issue_is_postponed_is_not_held_up() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck", "postponed"]);
    held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(held(&rig).is_empty(), "{:?}", held(&rig));
}

#[test]
fn a_label_that_only_starts_with_postponed_keeps_the_run_held_up() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:needs-info", "postponed-later"]);
    let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
    rig.pass();
    assert_eq!(held(&rig), vec![run]);
}

#[test]
fn postponing_lets_the_run_go_and_unpostponing_holds_it_up_again() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:needs-info"]);
    let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
    rig.pass();
    assert_eq!(held(&rig), vec![run.clone()]);
    rig.hub
        .edit(5, |issue| issue.labels.push("postponed".into()));
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert!(held(&rig).is_empty(), "{:?}", held(&rig));
    rig.hub
        .edit(5, |issue| issue.labels.retain(|label| label != "postponed"));
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert_eq!(held(&rig), vec![run]);
}

#[test]
fn past_the_cut_a_run_whose_issue_is_postponed_is_not_held_up() {
    let mut rig = Rig::new();
    for n in 1..=200 {
        rig.hub.issue(n, &["factory:needs-info"]);
    }
    rig.hub.issue(300, &["factory:needs-info", "postponed"]);
    held_up_run(&rig, 300, 1, State::NeedsInfo, "Which login?");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(held(&rig).is_empty(), "{:?}", held(&rig));
    let read = rig
        .hub
        .calls()
        .iter()
        .filter(|args| args.join(" ").contains("resource(url:"))
        .count();
    assert_eq!(
        read, 1,
        "the issue past the cut is read, and judged postponed"
    );
}

#[test]
fn a_postponed_issue_in_a_cut_listing_is_not_read_again() {
    let mut rig = Rig::new();
    for n in 1..=201 {
        rig.hub.issue(n, &["factory:needs-info"]);
    }
    rig.hub
        .edit(5, |issue| issue.labels.push("postponed".into()));
    held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(held(&rig).is_empty(), "{:?}", held(&rig));
    let read: Vec<Vec<String>> = rig
        .hub
        .calls()
        .into_iter()
        .filter(|args| args.join(" ").contains("resource(url:"))
        .collect();
    assert!(read.is_empty(), "{read:?}");
}

#[test]
fn the_director_writes_no_record_for_a_run_whose_issue_is_postponed() {
    let mut rig = Rig::new();
    drafting(&mut rig);
    rig.hub.issue(5, &["factory:needs-info", "postponed"]);
    let run = stopped(&rig, 5, 1, Stop::default());
    directed(&mut rig, DIRECTOR);
    assert_eq!(record(&rig, &run), None);
}

#[test]
fn a_waiting_director_record_dies_once_its_issue_is_postponed() {
    let mut rig = Rig::new();
    drafting(&mut rig);
    rig.hub.issue(5, &["factory:needs-info"]);
    let run = stopped(&rig, 5, 1, Stop::default());
    directed(&mut rig, DIRECTOR);
    assert_eq!(
        state_of(&rig, &run),
        Some((
            "waiting",
            Some(crate::factory::runs::directing::NO_SLOT.into())
        ))
    );
    rig.hub
        .edit(5, |issue| issue.labels.push("postponed".into()));
    rig.clock.advance(SNAPSHOT_EVERY);
    directed(&mut rig, DIRECTOR);
    assert_eq!(
        state_of(&rig, &run),
        Some(("dead", Some(LEFT_LABEL.into())))
    );
}
