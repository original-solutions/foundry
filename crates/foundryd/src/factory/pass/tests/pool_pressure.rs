use super::following_a_building_run::building_with_report;
use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
    pass_reviewed, reviewed_pr_open,
};
use super::*;
use crate::factory::worker::HostState;

const DEPENDS_ON_2: &str = "Do it.\n\n## Depends on\n\n#2\n";

fn spent() -> Pool {
    Pool::Spent {
        horizon: Some(Duration::from_secs(90 * 60)),
        no_accounts: false,
    }
}

fn deferring(pool: Pool) -> Rig {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
    rig.pool = pool;
    rig
}

fn held_reason(report: &PassReport, issue: u64) -> String {
    waiting_reason(report, issue).unwrap_or_default()
}

fn writes_naming(rig: &Rig, issue: u64) -> Vec<String> {
    rig.hub
        .writes()
        .into_iter()
        .filter(|w| w.contains(&format!("issues/{issue}")))
        .collect()
}

fn dependency_reads(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("dependencies")))
        .count()
}

fn held_runs(runs: u32) -> Held {
    Held {
        runs,
        gates: 0,
        ..Held::default()
    }
}

fn rival_rig(x: &mut Rig) -> Rig {
    x.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    let mut y = Rig::new();
    y.project.id = other_project();
    y.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    y.book = x.book.clone();
    y
}

#[test]
fn a_priority_high_issue_is_claimed_and_a_plain_one_waits_with_the_pools_reason() {
    let mut rig = deferring(spent());
    rig.hub.ready(5);
    rig.hub.issue(7, &["factory:ready", PRIORITY_HIGH]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![7]);
    let why = held_reason(&report, 5);
    assert!(
        why.starts_with("the model pool is spent; capacity expected around "),
        "{why}"
    );
    assert!(
        why.ends_with("(defer_bulk holds issues without priority:high)"),
        "{why}"
    );
    assert_eq!(writes_naming(&rig, 5), Vec::<String>::new());
    assert!(
        rig.creates().iter().all(|c| !c.name.contains("fac/5-")),
        "{:?}",
        rig.creates()
    );
    assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
}

#[test]
fn a_held_issue_is_written_to_nowhere_and_no_workspace_is_asked_for() {
    let mut rig = deferring(spent());
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert!(rig.creates().is_empty());
    assert!(report.claimed.is_empty());
    assert!(held_reason(&report, 5).contains("model pool is spent"));
    let shown = rig.status().ready;
    assert_eq!(shown.len(), 1);
    assert!(shown[0].reason.contains("model pool is spent"));
}

#[test]
fn the_reason_names_the_time_in_the_zone_and_from_the_wall_time_the_pass_was_given() {
    let mut rig = deferring(spent());
    rig.zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(10));
    let wall = "2026-12-05T12:30:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond() as u64;
    rig.ledger = rig.ledger.with_wall(Arc::new(move || wall));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(
            "the model pool is spent; capacity expected around 00:00 (defer_bulk holds \
                 issues without priority:high)"
        )
    );
    let line = rig.status().pool.expect("a pool line");
    assert_eq!(line.horizon.as_deref(), Some("2026-12-05T14:00:00Z"));
}

#[test]
fn the_pool_is_read_once_a_pass_and_the_status_line_is_that_reading() {
    let mut rig = deferring(Pool::NoGateway);
    rig.pool_view = Some(Arc::new(FlipsToFree(AtomicUsize::new(0))));
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(held_reason(&report, 5).contains("model pool is spent"));
    assert_eq!(
        rig.status().pool.map(|line| line.state),
        Some(PoolState::Spent)
    );
}

#[test]
fn a_pass_that_fails_before_the_claims_still_shows_the_pool_it_reads_for_the_status() {
    let mut rig = deferring(spent());
    rig.hub.ready(5);
    rig.hub.fail("git/ref/heads/main", 1);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    let status = rig.status();
    assert!(status.holds);
    assert_eq!(status.pool.map(|line| line.state), Some(PoolState::Spent));
}

#[test]
fn a_pool_with_no_enabled_accounts_holds_with_its_own_reason() {
    let mut rig = deferring(Pool::Spent {
        horizon: None,
        no_accounts: true,
    });
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(
            "the gateway has no enabled accounts (defer_bulk holds issues without \
                 priority:high)"
        )
    );
}

#[test]
fn under_ignore_a_spent_pool_holds_nothing_back() {
    let mut rig = Rig::new();
    rig.pool = spent();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_held_issue_does_not_make_the_project_wait_in_the_book() {
    let mut rig = deferring(spent());
    rig.fleet_settings(|f| f.max_runs = 1);
    rig.book.seed(other_project(), held_runs(1));
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(held_reason(&report, 5).contains("model pool is spent"));
    assert_eq!(rig.book.waiting_pass(project_id()), None, "{report:?}");

    let mut free = deferring(Pool::Free);
    free.fleet_settings(|f| f.max_runs = 1);
    free.book.seed(other_project(), held_runs(1));
    free.hub.ready(5);
    let report = free.pass();
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(free.book.waiting_pass(project_id()).is_some());
}

#[test]
fn a_held_issue_with_no_machine_free_does_not_make_the_project_wait_either() {
    let mut rig = deferring(spent());
    rig.view = StoreView::builder().online(me()).build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(held_reason(&report, 5).contains("model pool is spent"));
    assert_eq!(rig.book.waiting_pass(project_id()), None, "{report:?}");

    let mut free = deferring(Pool::Free);
    free.view = StoreView::builder().online(me()).build();
    free.hub.ready(5);
    let report = free.pass();
    assert!(held_reason(&report, 5).contains("no machine"), "{report:?}");
    assert!(free.book.waiting_pass(project_id()).is_some());
}

#[test]
fn another_projects_claim_gets_the_machine_a_held_project_does_not_keep() {
    let mut x = deferring(spent());
    let mut y = rival_rig(&mut x);
    x.hub.ready(9);
    y.hub.ready(5);
    let report = x.pass();
    assert!(held_reason(&report, 9).contains("model pool is spent"));
    assert_eq!(x.book.waiting_pass(project_id()), None);
    let report = y.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(y.claimed_issues(), vec![5]);
    assert_eq!(waiting_reason(&report, 5), None, "{report:?}");
}

#[test]
fn a_postponed_issue_shows_postponed_and_not_the_pools_reason() {
    let mut rig = deferring(spent());
    rig.hub.issue(5, &["factory:ready", "postponed"]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some("labelled postponed, so it is not claimed")
    );
}

#[test]
fn a_held_issue_with_a_kept_blocked_verdict_shows_its_blocked_by_text_and_reads_nothing() {
    let mut rig = deferring(Pool::Free);
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
    let report = rig.pass();
    assert!(held_reason(&report, 5).contains("Depends on"), "{report:?}");
    let reads = dependency_reads(&rig);
    assert!(reads > 0);

    rig.pool = spent();
    rig.clock.advance(Duration::from_secs(29));
    let report = rig.pass();
    assert!(held_reason(&report, 5).contains("Depends on"), "{report:?}");
    assert_eq!(dependency_reads(&rig), reads);
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
}

#[test]
fn a_held_issue_with_no_kept_verdict_shows_the_pools_reason_and_reads_no_blockers() {
    let mut rig = deferring(spent());
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
    let report = rig.pass();
    assert!(
        held_reason(&report, 5).contains("model pool is spent"),
        "{report:?}"
    );
    assert_eq!(dependency_reads(&rig), 0, "{:?}", rig.hub.calls());
}

#[test]
fn it_is_claimed_once_the_pool_is_free_again() {
    let mut rig = deferring(spent());
    rig.hub.ready(5);
    rig.pass();
    assert!(rig.claimed_issues().is_empty());
    rig.pool = Pool::Free;
    rig.clock.advance(Duration::from_secs(10));
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn an_unknown_pool_claims_every_issue_a_free_slot_allows() {
    let mut rig = deferring(Pool::Unknown {
        reason: "the gateway does not answer".into(),
    });
    for n in [5, 6, 7] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
}

#[test]
fn no_gateway_claims_as_before_under_defer_bulk() {
    let mut rig = deferring(Pool::NoGateway);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

fn on_vims(pool: Pool) -> Rig {
    let mut rig = deferring(pool);
    super::overflow::overflowing(&mut rig);
    rig
}

#[test]
fn a_vims_projects_plain_issue_waits_on_a_spent_pool_with_no_room_call_and_its_high_one_is_claimed()
{
    let mut rig = on_vims(spent());
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(held_reason(&report, 5).contains("model pool is spent"));
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(rig.book.waiting_pass(project_id()), None);

    let mut rig = on_vims(spent());
    rig.hub.issue(7, &["factory:ready", PRIORITY_HIGH]);
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![7]);
    assert_eq!(rig.worker.inner.rooms(), [false]);
}

#[test]
fn a_vims_project_is_claimed_as_usual_on_a_free_pool() {
    let mut rig = on_vims(Pool::Free);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
}

#[test]
fn a_feedback_round_goes_ahead_with_a_spent_pool_and_the_ready_issue_still_waits() {
    let mut rig = deferring(spent());
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = reviewed_pr_open(&mut rig, 8);
    rig.hub.ready(5);
    let report = pass_reviewed(&mut rig);
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.starts_with("feedback: Decided")),
        "{report:?}"
    );
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(held_reason(&report, 5).contains("model pool is spent"));
}

#[test]
fn a_gate_goes_ahead_with_a_spent_pool() {
    let mut rig = deferring(spent());
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, s)| s)
        .collect();
    assert!(
        said.iter()
            .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
        "{said:?}"
    );
}

#[test]
fn a_resume_goes_ahead_with_a_spent_pool_even_with_every_slot_taken() {
    let mut rig = deferring(spent());
    rig.fleet_settings(|f| f.max_runs = 0);
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
    );
    rig.pass();
    assert_eq!(
        rig.creates()
            .iter()
            .map(|c| c.name.clone())
            .collect::<Vec<_>>(),
        vec!["fac/5-1".to_string()]
    );
}

#[test]
fn the_status_carries_the_pool_line_under_either_setting() {
    for mode in [PoolMode::Ignore, PoolMode::DeferBulk] {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.pool = mode);
        rig.pool = spent();
        rig.hub.ready(5);
        rig.pass();
        let line = rig.status().pool.expect("a pool line");
        assert_eq!(line.state, PoolState::Spent, "{mode:?}");
        assert!(line.horizon.is_some(), "{line:?}");
        assert_eq!(line.reason, None);
    }
}

#[test]
fn the_status_line_follows_each_pool_and_is_none_with_no_gateway() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.status().pool, None);

    rig.pool = Pool::Free;
    rig.pass();
    assert_eq!(
        rig.status().pool.map(|line| line.state),
        Some(PoolState::Free)
    );

    rig.pool = Pool::Spent {
        horizon: None,
        no_accounts: true,
    };
    rig.pass();
    assert_eq!(
        rig.status().pool.map(|line| line.state),
        Some(PoolState::NoAccounts)
    );

    rig.pool = Pool::Unknown {
        reason: "the gateway does not answer".into(),
    };
    rig.pass();
    let line = rig.status().pool.expect("a pool line");
    assert_eq!(line.state, PoolState::Unknown);
    assert_eq!(line.reason.as_deref(), Some("the gateway does not answer"));
}

#[test]
fn a_machine_that_does_not_hold_the_lease_writes_no_pool_line() {
    let mut rig = Rig::new();
    rig.pool = spent();
    rig.lease = LeaseState::HeldBy {
        machine: builder_machine(),
        generation: 4,
    };
    rig.guard = Box::new(Lost);
    rig.pass();
    assert!(!rig.status().holds);
    assert_eq!(rig.status().pool, None);
}

#[test]
fn a_vims_step_that_waits_leaves_the_pools_reason_on_a_plain_issue() {
    let mut rig = on_vims(spent());
    rig.hub.ready(5);
    rig.worker.inner.on_host_state(Some(HostState {
        waits: Some("QUOTA_EXCEEDED".into()),
        ..HostState::default()
    }));
    let report = rig.pass();
    assert!(
        held_reason(&report, 5).contains("model pool is spent"),
        "{report:?}"
    );
    assert!(rig.worker.inner.rooms().is_empty());
}
