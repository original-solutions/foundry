use super::*;
use crate::factory::github::SnapshotIssue;
use crate::factory::runs::testing::issue_views;

fn comment_reads(rig: &Rig, issue: u64) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| {
            args.iter()
                .any(|a| a.contains(&format!("issues/{issue}/comments")))
        })
        .count()
}

#[test]
fn an_unheld_building_issue_has_its_comments_read_again_when_it_changes() {
    let mut rig = Rig::new();
    rig.hub.issue(4, &["factory:building"]);
    rig.hub
        .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        4,
        LOGIN,
        "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
    );
    let foreign = vec![ForeignClaim {
        issue: 4.into(),
        title: "Issue 4".into(),
        state: "building".into(),
    }];
    assert_eq!(rig.pass().foreign, foreign);
    assert_eq!(comment_reads(&rig, 4), 1);
    for _ in 0..10 {
        rig.clock.advance(Duration::from_secs(30));
        assert_eq!(rig.pass().foreign, foreign);
    }
    assert_eq!(comment_reads(&rig, 4), 1);
    rig.hub
        .edit(4, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
    rig.clock.advance(SNAPSHOT_EVERY);
    assert_eq!(rig.pass().foreign, foreign);
    assert_eq!(comment_reads(&rig, 4), 2);
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 2);
}

#[test]
fn an_unheld_building_issue_has_its_comments_read_again_after_the_backstop() {
    let mut rig = Rig::new();
    rig.hub.issue(4, &["factory:building"]);
    rig.hub
        .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        4,
        LOGIN,
        "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
    );
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 1);
    rig.clock
        .advance(RUN_READS_BACKSTOP - Duration::from_secs(1));
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 1);
    rig.clock.advance(Duration::from_secs(1));
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 2);
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 2);
}

fn snapshot_with_issue_4(updated_at: Option<&str>) -> Arc<IssueSnapshot> {
    Arc::new(IssueSnapshot {
        read_at: Duration::ZERO,
        label_writes: 0,
        issues: updated_at
            .map(|updated_at| SnapshotIssue {
                number: 4.into(),
                title: "Issue 4".into(),
                body: String::new(),
                updated_at: updated_at.into(),
                author: None,
                assignees: vec![],
                labels: vec!["factory:building".into()],
            })
            .into_iter()
            .collect(),
        cut: false,
    })
}

#[test]
fn a_claim_is_kept_only_for_an_issue_the_snapshot_holds() {
    let at = Duration::from_secs(30);
    let mut memo = Memo {
        snapshot: Some(snapshot_with_issue_4(Some("2026-10-04T10:00:00Z"))),
        ..Memo::default()
    };
    memo.keep_claim(4.into(), &None, Duration::ZERO);
    assert_eq!(memo.kept_claim(4.into(), at), Some(None));
    memo.snapshot = Some(snapshot_with_issue_4(None));
    assert_eq!(memo.kept_claim(4.into(), at), None);
    memo.keep_claim(4.into(), &None, at);
    assert!(!memo.claims.contains_key(&4.into()));
    memo.snapshot = None;
    memo.keep_claim(4.into(), &None, at);
    assert_eq!(memo.kept_claim(4.into(), at), None);
    assert!(memo.claims.is_empty());
}

#[test]
fn an_issue_that_leaves_the_listings_has_its_comments_read_again_when_it_is_back() {
    let mut rig = Rig::new();
    rig.hub.issue(4, &["factory:building"]);
    rig.hub
        .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        4,
        LOGIN,
        "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
    );
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 1);
    rig.hub
        .edit(4, |issue| issue.labels = vec!["factory:pr-open".into()]);
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 1);
    rig.hub
        .edit(4, |issue| issue.labels = vec!["factory:building".into()]);
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert_eq!(comment_reads(&rig, 4), 2);
}

#[test]
fn a_building_run_whose_issue_is_in_the_snapshot_reads_no_issue_across_ten_passes() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    rig.run_in(5, 1, State::Building);
    for _ in 0..10 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.clock.advance(Duration::from_secs(30));
    }
    assert_eq!(issue_views(&rig.hub.calls(), 5), 0, "{:?}", rig.hub.calls());
}

#[test]
fn a_building_run_whose_issue_left_the_snapshot_reads_it_live() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(5, 1, State::Building);
    rig.pass();
    assert_eq!(issue_views(&rig.hub.calls(), 5), 0);
    rig.hub.edit(5, |i| i.closed = true);
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(issue_views(&rig.hub.calls(), 5), 1, "{:?}", rig.hub.calls());
    assert!(
        rig.ledger
            .read(&run)
            .unwrap()
            .iter()
            .any(|e| e.event == "finished"),
        "{report:?}"
    );
}

fn text_and_activity_reads(rig: &Rig) -> (usize, usize) {
    let calls = rig.hub.calls();
    let timeline = calls
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
        .count();
    let activity = calls
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
        .count();
    (timeline, activity)
}

#[test]
fn a_building_runs_text_and_activity_reads_are_kept_across_passes_until_its_issue_changes() {
    let mut rig = Rig::new();
    let run = super::following_a_building_run::building_with_report(&mut rig);
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: "turn-read 1".into(),
            },
            &Cause::new(CauseStep::Advance, "test"),
        )
        .unwrap();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        text_and_activity_reads(&rig),
        (1, 1),
        "{:?}",
        rig.hub.calls()
    );
    for _ in 0..10 {
        rig.clock.advance(Duration::from_secs(30));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }
    assert_eq!(
        text_and_activity_reads(&rig),
        (1, 1),
        "{:?}",
        rig.hub.calls()
    );
    rig.hub
        .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert_eq!(
        text_and_activity_reads(&rig),
        (2, 2),
        "{:?}",
        rig.hub.calls()
    );
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert_eq!(
        text_and_activity_reads(&rig),
        (2, 2),
        "{:?}",
        rig.hub.calls()
    );
    assert!(rig.memo.reads.lock().unwrap().holds_run(&run));
    rig.hub.edit(5, |issue| issue.closed = true);
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert!(
        rig.ledger
            .read(&run)
            .unwrap()
            .iter()
            .any(|e| e.event == "finished")
    );
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert!(!rig.memo.reads.lock().unwrap().holds_run(&run));
}
