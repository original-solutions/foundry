use super::*;
use foundry_proto::factory::IssueRef;

fn waiting_of(report: &PassReport, issue: u64) -> Waiting {
    report
        .waiting
        .iter()
        .find(|w| w.issue == issue)
        .cloned()
        .unwrap_or_else(|| panic!("{issue} does not wait: {report:?}"))
}

fn ours(number: u64) -> IssueRef {
    IssueRef {
        repo: None,
        number: number.into(),
    }
}

fn rig_blocked_by_2() -> Rig {
    let rig = Rig::new();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |i| i.linked = vec![2]);
    rig
}

fn rig_with_no_builder() -> Rig {
    let mut rig = Rig::new();
    rig.view = StoreView::builder().online(me()).build();
    rig
}

#[test]
fn a_blocked_issue_left_for_a_slot_past_blockers_every_still_names_its_blocker() {
    let mut rig = rig_blocked_by_2();
    let report = rig.pass();
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));

    rig.fleet_settings(|f| f.max_runs = 0);
    rig.clock.advance(BLOCKERS_EVERY + Duration::from_secs(1));
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert_eq!(waiting.reason, NO_SLOT, "{report:?}");
    assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
    assert!(waiting.blockers_read, "{report:?}");
    assert_eq!(rig.status().ready, vec![waiting]);
}

#[test]
fn a_blocked_issue_edited_since_its_read_and_left_for_a_slot_still_names_its_blocker() {
    let mut rig = rig_blocked_by_2();
    rig.pass();

    rig.fleet_settings(|f| f.max_runs = 0);
    rig.hub
        .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert_eq!(waiting.reason, NO_SLOT, "{report:?}");
    assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
    assert!(waiting.blockers_read, "{report:?}");
}

#[test]
fn an_issue_read_clear_has_no_blockers_and_says_they_were_read() {
    let mut rig = rig_with_no_builder();
    rig.hub.ready(5);
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert!(waiting.reason.contains("no machine"), "{report:?}");
    assert!(waiting.blocked_by.is_empty(), "{report:?}");
    assert!(waiting.blockers_read, "{report:?}");
}

#[test]
fn an_issue_its_claim_finds_blocked_by_a_live_depends_on_names_that_blocker() {
    let mut rig = rig_with_no_builder();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.pass();

    rig.hub
        .edit(5, |i| i.body = "Do it.\n\n## Depends on\n\n#2\n".into());
    rig.view = fleet();
    rig.clock.advance(Duration::from_secs(30));
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty());
    let waiting = waiting_of(&report, 5);
    assert!(waiting.reason.ends_with(FROM_TEXT), "{report:?}");
    assert_eq!(waiting.blocked_by, vec![ours(2)], "{report:?}");
    assert!(waiting.blockers_read, "{report:?}");
}

#[test]
fn an_issue_that_waits_before_any_read_says_its_blockers_were_not_read() {
    let mut rig = rig_blocked_by_2();
    rig.fleet_settings(|f| f.paused = true);
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert!(waiting.reason.contains("paused"), "{report:?}");
    assert!(!waiting.blockers_read, "{report:?}");
    assert!(waiting.blocked_by.is_empty(), "{report:?}");
    assert!(!waiting.high_priority, "{report:?}");
}

#[test]
fn priority_high_in_any_letter_case_marks_the_entry_high() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 0);
    rig.hub.ready(5);
    rig.hub.issue(7, &["factory:ready", "Priority:High"]);
    rig.hub.issue(9, &["factory:ready", PRIORITY_HIGH]);
    rig.hub.issue(11, &["factory:ready", "priority:higher"]);
    let report = rig.pass();
    for (n, high) in [(5, false), (7, true), (9, true), (11, false)] {
        assert_eq!(
            waiting_of(&report, n).high_priority,
            high,
            "{n}: {report:?}"
        );
    }
}

#[test]
fn a_depends_on_blocker_in_another_repo_names_its_repo_and_the_reason_keeps_its_suffix() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |i| {
        i.body = "Do it.\n\n## Depends on\n\n- #2\n- other/repo#3\n".into()
    });
    for _ in 0..2 {
        let report = rig.pass();
        let waiting = waiting_of(&report, 5);
        assert_eq!(
            waiting.blocked_by,
            vec![
                ours(2),
                IssueRef {
                    repo: Some("other/repo".into()),
                    number: 3.into()
                }
            ],
            "{report:?}"
        );
        assert!(waiting.reason.ends_with(FROM_TEXT), "{report:?}");
        assert!(waiting.blockers_read, "{report:?}");
        rig.clock.advance(Duration::from_secs(30));
    }
}

#[test]
fn a_linked_blocker_in_the_projects_own_repo_in_another_case_names_no_repo() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.hub
        .edit(5, |i| i.linked_in = vec![(REPO.to_ascii_uppercase(), 4)]);
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert_eq!(waiting.blocked_by, vec![ours(4)], "{report:?}");
    assert_eq!(waiting.reason, "blocked by #4", "{report:?}");
}

#[test]
fn a_later_read_that_finds_it_clear_empties_its_blockers_and_leaving_ready_drops_them() {
    let mut rig = rig_blocked_by_2();
    rig.view = StoreView::builder().online(me()).build();
    let report = rig.pass();
    assert_eq!(waiting_of(&report, 5).blocked_by, vec![ours(2)]);

    rig.hub.edit(5, |i| i.linked = vec![]);
    rig.clock.advance(BLOCKERS_EVERY + Duration::from_secs(1));
    let report = rig.pass();
    let waiting = waiting_of(&report, 5);
    assert!(waiting.reason.contains("no machine"), "{report:?}");
    assert!(waiting.blocked_by.is_empty(), "{report:?}");
    assert!(waiting.blockers_read, "{report:?}");
    assert!(rig.memo.blockers.contains_key(&5.into()));

    rig.hub
        .edit(5, |i| i.labels = vec!["factory:needs-info".into()]);
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert!(!rig.memo.blockers.contains_key(&5.into()));
}

mod stage_times {
    use super::*;
    use crate::factory::ledger::events::Outcome;
    use crate::wall::system_ms;

    const BASE: u64 = 10 * 60 * 1000;

    fn wall(rig: &mut Rig, back: u64) {
        let at = system_ms() - back;
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || at));
    }

    fn stamped(rig: &Rig, run: &RunId, event: &Event) -> u64 {
        rig.ledger
            .write(run, event, &Cause::new(CauseStep::Start, "test"))
            .unwrap()
            .ms
    }

    fn claimed_ms(rig: &Rig, run: &RunId) -> u64 {
        let events = rig.store.lock().unwrap().run_events(run).unwrap();
        events
            .iter()
            .find(|e| e.event == "claimed")
            .expect("a claimed event")
            .ms
    }

    fn live_of(rig: &mut Rig, run: &RunId) -> LiveRun {
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let status = rig.status();
        status
            .runs
            .iter()
            .find(|r| r.run == *run)
            .cloned()
            .unwrap_or_else(|| panic!("the run is live: {status:?}"))
    }

    fn building_run(rig: &mut Rig) -> RunId {
        rig.hub.issue(7, &["factory:building"]);
        rig.hub
            .edit(7, |issue| issue.assignees = vec![LOGIN.into()]);
        wall(rig, BASE);
        rig.run_in(7, 1, State::Building)
    }

    fn opened() -> Event {
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        }
    }

    fn adopted() -> Event {
        Event::PrAdopted {
            pr: 12,
            branch: "fac/7-1".into(),
            run: "o/foundry#7/1".into(),
        }
    }

    fn checkout(attempt: u32) -> Event {
        Event::GateCheckout {
            attempt,
            dir: "/d".into(),
            sha: "a1".into(),
            base_sha: "b1".into(),
        }
    }

    #[test]
    fn a_live_run_names_when_it_was_claimed_built_and_gated() {
        let mut rig = Rig::new();
        let run = building_run(&mut rig);
        let claimed = claimed_ms(&rig, &run);
        wall(&mut rig, BASE - 1_000);
        let built = stamped(&rig, &run, &opened());
        wall(&mut rig, BASE - 2_000);
        stamped(&rig, &run, &opened());
        wall(&mut rig, BASE - 3_000);
        stamped(&rig, &run, &checkout(1));
        wall(&mut rig, BASE - 4_000);
        let gated = stamped(&rig, &run, &checkout(2));
        let live = live_of(&mut rig, &run);
        assert_eq!(live.claimed_at, Some(claimed), "{live:?}");
        assert_eq!(live.built_at, Some(built), "the first pr_opened: {live:?}");
        assert_eq!(
            live.gate_at,
            Some(gated),
            "the newest gate_checkout: {live:?}"
        );
    }

    #[test]
    fn a_live_run_that_adopted_a_pull_request_was_built_when_it_adopted_it() {
        let mut rig = Rig::new();
        let run = building_run(&mut rig);
        wall(&mut rig, BASE - 1_000);
        stamped(&rig, &run, &opened());
        wall(&mut rig, BASE - 2_000);
        let adopted_at = stamped(&rig, &run, &adopted());
        let live = live_of(&mut rig, &run);
        assert_eq!(live.built_at, Some(adopted_at), "{live:?}");
    }

    #[test]
    fn a_live_run_with_no_pull_request_or_gate_names_neither() {
        let mut rig = Rig::new();
        let run = building_run(&mut rig);
        let live = live_of(&mut rig, &run);
        assert_eq!(live.built_at, None, "{live:?}");
        assert_eq!(live.gate_at, None, "{live:?}");
        assert!(live.claimed_at.is_some(), "{live:?}");
    }

    mod run_activity {
        use super::*;
        use foundry_proto::factory::RunActivity;

        const SESSION: &str = "5b0f8a52-7c4e-4a8e-9d55-0b5e8f1f6a10";
        const HEAD: &str = "cb6b77800000000000000000000000000000000a";

        fn step(rig: &mut Rig, run: &RunId, back: u64, text: &str) -> u64 {
            wall(rig, back);
            stamped(rig, run, &Event::StepChanged { step: text.into() })
        }

        fn activity_of(live: &LiveRun) -> (Option<RunActivity>, Option<u64>) {
            (live.activity, live.activity_since)
        }

        #[test]
        fn a_ci_attempt_whose_gate_session_passed_its_receipt_is_at_its_checks_since_the_receipt() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            step(
                &mut rig,
                &run,
                BASE - 1_000,
                &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
            );
            step(
                &mut rig,
                &run,
                BASE - 2_000,
                &format!("gate-session-started 1 {SESSION}"),
            );
            let receipt = step(&mut rig, &run, BASE - 3_000, "gate-receipt-passed 1");
            let live = live_of(&mut rig, &run);
            assert_eq!(
                activity_of(&live),
                (Some(RunActivity::Checks), Some(receipt)),
                "{live:?}"
            );
        }

        #[test]
        fn two_checks_steps_in_a_row_are_at_the_checks_since_the_first() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            let first = step(
                &mut rig,
                &run,
                BASE - 1_000,
                &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
            );
            step(&mut rig, &run, BASE - 2_000, "checks-waiting 6 3827778");
            let live = live_of(&mut rig, &run);
            assert_eq!(
                activity_of(&live),
                (Some(RunActivity::Checks), Some(first)),
                "{live:?}"
            );
        }

        #[test]
        fn a_run_whose_newest_step_maps_to_nothing_has_no_activity_even_after_a_passed_gate() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            step(
                &mut rig,
                &run,
                BASE - 1_000,
                &format!("gate-passed {HEAD} 1"),
            );
            step(&mut rig, &run, BASE - 2_000, "feedback-read 6 3827778");
            let live = live_of(&mut rig, &run);
            assert_eq!(activity_of(&live), (None, None), "{live:?}");
        }

        #[test]
        fn a_run_sent_back_by_its_gate_and_typing_again_is_building() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            step(&mut rig, &run, BASE - 1_000, "gate-failing 1 gate");
            let typed = step(
                &mut rig,
                &run,
                BASE - 2_000,
                &format!("send-typed {SESSION}"),
            );
            let live = live_of(&mut rig, &run);
            assert_eq!(
                activity_of(&live),
                (Some(RunActivity::Building), Some(typed)),
                "{live:?}"
            );
        }
    }

    mod arbiter_ruling {
        use super::*;
        use crate::factory::ledger::steps::Step;

        #[test]
        fn a_live_run_whose_ruling_was_requested_carries_it() {
            let mut rig = Rig::new();
            let run = building_run(&mut rig);
            wall(&mut rig, BASE - 1_000);
            let requested = Step::RulingRequested {
                k: 1,
                head: SHA.into(),
                machine: "forge".into(),
                ids: vec!["f1".into()],
            };
            stamped(
                &rig,
                &run,
                &Event::StepChanged {
                    step: requested.to_string(),
                },
            );
            let live = live_of(&mut rig, &run);
            let ruling = live.ruling.as_ref().expect("a ruling");
            assert_eq!(
                (ruling.k, ruling.ids.clone()),
                (1, vec!["f1".to_owned()]),
                "{live:?}"
            );
        }
    }

    fn held_live(rig: &mut Rig, label: &str, to: State, said: &Event) -> (RunId, u64) {
        if !label.is_empty() {
            rig.hub.issue(5, &[label]);
        }
        wall(rig, BASE);
        let run = RunId::new(REPO, 5, 1).unwrap();
        stamped(
            rig,
            &run,
            &Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
        );
        for (from, to) in [
            (State::Ready, State::Triage),
            (State::Triage, State::Building),
        ] {
            stamped(rig, &run, &Event::StateChanged { from, to });
        }
        wall(rig, BASE - 1_000);
        stamped(rig, &run, said);
        wall(rig, BASE - 2_000);
        let newest = stamped(rig, &run, said);
        stamped(
            rig,
            &run,
            &Event::StateChanged {
                from: State::Building,
                to,
            },
        );
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        (run, newest)
    }

    fn held_of(rig: &mut Rig, run: &RunId) -> HeldUp {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let held = rig.status().held_up;
        held.into_iter()
            .find(|h| h.run == *run)
            .unwrap_or_else(|| panic!("{run} is not held up"))
    }

    #[test]
    fn a_confirmed_stuck_run_the_pass_cannot_finish_is_held_since_its_newest_stuck_and_named_by_its_issue()
     {
        let mut rig = Rig::new();
        let stuck = Event::Stuck {
            reason: "no".into(),
            branch: None,
            commits_ahead: None,
        };
        let (run, newest) = held_live(&mut rig, "factory:stuck", State::Stuck, &stuck);
        stamped(
            &rig,
            &run,
            &Event::StepChanged {
                step: format!("approved {LABELED_AT}"),
            },
        );
        rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER no_finish BEFORE INSERT ON factory_records \
                     WHEN NEW.kind = 'run_event' AND NEW.record LIKE '%finished%' \
                     BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
            )
            .unwrap();
        let report = rig.pass();
        let held = rig
            .status()
            .held_up
            .into_iter()
            .find(|h| h.run == run)
            .unwrap_or_else(|| panic!("{run} is not held up: {report:?}"));
        assert!(
            rig.ledger
                .read(&run)
                .unwrap()
                .iter()
                .all(|e| e.event != "finished"),
            "{report:?}"
        );
        assert_eq!(held.held_since, Some(newest), "{held:?}");
        assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
    }

    #[test]
    fn a_live_needs_info_run_is_held_since_its_newest_questions() {
        let mut rig = Rig::new();
        let asked = Event::QuestionsPosted {
            questions: "Which login?".into(),
        };
        let (run, newest) = held_live(&mut rig, "factory:needs-info", State::NeedsInfo, &asked);
        let held = held_of(&mut rig, &run);
        assert_eq!(held.held_since, Some(newest), "{held:?}");
        assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
    }

    #[test]
    fn a_live_held_run_whose_issue_title_is_unknown_names_none() {
        let mut rig = Rig::new();
        let asked = Event::QuestionsPosted {
            questions: "Which login?".into(),
        };
        let (run, _) = held_live(&mut rig, "", State::NeedsInfo, &asked);
        let held = held_of(&mut rig, &run);
        assert_eq!(held.title, None, "{held:?}");
    }

    fn finished_held(rig: &mut Rig, title: Option<&str>) -> (RunId, u64) {
        rig.hub.issue(5, &["factory:stuck"]);
        wall(rig, BASE);
        let run = rig.run_in(5, 1, State::Building);
        stamped(
            rig,
            &run,
            &Event::SessionLaunched {
                thread_id: SessionId(uuid::Uuid::from_u128(0xe5)).to_string(),
                worktree: None,
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: title.map(str::to_owned),
            },
        );
        wall(rig, BASE - 1_000);
        let stuck_at = stamped(
            rig,
            &run,
            &Event::Stuck {
                reason: "the gate failed".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        for event in [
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
            stamped(rig, &run, &event);
        }
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        (run, stuck_at)
    }

    #[test]
    fn a_finished_held_up_run_is_held_since_its_stuck_and_named_by_its_run_title() {
        let mut rig = Rig::new();
        let (run, stuck_at) = finished_held(&mut rig, Some("feat: the clock"));
        let held = held_of(&mut rig, &run);
        assert_eq!(held.held_since, Some(stuck_at), "{held:?}");
        assert_eq!(held.title.as_deref(), Some("feat: the clock"), "{held:?}");
    }

    #[test]
    fn a_finished_held_up_run_with_no_title_is_named_by_its_issue() {
        let mut rig = Rig::new();
        let (run, _) = finished_held(&mut rig, None);
        let held = held_of(&mut rig, &run);
        assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
    }

    #[test]
    fn a_finished_held_up_run_whose_events_cannot_be_read_is_held_since_none() {
        let mut rig = Rig::new();
        let (run, _) = finished_held(&mut rig, Some("feat: the clock"));
        rig.pass();
        super::super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
        let held = held_of(&mut rig, &run);
        assert_eq!(held.held_since, None, "{held:?}");
    }
}

mod typical_minutes {
    use super::*;
    use crate::factory::ledger::events::Outcome;
    use crate::wall::system_ms;

    fn at(rig: &mut Rig, ms: u64) {
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || ms));
    }

    fn finished(rig: &mut Rig, issue: u64, outcome: Outcome, total_ms: u64) {
        let begun = system_ms() - 24 * 60 * 60 * 1000;
        at(rig, begun);
        let run = rig.run_in(issue, 1, State::Building);
        let to = match outcome {
            Outcome::Stuck => Some(State::Stuck),
            Outcome::NeedsInfo => Some(State::NeedsInfo),
            _ => None,
        };
        let cause = Cause::new(CauseStep::Start, "test");
        if let Some(to) = to {
            rig.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Building,
                        to,
                    },
                    &cause,
                )
                .unwrap();
        }
        at(rig, begun + total_ms);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &cause,
            )
            .unwrap();
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    }

    fn typical_of(totals: &[u64]) -> Option<u32> {
        let mut rig = Rig::new();
        for (issue, total) in (1..).zip(totals) {
            finished(&mut rig, issue, Outcome::PrOpen, *total);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.status().typical_minutes
    }

    #[test]
    fn three_runs_give_the_middle_one_rounded_to_the_minute() {
        assert_eq!(typical_of(&[2_400_000, 3_150_000, 3_660_000]), Some(53));
    }

    #[test]
    fn four_runs_give_the_mean_of_the_middle_two_rounded_up() {
        assert_eq!(
            typical_of(&[600_000, 1_200_000, 1_860_000, 2_400_000]),
            Some(26)
        );
    }

    #[test]
    fn fewer_than_three_runs_give_none() {
        assert_eq!(typical_of(&[600_000, 1_200_000]), None);
        assert_eq!(typical_of(&[]), None);
    }

    #[test]
    fn of_twenty_one_runs_the_first_to_finish_is_left_out() {
        let mut totals = vec![60_000];
        totals.extend([600_000; 10]);
        totals.extend([1_200_000; 10]);
        assert_eq!(typical_of(&totals), Some(15));
    }

    #[test]
    fn the_twenty_are_the_newest_to_finish_and_not_the_highest_issues() {
        let mut rig = Rig::new();
        finished(&mut rig, 21, Outcome::PrOpen, 3_600_000);
        for issue in 1..=11 {
            finished(&mut rig, issue, Outcome::PrOpen, 600_000);
        }
        for issue in 12..=20 {
            finished(&mut rig, issue, Outcome::PrOpen, 1_200_000);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().typical_minutes, Some(10));
    }

    #[test]
    fn the_newest_stuck_runs_take_no_place_among_the_twenty() {
        let mut rig = Rig::new();
        finished(&mut rig, 1, Outcome::PrOpen, 60_000);
        for issue in 2..=11 {
            finished(&mut rig, issue, Outcome::PrOpen, 600_000);
        }
        for issue in 12..=21 {
            finished(&mut rig, issue, Outcome::PrOpen, 1_200_000);
        }
        finished(&mut rig, 22, Outcome::Stuck, 60_000);
        finished(&mut rig, 23, Outcome::Stuck, 60_000);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().typical_minutes, Some(15));
    }

    fn passed(rig: &mut Rig, issue: u64, built: Option<u64>, ready: Option<u64>) {
        let begun = system_ms() - 24 * 60 * 60 * 1000;
        at(rig, begun);
        let run = rig.run_in(issue, 1, State::Building);
        let cause = Cause::new(CauseStep::Start, "test");
        let opened = |pr: u64| Event::PrOpened {
            pr,
            url: format!("https://github.com/{REPO}/pull/{pr}"),
        };
        if let Some(ms) = built {
            at(rig, begun + ms);
            rig.ledger.write(&run, &opened(issue), &cause).unwrap();
            at(rig, begun + ms + 600_000);
            rig.ledger.write(&run, &opened(issue), &cause).unwrap();
        }
        if let Some(ms) = ready {
            at(rig, begun + ms);
            rig.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Building,
                        to: State::PrOpen,
                    },
                    &cause,
                )
                .unwrap();
        }
        at(rig, begun + 20 * 60 * 60 * 1000);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &cause,
            )
            .unwrap();
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    }

    #[test]
    fn a_build_runs_to_its_first_pull_request_and_ready_to_the_gate_passing() {
        let mut rig = Rig::new();
        passed(&mut rig, 1, Some(1_200_000), Some(3_000_000));
        passed(&mut rig, 2, Some(1_800_000), Some(3_600_000));
        passed(&mut rig, 3, Some(2_400_000), Some(5_400_000));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let status = rig.status();
        assert_eq!(status.typical_build_minutes, Some(30));
        assert_eq!(status.typical_ready_minutes, Some(60));
        assert_eq!(status.typical_minutes, Some(1200));
    }

    #[test]
    fn a_run_that_never_got_that_far_takes_no_place_in_that_median() {
        let mut rig = Rig::new();
        passed(&mut rig, 1, Some(1_200_000), Some(3_000_000));
        passed(&mut rig, 2, Some(1_800_000), Some(3_600_000));
        passed(&mut rig, 3, Some(2_400_000), None);
        passed(&mut rig, 4, None, None);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let status = rig.status();
        assert_eq!(status.typical_build_minutes, Some(30));
        assert_eq!(status.typical_ready_minutes, None);
    }

    #[test]
    fn a_stuck_or_needs_info_run_is_never_counted() {
        let mut rig = Rig::new();
        for (issue, total) in [(1, 2_400_000), (2, 3_150_000), (3, 3_660_000)] {
            finished(&mut rig, issue, Outcome::PrOpen, total);
        }
        finished(&mut rig, 4, Outcome::Stuck, 0);
        finished(&mut rig, 5, Outcome::NeedsInfo, 0);
        finished(&mut rig, 6, Outcome::Stuck, 60_000);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().typical_minutes, Some(53));
    }
}
