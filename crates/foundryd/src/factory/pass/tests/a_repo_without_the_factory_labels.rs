use super::*;
use crate::factory::pass::testing::is_search;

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

fn stopped_by_hand(rig: &Rig, issue: u64) {
    rig.hub.issue(issue, &["factory:building"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(issue, 1, State::Building);
    let asked = Event::StopRequested {
        by: "operator".into(),
    };
    rig.ledger
        .write(&run, &asked, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn orphan_of_a_finished_run(rig: &mut Rig, issue: u64) -> WorkspaceId {
    let run = rig.run_in(issue, 1, State::Building);
    let finished = Event::Finished {
        outcome: crate::factory::ledger::events::Outcome::PrOpen,
        total_ms: 0,
        gate_attempts: 0,
        review_cycles: None,
        pr_url: None,
        pr_end: None,
    };
    rig.ledger
        .write(&run, &finished, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
    let orphan = WorkspaceId(uuid::Uuid::from_u128(0x99));
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .workspace(workspace_record(
            builder_machine(),
            orphan,
            &format!("fac/{issue}-1"),
        ))
        .build();
    orphan
}

struct LostAtTheSnapshot(Arc<Hub>);

impl Guard for LostAtTheSnapshot {
    fn check(&self) -> Result<u64, LeaseLost> {
        if self.0.calls().iter().any(|call| is_search(call)) {
            return Err(LeaseLost {
                reason: "the lease was lost during the snapshot".into(),
            });
        }
        Ok(1)
    }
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
fn labels_that_cannot_be_made_hold_the_claims_and_leave_the_issue_ready_for_the_next_pass() {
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

#[test]
fn a_run_that_needs_a_missing_label_gets_it_in_the_same_pass() {
    let mut rig = Rig::new();
    rig.hub.lock().missing_labels = [State::Stuck.label().to_owned()].into();
    stopped_by_hand(&rig, 5);

    let report = rig.pass();

    assert_eq!(report.failed, None);
    assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
}

#[test]
fn labels_that_cannot_be_made_stop_no_run_step_and_no_sweep() {
    let mut rig = Rig::new();
    rig.hub.lock().missing_labels = [State::Proposed.label().to_owned()].into();
    rig.hub.ready(6);
    stopped_by_hand(&rig, 5);
    let orphan = orphan_of_a_finished_run(&mut rig, 7);
    rig.hub.fail("label create", 1);

    let report = rig.pass();

    assert!(report.failed.unwrap().contains("injected failure"));
    assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
    assert_eq!(report.archived, [orphan]);
    assert_eq!(rig.hub.labels(6), ["factory:ready"]);
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_ready_issue_that_waits_for_the_labels_is_in_the_status_with_why() {
    let mut rig = Rig::new();
    only_ready_exists(&rig);
    rig.hub.ready(6);
    rig.hub.fail("label create", 1);

    rig.pass();

    let ready = rig.status().ready;
    assert_eq!(ready.len(), 1, "{ready:?}");
    assert_eq!(ready[0].issue, 6);
    assert!(ready[0].reason.starts_with(UNLABELLED), "{ready:?}");
    assert!(ready[0].reason.contains("injected failure"), "{ready:?}");
}

#[test]
fn a_pass_that_cannot_make_the_labels_keeps_which_machines_it_saw_online() {
    let mut rig = Rig::new();
    only_ready_exists(&rig);
    rig.hub.fail("label create", 1);

    rig.pass();

    assert!(rig.memo.online.is_some());
}

#[test]
fn a_label_in_another_case_does_not_keep_a_run_from_a_label_that_can_be_made() {
    let mut rig = Rig::new();
    rig.hub.lock().other_spelling = Some("Factory:Proposed".into());
    rig.hub.lock().missing_labels = [State::Proposed, State::Stuck]
        .map(|state| state.label().to_owned())
        .into();
    stopped_by_hand(&rig, 5);

    let report = rig.pass();

    assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
    let failed = report.failed.unwrap();
    assert!(
        failed.contains("rename it to `factory:proposed`"),
        "{failed}"
    );
}

#[test]
fn a_lease_lost_before_the_labels_are_made_makes_none() {
    let mut rig = Rig::new();
    only_ready_exists(&rig);
    rig.hub.ready(5);
    rig.guard = Box::new(LostAtTheSnapshot(rig.hub.clone()));

    let report = rig.pass();

    assert!(report.lease_lost);
    assert_eq!(report.failed, None);
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
}
