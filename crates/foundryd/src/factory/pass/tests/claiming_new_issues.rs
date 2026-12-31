use super::*;

#[test]
fn a_claims_status_comment_names_the_machine_by_the_shared_settings_name() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
    let writes = rig.hub.writes();
    assert!(
        writes.iter().any(|w| w.contains("- Machine: builder")),
        "{writes:?}"
    );
}

#[test]
fn ready_issues_are_claimed_oldest_first() {
    let mut rig = Rig::new();
    for n in [9, 5, 7] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5, 7, 9]);
    assert_eq!(
        report.claimed,
        [5, 7, 9]
            .iter()
            .map(|n| RunId::new(REPO, *n, 1).unwrap())
            .collect::<Vec<_>>()
    );
    for n in [5, 7, 9] {
        assert!(rig.hub.labels(n).contains(&"factory:triage".to_string()));
    }
}

#[test]
fn no_more_issues_are_claimed_than_max_concurrent_runs_allows() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 2);
    for n in [5, 6, 7] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5, 6]);
    assert_eq!(waiting_reason(&report, 7).as_deref(), Some(NO_SLOT));
}

#[test]
fn runs_that_are_already_active_use_up_the_slots() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 2);
    rig.hub.issue(3, &["factory:building"]);
    rig.run_in(3, 1, State::Building);
    for n in [5, 6] {
        rig.hub.ready(n);
    }
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_run_in_any_watched_repo_uses_a_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let other = rig.book.ticket(other_project());
    assert!(rig.book.begin(
        other,
        Held {
            runs: 1,
            gates: 0,
            ..Held::default()
        },
    ));
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
}

#[test]
fn an_issue_that_was_not_claimed_does_not_use_a_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    rig.hub.ready(5);
    rig.hub
        .edit(5, |issue| issue.assignees = vec!["someone".into()]);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![6]);
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
        "{report:?}"
    );
}

#[test]
fn a_claimed_issue_gets_a_line_naming_its_run() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    let report = rig.pass();
    let run = RunId::new(REPO, 5, 1).unwrap();
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("claimed")),
        "{report:?}"
    );
}

#[test]
fn a_claim_refused_for_no_room_says_it_waits_counts_no_error_and_claims_nothing_more_from_that_repo()
 {
    let mut rig = Rig::new();
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 8))
        .held(builder_machine(), builder_held())
        .build();
    for n in [5, 6] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty());
    assert!(
        rig.hub
            .writes()
            .iter()
            .all(|w| !w.contains("foundry:claim"))
    );
    assert_eq!(report.failed, None);
    for n in [5, 6] {
        assert!(
            waiting_reason(&report, n).is_some_and(|r| r.contains("no machine")),
            "{report:?}"
        );
    }
}

#[test]
fn a_repo_whose_ready_issues_cannot_be_listed_is_an_error_and_the_others_go_on() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.hub.fail("factory:ready", 1);
    let report = rig.pass();
    assert!(report.failed.is_some());
    assert!(rig.claimed_issues().is_empty());
    let report = rig.pass();
    assert_eq!(report.failed, None);
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_repo_whose_config_cannot_be_loaded_is_reported_and_skipped_while_others_go_on() {
    let mut rig = Rig::new();
    rig.hub.lock().config = "factory: [not, a, map]\n".into();
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty());
    assert!(rig.hub.writes().is_empty());
    assert_eq!(report.failed, None);
    let status = rig.status();
    assert!(status.holds);
    assert!(
        status
            .idle
            .as_deref()
            .is_some_and(|i| i.contains(".dw/config.yml")),
        "{status:?}"
    );
}
