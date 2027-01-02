use super::*;

fn step(rig: &Rig, run: &RunId, text: &str) {
    rig.ledger
        .write(
            run,
            &Event::StepChanged { step: text.into() },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
}

fn said(report: &PassReport, run: &RunId) -> Vec<String> {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .collect()
}

#[test]
fn an_unfinished_stuck_run_is_reconciled_on_every_pass_before_the_stuck_sweep_is_due() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(5, 1, State::Stuck);
    step(
        &rig,
        &run,
        "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}",
    );
    let report = rig.pass();
    let lines = said(&report, &run);
    assert!(
        lines.iter().any(|l| l.starts_with("reconcile: Stopped")),
        "{report:?}"
    );
}

#[test]
fn a_triage_issue_that_start_fails_on_is_noted_against_its_run_and_the_pass_goes_on() {
    let mut rig = Rig::new();
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
    );
    rig.hub.ready(6);
    rig.worker
        .inner
        .on_create(Err(WorkerError::Failed("the worker broke".into())));
    let report = rig.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("the worker broke")),
        "{report:?}"
    );
    assert!(report.failed.is_none(), "{report:?}");
    assert!(rig.status().holds);
    assert_eq!(rig.claimed_issues(), vec![6]);
}

struct Reviewed(Arc<Hub>, bool);

impl Reviewed {
    fn hub(&self) -> &Hub {
        &self.0
    }
}

impl crate::factory::github::IssueHost for Reviewed {
    crate::factory::github::forward_tracker!(hub => ISSUES except activity_since);
    crate::factory::github::forward_tracker!(hub => retry_stuck);

    fn activity_since(
        &self,
        _repo: &str,
        _issue: IssueKey,
        _since: &str,
        _instructors: &[String],
    ) -> Result<crate::factory::github::read::Activity, crate::factory::github::TrackerError> {
        Ok(crate::factory::github::read::Activity {
            comments: vec![],
            body_edit: None,
            dropped: vec![],
        })
    }
}

impl crate::factory::github::CodeHost for Reviewed {
    crate::factory::github::forward_tracker!(hub => CODE except pr_feedback, mark_pr_ready, mark_pr_draft);

    fn mark_pr_ready(&self, _: &str, _: u64) -> Result<(), crate::factory::github::TrackerError> {
        Ok(())
    }

    fn mark_pr_draft(&self, _: &str, _: u64) -> Result<(), crate::factory::github::TrackerError> {
        Ok(())
    }

    fn pr_feedback(
        &self,
        _repo: &str,
        _pr: u64,
        _since: &str,
        _floor: &str,
        _instructors: &[String],
    ) -> Result<Vec<crate::factory::github::read::Feedback>, crate::factory::github::TrackerError>
    {
        use crate::factory::github::read::{Feedback, FeedbackKind};
        if !self.1 {
            return Ok(vec![]);
        }
        Ok(vec![Feedback {
            id: "review:11".into(),
            author: "tom".into(),
            kind: FeedbackKind::Review {
                state: "CHANGES_REQUESTED".into(),
            },
            created_at: "2026-10-04T11:00:00Z".into(),
            body: "Please rename it.".into(),
            inline: vec![],
            inline_unread: 0,
        }])
    }
}

pub(super) fn reviewed_pr_open(rig: &mut Rig, issue: u64) -> RunId {
    let run = gate_results_posted(rig, issue);
    rig.ledger
        .write(
            &run,
            &Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.hub.issue(issue, &["factory:pr-open"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    run
}

pub(super) fn gate_results_posted(rig: &mut Rig, issue: u64) -> RunId {
    let run = RunId::new(REPO, issue, 1).unwrap();
    let write = |event: Event| {
        rig.ledger
            .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    };
    let note = |text: &str| write(Event::StepChanged { step: text.into() });
    let moved = |from, to| write(Event::StateChanged { from, to });
    note(&format!("approved {LABELED_AT}"));
    write(Event::Claimed {
        machine: builder_machine().to_string(),
        github_user: LOGIN.into(),
    });
    moved(State::Ready, State::Triage);
    note("launch-model opus");
    note(&format!("workspace-requested fac/{issue}-1"));
    let old = uuid::Uuid::from_u128(0xa0);
    note(&format!("workspace-created {old}"));
    note("approval-rechecked");
    write(Event::SessionLaunched {
        thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
        worktree: Some(old.to_string()),
        branch: Some(format!("fac/{issue}-1")),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: Some("Make it faster".into()),
    });
    moved(State::Triage, State::Building);
    write(Event::PrOpened {
        pr: 12,
        url: "https://github.com/rawphp/softfac/pull/12".into(),
    });
    write(Event::GateCommand {
        attempt: 1,
        command: "cargo test".into(),
        exit_code: 0,
        duration_ms: 1000,
    });
    note(&format!("gate-passed {SHA} 1"));
    for text in [
        "build-session-ended",
        "build-archiving",
        "build-archived",
        "gate-results-posted",
    ] {
        note(text);
    }
    rig.hub.issue(issue, &["factory:building"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.lock().pulls.insert(12, format!("fac/{issue}-1"));
    run
}

impl crate::factory::github::Commenting for Reviewed {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }
}

pub(super) fn pass_reviewed(rig: &mut Rig) -> PassReport {
    pass_with(rig, true)
}

fn pass_with(rig: &mut Rig, reviewed: bool) -> PassReport {
    let tracker = Reviewed(rig.hub.clone(), reviewed);
    let world = World {
        director: "",
        credential: None,
        app_to_install: None,
        app_lacks_actions: false,
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker: &tracker,
        worker: &rig.worker,
        view: &rig.view,
        ledger: &rig.ledger,
        store: &rig.store,
        me: me(),
        sending: &rig.sending,
        shared: &rig.shared,
        book: &rig.book,
        clock: &*rig.clock,
        pool: &rig.pool,
        zone: &rig.zone,
    };
    run(&world, &mut rig.memo)
}

#[test]
fn a_pr_open_run_whose_pull_request_conflicts_with_its_base_is_flagged_in_its_status() {
    for (mergeable, flagged) in [
        ("CONFLICTING", true),
        ("MERGEABLE", false),
        ("UNKNOWN", false),
    ] {
        let mut rig = Rig::new();
        rig.fleet_settings(|f| f.max_runs = 0);
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.lock().undrafted.insert(12);
        rig.hub.lock().mergeable.insert(12, mergeable.into());
        rig.pass();
        let views = rig
            .hub
            .lock()
            .calls
            .iter()
            .filter(|call| call.first().map(String::as_str) == Some("pr"))
            .filter(|call| call.get(1).map(String::as_str) == Some("view"))
            .count();
        assert_eq!(views, 1, "one read of the pull request: {mergeable}");
        let status = rig.status();
        let live = status.runs.iter().find(|r| r.run == run);
        let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
        assert_eq!(live.step, "pr-open", "{mergeable}");
        assert_eq!(live.conflict, flagged, "{mergeable}: {live:?}");
        let json = serde_json::to_value(live).unwrap();
        assert_eq!(
            json.get("conflict").is_some(),
            flagged,
            "{mergeable}: {json}"
        );
    }
}

#[test]
fn a_conflicting_run_sent_back_by_a_round_is_not_flagged_while_building_or_back_at_pr_open() {
    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    rig.hub.lock().mergeable.insert(12, "CONFLICTING".into());
    let report = pass_reviewed(&mut rig);
    assert!(
        said(&report, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "the round starts: {report:?}"
    );
    let status = rig.status();
    let live = status.runs.iter().find(|r| r.run == run);
    let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
    assert!(!live.conflict, "{live:?}");
    let write = |event: Event| {
        rig.ledger
            .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    };
    write(Event::SessionLaunched {
        thread_id: uuid::Uuid::from_u128(0x5e6).to_string(),
        worktree: Some(uuid::Uuid::from_u128(0xa1).to_string()),
        branch: Some("fac/8-1".into()),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: None,
    });
    write(Event::StateChanged {
        from: State::Building,
        to: State::PrOpen,
    });
    rig.hub.lock().mergeable.insert(12, "MERGEABLE".into());
    pass_with(&mut rig, false);
    let status = rig.status();
    let live = status.runs.iter().find(|r| r.run == run);
    let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
    assert_eq!(live.step, "pr-open", "{live:?}");
    assert!(!live.conflict, "back at pr-open: {live:?}");
}

fn pr_views(rig: &Rig) -> usize {
    rig.hub
        .lock()
        .calls
        .iter()
        .filter(|call| call.first().map(String::as_str) == Some("pr"))
        .filter(|call| call.get(1).map(String::as_str) == Some("view"))
        .count()
}

mod merge_blocked;

mod auto_resolve_conflicts {
    use super::*;
    use crate::factory::ledger::steps::Step as LedgerStep;
    use foundry_proto::factory::{MergeQueue, QueueHold, RunQueue, RunQueueState};

    const MOVED: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const SECOND: Duration = Duration::from_secs(1);

    fn mergeable_run() -> (Rig, RunId) {
        let mut rig = Rig::new();
        let run = reviewed_pr_open(&mut rig, 8);
        rig.hub.lock().undrafted.insert(12);
        (rig, run)
    }

    fn github_says(rig: &Rig, mergeable: &str, merge_state: &str) {
        let mut hub = rig.hub.lock();
        hub.mergeable.insert(12, mergeable.into());
        hub.merge_state.insert(12, merge_state.into());
    }

    fn conflicting(rig: &Rig) {
        github_says(rig, "CONFLICTING", "DIRTY");
    }

    fn quiet_pass(rig: &mut Rig) -> PassReport {
        let report = pass_with(rig, false);
        assert_eq!(report.failed, None, "{report:?}");
        report
    }

    fn asked_by(rig: &Rig, run: &RunId) -> Vec<CauseStep> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|event| event.data["step"] == LedgerStep::ConflictsAsked.to_string())
            .map(|event| {
                let cause = event.cause.unwrap();
                serde_json::from_value(cause["step"].clone()).unwrap()
            })
            .collect()
    }

    fn rounds(rig: &Rig, run: &RunId) -> Vec<serde_json::Value> {
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter(|event| event.event == "feedback_relaunching")
            .map(|event| event.data["items"].clone())
            .collect()
    }

    fn live(rig: &Rig, run: &RunId) -> foundry_proto::factory::LiveRun {
        let status = rig.status();
        let found = status.runs.iter().find(|r| r.run == *run).cloned();
        found.unwrap_or_else(|| panic!("the run is live: {status:?}"))
    }

    fn started(rig: &Rig, run: &RunId, report: &PassReport) {
        assert!(
            said(report, run)
                .iter()
                .any(|l| l.starts_with("feedback: Decided")),
            "the round starts: {report:?}"
        );
        assert_eq!(asked_by(rig, run), vec![CauseStep::Pass]);
        let rounds = rounds(rig, run);
        assert!(!rounds.is_empty());
        for items in rounds {
            assert_eq!(items, serde_json::json!(["resolve-conflicts"]));
        }
        assert_eq!(live(rig, run).step, "building");
        assert_eq!(rig.hub.labels(8), vec!["factory:building"]);
    }

    fn left_for_a_person(rig: &Rig, run: &RunId, why: &str) {
        assert_eq!(asked_by(rig, run), vec![], "{why}");
        assert_eq!(rounds(rig, run), Vec::<serde_json::Value>::new(), "{why}");
        assert_eq!(live(rig, run).step, "pr-open", "{why}");
        assert!(live(rig, run).conflict, "{why}");
    }

    fn queue_card(rig: &Rig, run: &RunId) -> Option<RunQueue> {
        lock(&rig.memo.reads).queue.shown(run).cloned()
    }

    fn queue_shows(rig: &Rig, run: &RunId, state: RunQueueState, holds: &[&str]) {
        queue_shows_at(rig, run, SHA, state, holds);
    }

    fn queue_shows_at(rig: &Rig, run: &RunId, head: &str, state: RunQueueState, holds: &[&str]) {
        let card = RunQueue {
            state,
            head: head.into(),
            place: None,
            why: None,
            next: false,
            checks_failed: false,
            holds: holds
                .iter()
                .map(|key| QueueHold {
                    key: (*key).into(),
                    text: "waits for a person".into(),
                })
                .collect(),
        };
        lock(&rig.memo.reads)
            .queue
            .show(rig.ledger.generation(), run, card);
    }

    #[test]
    fn a_round_started_after_a_failed_label_write_drops_the_conflict_read_again_before_it() {
        let (mut rig, run) = mergeable_run();
        conflicting(&rig);
        rig.hub.fail("--add-label factory:building", 1);
        let report = pass_with(&mut rig, false);
        assert!(!rounds(&rig, &run).is_empty(), "decided: {report:?}");
        assert_eq!(rig.hub.labels(8), vec!["factory:pr-open"], "{report:?}");
        let before = pr_views(&rig);

        let report = quiet_pass(&mut rig);
        started(&rig, &run, &report);
        assert!(pr_views(&rig) > before, "read again before the round");
        assert!(!lock(&rig.memo.reads).conflicting(&run));
    }

    #[test]
    fn a_moved_base_that_conflicts_starts_a_round_on_the_very_next_pass() {
        let (mut rig, run) = mergeable_run();
        quiet_pass(&mut rig);
        assert_eq!(pr_views(&rig), 1);
        conflicting(&rig);
        quiet_pass(&mut rig);
        assert_eq!(pr_views(&rig), 1, "an unmoved tip costs no read");
        assert!(!live(&rig, &run).conflict);
        assert_eq!(asked_by(&rig, &run), vec![]);

        rig.hub.lock().head = MOVED.into();
        let report = quiet_pass(&mut rig);
        started(&rig, &run, &report);
    }

    #[test]
    fn a_moved_base_github_is_still_working_out_is_read_again_after_ten_seconds() {
        let (mut rig, run) = mergeable_run();
        quiet_pass(&mut rig);
        rig.hub.lock().head = MOVED.into();
        github_says(&rig, "UNKNOWN", "UNKNOWN");
        quiet_pass(&mut rig);
        assert_eq!(pr_views(&rig), 2);
        conflicting(&rig);
        rig.clock.advance(SECOND * 9);
        quiet_pass(&mut rig);
        assert_eq!(pr_views(&rig), 2, "ten seconds have not passed");
        assert_eq!(asked_by(&rig, &run), vec![]);

        rig.clock.advance(SECOND);
        let report = quiet_pass(&mut rig);
        started(&rig, &run, &report);
    }

    #[test]
    fn a_project_with_a_merge_queue_leaves_the_conflict_to_it() {
        for mode in [MergeQueue::Press, MergeQueue::Auto] {
            let (mut rig, run) = mergeable_run();
            rig.project_settings(|p| p.merge_queue = mode);
            conflicting(&rig);
            for card in [
                None,
                Some(RunQueueState::Testing),
                Some(RunQueueState::Waiting),
                Some(RunQueueState::Unknown),
            ] {
                let why = format!("{mode:?} {card:?}");
                if let Some(state) = card {
                    queue_shows(&rig, &run, state, &[]);
                }
                quiet_pass(&mut rig);
                assert_eq!(queue_card(&rig, &run).map(|card| card.state), card, "{why}");
                left_for_a_person(&rig, &run, &why);
            }
        }
    }

    #[test]
    fn a_paused_project_or_fleet_asks_for_no_round_until_it_is_unpaused() {
        type Pause = fn(&mut Rig, bool);
        let project: Pause = |rig, on| rig.project_settings(|p| p.paused = on);
        let fleet: Pause = |rig, on| rig.fleet_settings(|f| f.paused = on);
        for (what, pause) in [("project", project), ("fleet", fleet)] {
            let (mut rig, run) = mergeable_run();
            pause(&mut rig, true);
            conflicting(&rig);
            quiet_pass(&mut rig);
            left_for_a_person(&rig, &run, what);
            pause(&mut rig, false);
            let report = quiet_pass(&mut rig);
            started(&rig, &run, &report);
        }
    }

    #[test]
    fn a_draft_is_left_for_a_person_whose_own_ask_still_starts_the_round() {
        use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
        let (mut rig, run) = mergeable_run();
        rig.hub.lock().undrafted.remove(&12);
        conflicting(&rig);
        quiet_pass(&mut rig);
        left_for_a_person(&rig, &run, "a draft");
        let by = CauseStep::Operator;
        assert_eq!(
            ask_to_resolve_conflicts(&rig.ledger, rig.guard.as_ref(), &run, by).unwrap(),
            ConflictsAsk::Recorded
        );
        quiet_pass(&mut rig);
        assert_eq!(live(&rig, &run).step, "building");
    }

    #[test]
    fn a_pull_request_holding_commits_the_gate_did_not_see_is_left_for_a_person() {
        let (mut rig, run) = mergeable_run();
        step(&rig, &run, &format!("gate-passed {MOVED} 1"));
        conflicting(&rig);
        quiet_pass(&mut rig);
        left_for_a_person(&rig, &run, "new commits");
    }

    #[test]
    fn a_round_with_no_free_slot_waits_and_takes_the_first_one_before_a_ready_issue() {
        let (mut rig, run) = mergeable_run();
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.hub.ready(5);
        conflicting(&rig);
        for _ in 0..2 {
            let report = quiet_pass(&mut rig);
            assert_eq!(asked_by(&rig, &run), vec![CauseStep::Pass], "{report:?}");
            assert_eq!(rounds(&rig, &run), Vec::<serde_json::Value>::new());
            let live = live(&rig, &run);
            assert_eq!(live.step, "pr-open");
            assert!(live.conflict, "{live:?}");
            let waiting: Vec<_> = report
                .status
                .iter()
                .flat_map(|status| &status.feedback_waiting)
                .map(|waiting| (waiting.run.as_ref(), waiting.reason.as_str()))
                .collect();
            assert_eq!(waiting, vec![(Some(&run), NO_SLOT)], "{report:?}");
        }

        rig.fleet_settings(|f| f.max_runs = 1);
        let report = quiet_pass(&mut rig);
        started(&rig, &run, &report);
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
    }

    mod auto_resolve_outside_queue {
        use super::*;

        const MODES: [MergeQueue; 2] = [MergeQueue::Press, MergeQueue::Auto];

        fn conflicting_under(mode: MergeQueue) -> (Rig, RunId) {
            let (mut rig, run) = mergeable_run();
            rig.project_settings(|p| p.merge_queue = mode);
            conflicting(&rig);
            (rig, run)
        }

        #[test]
        fn one_out_of_the_queue_or_held_for_a_person_starts_its_round() {
            for mode in MODES {
                for (state, holds) in [
                    (RunQueueState::Out, &[][..]),
                    (RunQueueState::Person, &[]),
                    (RunQueueState::Person, &["press"]),
                    (
                        RunQueueState::Person,
                        &["ready-not-shown", "build-refused:2"],
                    ),
                ] {
                    let (mut rig, run) = conflicting_under(mode);
                    queue_shows(&rig, &run, state, holds);
                    let report = quiet_pass(&mut rig);
                    started(&rig, &run, &report);
                }
            }
        }

        #[test]
        fn one_an_older_build_sent_back_twice_starts_its_round_too() {
            for mode in MODES {
                for holds in [&["sent-back-twice:4"][..], &["press", "sent-back-twice:4"]] {
                    let (mut rig, run) = conflicting_under(mode);
                    queue_shows(&rig, &run, RunQueueState::Person, holds);
                    let report = quiet_pass(&mut rig);
                    started(&rig, &run, &report);
                }
            }
        }

        #[test]
        fn a_card_for_an_older_head_starts_no_round() {
            for mode in MODES {
                let (mut rig, run) = conflicting_under(mode);
                queue_shows_at(&rig, &run, MOVED, RunQueueState::Out, &[]);
                for _ in 0..2 {
                    quiet_pass(&mut rig);
                    left_for_a_person(&rig, &run, &format!("{mode:?}"));
                }
                queue_shows(&rig, &run, RunQueueState::Out, &[]);
                let report = quiet_pass(&mut rig);
                started(&rig, &run, &report);
            }
        }

        #[test]
        fn a_paused_project_or_fleet_starts_no_round_for_one_out_of_the_queue() {
            type Pause = fn(&mut Rig);
            let project: Pause = |rig| rig.project_settings(|p| p.paused = true);
            let fleet: Pause = |rig| rig.fleet_settings(|f| f.paused = true);
            for (what, pause) in [("project", project), ("fleet", fleet)] {
                let (mut rig, run) = conflicting_under(MergeQueue::Auto);
                pause(&mut rig);
                queue_shows(&rig, &run, RunQueueState::Out, &[]);
                quiet_pass(&mut rig);
                left_for_a_person(&rig, &run, what);
            }
        }

        #[test]
        fn a_queue_turned_off_holds_nothing_back() {
            let (mut rig, run) = conflicting_under(MergeQueue::Off);
            queue_shows(&rig, &run, RunQueueState::Person, &["sent-back-twice:4"]);
            let report = quiet_pass(&mut rig);
            started(&rig, &run, &report);
        }
    }

    mod a_waiting_round {
        use super::*;
        use crate::factory::runs::feedback::{
            ConflictsAsk, ask_to_resolve_conflicts, waiting as round_waiting,
        };

        fn waiting_run() -> (Rig, RunId) {
            let (mut rig, run) = mergeable_run();
            rig.fleet_settings(|f| f.max_runs = 0);
            conflicting(&rig);
            quiet_pass(&mut rig);
            assert_eq!(asked_by(&rig, &run), vec![CauseStep::Pass]);
            (rig, run)
        }

        fn slot_frees(rig: &mut Rig) -> PassReport {
            rig.fleet_settings(|f| f.max_runs = 1);
            quiet_pass(rig)
        }

        fn held(rig: &Rig, run: &RunId, report: &PassReport, why: &str) {
            assert_eq!(rounds(rig, run), Vec::<serde_json::Value>::new(), "{why}");
            assert_eq!(live(rig, run).step, "pr-open", "{why}");
            assert_eq!(rig.hub.labels(8), vec!["factory:pr-open"], "{why}");
            assert_eq!(asked_by(rig, run), vec![CauseStep::Pass], "{why}");
            let waits = report.status.iter().flat_map(|s| &s.feedback_waiting);
            assert_eq!(waits.count(), 0, "{why}: {report:?}");
            assert!(!round_waiting(&rig.ledger.read(run).unwrap()), "{why}");
        }

        fn operator_asks(rig: &Rig, run: &RunId) -> ConflictsAsk {
            let by = CauseStep::Operator;
            ask_to_resolve_conflicts(&rig.ledger, rig.guard.as_ref(), run, by).unwrap()
        }

        #[test]
        fn is_not_started_once_the_moved_base_no_longer_conflicts() {
            let (mut rig, run) = waiting_run();
            github_says(&rig, "MERGEABLE", "CLEAN");
            rig.hub.lock().head = MOVED.into();
            let report = slot_frees(&mut rig);
            held(&rig, &run, &report, "resolved");
            assert!(!live(&rig, &run).conflict);
        }

        #[test]
        fn is_held_while_its_reason_is_gone_and_starts_when_it_is_back() {
            type Turn = fn(&mut Rig, bool);
            let project: Turn = |rig, on| rig.project_settings(|p| p.paused = on);
            let fleet: Turn = |rig, on| rig.fleet_settings(|f| f.paused = on);
            let press: Turn = |rig, on| {
                let mode = if on {
                    MergeQueue::Press
                } else {
                    MergeQueue::Off
                };
                rig.project_settings(|p| p.merge_queue = mode);
            };
            let auto: Turn = |rig, on| {
                let mode = if on {
                    MergeQueue::Auto
                } else {
                    MergeQueue::Off
                };
                rig.project_settings(|p| p.merge_queue = mode);
            };
            for (why, turn) in [
                ("the project is paused", project),
                ("the fleet is paused", fleet),
                ("the queue is at press", press),
                ("the queue is at auto", auto),
            ] {
                let (mut rig, run) = waiting_run();
                turn(&mut rig, true);
                let report = slot_frees(&mut rig);
                held(&rig, &run, &report, why);
                assert!(live(&rig, &run).conflict, "{why}");
                turn(&mut rig, false);
                let report = quiet_pass(&mut rig);
                started(&rig, &run, &report);
            }
        }

        #[test]
        fn starts_when_a_slot_frees_for_one_out_of_the_queue() {
            for mode in [MergeQueue::Press, MergeQueue::Auto] {
                let (mut rig, run) = mergeable_run();
                rig.project_settings(|p| p.merge_queue = mode);
                rig.fleet_settings(|f| f.max_runs = 0);
                conflicting(&rig);
                queue_shows(&rig, &run, RunQueueState::Out, &[]);
                let report = quiet_pass(&mut rig);
                assert_eq!(asked_by(&rig, &run), vec![CauseStep::Pass], "{report:?}");
                assert_eq!(rounds(&rig, &run), Vec::<serde_json::Value>::new());
                let status = report.status.as_ref().unwrap();
                let [waits] = &status.feedback_waiting[..] else {
                    panic!("{mode:?}: {report:?}");
                };
                assert_eq!(waits.run.as_ref(), Some(&run), "{mode:?}");
                assert_eq!(waits.reason, NO_SLOT, "{mode:?}");
                let report = slot_frees(&mut rig);
                started(&rig, &run, &report);
            }
        }

        #[test]
        fn is_not_started_when_the_read_before_it_finds_its_reason_gone() {
            type Change = fn(&mut Rig, &RunId);
            let resolved: Change = |rig, _| github_says(rig, "MERGEABLE", "CLEAN");
            let unknown: Change = |rig, _| github_says(rig, "UNKNOWN", "UNKNOWN");
            let draft: Change = |rig, _| {
                rig.hub.lock().undrafted.remove(&12);
            };
            let pushed: Change = |rig, run| step(rig, run, &format!("gate-passed {MOVED} 1"));
            for (why, change, conflict) in [
                ("resolved", resolved, false),
                ("unknown", unknown, true),
                ("a draft", draft, true),
                ("new commits", pushed, true),
            ] {
                let (mut rig, run) = waiting_run();
                change(&mut rig, &run);
                let views = pr_views(&rig);
                let report = slot_frees(&mut rig);
                held(&rig, &run, &report, why);
                assert_eq!(pr_views(&rig), views + 1, "{why}");
                assert!(live(&rig, &run).conflict, "{why}: the last answer");
                let report = quiet_pass(&mut rig);
                held(&rig, &run, &report, why);
                assert_eq!(live(&rig, &run).conflict, conflict, "{why}: read again");
                let views = pr_views(&rig);
                let report = quiet_pass(&mut rig);
                held(&rig, &run, &report, why);
                assert_eq!(pr_views(&rig), views, "{why}: no read each pass");
            }
        }

        #[test]
        fn starts_once_github_has_worked_out_that_it_still_conflicts() {
            let (mut rig, run) = waiting_run();
            rig.hub.lock().head = MOVED.into();
            github_says(&rig, "UNKNOWN", "UNKNOWN");
            let report = slot_frees(&mut rig);
            held(&rig, &run, &report, "unknown");
            assert!(live(&rig, &run).conflict, "the last answer is kept");
            conflicting(&rig);
            rig.clock.advance(SECOND * 10);
            let report = quiet_pass(&mut rig);
            started(&rig, &run, &report);
        }

        #[test]
        fn keeps_its_last_answer_when_the_read_after_a_moved_base_fails() {
            let (mut rig, run) = waiting_run();
            rig.hub.lock().head = MOVED.into();
            rig.hub.fail("pr view", 1);
            rig.fleet_settings(|f| f.max_runs = 1);
            let report = pass_with(&mut rig, false);
            assert!(report.failed.is_some(), "{report:?}");
            assert_eq!(rounds(&rig, &run), Vec::<serde_json::Value>::new());
            {
                let reads = rig.memo.reads.lock().unwrap();
                assert!(reads.conflicting(&run), "the last answer is kept");
                assert!(!reads.should_auto_resolve(&run), "it is not acted on");
            }
            github_says(&rig, "UNKNOWN", "UNKNOWN");
            let report = quiet_pass(&mut rig);
            held(&rig, &run, &report, "unknown after a failed read");
            assert!(live(&rig, &run).conflict, "the last answer is kept");
            conflicting(&rig);
            rig.clock.advance(SECOND * 10);
            let report = quiet_pass(&mut rig);
            started(&rig, &run, &report);
        }

        #[test]
        fn is_taken_over_by_a_person_whose_ask_starts_it_while_paused() {
            let (mut rig, run) = waiting_run();
            rig.project_settings(|p| p.paused = true);
            assert_eq!(operator_asks(&rig, &run), ConflictsAsk::Recorded);
            assert_eq!(operator_asks(&rig, &run), ConflictsAsk::Already);
            assert!(round_waiting(&rig.ledger.read(&run).unwrap()));
            slot_frees(&mut rig);
            assert_eq!(live(&rig, &run).step, "building");
        }

        fn finishes_its_round(rig: &Rig, run: &RunId) {
            let write = |event: Event| {
                let cause = Cause::new(CauseStep::Start, "test");
                rig.ledger.write(run, &event, &cause).unwrap();
            };
            write(Event::SessionLaunched {
                thread_id: uuid::Uuid::from_u128(0x5e6).to_string(),
                worktree: Some(uuid::Uuid::from_u128(0xa1).to_string()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            });
            for text in [
                &format!("gate-passed {SHA} 2"),
                "build-session-ended",
                "build-archiving",
                "build-archived",
                "gate-results-posted",
            ] {
                step(rig, run, text);
            }
            write(Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            });
            rig.hub.issue(8, &["factory:pr-open"]);
            rig.hub.edit(8, |i| i.assignees = vec![LOGIN.into()]);
            rig.hub.lock().undrafted.insert(12);
        }

        #[test]
        fn is_held_after_an_earlier_round_a_person_asked_for() {
            let (mut rig, run) = mergeable_run();
            assert_eq!(operator_asks(&rig, &run), ConflictsAsk::Recorded);
            quiet_pass(&mut rig);
            assert_eq!(live(&rig, &run).step, "building");
            finishes_its_round(&rig, &run);
            let decided = rounds(&rig, &run);
            assert!(!decided.is_empty());

            let asks = vec![CauseStep::Operator, CauseStep::Pass];
            rig.fleet_settings(|f| f.max_runs = 0);
            conflicting(&rig);
            rig.hub.lock().head = MOVED.into();
            quiet_pass(&mut rig);
            assert_eq!(asked_by(&rig, &run), asks);
            assert_eq!(rounds(&rig, &run), decided);

            rig.project_settings(|p| p.paused = true);
            assert!(!round_waiting(&rig.ledger.read(&run).unwrap()));
            let report = slot_frees(&mut rig);
            assert_eq!(rounds(&rig, &run), decided, "{report:?}");
            assert_eq!(live(&rig, &run).step, "pr-open", "{report:?}");
            assert_eq!(asked_by(&rig, &run), asks);

            rig.project_settings(|p| p.paused = false);
            let report = quiet_pass(&mut rig);
            assert!(rounds(&rig, &run).len() > decided.len(), "{report:?}");
            assert_eq!(live(&rig, &run).step, "building", "{report:?}");
        }

        #[test]
        fn the_queue_sent_back_starts_with_the_queue_on() {
            let (mut rig, run) = waiting_run();
            rig.project_settings(|p| p.merge_queue = MergeQueue::Press);
            let sent_back = LedgerStep::QueueSentBack {
                head: MOVED.into(),
                why: crate::factory::ledger::steps::QueueSentBack::Conflict,
            };
            step(&rig, &run, &sent_back.to_string());
            assert!(round_waiting(&rig.ledger.read(&run).unwrap()));
            slot_frees(&mut rig);
            assert_eq!(live(&rig, &run).step, "building");
        }
    }
}

#[test]
fn a_request_to_resolve_conflicts_starts_a_round_through_the_pass_with_only_the_merge_item() {
    use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
    let mut reviewed = Rig::new();
    let alone = reviewed_pr_open(&mut reviewed, 8);
    reviewed
        .hub
        .lock()
        .mergeable
        .insert(12, "CONFLICTING".into());
    let report = pass_reviewed(&mut reviewed);
    assert!(
        said(&report, &alone)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "a review round starts: {report:?}"
    );
    let reads = pr_views(&reviewed);

    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    rig.hub.lock().mergeable.insert(12, "CONFLICTING".into());
    assert_eq!(
        ask_to_resolve_conflicts(&rig.ledger, rig.guard.as_ref(), &run, CauseStep::Operator)
            .unwrap(),
        ConflictsAsk::Recorded
    );
    let report = pass_with(&mut rig, false);
    assert!(
        said(&report, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "the round starts: {report:?}"
    );
    let decided: Vec<_> = rig
        .ledger
        .read(&run)
        .unwrap()
        .into_iter()
        .filter(|event| event.event == "feedback_relaunching")
        .map(|event| event.data)
        .collect();
    assert!(!decided.is_empty());
    for round in &decided {
        assert_eq!(round["items"], serde_json::json!(["resolve-conflicts"]));
    }
    assert_eq!(pr_views(&rig), reads, "no read beyond a review round's");
}

#[test]
fn a_round_that_is_due_takes_the_last_slot_before_a_ready_issue_is_claimed() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = reviewed_pr_open(&mut rig, 8);
    rig.hub.ready(5);
    let report = pass_reviewed(&mut rig);
    assert!(
        said(&report, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "the round starts: {report:?}"
    );
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
}

#[test]
fn a_round_under_way_takes_no_run_slot_while_it_is_carried_on() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 2);
    let run = reviewed_pr_open(&mut rig, 8);
    let first = pass_reviewed(&mut rig);
    assert!(
        said(&first, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "the round is decided: {first:?}"
    );
    rig.hub.ready(5);
    rig.clock.advance(SNAPSHOT_EVERY);
    let second = pass_reviewed(&mut rig);
    assert!(
        said(&second, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Preparing")),
        "{second:?}"
    );
    assert_eq!(rig.claimed_issues(), vec![5], "{second:?}");
}
