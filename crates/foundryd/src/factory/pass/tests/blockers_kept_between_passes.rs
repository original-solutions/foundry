use super::*;
use crate::factory::runs::testing::any_issue_views;

const DEPENDS_ON_2: &str = "Do it.\n\n## Depends on\n\n#2\n";

fn blocker_reads(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| {
            args.iter().any(|a| {
                a.contains("issues/5/dependencies") || *a == format!("repos/{REPO}/issues/2")
            })
        })
        .count()
}

fn rig_waiting_on_its_text() -> Rig {
    let rig = Rig::new();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
    rig
}

#[test]
fn an_issue_whose_depends_on_names_an_open_issue_waits_with_its_body_from_the_snapshot() {
    let mut rig = rig_waiting_on_its_text();
    let report = rig.pass();
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
        "{report:?}"
    );
    assert_eq!(
        any_issue_views(&rig.hub.calls()),
        0,
        "{:?}",
        rig.hub.calls()
    );
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn its_blockers_are_read_again_only_after_five_minutes_or_when_it_changes() {
    let mut rig = rig_waiting_on_its_text();
    rig.pass();
    let first = blocker_reads(&rig);
    assert_eq!(first, 2, "{:?}", rig.hub.calls());

    for _ in 0..10 {
        rig.clock.advance(Duration::from_secs(29));
        let report = rig.pass();
        assert!(
            waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
            "{report:?}"
        );
    }
    assert_eq!(blocker_reads(&rig), first);

    rig.clock.advance(Duration::from_secs(301 - 290));
    rig.pass();
    assert_eq!(blocker_reads(&rig), 2 * first);

    rig.hub
        .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = rig.pass();
    assert_eq!(blocker_reads(&rig), 3 * first);
    assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));
    assert_eq!(any_issue_views(&rig.hub.calls()), 0);
}

fn a_lapsed_verdict_releases_it_once_its_blocker_closes(move_on: impl FnOnce(&mut Rig)) {
    let mut rig = rig_waiting_on_its_text();
    let report = rig.pass();
    assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));

    rig.hub.edit(2, |i| i.closed = true);
    move_on(&mut rig);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(waiting_reason(&report, 5), None, "{report:?}");
    assert!(
        rig.memo
            .blockers
            .get(&5.into())
            .is_some_and(|kept| kept.found.blockers.is_empty()),
        "{:?}",
        rig.memo.blockers
    );
}

#[test]
fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_five_minutes_pass() {
    a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
        rig.clock.advance(Duration::from_secs(301));
    });
}

#[test]
fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_it_changes() {
    a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
        rig.hub
            .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
        rig.clock.advance(SNAPSHOT_EVERY);
    });
}

#[test]
fn an_issue_read_clear_is_read_again_live_before_the_claim() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.view = StoreView::builder().online(me()).build();
    let report = rig.pass();
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
        "{report:?}"
    );
    assert!(
        rig.memo
            .blockers
            .get(&5.into())
            .is_some_and(|kept| kept.found.blockers.is_empty())
    );

    rig.hub.edit(5, |i| i.linked = vec![2]);
    rig.view = fleet();
    rig.clock.advance(Duration::from_secs(30));
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));

    let reads = blocker_reads(&rig);
    rig.clock.advance(Duration::from_secs(30));
    let report = rig.pass();
    assert_eq!(blocker_reads(&rig), reads);
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));
}

#[test]
fn with_no_slot_free_no_blocker_is_read() {
    let mut rig = rig_waiting_on_its_text();
    rig.fleet_settings(|f| f.max_runs = 0);
    for _ in 0..3 {
        let report = rig.pass();
        assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        rig.clock.advance(Duration::from_secs(301));
    }
    assert_eq!(blocker_reads(&rig), 0);
}

#[test]
fn an_issue_that_leaves_the_ready_list_loses_its_kept_verdict() {
    let mut rig = rig_waiting_on_its_text();
    rig.pass();
    assert!(rig.memo.blockers.contains_key(&5.into()));
    rig.hub
        .edit(5, |i| i.labels = vec!["factory:needs-info".into()]);
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert!(!rig.memo.blockers.contains_key(&5.into()));
}
