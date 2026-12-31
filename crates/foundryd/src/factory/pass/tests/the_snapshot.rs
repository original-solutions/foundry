use super::the_held_up_runs_of_the_status::held_up_run;
use super::*;
use crate::factory::github::IssueHost;
use crate::factory::github::read::snapshot_labels;
use crate::factory::pass::testing::is_search;

fn searches(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| is_search(args))
        .count()
}

fn listings(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
        .count()
}

#[test]
fn a_pass_with_no_snapshot_sends_one_search_naming_every_factory_label_and_no_listing() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(searches(&rig), 1, "{:?}", rig.hub.calls());
    assert_eq!(listings(&rig), 0, "{:?}", rig.hub.calls());
    let search = rig
        .hub
        .calls()
        .into_iter()
        .find(|args| is_search(args))
        .unwrap();
    let labels = snapshot_labels();
    assert_eq!(
        labels,
        "factory:ready,factory:triage,factory:needs-info,factory:building,factory:pr-open,factory:stuck,factory:proposed"
    );
    assert!(
        search
            .iter()
            .any(|arg| arg.contains(&format!("label:{labels}"))),
        "{search:?}"
    );
    assert!(rig.memo.snapshot.is_some());
}

#[test]
fn with_poll_seconds_at_30_every_other_pass_searches() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.poll_seconds = 30);
    rig.hub.issue(5, &["factory:ready", "postponed"]);
    rig.pass();
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert_eq!(searches(&rig), 1);
    rig.clock.advance(Duration::from_secs(30));
    rig.pass();
    assert_eq!(searches(&rig), 2);
    assert_eq!(SNAPSHOT_EVERY, Duration::from_secs(60));
}

#[test]
fn a_ready_issue_is_offered_to_the_claims_a_triage_one_to_steps_3_and_4_and_one_with_both_to_both()
{
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:ready", "postponed"]);
    rig.hub.issue(6, &["factory:triage"]);
    rig.hub
        .issue(7, &["factory:ready", "factory:triage", "postponed"]);
    for n in [6, 7] {
        rig.hub.comment_as(
            n,
            LOGIN,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let waiting: Vec<IssueKey> = report.waiting.iter().map(|w| w.issue).collect();
    assert_eq!(waiting, vec![5, 7], "{report:?}");
    let foreign: Vec<IssueKey> = report.foreign.iter().map(|c| c.issue).collect();
    assert_eq!(foreign, vec![6, 7], "{report:?}");
}

#[test]
fn a_label_write_makes_the_next_pass_search_and_a_comment_or_a_refused_edit_does_not() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:needs-info"]);
    rig.pass();
    assert_eq!(searches(&rig), 1);
    rig.pass();
    assert_eq!(searches(&rig), 1, "nothing moved");
    rig.tracker.post_comment(REPO, 5.into(), "a note").unwrap();
    rig.pass();
    assert_eq!(searches(&rig), 1, "a comment does not move it");
    rig.hub.fail("issue edit", 1);
    rig.tracker
        .set_state(REPO, 5.into(), State::Stuck)
        .unwrap_err();
    rig.pass();
    assert_eq!(searches(&rig), 1, "a refused edit does not move it");
    rig.tracker.set_state(REPO, 5.into(), State::Stuck).unwrap();
    rig.pass();
    assert_eq!(searches(&rig), 2, "a label write does");
    rig.pass();
    assert_eq!(searches(&rig), 2);
}

#[test]
fn a_claim_the_pass_makes_moves_a_label_so_the_next_pass_searches() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
    rig.pass();
    assert_eq!(searches(&rig), 2);
}

#[test]
fn a_two_page_answer_is_one_refresh() {
    let mut rig = Rig::new();
    for n in 1..=150 {
        rig.hub.issue(n, &["factory:needs-info"]);
    }
    rig.hub.issue(151, &["factory:ready", "postponed"]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(searches(&rig), 2, "two pages");
    assert!(waiting_reason(&report, 151).is_some(), "{report:?}");
    rig.pass();
    assert_eq!(searches(&rig), 2, "one refresh, read once");
}

#[test]
fn issues_past_the_limit_in_one_state_cut_that_state_and_no_other() {
    let mut rig = Rig::new();
    for n in 1..=201 {
        rig.hub.issue(n, &["factory:stuck"]);
    }
    rig.hub.ready(300);
    rig.pass();
    let snapshot = rig.memo.snapshot.as_ref().unwrap();
    assert!(snapshot.listing(State::Stuck).cut);
    assert_eq!(snapshot.listing(State::Stuck).items.len(), 200);
    assert!(!snapshot.listing(State::Ready).cut);
    assert_eq!(rig.claimed_issues(), vec![300]);
}

#[test]
fn a_failed_refresh_keeps_the_old_snapshot_and_ends_the_pass() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:ready", "postponed"]);
    rig.pass();
    let kept = rig.memo.snapshot.clone().unwrap();
    rig.clock.advance(Duration::from_secs(121));
    rig.hub.ready(6);
    rig.hub.fail("search(type: ISSUE", 1);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    assert!(rig.claimed_issues().is_empty());
    assert_eq!(rig.memo.snapshot.as_ref(), Some(&kept));
    assert_eq!(searches(&rig), 2);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![6]);
}

mod told_to_the_director {
    use super::*;

    fn told(rig: &Rig) -> Option<Vec<IssueKey>> {
        let told = rig.memo.issues.lock().unwrap().clone()?;
        Some(told.issues.iter().map(|issue| issue.number).collect())
    }

    fn read_once() -> Rig {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        assert_eq!(told(&rig), None);
        rig.pass();
        assert_eq!(told(&rig), Some(vec![5.into()]));
        rig
    }

    #[test]
    fn a_pass_that_uses_the_kept_snapshot_leaves_it_told_and_a_new_read_replaces_it() {
        let mut rig = read_once();
        rig.hub.issue(6, &["factory:needs-info"]);
        rig.pass();
        assert_eq!(searches(&rig), 1);
        assert_eq!(told(&rig), Some(vec![5.into()]));
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.pass();
        assert_eq!(told(&rig), Some(vec![5.into(), 6.into()]));
    }

    #[test]
    fn a_pass_that_does_not_reach_a_good_read_tells_none_until_one_does() {
        type Step = fn(&mut Rig);
        let ends: [(&str, Step, Step); 3] = [
            (
                "the search failed",
                |rig| {
                    rig.clock.advance(SNAPSHOT_EVERY);
                    rig.hub.fail("search(type: ISSUE", 1);
                },
                |_| {},
            ),
            (
                "the config could not be read",
                |rig| rig.hub.fail("git/ref/heads/main", 1),
                |_| {},
            ),
            (
                "there is no token",
                |rig| rig.lease = LeaseState::NoToken,
                |rig| rig.lease = LeaseState::Held { generation: 1 },
            ),
        ];
        for (why, end, mend) in ends {
            let mut rig = read_once();
            end(&mut rig);
            rig.pass();
            assert_eq!(told(&rig), None, "{why}");
            mend(&mut rig);
            rig.pass();
            assert_eq!(told(&rig), Some(vec![5.into()]), "{why}");
        }
    }

    #[test]
    fn a_pass_that_could_not_begin_tells_none() {
        let mut rig = read_once();
        rig.with_world(|world, memo| fail(world, memo, "no settings".into()));
        assert_eq!(told(&rig), None);
    }

    #[test]
    fn a_pass_that_ends_early_after_a_good_read_still_tells_it() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.guard_for(1);
        let report = rig.pass();
        assert!(report.lease_lost, "{report:?}");
        assert_eq!(told(&rig), Some(vec![5.into()]));
    }
}

struct Jumps {
    hub: Arc<Hub>,
    clock: Arc<FakeClock>,
    needle: &'static str,
    by: Duration,
    jumped: AtomicBool,
}

impl crate::factory::github::Gh for Jumps {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if args.join(" ").contains(self.needle) && !self.jumped.swap(true, Ordering::SeqCst) {
            self.clock.advance(self.by);
        }
        self.hub.gh(args)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.hub, repo)
    }
}

fn claims_with_a_snapshot_aged(by: Duration) -> (Rig, PassReport) {
    let mut rig = Rig::new();
    rig.hub.issue(4, &["factory:triage"]);
    rig.hub.ready(5);
    let jumps = Jumps {
        hub: rig.hub.clone(),
        clock: rig.clock.clone(),
        needle: "issues/4/comments",
        by,
        jumped: AtomicBool::new(false),
    };
    rig.tracker = Hiding::new(Arc::new(jumps), Arc::new(|text: &str| text.to_string()));
    let report = rig.pass();
    (rig, report)
}

#[test]
fn a_snapshot_more_than_two_minutes_old_starts_no_claim() {
    let (rig, report) = claims_with_a_snapshot_aged(Duration::from_secs(121));
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{:?}", rig.hub.writes());
    assert!(report.claimed.is_empty());
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(STALE_SNAPSHOT),
        "{report:?}"
    );
    assert_eq!(searches(&rig), 1);
}

#[test]
fn a_snapshot_two_minutes_old_still_claims() {
    let (rig, report) = claims_with_a_snapshot_aged(SNAPSHOT_CLAIM_AGE);
    assert_eq!(SNAPSHOT_CLAIM_AGE, Duration::from_secs(120));
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn the_stuck_and_needs_info_labels_are_read_from_the_snapshot() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    rig.hub.issue(6, &["factory:needs-info"]);
    held_up_run(&rig, 5, 1, State::Stuck, "no");
    held_up_run(&rig, 6, 1, State::NeedsInfo, "which?");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.status().held_up.len(), 2);
    assert_eq!(searches(&rig), 1);
    assert_eq!(listings(&rig), 0);
}
