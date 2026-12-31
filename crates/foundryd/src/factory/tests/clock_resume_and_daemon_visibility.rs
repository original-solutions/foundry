
use foundry_proto::factory::{ProjectHost, RunId};

use super::*;
use crate::factory::ledger::events::{Cause, CauseStep, Event};
use crate::test_log::Logged;

fn a_run_event_at(store: &Arc<Mutex<Store>>, issue: u64, generation: u64) {
    let run = RunId::new("rawphp/softfac", issue, 1).unwrap();
    ledger::Ledger::new(
        store.clone(),
        me(),
        generation,
        Arc::new(|t: &str| t.to_owned()),
    )
    .write(
        &run,
        &Event::StepChanged {
            step: "a step".into(),
        },
        &Cause::new(CauseStep::Start, "test"),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_event_written_after_the_first_tick_raises_the_generation_a_later_tick_is_given() {
    let (_dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    a_run_event_at(&store, 3, 7);
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first tick", || host2.ticks(project(1)) == 1)
    })
    .await
    .unwrap();
    a_run_event_at(&store, 4, 11);
    clock.advance(LEASE_TICK);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || wait_for("a second tick", || host2.ticks(project(1)) == 2))
        .await
        .unwrap();
    running.abort();
    assert_eq!(host.given(project(1)), vec![7, 11]);
}

fn unreadable_run_event(db: &std::path::Path, issue: u64) {
    let other = MachineId(uuid::Uuid::from_u128(0x2));
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![
                format!("{}/{other}/1", run(issue)),
                other.to_string(),
                r#"{"kind":"run_event","later":true}"#
            ],
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_run_event_after_the_first_tick_leaves_the_lease_ticking_with_what_it_read() {
    let (dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    a_run_event_at(&store, 3, 7);
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("the first tick", || host2.ticks(project(1)) == 1)
    })
    .await
    .unwrap();
    unreadable_run_event(&dir.path().join("foundry.db"), 4);
    clock.advance(LEASE_TICK);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a tick past the unreadable row", || {
            host2.ticks(project(1)) == 2
        })
    })
    .await
    .unwrap();
    a_run_event_at(&store, 5, 11);
    clock.advance(LEASE_TICK);
    let host2 = host.clone();
    tokio::task::spawn_blocking(move || {
        wait_for("a tick that reads the later event", || {
            host2.ticks(project(1)) == 3
        })
    })
    .await
    .unwrap();
    running.abort();
    assert_eq!(host.given(project(1)), vec![7, 7, 11]);
}

#[test]
fn the_run_events_are_read_again_only_above_what_each_writer_was_read_to() {
    let (dir, store) = open_store();
    a_run_event_at(&store, 3, 7);
    let mut generations = EventGenerations::default();
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute(
            "UPDATE factory_records SET record = '{\"kind\":\"run_event\"}' \
                     WHERE kind = 'run_event'",
            [],
        )
        .unwrap();
    a_run_event_at(&store, 5, 11);
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
    assert!(store.lock().unwrap().run_events(&run(3)).is_err());
}

#[test]
fn a_run_event_that_cannot_be_read_fails_the_read_and_the_rest_are_still_read() {
    let (dir, store) = open_store();
    a_run_event_at(&store, 3, 7);
    unreadable_run_event(&dir.path().join("foundry.db"), 4);
    a_run_event_at(&store, 5, 11);
    let mut generations = EventGenerations::default();
    assert!(generations.read(&store, "rawphp/softfac").is_err());
    assert_eq!(generations.highest, 11);
    assert!(!generations.read_once);
}

fn stored_by(store: &Arc<Mutex<Store>>, writer: MachineId) -> u64 {
    store
        .lock()
        .unwrap()
        .highest_factory_version(writer)
        .unwrap()
        .unwrap()
}

#[test]
fn each_writer_is_read_again_only_above_what_it_had_stored_when_a_read_began() {
    let (_dir, store) = open_store();
    a_run_event_at(&store, 3, 7);
    let mut generations = EventGenerations::default();
    generations.read(&store, "rawphp/softfac").unwrap();
    generations.read(&store, "rawphp/softfac").unwrap();
    let first = stored_by(&store, me());
    assert_eq!(generations.marks, BTreeMap::from([(me(), first)]));
    a_run_event_at(&store, 5, 11);
    let later = stored_by(&store, me());
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
    assert_eq!(generations.marks, BTreeMap::from([(me(), later)]));
    a_run_event_at(&store, 6, 13);
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 13);
}

fn unreadable_run_event_by(db: &std::path::Path, writer: MachineId, issue: u64, version: u64) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, ?3, ?4)",
            rusqlite::params![
                format!("{}/{writer}/{version}", run(issue)),
                writer.to_string(),
                i64::try_from(version).unwrap(),
                r#"{"kind":"run_event","later":true}"#
            ],
        )
        .unwrap();
}

fn without_unreadable_rows(db: &std::path::Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "DELETE FROM factory_records WHERE record LIKE '%\"later\":true%'",
            [],
        )
        .unwrap();
}

#[test]
fn a_writer_with_a_run_event_that_cannot_be_read_is_marked_just_below_it_and_its_other_events_still_count()
 {
    let (dir, store) = open_store();
    let db = dir.path().join("foundry.db");
    a_run_event_at(&store, 3, 7);
    let mut generations = EventGenerations::default();
    generations.read(&store, "rawphp/softfac").unwrap();
    a_run_event_at(&store, 4, 12);
    a_run_event_at(&store, 5, 9);
    let unreadable = stored_by(&store, me()) + 1;
    unreadable_run_event_by(&db, me(), 4, unreadable);
    for _ in 0..3 {
        assert!(generations.read(&store, "rawphp/softfac").is_err());
        assert_eq!(generations.highest, 12);
        assert_eq!(generations.marks.get(&me()), Some(&(unreadable - 1)));
    }
    without_unreadable_rows(&db);
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 12);
    assert_eq!(generations.marks.get(&me()), Some(&stored_by(&store, me())));
}

#[test]
fn a_run_event_stored_while_a_read_runs_is_below_no_mark_that_read_takes() {
    let (_dir, store) = open_store();
    a_run_event_at(&store, 3, 7);
    let mut generations = EventGenerations::default();
    generations.read(&store, "rawphp/softfac").unwrap();
    generations.read(&store, "rawphp/softfac").unwrap();
    let before = stored_by(&store, me());
    let began = generations.reached(&store);
    a_run_event_at(&store, 5, 11);
    generations
        .read_after(&store, "rawphp/softfac", began)
        .unwrap();
    assert_eq!(generations.marks.get(&me()), Some(&before));
    assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
}

#[test]
fn a_repo_with_no_runs_reads_no_run_event_rows_of_other_repos() {
    let (_dir, store) = open_store();
    a_run_event_at(&store, 3, 7);
    let mut generations = EventGenerations::default();
    assert_eq!(generations.read(&store, "rawphp/other").unwrap(), 0);
    let before = Store::run_rows_read();
    assert_eq!(generations.read(&store, "rawphp/other").unwrap(), 0);
    assert_eq!(Store::run_rows_read(), before);
}

fn a_machine_that_takes_runs(store: &Arc<Mutex<Store>>) {
    let mut settings = settings_with(&[(1, LOGIN)]);
    settings.machines.push(foundry_proto::settings::Machine {
        id: me(),
        name: "builder".into(),
        address: String::new(),
        key: Hex::default(),
    });
    settings.limits.insert(
        me(),
        foundry_proto::settings::Limits {
            max_sessions: 8,
            max_load_per_core: 1.0,
            min_free_disk: foundry_proto::units::Bytes(10_000_000_000),
        },
    );
    let mut store = store.lock().unwrap();
    store.apply_settings(settings).unwrap();
    let version = store.own_next_version().unwrap();
    let sample = foundry_proto::record::AnyRecord::MachineSample(foundry_proto::record::Record {
        version,
        ..crate::factory::runs::testing::sample(me(), 0)
    });
    store.apply(&sample, me()).unwrap();
    let held = foundry_proto::factory::MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        sandbox: Some(true),
        ..Default::default()
    };
    store
        .write_own_factory(me(), foundry_proto::factory::FactoryBody::Held(held))
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claim_that_failed_in_a_served_pass_is_warned_through_the_hosts_hider() {
    let logged = Logged::everywhere();
    let (_dir, store) = open_store();
    a_machine_that_takes_runs(&store);
    let fake = fake_host();
    let hub = Hub::new();
    hub.ready(5);
    fake.worker.on_create(Err(worker::WorkerError::Failed(
        "refused ghp_secret123".into(),
    )));
    fake.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(hub, shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    *fake.hider.lock().unwrap() = Some(hiding());
    let service = Factory::new(store.clone(), me(), fake, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let failed = format!("{}", run(5));
    let warned = || {
        logged.warnings().iter().any(|warning| {
            warning.contains(&failed)
                && warning.contains("error: the call failed: refused [hidden]")
        })
    };
    for _ in 0..4 {
        if warned() {
            break;
        }
        clock.advance(Duration::from_secs(600));
        a_while().await;
    }
    running.abort();
    assert!(warned(), "{}", logged.text());
    assert!(
        !logged.text().contains("ghp_secret123"),
        "{}",
        logged.text()
    );
}

fn run(issue: u64) -> RunId {
    RunId::new("rawphp/softfac", issue, 1).unwrap()
}

fn report(runs: &[(u64, &str)]) -> pass::PassReport {
    pass::PassReport {
        runs: runs
            .iter()
            .map(|(issue, said)| (run(*issue), (*said).to_owned()))
            .collect(),
        ..pass::PassReport::default()
    }
}

fn hiding() -> Hide {
    Arc::new(|text: &str| text.replace("ghp_secret123", "[hidden]"))
}

#[test]
fn a_run_error_is_warned_once_while_it_says_the_same_with_its_secrets_hidden() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        let failing = report(&[(5, "error: the push was refused: ghp_secret123")]);
        for _ in 0..3 {
            log_run_notes(project(1), &failing, &mut said, &hiding());
        }
    }
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("[hidden]"), "{warnings:?}");
    assert!(warnings[0].contains(&run(5).to_string()), "{warnings:?}");
    assert!(
        !logged.text().contains("ghp_secret123"),
        "{}",
        logged.text()
    );
}

#[test]
fn a_run_note_is_logged_when_it_changes_and_not_while_it_stays() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI"), (6, "claimed")]),
            &mut said,
            &hiding(),
        );
        log_run_notes(
            project(1),
            &report(&[(5, "the pull request is open"), (6, "claimed")]),
            &mut said,
            &hiding(),
        );
    }
    let text = logged.text();
    assert_eq!(text.matches("it waits for CI").count(), 1, "{text}");
    assert_eq!(text.matches("claimed").count(), 1, "{text}");
    assert_eq!(
        text.matches("the pull request is open").count(),
        1,
        "{text}"
    );
    assert!(logged.warnings().is_empty(), "{text}");
}

#[test]
fn a_run_a_whole_pass_no_longer_names_is_forgotten_and_one_that_ended_early_forgets_none() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
        let ended = pass::PassReport {
            failed: Some("GitHub did not answer".into()),
            ..report(&[])
        };
        log_run_notes(project(1), &ended, &mut said, &hiding());
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
        log_run_notes(project(1), &report(&[]), &mut said, &hiding());
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
    }
    let text = logged.text();
    assert_eq!(text.matches("it waits for CI").count(), 2, "{text}");
}

#[test]
fn a_pass_that_lost_the_lease_forgets_none_of_the_runs_it_said() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
        let lost = pass::PassReport {
            lease_lost: true,
            ..report(&[])
        };
        log_run_notes(project(1), &lost, &mut said, &hiding());
        log_run_notes(
            project(1),
            &report(&[(5, "it waits for CI")]),
            &mut said,
            &hiding(),
        );
    }
    let text = logged.text();
    assert_eq!(text.matches("it waits for CI").count(), 1, "{text}");
}

#[test]
fn a_claim_that_failed_is_warned_with_its_secrets_hidden() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        let failing = report(&[(
            5,
            "claimed on a-host; error: the worker refused: ghp_secret123",
        )]);
        log_run_notes(project(1), &failing, &mut said, &hiding());
    }
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("claimed on a-host; error: the worker refused: [hidden]"),
        "{warnings:?}"
    );
    assert!(
        !logged.text().contains("ghp_secret123"),
        "{}",
        logged.text()
    );
}

#[test]
fn an_orphan_that_was_not_archived_is_warned_with_its_secrets_hidden() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        let failing = report(&[(
            5,
            "an orphan was not archived: the store refused: ghp_secret123",
        )]);
        log_run_notes(project(1), &failing, &mut said, &hiding());
    }
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("an orphan was not archived: the store refused: [hidden]"),
        "{warnings:?}"
    );
}

#[test]
fn a_run_with_an_error_among_its_notes_is_warned_once_with_all_of_them() {
    let logged = Logged::default();
    let mut said = BTreeMap::new();
    {
        let _capture = logged.capture();
        let notes = report(&[
            (5, "it waits for CI"),
            (5, "error: the push was refused: ghp_secret123"),
        ]);
        log_run_notes(project(1), &notes, &mut said, &hiding());
    }
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("it waits for CI; error: the push was refused: [hidden]"),
        "{warnings:?}"
    );
    assert_eq!(logged.text().matches("it waits for CI").count(), 1);
}

#[test]
fn a_project_whose_fleet_switch_is_on_with_no_valid_login_is_told_so() {
    for logins in [vec![], vec!["not a login!".to_owned()]] {
        let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
        settings
            .project_factory
            .get_mut(&project(2))
            .unwrap()
            .logins = logins;
        let (watched, left_out) = watched_and_left_out(&settings);
        assert_eq!(
            watched.iter().map(|w| w.project).collect::<Vec<_>>(),
            [project(1)]
        );
        let reason = left_out.get(&project(2)).expect("a reason");
        for words in ["factory:<project>", "login"] {
            assert!(reason.contains(words), "{words} in {reason}");
        }
        assert!(!reason.contains("not a login!"), "{reason}");
    }
}

#[test]
fn a_project_whose_host_switch_is_on_with_no_valid_login_is_told_so() {
    let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
    settings.project_factory.get_mut(&project(2)).unwrap().on = false;
    settings.project_host.insert(
        project(2),
        ProjectHost {
            on: true,
            paused: false,
            login: "not a login!".into(),
            options: foundry_proto::factory::HostOptions::Vims(
                foundry_proto::factory::VimsOptions::default(),
            ),
        },
    );
    let (watched, left_out) = watched_and_left_out(&settings);
    assert_eq!(
        watched.iter().map(|w| w.project).collect::<Vec<_>>(),
        [project(1)]
    );
    let reason = left_out.get(&project(2)).expect("a reason");
    for words in ["host:<project>", "vims", "login"] {
        assert!(reason.contains(words), "{words} in {reason}");
    }
    assert!(!reason.contains("not a login!"), "{reason}");
}

#[test]
fn a_project_on_with_a_repo_that_is_not_on_github_is_told_so() {
    let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
    settings.projects[1].repo = "https://gitlab.com/rawphp/softfac2".into();
    let (watched, left_out) = watched_and_left_out(&settings);
    assert_eq!(
        watched.iter().map(|w| w.project).collect::<Vec<_>>(),
        [project(1)]
    );
    let reason = left_out.get(&project(2)).expect("a reason");
    assert!(reason.contains("GitHub"), "{reason}");
}

#[test]
fn a_project_with_neither_switch_on_is_not_left_out() {
    let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
    let factory = settings.project_factory.get_mut(&project(2)).unwrap();
    factory.on = false;
    factory.logins.clear();
    settings.projects[1].repo = "https://gitlab.com/rawphp/softfac2".into();
    let (_, left_out) = watched_and_left_out(&settings);
    assert!(left_out.is_empty(), "{left_out:?}");
}
