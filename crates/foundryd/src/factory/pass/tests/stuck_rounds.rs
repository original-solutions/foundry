use std::sync::atomic::AtomicU64;

use super::*;
use crate::factory::ledger::events::Outcome;

const T0: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;

#[derive(Clone, Copy, PartialEq)]
enum How {
    Stuck,
    NeedsInfo,
    PrOpen,
}

fn walled() -> (Rig, Arc<AtomicU64>) {
    let rig = Rig::new();
    let wall = Arc::new(AtomicU64::new(T0));
    let mut rig = rig;
    let read = wall.clone();
    rig.ledger = rig
        .ledger
        .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
    (rig, wall)
}

fn config(rounds: &str, hours: Option<&str>) -> String {
    let hours = hours.map_or(String::new(), |h| format!(", stuck_window_hours: {h}"));
    CONFIG.replace(
        "interruption_resumes: 2 }",
        &format!("interruption_resumes: 2, stuck_rounds: {rounds}{hours} }}"),
    )
}

fn capped(rounds: u64) -> (Rig, Arc<AtomicU64>) {
    let (rig, wall) = walled();
    rig.hub.lock().config = config(&rounds.to_string(), None);
    (rig, wall)
}

fn utc(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap())
        .unwrap()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn held(count: usize, rounds: u64, from_ms: u64) -> String {
    format!(
        "held: {count} stuck endings in the last 24 hours (cap {rounds}); eligible from {}",
        utc(from_ms)
    )
}

fn never(count: usize, rounds: u64) -> String {
    format!(
        "held: {count} stuck endings in the last 24 hours (cap {rounds}); does not age out under the present settings"
    )
}

fn end(ledger: &Ledger, wall: &AtomicU64, issue: u64, attempt: u32, at: u64, how: How) -> RunId {
    wall.store(at, Ordering::SeqCst);
    let run = RunId::new(REPO, issue, attempt).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let write = |event: Event| ledger.write(&run, &event, &cause).unwrap();
    write(Event::StepChanged {
        step: format!("approved {LABELED_AT}"),
    });
    write(Event::Claimed {
        machine: builder_machine().to_string(),
        github_user: LOGIN.into(),
    });
    write(Event::StateChanged {
        from: State::Ready,
        to: State::Triage,
    });
    write(Event::StateChanged {
        from: State::Triage,
        to: State::Building,
    });
    let (to, outcome) = match how {
        How::Stuck => {
            write(Event::Stuck {
                reason: "the session reported PR #12 but its branch someone/else is not this session's branch\n\nDone.".into(),
                branch: None,
                commits_ahead: None,
            });
            (State::Stuck, Outcome::Stuck)
        }
        How::NeedsInfo => {
            write(Event::QuestionsPosted {
                questions: "which one?".into(),
            });
            (State::NeedsInfo, Outcome::NeedsInfo)
        }
        How::PrOpen => (State::PrOpen, Outcome::PrOpen),
    };
    write(Event::StateChanged {
        from: State::Building,
        to,
    });
    write(Event::Finished {
        outcome,
        total_ms: 0,
        gate_attempts: 0,
        review_cycles: None,
        pr_url: None,
        pr_end: None,
    });
    run
}

fn wedge(rig: &Rig, wall: &AtomicU64, issue: u64, attempt: u32, at: u64) -> RunId {
    end(&rig.ledger, wall, issue, attempt, at, How::Stuck)
}

fn wedges(rig: &Rig, wall: &AtomicU64, issue: u64, ages_in_hours: &[u64]) {
    for (i, age) in ages_in_hours.iter().enumerate() {
        wedge(rig, wall, issue, i as u32 + 1, T0 - age * HOUR);
    }
    wall.store(T0, Ordering::SeqCst);
}

fn writes_naming(rig: &Rig, issue: u64) -> Vec<String> {
    rig.hub
        .writes()
        .into_iter()
        .filter(|w| w.contains(&format!("issues/{issue}")))
        .collect()
}

fn records(rig: &Rig) -> usize {
    let store = rig.store.lock().unwrap();
    let runs = store.runs_of(REPO).unwrap();
    runs.len()
        + runs
            .iter()
            .map(|run| store.run_events(run).unwrap().len())
            .sum::<usize>()
}

fn assert_spent_nothing(rig: &Rig, report: &PassReport, issue: u64) {
    assert!(report.claimed.is_empty(), "{report:?}");
    assert!(rig.claimed_issues().is_empty());
    assert!(rig.creates().is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(
        writes_naming(rig, issue).is_empty(),
        "{:?}",
        rig.hub.writes()
    );
    assert_eq!(rig.hub.labels(issue), vec!["factory:ready".to_string()]);
    assert_eq!(rig.book.waiting_pass(project_id()), None);
}

fn reread(rig: &Rig, text: String) {
    rig.hub.lock().config = text;
    rig.hub.lock().head = SHA2.into();
}

#[test]
fn an_issue_at_the_cap_is_not_claimed_and_waits_with_when_it_is_eligible() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let before = records(&rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
    assert_eq!(records(&rig), before);
    let shown = rig.status().ready;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].reason, held(3, 3, T0 - 3 * HOUR + 24 * HOUR));
}

#[test]
fn an_issue_below_the_cap_is_claimed_as_today() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[2, 1]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5]);
}

#[test]
fn a_held_issue_does_not_keep_a_machine_from_another_project() {
    let (mut x, wall) = capped(3);
    x.hub.ready(5);
    wedges(&x, &wall, 5, &[3, 2, 1]);
    x.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    x.pass();
    assert_eq!(x.book.waiting_pass(project_id()), None);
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
    y.hub.ready(9);
    let report = y.pass();
    assert_eq!(y.claimed_issues(), vec![9], "{report:?}");
}

#[test]
fn a_held_issue_lets_a_later_ready_issue_of_its_project_be_claimed() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    rig.hub.ready(6);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
}

#[test]
fn the_endings_of_other_issues_never_count() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 6, &[3, 2, 1]);
    wedge(&rig, &wall, 5, 1, T0 - HOUR);
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn needs_info_and_pr_open_endings_never_count() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedge(&rig, &wall, 5, 1, T0 - 5 * HOUR);
    end(&rig.ledger, &wall, 5, 2, T0 - 4 * HOUR, How::NeedsInfo);
    end(&rig.ledger, &wall, 5, 3, T0 - 3 * HOUR, How::PrOpen);
    wedge(&rig, &wall, 5, 4, T0 - 2 * HOUR);
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn a_pr_open_between_wedges_does_not_reset_the_count() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedge(&rig, &wall, 5, 1, T0 - 5 * HOUR);
    wedge(&rig, &wall, 5, 2, T0 - 4 * HOUR);
    end(&rig.ledger, &wall, 5, 3, T0 - 3 * HOUR, How::PrOpen);
    wedge(&rig, &wall, 5, 4, T0 - 2 * HOUR);
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 5 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_backlog_over_the_cap_reads_its_count_and_exits_with_the_third_oldest() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[9, 8, 7, 6, 5]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(5, 3, T0 - 7 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_wedge_whose_age_reaches_the_window_drops_out_and_the_next_pass_claims() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let exit = T0 - 3 * HOUR + 24 * HOUR;
    wall.store(exit - 1, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(waiting_reason(&report, 5), Some(held(3, 3, exit)));
    assert_spent_nothing(&rig, &report, 5);
    wall.store(exit, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5]);
    assert_eq!(waiting_reason(&report, 5), None);
}

#[test]
fn a_released_issue_waits_for_capacity_as_any_ready_issue_does() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    rig.fleet_settings(|f| f.max_runs = 0);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    wall.store(T0 + 22 * HOUR, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(writes_naming(&rig, 5).is_empty());
}

#[test]
fn raising_the_cap_past_the_count_releases_the_issue_on_the_next_pass() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    rig.pass();
    assert!(rig.claimed_issues().is_empty());
    reread(&rig, config("4", None));
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn setting_the_cap_to_zero_releases_the_issue_on_the_next_pass() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    rig.pass();
    assert!(rig.claimed_issues().is_empty());
    reread(&rig, config("0", None));
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn shortening_the_window_releases_the_issue_on_the_next_pass() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    rig.pass();
    reread(&rig, config("3", Some("2")));
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn lowering_the_cap_keeps_the_issue_held_and_the_next_reason_names_the_new_cap() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    reread(&rig, config("2", None));
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 2, T0 - 2 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_label_set_again_on_every_pass_starts_no_run_and_writes_no_label() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    for _ in 0..4 {
        rig.hub.issue(5, &["factory:ready"]);
        rig.clock.advance(Duration::from_secs(10));
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_spent_nothing(&rig, &report, 5);
    }
    assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
    assert!(
        rig.hub
            .writes()
            .iter()
            .all(|w| w.starts_with("issue comment 5 ")),
        "{:?}",
        rig.hub.writes()
    );
}

#[test]
fn a_cap_of_zero_claims_an_issue_with_many_stuck_endings_as_today() {
    let (mut rig, wall) = walled();
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[5, 4, 3, 2, 1]);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn a_wedge_stamped_in_the_future_counts() {
    let (mut rig, wall) = capped(2);
    rig.hub.ready(5);
    wedge(&rig, &wall, 5, 1, T0 + 40 * HOUR);
    wedge(&rig, &wall, 5, 2, T0 - HOUR);
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(2, 2, T0 - HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_huge_window_saturates_and_the_reason_falls_back() {
    let (mut rig, wall) = walled();
    rig.hub.lock().config = config("2", Some("18446744073709551615"));
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[2, 1]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5),
        Some("held: 2 stuck endings in the last 18446744073709551615 hours (cap 2); does not age out under the present settings".to_string())
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_bad_window_or_cap_idles_the_project_and_claims_nothing() {
    for (rounds, hours) in [("3", Some("0")), ("-1", None), ("3", Some("1.5"))] {
        let (mut rig, wall) = walled();
        rig.hub.lock().config = config(rounds, hours);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(rig.creates().is_empty());
        let idle = rig.status().idle.unwrap_or_default();
        assert!(idle.contains("factory.limits.stuck_"), "{idle}");
    }
}

#[test]
fn the_hold_is_decided_before_the_run_slot_check() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    rig.fleet_settings(|f| f.max_runs = 0);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    let why = waiting_reason(&report, 5).unwrap_or_default();
    assert_eq!(why, held(3, 3, T0 - 3 * HOUR + 24 * HOUR));
    assert_ne!(why, NO_SLOT);
    assert_eq!(rig.book.waiting_pass(project_id()), None);
}

#[test]
fn a_postponed_issue_at_the_cap_shows_postponed_and_not_the_hold() {
    let (mut rig, wall) = capped(3);
    rig.hub.issue(5, &["factory:ready", POSTPONED]);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some("labelled postponed, so it is not claimed")
    );
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn the_hold_is_decided_before_a_vims_room_is_asked_for() {
    let (mut rig, wall) = capped(3);
    super::overflow::overflowing(&mut rig);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert!(rig.worker.inner.rooms().is_empty());
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn the_hold_is_decided_before_a_spent_pools_deferral() {
    let (mut rig, wall) = capped(3);
    rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
    rig.pool = Pool::Spent {
        horizon: Some(Duration::from_secs(90 * 60)),
        no_accounts: false,
    };
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

fn sync(from: &Arc<Mutex<Store>>, owner: MachineId, to: &Rig) {
    let records = from
        .lock()
        .unwrap()
        .factory_since(owner, 0, 100_000)
        .unwrap();
    for record in records {
        to.store
            .lock()
            .unwrap()
            .apply_factory(&record, owner)
            .unwrap();
    }
}

fn taker() -> (
    tempfile::TempDir,
    Arc<Mutex<Store>>,
    MachineId,
    Ledger,
    Arc<AtomicU64>,
) {
    let id = MachineId(uuid::Uuid::from_u128(0x3));
    let (dir, store) = open_store();
    let wall = Arc::new(AtomicU64::new(T0));
    let read = wall.clone();
    let ledger = Ledger::new(
        store.clone(),
        id,
        2,
        crate::factory::ledger::testing::shown(),
    )
    .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
    (dir, store, id, ledger, wall)
}

#[test]
fn a_new_holder_with_an_empty_memo_derives_the_same_count_from_synced_records() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    let (_dir, store, id, other, other_wall) = taker();
    for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
        end(&other, &other_wall, 5, attempt, T0 - age * HOUR, How::Stuck);
    }
    sync(&store, id, &rig);
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

#[test]
fn a_holder_that_regains_the_lease_counts_runs_another_machine_ended_stuck() {
    let (mut rig, wall) = capped(3);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let (_dir, store, id, other, other_wall) = taker();
    for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
        end(&other, &other_wall, 5, attempt, T0 - age * HOUR, How::Stuck);
    }
    sync(&store, id, &rig);
    rig.hub.ready(5);
    rig.clock.advance(Duration::from_secs(61));
    wall.store(T0, Ordering::SeqCst);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
}

fn spoil(rig: &Rig, run: &RunId) {
    let db = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
    db.execute(
        "INSERT INTO factory_records (kind, id, owner, version, record) \
         SELECT kind, ?1, owner, 99999, record FROM factory_records \
         WHERE kind = 'run_event' AND id LIKE ?2 ORDER BY version LIMIT 1",
        rusqlite::params![format!("{run}/zzz/1"), format!("{run}/%")],
    )
    .unwrap();
}

fn mend(rig: &Rig, run: &RunId) {
    let db = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
    db.execute(
        "DELETE FROM factory_records WHERE id = ?1",
        rusqlite::params![format!("{run}/zzz/1")],
    )
    .unwrap();
}

fn done_ms(rig: &Rig, run: &RunId) -> Option<u64> {
    rig.memo.finished.get(run).unwrap().as_ref().unwrap().ms
}

fn read_warnings(logged: &crate::test_log::Logged, run: &RunId) -> usize {
    logged
        .warnings()
        .iter()
        .filter(|line| line.contains("could not be read") && line.contains(&run.to_string()))
        .count()
}

#[test]
fn finishing_errs_on_an_unreadable_store_and_reads_none_or_the_events_time() {
    let (rig, wall) = capped(1);
    let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
    let unfinished = RunId::new(REPO, 5, 2).unwrap();
    rig.ledger
        .write(
            &unfinished,
            &Event::StepChanged {
                step: format!("approved {LABELED_AT}"),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let store = rig.store.lock().unwrap();
    let found = finishing(&store, &run).unwrap().unwrap();
    assert_eq!(found.ms, T0 - 2 * HOUR);
    assert!(finishing(&store, &unfinished).unwrap().is_none());
    drop(store);
    spoil(&rig, &run);
    assert!(finishing(&rig.store.lock().unwrap(), &run).is_err());
}

#[test]
fn a_failed_read_of_a_wedges_time_keeps_the_run_counted_with_its_time_unread_then_reads_it() {
    let (mut rig, wall) = capped(1);
    rig.hub.ready(5);
    let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
    wall.store(T0, Ordering::SeqCst);
    spoil(&rig, &run);
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let report = rig.pass();
    assert!(read_warnings(&logged, &run) >= 1, "{}", logged.text());
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 5), Some(never(1, 1)));
    assert_eq!(rig.status().finished.len(), 1);
    assert_eq!(done_ms(&rig, &run), None);
    mend(&rig, &run);
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(1, 1, T0 - 2 * HOUR + 24 * HOUR))
    );
    assert_eq!(done_ms(&rig, &run), Some(T0 - 2 * HOUR));
    wall.store(T0 + 22 * HOUR, Ordering::SeqCst);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
}

fn finished_order_after_a_mended_read(rounds: u64) -> Vec<RunId> {
    let (mut rig, wall) = capped(rounds);
    rig.hub.ready(7);
    wedge(&rig, &wall, 6, 1, T0 - 3 * HOUR);
    let newer = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
    wall.store(T0, Ordering::SeqCst);
    spoil(&rig, &newer);
    rig.pass();
    mend(&rig, &newer);
    rig.pass();
    rig.status().finished.into_iter().map(|f| f.run).collect()
}

#[test]
fn a_mended_read_leaves_the_finished_list_in_the_order_a_cap_of_zero_gives() {
    assert_eq!(
        finished_order_after_a_mended_read(3),
        finished_order_after_a_mended_read(0)
    );
}

#[test]
fn a_read_that_fails_every_pass_keeps_the_wedge_counted_each_pass() {
    let (mut rig, wall) = capped(1);
    rig.hub.ready(5);
    let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
    wall.store(T0 + 1000 * HOUR, Ordering::SeqCst);
    spoil(&rig, &run);
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let mut seen = 0;
    for _ in 0..3 {
        let report = rig.pass();
        let now = read_warnings(&logged, &run);
        assert!(now > seen, "{}", logged.text());
        seen = now;
        assert_eq!(waiting_reason(&report, 5), Some(never(1, 1)));
        assert_eq!(rig.status().finished.len(), 1);
    }
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn with_a_cap_of_zero_a_failed_read_leaves_the_lists_as_today_and_is_not_read_again() {
    let (mut rig, wall) = walled();
    rig.hub.ready(5);
    let run = wedge(&rig, &wall, 5, 1, T0 - 2 * HOUR);
    wall.store(T0, Ordering::SeqCst);
    spoil(&rig, &run);
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    rig.pass();
    assert_eq!(read_warnings(&logged, &run), 1, "{}", logged.text());
    assert_eq!(rig.status().finished.len(), 1);
    assert_eq!(done_ms(&rig, &run), None);
    mend(&rig, &run);
    rig.pass();
    assert_eq!(read_warnings(&logged, &run), 1, "{}", logged.text());
    assert_eq!(rig.status().finished.len(), 1);
    assert_eq!(done_ms(&rig, &run), None);
}

fn comment_reads(rig: &Rig, issue: u64) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.join(" ").contains(&format!("issues/{issue}/comments")))
        .count()
}

fn hold_posts(rig: &Rig, issue: u64) -> usize {
    rig.hub
        .writes()
        .iter()
        .filter(|w| w.starts_with(&format!("issue comment {issue} ")))
        .count()
}

fn hold_comments(rig: &Rig, issue: u64) -> Vec<String> {
    rig.hub
        .lock()
        .comments
        .iter()
        .filter(|(_, n, author, body)| {
            *n == issue && author == LOGIN && body.contains("foundry:held")
        })
        .map(|(_, _, _, body)| body.clone())
        .collect()
}

fn the_hold(rig: &mut Rig, wall: &AtomicU64) -> PassReport {
    rig.hub.ready(5);
    wedges(rig, wall, 5, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    report
}

#[test]
fn a_held_issue_gets_one_hold_comment_naming_each_wedge_and_the_newest_attempt() {
    let (mut rig, wall) = capped(3);
    let report = the_hold(&mut rig, &wall);
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_spent_nothing(&rig, &report, 5);
    assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
    let bodies = hold_comments(&rig, 5);
    assert_eq!(bodies.len(), 1);
    let body = &bodies[0];
    let t = utc(T0 - 3 * HOUR + 24 * HOUR);
    assert!(
        body.starts_with(&format!(
            "The factory is holding this issue: its runs have ended stuck 3 times in the last 24 \
             hours, and this project's `stuck_rounds` is 3. It will not be claimed until fewer \
             than 3 of those endings are inside the window; under the present settings that \
             happens at {t} (UTC)."
        )),
        "{body}"
    );
    for (attempt, age) in [(1, 3), (2, 2), (3, 1)] {
        assert!(
            body.contains(&format!("- attempt {attempt}, {}\n", utc(T0 - age * HOUR))),
            "{body}"
        );
    }
    assert!(!body.contains("someone/else"), "{body}");
    assert!(!body.contains("the session reported"), "{body}");
    assert!(body.contains("\n\n<!-- foundry:held 3 -->"), "{body}");
    assert!(
        !rig.hub
            .writes()
            .iter()
            .any(|w| w.starts_with("api") && w.contains("comments/")),
        "{:?}",
        rig.hub.writes()
    );
}

#[test]
fn a_second_pass_posts_no_second_comment_and_reads_no_comments() {
    let (mut rig, wall) = capped(3);
    the_hold(&mut rig, &wall);
    let reads = comment_reads(&rig, 5);
    assert_eq!(reads, 1);
    for _ in 0..3 {
        rig.clock.advance(Duration::from_secs(61));
        rig.hub.issue(5, &["factory:ready"]);
        let report = rig.pass();
        assert_eq!(
            waiting_reason(&report, 5),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
    }
    assert_eq!(comment_reads(&rig, 5), reads);
    assert_eq!(hold_posts(&rig, 5), 1);
}

#[test]
fn two_held_issues_each_get_their_own_hold_comment_once() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    rig.hub.ready(6);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    wedges(&rig, &wall, 6, &[3, 2, 1]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    for issue in [5, 6] {
        assert_eq!(
            waiting_reason(&report, issue),
            Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
        );
        assert_eq!(
            hold_posts(&rig, issue),
            1,
            "{issue}: {:?}",
            rig.hub.writes()
        );
        let bodies = hold_comments(&rig, issue);
        assert_eq!(bodies.len(), 1, "{issue}: {bodies:?}");
        assert!(
            bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
            "{}",
            bodies[0]
        );
        assert_eq!(comment_reads(&rig, issue), 1, "{issue}");
    }
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    for issue in [5, 6] {
        assert_eq!(comment_reads(&rig, issue), 1, "{issue}");
        assert_eq!(hold_posts(&rig, issue), 1, "{issue}");
    }
}

#[test]
fn a_new_lease_holder_reads_the_comments_once_and_finds_the_marker() {
    let (mut rig, wall) = capped(3);
    the_hold(&mut rig, &wall);
    rig.memo = Memo::default();
    rig.clock.advance(Duration::from_secs(61));
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_posts(&rig, 5), 1);
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_posts(&rig, 5), 1);
}

#[test]
fn a_marker_in_another_logins_comment_does_not_count() {
    let (mut rig, wall) = capped(3);
    rig.hub.comment_as(
        5,
        "mallory",
        "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
    );
    the_hold(&mut rig, &wall);
    assert_eq!(hold_posts(&rig, 5), 1);
    assert_eq!(hold_comments(&rig, 5).len(), 1);
}

#[test]
fn a_marker_for_attempt_30_is_not_the_marker_for_attempt_3() {
    let (mut rig, wall) = capped(3);
    rig.hub.comment_as(
        5,
        LOGIN,
        "The factory is holding this issue: earlier.\n\n<!-- foundry:held 30 -->",
    );
    the_hold(&mut rig, &wall);
    assert_eq!(hold_posts(&rig, 5), 1);
    assert!(hold_comments(&rig, 5)[1].contains("<!-- foundry:held 3 -->"));
}

#[test]
fn a_marker_in_a_factory_comment_that_is_not_a_hold_comment_does_not_count() {
    let (mut rig, wall) = capped(3);
    rig.hub.comment_as(
        5,
        LOGIN,
        "The run ended stuck: expected foundry:held 3 in the body",
    );
    rig.hub.comment_as(
        5,
        LOGIN,
        "- attempt 2, time unknown: saw <!-- foundry:held 3 --> in a reply",
    );
    rig.hub.comment_as(
        5,
        LOGIN,
        "The factory stopped this run: stuck.\n\n```text\n<!-- foundry:held 3 -->\n```",
    );
    the_hold(&mut rig, &wall);
    assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
    assert!(hold_comments(&rig, 5)[3].contains("\n\n<!-- foundry:held 3 -->"));
}

#[test]
fn the_factorys_own_marker_for_the_attempt_posts_nothing_and_is_remembered() {
    let (mut rig, wall) = capped(3);
    rig.hub.comment_as(
        5,
        LOGIN,
        "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
    );
    the_hold(&mut rig, &wall);
    assert_eq!(hold_posts(&rig, 5), 0);
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 1);
    assert_eq!(hold_posts(&rig, 5), 0);
}

mod factory_identity {
    use super::*;

    fn fallen_back(rig: &mut Rig) {
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
    }

    #[test]
    fn an_earlier_logins_marker_for_the_attempt_posts_nothing_after_a_fallback() {
        let (mut rig, wall) = capped(3);
        fallen_back(&mut rig);
        rig.hub.comment_as(
            5,
            LOGIN,
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
    }

    #[test]
    fn a_strangers_marker_for_the_attempt_still_does_not_count_after_a_fallback() {
        let (mut rig, wall) = capped(3);
        fallen_back(&mut rig);
        rig.hub.comment_as(
            5,
            "mallory",
            "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
        );
        the_hold(&mut rig, &wall);
        assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
    }
}

#[test]
fn a_failed_read_stores_nothing_keeps_the_hold_and_the_next_pass_reads_again() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(7);
    rig.hub.fail("issues/5/comments", 1);
    let report = the_hold(&mut rig, &wall);
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
    assert_eq!(comment_reads(&rig, 5), 1);
    assert_eq!(hold_posts(&rig, 5), 0);
    rig.clock.advance(Duration::from_secs(61));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_posts(&rig, 5), 1);
}

#[test]
fn a_failed_post_stores_nothing_keeps_the_hold_and_the_next_pass_reads_and_posts() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(7);
    rig.hub.fail("issue comment 5 ", 1);
    let report = the_hold(&mut rig, &wall);
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
    assert!(hold_comments(&rig, 5).is_empty());
    rig.clock.advance(Duration::from_secs(61));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_comments(&rig, 5).len(), 1);
}

#[test]
fn a_hold_comment_the_hider_would_blank_is_not_posted_and_the_next_pass_tries_again() {
    let (mut rig, wall) = capped(3);
    rig.tracker = Hiding::new(
        rig.hub.clone(),
        Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_string()),
    );
    let report = the_hold(&mut rig, &wall);
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 3 * HOUR + 24 * HOUR))
    );
    assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
    assert_eq!(comment_reads(&rig, 5), 1);
    rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()));
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_posts(&rig, 5), 1);
    let bodies = hold_comments(&rig, 5);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert!(
        bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
        "{}",
        bodies[0]
    );
}

#[test]
fn a_hold_comment_is_hidden_once_and_posted_as_it_was_checked() {
    let (mut rig, wall) = capped(3);
    let seen = Arc::new(AtomicBool::new(false));
    let hider = {
        let seen = seen.clone();
        move |text: &str| {
            if text.starts_with("The factory is holding this issue:")
                && seen.swap(true, Ordering::SeqCst)
            {
                crate::secrets::HIDDEN_UNREADABLE.to_string()
            } else {
                text.to_string()
            }
        }
    };
    rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(hider));
    the_hold(&mut rig, &wall);
    assert_eq!(hold_posts(&rig, 5), 1, "{:?}", rig.hub.writes());
    let bodies = hold_comments(&rig, 5);
    assert_eq!(bodies.len(), 1, "{:?}", rig.hub.writes());
    assert!(
        bodies[0].contains("\n\n<!-- foundry:held 3 -->"),
        "{}",
        bodies[0]
    );
}

#[test]
fn a_post_whose_response_is_lost_is_found_by_the_next_passs_fresh_read() {
    let (mut rig, wall) = capped(3);
    rig.hub.fail("issue comment 5 ", 1);
    the_hold(&mut rig, &wall);
    rig.hub.comment_as(
        5,
        LOGIN,
        "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
    );
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 2);
    assert_eq!(hold_posts(&rig, 5), 1);
    assert_eq!(hold_comments(&rig, 5).len(), 1);
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 2);
}

#[test]
fn a_new_wedge_after_release_makes_a_new_newest_attempt_and_posts_one_new_comment() {
    let (mut rig, wall) = capped(3);
    rig.fleet_settings(|f| f.max_runs = 0);
    the_hold(&mut rig, &wall);
    assert_eq!(hold_comments(&rig, 5).len(), 1);
    wall.store(T0 + 21 * HOUR + HOUR / 2, Ordering::SeqCst);
    rig.clock.advance(Duration::from_secs(61));
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(NO_SLOT),
        "{report:?}"
    );
    wedge(&rig, &wall, 5, 4, T0 + 21 * HOUR + HOUR / 2);
    rig.hub.ready(5);
    rig.clock.advance(Duration::from_secs(61));
    let report = rig.pass();
    assert_eq!(
        waiting_reason(&report, 5),
        Some(held(3, 3, T0 - 2 * HOUR + 24 * HOUR))
    );
    let bodies = hold_comments(&rig, 5);
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(
        bodies[1].contains("<!-- foundry:held 4 -->"),
        "{}",
        bodies[1]
    );
    assert!(!bodies[1].contains("- attempt 1,"), "{}", bodies[1]);
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(hold_comments(&rig, 5).len(), 2);
}

#[test]
fn the_comment_lists_wedges_in_attempt_order_with_time_unknown_and_no_reason() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    let first = wedge(&rig, &wall, 5, 1, T0 - 3 * HOUR);
    wedge(&rig, &wall, 5, 2, T0 - 2 * HOUR);
    let third = RunId::new(REPO, 5, 3).unwrap();
    wall.store(T0 - HOUR, Ordering::SeqCst);
    let cause = Cause::new(CauseStep::Start, "test");
    for event in [
        Event::StepChanged {
            step: format!("approved {LABELED_AT}"),
        },
        Event::Stuck {
            reason: "  ".into(),
            branch: None,
            commits_ahead: None,
        },
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
        Event::Finished {
            outcome: Outcome::Stuck,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    ] {
        rig.ledger.write(&third, &event, &cause).unwrap();
    }
    wall.store(T0, Ordering::SeqCst);
    spoil(&rig, &first);
    rig.pass();
    let bodies = hold_comments(&rig, 5);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let lines: Vec<&str> = bodies[0].lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(
        lines,
        [
            "- attempt 1, time unknown".to_string(),
            format!("- attempt 2, {}", utc(T0 - 2 * HOUR)),
            format!("- attempt 3, {}", utc(T0 - HOUR)),
        ]
    );
}

#[test]
fn under_the_cap_or_with_a_cap_of_zero_no_comment_is_read_or_posted() {
    for (rounds, ages) in [(3, &[2, 1][..]), (0, &[3, 2, 1][..])] {
        let (mut rig, wall) = capped(rounds);
        rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
        rig.pool = Pool::Spent {
            horizon: Some(Duration::from_secs(90 * 60)),
            no_accounts: false,
        };
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, ages);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty());
        assert_eq!(comment_reads(&rig, 5), 0, "{:?}", rig.hub.calls());
        assert_eq!(hold_posts(&rig, 5), 0);
    }
}

struct LostAtTheRead(Arc<Hub>);

impl Guard for LostAtTheRead {
    fn check(&self) -> Result<u64, LeaseLost> {
        let read = self
            .0
            .calls()
            .iter()
            .any(|call| call.join(" ").contains("issues/5/comments"));
        if read {
            self.0.lost.store(true, Ordering::SeqCst);
            return Err(LeaseLost {
                reason: "the lease was lost during the comment read".into(),
            });
        }
        Ok(1)
    }
}

#[test]
fn a_lease_lost_during_the_comment_read_posts_no_comment() {
    let (mut rig, wall) = capped(3);
    rig.hub.ready(5);
    wedges(&rig, &wall, 5, &[3, 2, 1]);
    rig.guard = Box::new(LostAtTheRead(rig.hub.clone()));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 1, "{:?}", rig.hub.calls());
    assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
    assert!(
        rig.hub.late_writes().is_empty(),
        "{:?}",
        rig.hub.late_writes()
    );
}

#[test]
fn the_apps_bot_marker_for_the_attempt_posts_nothing_and_is_remembered() {
    const BOT: &str = "original-solutions-foundry[bot]";
    let (mut rig, wall) = capped(3);
    rig.project.bot = Some(BOT.into());
    rig.hub.ready(5);
    rig.hub.comment_as(
        5,
        BOT,
        "The factory is holding this issue: earlier.\n\n<!-- foundry:held 3 -->",
    );
    the_hold(&mut rig, &wall);
    assert_eq!(comment_reads(&rig, 5), 1);
    assert_eq!(hold_posts(&rig, 5), 0, "{:?}", rig.hub.writes());
    rig.clock.advance(Duration::from_secs(61));
    rig.pass();
    assert_eq!(comment_reads(&rig, 5), 1);
    assert_eq!(hold_posts(&rig, 5), 0);
}

#[test]
fn a_lease_lost_before_the_post_writes_no_comment() {
    for checks in 0..40 {
        let (mut rig, wall) = capped(3);
        rig.hub.ready(5);
        wedges(&rig, &wall, 5, &[3, 2, 1]);
        rig.guard_for(checks);
        rig.pass();
        assert!(
            rig.hub.late_writes().is_empty(),
            "after {checks} checks: {:?}",
            rig.hub.late_writes()
        );
    }
}
