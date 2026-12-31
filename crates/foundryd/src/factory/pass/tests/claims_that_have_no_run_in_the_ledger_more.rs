use super::*;

pub(super) fn claimed_on_github(rig: &Rig, issue: u64, attempt: u32) -> RunId {
    let run = RunId::new(REPO, issue, attempt).unwrap();
    rig.hub.issue(issue, &["factory:triage"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        issue,
        LOGIN,
        &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
    );
    run
}

fn names(rig: &Rig) -> Vec<String> {
    rig.creates().iter().map(|c| c.name.clone()).collect()
}

#[test]
fn a_triage_issue_that_has_an_unfinished_run_is_resumed_by_the_run_step_alone() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(5, 1, State::Triage);
    let report = rig.pass();
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, s)| s)
        .collect();
    assert_eq!(said.len(), 1, "{report:?}");
    assert!(said[0].starts_with("start:"), "{report:?}");
    assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
}

#[test]
fn a_triage_issue_whose_only_run_is_not_confirmed_is_resumed_again() {
    let mut rig = Rig::new();
    let run = claimed_on_github(&rig, 5, 1);
    rig.ledger
        .write(
            &run,
            &Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let report = rig.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.starts_with("carried on")),
        "{report:?}"
    );
}

#[test]
fn a_run_that_is_not_confirmed_takes_no_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = RunId::new(REPO, 3, 1).unwrap();
    rig.ledger
        .write(
            &run,
            &Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_triage_issue_with_no_run_is_resumed_even_when_every_slot_is_taken() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 0);
    claimed_on_github(&rig, 5, 1);
    rig.pass();
    assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
}

#[test]
fn a_triage_issue_is_resumed_before_new_issues_are_claimed() {
    let mut rig = Rig::new();
    claimed_on_github(&rig, 5, 1);
    rig.hub.ready(3);
    rig.pass();
    assert_eq!(
        names(&rig),
        vec!["fac/5-1".to_string(), "fac/3-1".to_string()]
    );
}

#[test]
fn a_triage_issue_that_start_leaves_alone_or_fails_on_is_said_so() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:triage"]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.view = StoreView::builder()
        .online(me())
        .workspace(workspace_record(
            builder_machine(),
            WorkspaceId(uuid::Uuid::from_u128(0x77)),
            "fac/5-1",
        ))
        .build();
    let report = rig.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("Skipped")),
        "{report:?}"
    );
    assert!(report.foreign.is_empty());
}

#[test]
fn triage_issues_that_cannot_be_listed_are_an_error_and_the_others_go_on() {
    let mut rig = Rig::new();
    claimed_on_github(&rig, 5, 1);
    rig.hub.fail("factory:triage", 1);
    let report = rig.pass();
    assert!(report.failed.is_some());
    assert!(rig.creates().is_empty());
    rig.pass();
    assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
}

#[test]
fn a_repo_whose_config_is_broken_has_its_triage_issues_left_alone() {
    let mut rig = Rig::new();
    rig.hub.lock().config = "factory: [not, a, map]\n".into();
    claimed_on_github(&rig, 5, 1);
    rig.pass();
    assert!(rig.creates().is_empty());
    assert!(
        !rig.hub
            .calls()
            .iter()
            .any(|args| args.iter().any(|a| a.contains("/comments")))
    );
}
