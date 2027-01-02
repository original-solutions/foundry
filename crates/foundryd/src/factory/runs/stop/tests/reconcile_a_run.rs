use super::*;
use crate::factory::github::read::ApprovalIssue;
use crate::factory::messages::{CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD};

const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
const FEEDBACK_WS: &str = "00000000-0000-0000-0000-000000000f11";

fn pass(rig: &Rig, run: &RunId) -> ReconcileStep {
    reconcile(&rig.ctx(), run).unwrap()
}

fn building_run() -> (Rig, RunId) {
    let mut rig = Rig::on_fake();
    let run = run_id(1);
    built(&mut rig, &run);
    (rig, run)
}

fn pr_opened() -> Event {
    Event::PrOpened {
        pr: 12,
        url: URL12.into(),
    }
}

fn fws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xf11))
}

fn pr_open_run() -> (Rig, RunId) {
    let (mut rig, run) = building_run();
    rig.write(&run, pr_opened());
    rig.moved(&run, State::Building, State::PrOpen);
    rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
    rig.fake.set_assignees(REPO, ISSUE, &[]);
    rig.fake.set_pull(REPO, pull(PullState::Open));
    rig.view = StoreView::builder().online(rig.machine).build();
    (rig, run)
}

fn pr_open_run_without_its_pull_request() -> (Rig, RunId) {
    let (mut rig, run) = (Rig::on_fake(), run_id(1));
    built(&mut rig, &run);
    rig.write(&run, pr_opened());
    rig.moved(&run, State::Building, State::PrOpen);
    rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
    rig.fake.set_assignees(REPO, ISSUE, &[]);
    rig.view = StoreView::builder().online(rig.machine).build();
    (rig, run)
}

fn with_feedback_workspace(rig: &mut Rig, span: Option<Duration>) {
    let builder =
        StoreView::builder().workspace(workspace_record(rig.machine, fws(), "fac/8-1-f1"));
    rig.view = match span {
        Some(span) => builder.unreachable(rig.machine, span).build(),
        None => builder.online(rig.machine).build(),
    };
}

const ROUND_SESSION: &str = "00000000-0000-0000-0000-0000000005e9";

fn round_decision() -> Event {
    Event::FeedbackRelaunching {
        n: 1,
        branch: BRANCH.into(),
        items: vec!["review:11".into()],
        left: vec![],
        message: "Please rename it.".into(),
    }
}

fn round_session_launched(run: &RunId) -> Event {
    Event::SessionLaunched {
        thread_id: ROUND_SESSION.into(),
        worktree: Some(FEEDBACK_WS.into()),
        branch: Some(BRANCH.into()),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: Some(crate::factory::ledger::events::ResumedFrom {
            run: run.to_string(),
            branch: BRANCH.into(),
        }),
        base: Some("main".into()),
        title: None,
    }
}

fn round_moved() -> (Rig, RunId) {
    let (mut rig, run) = pr_open_run();
    rig.write(&run, round_decision());
    rig.moved(&run, State::PrOpen, State::Building);
    rig.write(&run, round_decision());
    rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    with_feedback_workspace(&mut rig, None);
    (rig, run)
}

fn round_launched() -> (Rig, RunId) {
    let (rig, run) = round_moved();
    rig.write(&run, round_session_launched(&run));
    (rig, run)
}

fn stranger_edited() -> ApprovalIssue {
    approval_history(
        "2026-10-04T12:00:00Z",
        "tom",
        &[("2026-10-04T10:30:00Z", "mallory")],
    )
}

fn history_that_cannot_be_judged() -> ApprovalIssue {
    let mut history = approval_history(LABELED_AT, "tom", &[]);
    history.timeline_items.total_count = 2;
    history
}

fn steps_starting(rig: &Rig, run: &RunId, prefix: &str) -> Vec<String> {
    rig.steps(run)
        .into_iter()
        .filter(|step| step.starts_with(prefix))
        .collect()
}

fn nothing_asked(rig: &Rig) {
    assert!(calls(rig).is_empty(), "{:?}", calls(rig));
    assert!(rig.fake.writes().is_empty(), "{:?}", rig.fake.writes());
}

mod watch {
    use super::*;

    #[test]
    fn leaves_a_run_alone_when_the_text_is_unchanged_since_the_approval() {
        let (rig, run) = building_run();
        let events = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(approval_reads(&rig.fake, ISSUE), 1);
        nothing_asked(&rig);
        assert_eq!(rig.events(&run).len(), events);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(approval_reads(&rig.fake, ISSUE), 2);
        assert_eq!(rig.events(&run).len(), events);
    }

    #[test]
    fn checks_since_the_approval_the_ledger_records() {
        let (rig, run) = building_run_approved_at("2026-10-04T12:34:56Z");
        rig.fake.set_history(
            REPO,
            ISSUE,
            approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "mallory")]),
        );
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        rig.fake.set_history(
            REPO,
            ISSUE,
            approval_history(LABELED_AT, "tom", &[("2026-10-04T13:00:00Z", "mallory")]),
        );
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Stopped {
                reason: CHANGED_DURING_BUILD.into()
            }
        );
    }

    fn building_run_approved_at(at: &str) -> (Rig, RunId) {
        let (mut rig, run) = (Rig::on_fake(), run_id(1));
        rig.step(&run, &format!("approved {at}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, &format!("workspace-created {WS}"));
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launched());
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = fleet(&rig);
        (rig, run)
    }

    fn launched() -> Event {
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WS.into()),
            branch: Some(BRANCH.into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        }
    }

    fn assert_stopped_for(rig: &Rig, run: &RunId, code: &str, reason: &str) {
        assert_eq!(
            pass(rig, run),
            ReconcileStep::Stopped {
                reason: reason.into()
            }
        );
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert_eq!(rig.fake.assignees(REPO, ISSUE), Vec::<String>::new());
        assert_eq!(stuck_comments(rig), 1);
        assert!(
            rig.fake
                .comments(REPO, ISSUE)
                .iter()
                .any(|c| c.contains(reason))
        );
        assert_eq!(calls(rig), vec![Call::EndSessions { workspace: ws() }]);
        assert!(rig.finished(run));
        let causes: Vec<_> = rig
            .events(run)
            .into_iter()
            .filter(|e| ["stuck", "state_changed", "finished"].contains(&e.event.as_str()))
            .skip(2)
            .map(|e| e.cause.unwrap())
            .collect();
        assert_eq!(causes.len(), 3);
        assert!(
            causes
                .iter()
                .all(|cause| cause == &serde_json::json!({"step": "watch", "reason": code}))
        );
    }

    #[test]
    fn stops_a_run_whose_text_someone_else_changed() {
        let (rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        assert_stopped_for(
            &rig,
            &run,
            "text-changed-during-build",
            CHANGED_DURING_BUILD,
        );
    }

    #[test]
    fn stops_a_run_whose_history_cannot_be_judged_without_blaming_anyone() {
        let (rig, run) = building_run();
        rig.fake
            .set_history(REPO, ISSUE, history_that_cannot_be_judged());
        assert_stopped_for(&rig, &run, "edits-unverifiable", CANNOT_VERIFY_DURING_BUILD);
        assert!(
            !rig.fake
                .comments(REPO, ISSUE)
                .iter()
                .any(|c| c.contains("mallory"))
        );
    }

    #[test]
    fn finishes_a_stopped_run_and_nothing_polls_it_again() {
        let (rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        pass(&rig, &run);
        let reads = approval_reads(&rig.fake, ISSUE);
        let asked = calls(&rig).len();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(approval_reads(&rig.fake, ISSUE), reads);
        assert_eq!(calls(&rig).len(), asked);
        assert_eq!(
            advance(&rig.ctx(), &run).unwrap(),
            StopStep::Skipped { why: "finished" }
        );
    }

    #[test]
    fn leaves_the_draft_pull_request_open_and_does_not_mark_it_ready() {
        let (rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_pull(REPO, pull(PullState::Open));
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
        assert_eq!(counted(&rig.fake, Op::MarkPrReady, 12), 0);
    }

    #[test]
    fn does_nothing_for_a_run_that_has_no_session_or_is_not_building() {
        let questions = Event::QuestionsPosted {
            questions: "1. Which?".into(),
        };
        let stuck = Event::Stuck {
            reason: "gave up".into(),
            branch: None,
            commits_ahead: None,
        };
        let cases = [
            ("no session", "no-session"),
            ("triage", "not-building"),
            ("needs-info", "not-building"),
            ("stuck", "not-building"),
            ("half stuck", "not-building"),
            ("half needs-info", "not-building"),
        ];
        for (name, why) in cases {
            let rig = Rig::on_fake();
            let run = run_id(1);
            let claim = Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            };
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(&run, claim);
            rig.moved(&run, State::Ready, State::Triage);
            match name {
                "no session" => rig.moved(&run, State::Triage, State::Building),
                "triage" => {}
                _ => {
                    rig.write(&run, launched());
                    rig.moved(&run, State::Triage, State::Building);
                    match name {
                        "needs-info" => {
                            rig.write(&run, questions.clone());
                            rig.moved(&run, State::Building, State::NeedsInfo);
                        }
                        "stuck" => {
                            rig.write(&run, stuck.clone());
                            rig.moved(&run, State::Building, State::Stuck);
                        }
                        "half stuck" => rig.write(&run, stuck.clone()),
                        _ => rig.write(&run, questions.clone()),
                    }
                }
            }
            rig.fake.set_history(REPO, ISSUE, stranger_edited());
            let events = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), ReconcileStep::Skipped { why }, "{name}");
            assert!(rig.fake.calls().is_empty(), "{name}");
            assert!(calls(&rig).is_empty(), "{name}");
            assert_eq!(rig.events(&run).len(), events, "{name}");
        }
    }

    #[test]
    fn does_nothing_for_a_run_that_is_finished_and_holds_no_workspace() {
        let (mut rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        finish(&rig, &run);
        rig.view = StoreView::builder().online(rig.machine).build();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(rig.fake.calls().is_empty());
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn is_an_error_never_a_stop_or_a_pass_when_the_text_cannot_be_read() {
        let (rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.fail(Op::TextCheck, 1);
        let events = rig.events(&run).len();
        let error = reconcile(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Tracker(_)), "{error}");
        assert!(calls(&rig).is_empty(), "nothing ended");
        assert_eq!(rig.events(&run).len(), events, "nothing written");
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
    }

    #[test]
    fn is_an_error_with_nothing_written_when_the_archive_fails_and_the_next_pass_retries() {
        let (rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        for _ in 0..2 {
            rig.worker
                .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                    "refused".into(),
                )));
        }
        let events = rig.events(&run).len();
        for pass_number in 1..=2 {
            let error = reconcile(&rig.ctx(), &run).unwrap_err();
            assert!(matches!(error, RunError::Worker(_)), "{error}");
            assert_eq!(rig.events(&run).len(), events, "pass {pass_number}");
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
            assert!(rig.fake.writes().is_empty());
        }
        assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
        assert_eq!(stuck_comments(&rig), 1);
    }

    #[test]
    fn fails_closed_for_a_run_with_no_approval_step() {
        let (mut rig, run) = (Rig::on_fake(), run_id(1));
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, &format!("workspace-created {WS}"));
        rig.write(&run, launched());
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = fleet(&rig);
        assert_stopped_for(&rig, &run, "approval-unconfirmed", CANNOT_CONFIRM);
        assert_eq!(approval_reads(&rig.fake, ISSUE), 0);
    }

    #[test]
    fn is_an_error_with_nothing_written_for_a_run_with_no_approval_step_and_a_failing_archive() {
        let (mut rig, run) = (Rig::on_fake(), run_id(1));
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.write(&run, launched());
        rig.moved(&run, State::Triage, State::Building);
        rig.view = fleet(&rig);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                "refused".into(),
            )));
        let events = rig.events(&run).len();
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(rig.events(&run).len(), events);
        assert!(rig.fake.calls().is_empty());
    }

    #[test]
    fn leaves_a_stopped_run_to_advance() {
        let (rig, run) = building_run();
        rig.write(&run, stop_line());
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped {
                why: "not-building"
            }
        );
        assert!(rig.fake.calls().is_empty());
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn skips_a_run_whose_own_merged_pull_request_closed_the_issue() {
        let (rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        let events = rig.events(&run).len();
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped { why: "pr-merged" }
        );
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn skips_a_run_whose_own_merge_closed_the_issue_the_snapshot_still_holds() {
        let (mut rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        let events = rig.events(&run).len();
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped { why: "pr-merged" }
        );
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        assert!(rig.fake.writes().is_empty());
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn goes_on_to_stop_a_run_whose_issue_a_person_closed() {
        let (rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.fake.set_pull(REPO, pull(PullState::Closed));
        assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
    }

    #[test]
    fn abandons_a_run_whose_issue_a_person_closed_the_snapshot_still_holds() {
        let (mut rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.fake.set_pull(REPO, pull(PullState::Closed));
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn abandons_a_run_with_a_stuck_decision_begun_whose_issue_a_person_closed() {
        let (mut rig, run) = building_run();
        rig.step(
            &run,
            "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
        );
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn asks_about_the_issue_only_for_a_run_that_reported_a_pull_request() {
        let (rig, run) = building_run();
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        rig.fake.set_closed(REPO, ISSUE, true);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Stopped { .. }));
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 0);
    }
}

mod merge_blocked {
    use super::*;
    use crate::factory::github::{MergeState, Mergeable};
    use crate::workspaces::{Checks, Review};

    const EVERY: Duration = Duration::from_secs(5 * 60);
    const SOON: Duration = Duration::from_secs(60);
    const SECOND: Duration = Duration::from_secs(1);

    fn github_says(rig: &Rig, change: impl FnOnce(&mut FakePull)) {
        let mut fake = FakePull::new(12, BRANCH, SHA);
        fake.pull = pull(PullState::Open);
        fake.pull.is_draft = false;
        change(&mut fake);
        rig.fake.put_pull(REPO, fake);
    }

    fn gated_run() -> (Rig, RunId) {
        let (mut rig, run) = pr_open_run();
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 5,
            },
        );
        rig.step(&run, &format!("gate-passed {SHA} 1"));
        rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
        github_says(&rig, |_| {});
        (rig, run)
    }

    fn blocked(rig: &Rig, run: &RunId) -> Option<String> {
        let ctx = rig.ctx();
        ctx.reads().merge_blocked(run)
    }

    fn conflicts(rig: &Rig, run: &RunId) -> bool {
        let ctx = rig.ctx();
        ctx.reads().conflicting(run)
    }

    fn reads(rig: &Rig) -> usize {
        counted(&rig.fake, Op::PullRequest, 12)
    }

    fn second_reads(rig: &Rig) -> usize {
        counted(&rig.fake, Op::PullRequestSummary, 12)
    }

    #[test]
    fn a_conflict_covers_every_other_reason() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.mergeable = Mergeable::Conflicting;
            fake.pull.merge_state = MergeState::Dirty;
            fake.pull.head_sha = "b".repeat(40);
            fake.pull.is_draft = true;
        });
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(blocked(&rig, &run), None);
        assert!(conflicts(&rig, &run));
        assert_eq!(second_reads(&rig), 0);
    }

    #[test]
    fn new_commits_since_the_gate_passed_block_it_before_a_draft_does() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.head_sha = "b".repeat(40);
            fake.pull.is_draft = true;
            fake.pull.merge_state = MergeState::Blocked;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("New commits since the gate passed")
        );
    }

    #[test]
    fn a_draft_blocks_it_before_a_base_that_moved_does() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.is_draft = true;
            fake.pull.merge_state = MergeState::Behind;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("The pull request is a draft")
        );
    }

    #[test]
    fn a_branch_behind_its_base_blocks_it() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Behind;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Behind its base branch")
        );
    }

    #[test]
    fn pending_checks_block_it() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Pending;
            fake.review = Review::Required;
        });
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks still running"));
    }

    #[test]
    fn failing_checks_block_it() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Failing;
            fake.review = Review::ChangesRequested;
        });
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks failing"));
    }

    #[test]
    fn a_check_still_running_beside_a_failed_one_is_waited_for() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Failing;
            fake.checks_running = true;
        });
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run).as_deref(), Some("Checks still running"));
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unstable);
        rig.clock.advance(SOON - SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 1);
        rig.clock.advance(SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert_eq!(blocked(&rig, &run), None);
    }

    #[test]
    fn a_review_that_asked_for_changes_blocks_it() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Passing;
            fake.review = Review::ChangesRequested;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("A reviewer asked for changes")
        );
    }

    #[test]
    fn a_review_it_still_needs_blocks_it() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Passing;
            fake.review = Review::Required;
        });
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run).as_deref(), Some("Needs a review"));
    }

    #[test]
    fn any_other_block_names_the_branchs_rules() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Passing;
            fake.review = Review::Approved;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Blocked by the branch's rules on GitHub")
        );
    }

    #[test]
    fn an_unknown_state_on_the_first_read_says_github_is_working_it_out() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Unknown;
        });
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("GitHub is working out whether it can merge")
        );
    }

    #[test]
    fn every_other_state_blocks_nothing_and_makes_no_second_read() {
        for state in [
            MergeState::Clean,
            MergeState::Unstable,
            MergeState::HasHooks,
            MergeState::Dirty,
            MergeState::Draft,
        ] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.merge_state = state;
                fake.checks = Checks::Failing;
                fake.review = Review::Required;
            });
            pass(&rig, &run);
            assert_eq!(blocked(&rig, &run), None, "{state:?}");
            assert_eq!(reads(&rig), 1, "{state:?}");
            assert_eq!(second_reads(&rig), 0, "{state:?}");
        }
    }

    #[test]
    fn a_run_whose_gate_never_passed_is_not_offered_its_head() {
        let (mut rig, run) = pr_open_run();
        rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
        github_says(&rig, |_| {});
        pass(&rig, &run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("New commits since the gate passed")
        );
    }

    #[test]
    fn a_second_read_that_fails_names_the_branchs_rules_and_the_pass_goes_on() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Pending;
        });
        rig.fake.fail(Op::PullRequestSummary, 1);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(second_reads(&rig), 1);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Blocked by the branch's rules on GitHub")
        );
        rig.clock.advance(EVERY - SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 1);
    }

    #[test]
    fn an_unknown_state_keeps_the_last_answer() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Behind);
        pass(&rig, &run);
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
        rig.clock.advance(EVERY);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Behind its base branch")
        );
    }

    #[test]
    fn an_unknown_state_after_a_clean_one_still_blocks_nothing() {
        let (rig, run) = gated_run();
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run), None);
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
        rig.clock.advance(EVERY);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert_eq!(blocked(&rig, &run), None);
    }

    #[test]
    fn a_conflict_stays_while_github_works_it_out_again() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.mergeable = Mergeable::Conflicting;
            fake.pull.merge_state = MergeState::Dirty;
        });
        pass(&rig, &run);
        github_says(&rig, |fake| {
            fake.pull.mergeable = Mergeable::Unknown;
            fake.pull.merge_state = MergeState::Unknown;
        });
        rig.clock.advance(EVERY);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert!(conflicts(&rig, &run));
        assert_eq!(blocked(&rig, &run), None);
        github_says(&rig, |_| {});
        rig.clock.advance(SOON);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 3);
        assert!(!conflicts(&rig, &run));
        assert_eq!(blocked(&rig, &run), None);
    }

    #[test]
    fn an_unknown_state_drops_a_reason_the_same_read_disproved() {
        let new_commits: fn(&mut FakePull) = |fake| fake.pull.head_sha = "b".repeat(40);
        let draft: fn(&mut FakePull) = |fake| fake.pull.is_draft = true;
        for (change, reason) in [
            (new_commits, "New commits since the gate passed"),
            (draft, "The pull request is a draft"),
        ] {
            let (rig, run) = gated_run();
            github_says(&rig, change);
            pass(&rig, &run);
            assert_eq!(blocked(&rig, &run).as_deref(), Some(reason));
            github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
            rig.clock.advance(EVERY);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 2, "{reason}");
            assert_eq!(
                blocked(&rig, &run).as_deref(),
                Some("GitHub is working out whether it can merge"),
                "{reason}"
            );
        }
    }

    #[test]
    fn a_conflict_that_is_gone_offers_no_merge_until_github_has_worked_it_out() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.mergeable = Mergeable::Conflicting;
            fake.pull.merge_state = MergeState::Dirty;
        });
        pass(&rig, &run);
        assert!(conflicts(&rig, &run));
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
        rig.clock.advance(EVERY);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert!(!conflicts(&rig, &run));
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("GitHub is working out whether it can merge")
        );
    }

    #[test]
    fn a_pull_request_not_read_yet_is_being_read() {
        let (rig, run) = gated_run();
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Reading the pull request…")
        );
        rig.fake.fail(Op::PullRequest, 1);
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Reading the pull request…")
        );
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run), None);
    }

    #[test]
    fn a_later_read_that_fails_leaves_the_last_answer() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Behind);
        pass(&rig, &run);
        github_says(&rig, |_| {});
        rig.clock.advance(EVERY);
        rig.fake.fail(Op::PullRequest, 1);
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(reads(&rig), 2);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Behind its base branch")
        );
    }

    #[test]
    fn a_run_sent_back_by_a_round_forgets_its_answer() {
        let (rig, run) = gated_run();
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run), None);
        rig.ctx().reads().forget_pull_request(&run);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Reading the pull request…")
        );
    }

    #[test]
    fn a_run_back_at_pr_open_after_a_round_is_not_shown_the_answer_from_before_it() {
        let (mut rig, run) = gated_run();
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run), None);
        rig.write(&run, round_decision());
        rig.moved(&run, State::PrOpen, State::Building);
        rig.write(&run, round_decision());
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        with_feedback_workspace(&mut rig, None);
        pass(&rig, &run);
        rig.moved(&run, State::Building, State::PrOpen);
        assert_eq!(
            blocked(&rig, &run).as_deref(),
            Some("Reading the pull request…")
        );
    }

    #[test]
    fn pending_checks_and_an_unknown_state_are_read_again_after_a_minute() {
        for (state, wait) in [
            (MergeState::Blocked, SOON),
            (MergeState::Unknown, PR_UNKNOWN_EVERY),
        ] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.merge_state = state;
                fake.checks = Checks::Pending;
            });
            pass(&rig, &run);
            rig.clock.advance(wait - SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 1, "{state:?}");
            github_says(&rig, |_| {});
            rig.clock.advance(SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 2, "{state:?}");
            assert_eq!(blocked(&rig, &run), None, "{state:?}");
            rig.clock.advance(EVERY - SECOND);
            pass(&rig, &run);
            assert_eq!(
                reads(&rig),
                2,
                "{state:?}: a clean answer keeps the interval"
            );
        }
    }

    #[test]
    fn an_unknown_state_is_read_again_after_a_minute_whatever_answer_it_keeps() {
        let (rig, run) = gated_run();
        pass(&rig, &run);
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
        rig.clock.advance(EVERY);
        pass(&rig, &run);
        assert_eq!(blocked(&rig, &run), None);
        rig.clock.advance(PR_UNKNOWN_EVERY - SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        rig.clock.advance(SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 3);
    }

    #[test]
    fn a_kept_checks_still_running_is_read_again_after_ten_seconds() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.merge_state = MergeState::Blocked;
            fake.checks = Checks::Pending;
        });
        pass(&rig, &run);
        github_says(&rig, |fake| fake.pull.merge_state = MergeState::Unknown);
        rig.clock.advance(SOON);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        assert_eq!(blocked(&rig, &run).as_deref(), Some(CHECKS_RUNNING));
        rig.clock.advance(PR_UNKNOWN_EVERY - SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
        rig.clock.advance(SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 3);
    }

    #[test]
    fn an_unknown_mergeability_is_read_again_after_ten_seconds_in_every_state() {
        assert_eq!(PR_UNKNOWN_EVERY, Duration::from_secs(10));
        for (state, checks, wait) in [
            (MergeState::Behind, Checks::Passing, PR_UNKNOWN_EVERY),
            (MergeState::Blocked, Checks::Passing, PR_UNKNOWN_EVERY),
            (MergeState::Clean, Checks::Passing, PR_UNKNOWN_EVERY),
            (MergeState::Unknown, Checks::Passing, PR_UNKNOWN_EVERY),
            (MergeState::Blocked, Checks::Pending, SOON),
        ] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.mergeable = Mergeable::Unknown;
                fake.pull.merge_state = state;
                fake.checks = checks;
            });
            pass(&rig, &run);
            rig.clock.advance(wait - SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 1, "{state:?} {checks:?}");
            rig.clock.advance(SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 2, "{state:?} {checks:?}");
        }
    }

    #[test]
    fn a_conflict_keeps_the_usual_interval_while_its_state_is_unknown() {
        let (rig, run) = gated_run();
        github_says(&rig, |fake| {
            fake.pull.mergeable = Mergeable::Conflicting;
            fake.pull.merge_state = MergeState::Unknown;
        });
        pass(&rig, &run);
        assert!(conflicts(&rig, &run));
        rig.clock.advance(EVERY - SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 1);
        rig.clock.advance(SECOND);
        pass(&rig, &run);
        assert_eq!(reads(&rig), 2);
    }

    #[test]
    fn a_draft_or_new_commits_keep_the_usual_interval_while_mergeability_is_unknown() {
        type Change = fn(&mut PullRequest);
        let draft: Change = |pull| pull.is_draft = true;
        let pushed: Change = |pull| pull.head_sha = "f".repeat(40);
        for change in [draft, pushed] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.mergeable = Mergeable::Unknown;
                change(&mut fake.pull);
            });
            pass(&rig, &run);
            rig.clock.advance(EVERY - SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 1);
        }
    }

    #[test]
    fn only_a_conflict_on_the_gated_head_of_a_ready_pull_request_is_resolved_unasked() {
        type Change = fn(&mut PullRequest);
        let gated: Change = |_| {};
        let shouted: Change = |pull| pull.head_sha = pull.head_sha.to_uppercase();
        let draft: Change = |pull| pull.is_draft = true;
        let pushed: Change = |pull| pull.head_sha = "f".repeat(40);
        let clean: Change = |pull| pull.mergeable = Mergeable::Mergeable;
        for (what, change, conflict, unasked) in [
            ("gated", gated, true, true),
            ("another case", shouted, true, true),
            ("draft", draft, true, false),
            ("new commits", pushed, true, false),
            ("mergeable", clean, false, false),
        ] {
            let (rig, run) = gated_run();
            assert!(!rig.ctx().reads().should_auto_resolve(&run), "{what}");
            github_says(&rig, |fake| {
                fake.pull.mergeable = Mergeable::Conflicting;
                change(&mut fake.pull);
            });
            pass(&rig, &run);
            assert_eq!(conflicts(&rig, &run), conflict, "{what}");
            assert_eq!(
                rig.ctx().reads().should_auto_resolve(&run),
                unasked,
                "{what}"
            );
        }
    }

    #[test]
    fn a_kept_conflict_keeps_whether_it_is_resolved_unasked() {
        for draft in [false, true] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.mergeable = Mergeable::Conflicting;
                fake.pull.is_draft = draft;
            });
            pass(&rig, &run);
            github_says(&rig, |fake| {
                fake.pull.mergeable = Mergeable::Unknown;
                fake.pull.merge_state = MergeState::Unknown;
            });
            rig.clock.advance(EVERY);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 2);
            assert!(conflicts(&rig, &run));
            assert_eq!(rig.ctx().reads().should_auto_resolve(&run), !draft);
        }
    }

    #[test]
    fn a_run_whose_pull_request_ended_has_every_other_one_read_again() {
        let (rig, run) = gated_run();
        pass(&rig, &run);
        let other = RunId::new(REPO, ISSUE + 1, 1).unwrap();
        let kept = rig.ctx().reads().merge_answer(&run).unwrap();
        let now = rig.ctx().clock.now();
        rig.ctx().reads().keep_pull_request(&other, now, kept);
        assert!(rig.ctx().reads().pull_request_holds(&other, now));
        github_says(&rig, |fake| fake.pull.open = false);
        rig.clock.advance(EVERY);
        let now = rig.ctx().clock.now();
        rig.ctx().reads().keep_pull_request(&other, now, kept);
        assert_eq!(reconcile(&rig.ctx(), &run).unwrap(), ReconcileStep::Ended);
        assert!(!rig.ctx().reads().pull_request_holds(&other, now));
        assert_eq!(rig.ctx().reads().merge_answer(&other), Some(kept));
    }

    #[test]
    fn every_other_answer_is_read_again_only_after_the_usual_interval() {
        for (state, checks) in [
            (MergeState::Behind, Checks::Pending),
            (MergeState::Blocked, Checks::Failing),
            (MergeState::Blocked, Checks::Passing),
            (MergeState::Clean, Checks::Pending),
        ] {
            let (rig, run) = gated_run();
            github_says(&rig, |fake| {
                fake.pull.merge_state = state;
                fake.checks = checks;
            });
            pass(&rig, &run);
            rig.clock.advance(EVERY - SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 1, "{state:?} {checks:?}");
            rig.clock.advance(SECOND);
            pass(&rig, &run);
            assert_eq!(reads(&rig), 2, "{state:?} {checks:?}");
        }
    }
}

mod the_end_of_a_run {
    use super::*;

    fn archive_calls(rig: &Rig) -> Vec<WorkspaceId> {
        calls(rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Archive { workspace } => Some(workspace),
                _ => None,
            })
            .collect()
    }

    fn outcome(rig: &Rig, run: &RunId) -> serde_json::Value {
        rig.events(run)
            .into_iter()
            .find(|e| e.event == "finished")
            .unwrap()
            .data
    }

    #[test]
    fn an_open_pull_request_and_an_open_issue_leave_a_pr_open_run_alone() {
        let (rig, run) = pr_open_run();
        let events = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
        rig.fake.set_history(REPO, ISSUE, stranger_edited());
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(approval_reads(&rig.fake, ISSUE), 0);
    }

    #[test]
    fn a_merged_pull_request_ends_a_pr_open_run_with_a_round_decided_without_ending_the_old_session()
     {
        let (mut rig, run) = pr_open_run();
        rig.write(&run, round_decision());
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .build();
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(rig.finished(&run));
        assert!(
            !calls(&rig)
                .iter()
                .any(|call| matches!(call, Call::EndSessions { .. })),
            "{:?}",
            calls(&rig)
        );
    }

    #[test]
    fn a_merged_pull_request_leaves_a_gate_workspace_made_again_for_a_resume() {
        let gate_workspace = WorkspaceId(uuid::Uuid::from_u128(0xe04));
        let ended_with = |name: &dyn Fn(&RunId) -> String| {
            let (mut rig, run) = pr_open_run();
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, gate_workspace, &name(&run)))
                .build();
            rig.fake.set_pull(REPO, pull(PullState::Merged));
            assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
            archive_calls(&rig)
        };
        assert_eq!(
            ended_with(&|run| crate::factory::gate::name(run, 1)),
            vec![gate_workspace]
        );
        assert_eq!(
            ended_with(&|run| crate::factory::gate::resumed_name(run, 1)),
            vec![]
        );
    }

    #[test]
    fn a_merged_pull_request_ends_a_pr_open_run_and_archives_a_feedback_workspace() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(calls(&rig), vec![Call::Archive { workspace: fws() }]);
        assert!(rig.finished(&run));
        let finished = outcome(&rig, &run);
        assert_eq!(finished["outcome"], "pr-open");
        assert_eq!(finished["pr_end"], "merged");
        assert_eq!(finished["pr_url"], URL12);
        assert_eq!(
            steps_starting(&rig, &run, "reconcile-"),
            vec![
                "reconcile-session-ended".to_owned(),
                format!("reconcile-archiving {FEEDBACK_WS}"),
                format!("reconcile-archived {FEEDBACK_WS}"),
            ]
        );
        assert!(rig.fake.writes().is_empty());
        rig.view = StoreView::builder().online(rig.machine).build();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archive_calls(&rig), vec![fws()]);
    }

    #[test]
    fn a_closed_pull_request_ends_a_pr_open_run_as_closed() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Closed));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(outcome(&rig, &run)["pr_end"], "closed");
        assert_eq!(archive_calls(&rig), vec![fws()]);
    }

    #[test]
    fn a_pull_request_that_is_gone_ends_a_pr_open_run_as_closed() {
        let (rig, run) = pr_open_run_without_its_pull_request();
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(outcome(&rig, &run)["pr_end"], "closed");
    }

    #[test]
    fn a_closed_issue_ends_a_pr_open_run_that_nobody_merged() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert_eq!(archive_calls(&rig), vec![fws()]);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn a_closed_issue_abandons_a_building_run_and_archives_every_workspace_of_it() {
        let (mut rig, run) = building_run();
        let gate = WorkspaceId(uuid::Uuid::from_u128(0x911));
        let resume = WorkspaceId(uuid::Uuid::from_u128(0x5a1));
        rig.step(
            &run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
        );
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .workspace(workspace_record(rig.machine, gate, "fac/8-1-g1"))
            .workspace(workspace_record(rig.machine, resume, "fac/8-1-r1"))
            .build();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped {
                why: "gate-running"
            }
        );
        rig.step(&run, "gate-archived 1");
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        let mut archived = archive_calls(&rig);
        archived.sort_by_key(|id| id.0);
        let mut expected = vec![ws(), gate, resume];
        expected.sort_by_key(|id| id.0);
        assert_eq!(archived, expected);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
        assert_eq!(
            calls(&rig).first(),
            Some(&Call::EndSessions { workspace: ws() })
        );
    }

    #[test]
    fn a_closed_issue_archives_the_gate_workspace_one_past_the_highest_gate_requested() {
        let (mut rig, run) = building_run();
        let gate = WorkspaceId(uuid::Uuid::from_u128(0x913));
        rig.step(
            &run,
            &format!("gate-requested 1 2 {SHA} {SHA} {}", rig.machine),
        );
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .workspace(workspace_record(rig.machine, gate, "fac/8-1-g3"))
            .build();
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.step(&run, "gate-archived 2");
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(archive_calls(&rig).contains(&gate));
    }

    #[test]
    fn the_runs_own_merged_pull_request_that_closed_its_issue_ends_a_building_run() {
        let (rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(outcome(&rig, &run)["pr_end"], "merged");
        assert_eq!(archive_calls(&rig), vec![ws()]);
    }

    #[test]
    fn a_workspace_already_archived_is_not_asked_for_again() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.step(&run, &format!("reconcile-archiving {FEEDBACK_WS}"));
        rig.step(&run, &format!("reconcile-archived {FEEDBACK_WS}"));
        rig.step(&run, "reconcile-session-ended");
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(archive_calls(&rig).is_empty());
    }

    #[test]
    fn an_archive_the_worker_calls_not_live_counts_as_done() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.worker
            .on_archive(Err(crate::factory::worker::WorkerError::Gone(
                "workspace is not a live workspace of this machine".into(),
            )));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 1);
    }

    #[test]
    fn a_machine_unreachable_for_fifteen_minutes_is_left_with_no_call() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(
            &mut rig,
            Some(crate::factory::runs::progress::UNREACHABLE_FOR),
        );
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(calls(&rig).is_empty());
        assert_eq!(
            steps_starting(&rig, &run, "reconcile-left"),
            vec![format!("reconcile-left {FEEDBACK_WS} its machine is gone")]
        );
    }

    #[test]
    fn a_merged_pull_request_of_a_host_run_whose_build_workspace_the_host_let_go_ends_with_no_end_call()
     {
        let (mut rig, run) = (Rig::on_fake(), run_id(1));
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        built_at(&mut rig, &run, "vims");
        rig.write(&run, pr_opened());
        rig.moved(&run, State::Building, State::PrOpen);
        rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
        rig.fake.set_assignees(REPO, ISSUE, &[]);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.view = StoreView::builder().online(rig.machine).build();
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                "refused".into(),
            )));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_merged_pull_request_ends_a_live_session_whose_workspace_the_fleet_does_not_list_yet() {
        let (mut rig, run) = pr_open_run();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .session(session_record(
                rig.machine,
                foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                ws(),
                foundry_proto::state::SessionState::Idle,
            ))
            .build();
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
        assert!(rig.finished(&run));
    }

    fn unlisted_with_live_session_long_after_its_workspace() -> (Rig, RunId, Arc<AtomicU64>) {
        let (mut rig, run) = pr_open_run();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .session(session_record(
                rig.machine,
                foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                ws(),
                foundry_proto::state::SessionState::Idle,
            ))
            .build();
        let latest = rig
            .ledger
            .read(&run)
            .unwrap()
            .iter()
            .map(|e| e.ms)
            .max()
            .unwrap();
        let now = Arc::new(AtomicU64::new(latest + 3 * refused_for()));
        let read = now.clone();
        rig.ledger = rig
            .ledger
            .clone()
            .with_wall(Arc::new(move || read.load(AtomicOrdering::SeqCst)));
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        (rig, run, now)
    }

    #[test]
    fn an_unknown_workspace_refused_by_the_fleet_router_records_a_refusal() {
        use crate::api::Api;
        use crate::factory::fleet::FleetWorker;
        use crate::factory::ledger::testing::open_store;
        use crate::sessions::{Config, Sessions};
        use crate::sync::{Peers, ws::WsDialer};
        use crate::terminals::Terminals;
        use crate::workspaces::Workspaces;

        let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
        let (dir, store) = open_store();
        let data = dir.path();
        let me = rig.machine;
        let peers = Peers::new(me, store.clone(), Arc::new(WsDialer { port: 0 }));
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            data,
            data.join("no-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(me, store.clone(), data, terminals.clone()));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            data,
            Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: Vec::new(),
                claude_json: data.join(".claude.json"),
                hook_port: 0,
                gateway_url: None,
                sandbox: None,
            },
        ));
        let api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let worker = FleetWorker::new(crate::api::factory::reach(&api), runtime.handle().clone());
        let ctx = RunContext {
            calls: Calls::new(&rig.tracker, &worker, rig.guard.as_ref()),
            ..rig.ctx()
        };

        assert!(matches!(
            reconcile(&ctx, &run).unwrap(),
            ReconcileStep::Waiting { .. }
        ));
        assert_eq!(refusals(&rig, &run), vec![now.load(AtomicOrdering::SeqCst)]);
    }

    #[test]
    fn a_live_session_in_a_workspace_made_long_ago_that_the_fleet_does_not_list_is_asked_until_refused_for_unreachable_for()
     {
        let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
        refuse_the_end(&rig);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }));
        assert!(!rig.finished(&run));
        let first = refusals(&rig, &run)[0];
        now.store(first + refused_for() - 1, AtomicOrdering::SeqCst);
        refuse_the_end(&rig);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }));
        assert!(!rig.finished(&run));
        now.store(first + refused_for(), AtomicOrdering::SeqCst);
        refuse_the_end(&rig);
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }; 3]);
        assert_eq!(refusals(&rig, &run), vec![first]);
        assert!(rig.finished(&run));
    }

    #[test]
    fn an_end_call_that_is_not_answered_on_an_online_machine_is_waited_for_with_no_refusal_recorded()
     {
        for said in [
            "the link to m went down before it answered; the call may have run there",
            "the link to m is down",
        ] {
            let (rig, run, now) = unlisted_with_live_session_long_after_its_workspace();
            let start = now.load(AtomicOrdering::SeqCst);
            for later in [0, 2 * refused_for()] {
                now.store(start + later, AtomicOrdering::SeqCst);
                rig.worker
                    .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                        said.into(),
                    )));
                assert!(
                    matches!(pass(&rig, &run), ReconcileStep::Waiting { .. }),
                    "{said}"
                );
            }
            assert!(refusals(&rig, &run).is_empty(), "{said}");
            assert!(!rig.finished(&run), "{said}");
        }
    }

    #[test]
    fn a_session_whose_machine_is_gone_is_counted_ended_with_no_call() {
        let (mut rig, run) = pr_open_run();
        rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(calls(&rig).is_empty());
        assert_eq!(
            steps_starting(&rig, &run, "reconcile-session-ended").len(),
            1
        );
        assert_eq!(
            steps_starting(&rig, &run, "reconcile-left"),
            vec![format!("reconcile-left {WS} its machine is gone")]
        );
    }

    #[test]
    fn a_wind_up_that_waits_reads_the_pull_request_again_at_the_next_pass_with_a_snapshot() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
        rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.worker
            .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                "timed out".into(),
            )));
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Waiting {
                workspaces: vec![fws()]
            }
        );
        rig.clock.advance(Duration::from_secs(30));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(counted(&rig.fake, Op::PullRequest, 12), 2);
        assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
    }

    #[test]
    fn a_closed_issue_between_pull_request_reads_abandons_a_pr_open_run() {
        let (mut rig, run) = pr_open_run();
        rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_without_the_issue());
        rig.clock.advance(Duration::from_secs(30));
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(rig.finished(&run));
        assert_eq!(counted(&rig.fake, Op::PullRequest, 12), 2);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn a_machine_that_does_not_answer_yet_is_waited_for_and_asked_again() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.worker
            .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                "timed out".into(),
            )));
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Waiting {
                workspaces: vec![fws()]
            }
        );
        assert!(!rig.finished(&run));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
        assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 1);
    }

    mod gone_and_not_routed {
        use super::*;

        #[test]
        fn a_machine_whose_record_has_not_come_yet_is_waited_for_and_asked_again() {
            let (mut rig, run) = pr_open_run();
            with_feedback_workspace(&mut rig, Some(Duration::from_secs(60)));
            rig.fake.set_pull(REPO, pull(PullState::Merged));
            rig.worker
                .on_archive(Err(crate::factory::worker::WorkerError::NotRouted(
                    "its owner has not reached this machine yet".into(),
                )));
            assert_eq!(
                pass(&rig, &run),
                ReconcileStep::Waiting {
                    workspaces: vec![fws()]
                }
            );
            assert!(!rig.finished(&run));
            assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
            assert_eq!(archive_calls(&rig), vec![fws(), fws()]);
            assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 1);
        }
    }

    mod how_long_a_machine_is_waited_for {
        use super::*;
        use crate::factory::gate::MACHINE_GONE_AFTER;

        const GATE_WS: &str = "00000000-0000-0000-0000-000000000911";

        fn gate_ws() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0x911))
        }

        fn closed_with_a_gate_workspace_cut_off_for(span: Duration) -> (Rig, RunId) {
            let (mut rig, run) = pr_open_run();
            rig.step(
                &run,
                &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
            );
            rig.step(&run, "reconcile-session-ended");
            rig.step(&run, &format!("reconcile-archived {WS}"));
            rig.view = StoreView::builder()
                .workspace(workspace_record(rig.machine, gate_ws(), "fac/8-1-g1"))
                .unreachable(rig.machine, span)
                .build();
            rig.fake.set_closed(REPO, ISSUE, true);
            (rig, run)
        }

        #[test]
        fn a_gate_workspace_is_left_with_no_call_at_the_gates_limit() {
            let (rig, run) = closed_with_a_gate_workspace_cut_off_for(MACHINE_GONE_AFTER);
            assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
            assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
            assert_eq!(
                steps_starting(&rig, &run, "reconcile-left"),
                vec![format!("reconcile-left {GATE_WS} its machine is gone")]
            );
        }

        #[test]
        fn a_gate_workspace_is_still_asked_to_archive_a_second_before_the_gates_limit() {
            let (rig, run) = closed_with_a_gate_workspace_cut_off_for(
                MACHINE_GONE_AFTER - Duration::from_secs(1),
            );
            assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
            assert_eq!(archive_calls(&rig), vec![gate_ws()]);
            assert!(steps_starting(&rig, &run, "reconcile-left").is_empty());
        }

        #[test]
        fn a_feedback_workspace_is_still_asked_to_archive_at_the_gates_limit() {
            let (mut rig, run) = pr_open_run();
            with_feedback_workspace(&mut rig, Some(MACHINE_GONE_AFTER));
            rig.fake.set_closed(REPO, ISSUE, true);
            assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
            assert_eq!(archive_calls(&rig), vec![fws()]);
            assert!(steps_starting(&rig, &run, "reconcile-left").is_empty());
        }
    }

    #[test]
    fn a_lost_lease_ends_nothing_and_archives_nothing() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.guard = Box::new(Lost);
        let error = reconcile(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
        assert!(!rig.finished(&run));
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn a_tracker_failure_leaves_nothing_half_done_and_the_next_pass_ends_the_run_once() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.fake.fail(Op::PullRequest, 1);
        let events = rig.events(&run).len();
        let error = reconcile(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Tracker(_)), "{error}");
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(
            rig.events(&run)
                .iter()
                .filter(|e| e.event == "finished")
                .count(),
            1
        );
    }

    #[test]
    fn an_archive_that_fails_in_the_middle_is_carried_on_and_each_is_asked_once() {
        let (mut rig, run) = pr_open_run();
        let resume = WorkspaceId(uuid::Uuid::from_u128(0x5a1));
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, resume, "fac/8-1-r1"))
            .workspace(workspace_record(rig.machine, fws(), "fac/8-1-f1"))
            .build();
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.worker.on_archive(Ok(()));
        rig.worker
            .on_archive(Err(crate::factory::worker::WorkerError::Failed(
                "busy".into(),
            )));
        let error = reconcile(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Worker(_)), "{error}");
        assert!(!rig.finished(&run));
        assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 1);
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert_eq!(archive_calls(&rig), vec![resume, fws(), fws()]);
        assert_eq!(steps_starting(&rig, &run, "reconcile-archived").len(), 2);
        assert_eq!(steps_starting(&rig, &run, "reconcile-archiving").len(), 2);
    }
}

mod a_persons_move {
    use super::*;

    fn stopped(rig: &Rig, run: &RunId, reason: &str) {
        assert_eq!(
            pass(rig, run),
            ReconcileStep::Stopped {
                reason: reason.into()
            }
        );
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert!(rig.finished(run));
        assert_eq!(calls(rig), vec![Call::EndSessions { workspace: ws() }]);
        assert_eq!(stuck_comments(rig), 1);
        assert!(
            rig.fake
                .comments(REPO, ISSUE)
                .iter()
                .any(|c| c.contains(reason))
        );
    }

    #[test]
    fn a_removed_label_stops_a_building_run() {
        let (rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &[]);
        stopped(&rig, &run, LABEL_REMOVED);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn an_assignee_other_than_the_login_stops_a_building_run() {
        let (rig, run) = building_run();
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
        stopped(&rig, &run, ASSIGNEE_CHANGED);
        assert!(
            !rig.fake
                .comments(REPO, ISSUE)
                .iter()
                .any(|c| c.contains("mallory"))
        );
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn an_assignee_that_is_another_login_of_the_project_stops_nothing() {
        let (mut rig, run) = building_run();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(!rig.finished(&run));
        assert!(rig.project.identity().is_own_login("SECOND"));
        assert!(rig.project.identity().is_own_login(LOGIN));
        assert!(!rig.project.identity().is_own_login("mallory"));
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
        stopped(&rig, &run, ASSIGNEE_CHANGED);
    }

    #[test]
    fn a_release_takes_every_login_of_the_project_off_the_issue() {
        let (mut rig, run) = building_run();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.fake.set_labels(REPO, ISSUE, &[]);
        stopped(&rig, &run, LABEL_REMOVED);
        assert_eq!(
            rig.fake
                .calls()
                .iter()
                .filter(|call| **call == (Op::Unassign, format!("{ISSUE} {LOGIN}")))
                .count(),
            1,
            "{:?}",
            rig.fake.writes()
        );
        assert!(
            rig.fake.assignees(REPO, ISSUE).is_empty(),
            "{:?}",
            rig.fake.assignees(REPO, ISSUE)
        );
    }

    #[test]
    fn a_release_asks_no_login_off_the_issue_that_is_not_on_it() {
        let (mut rig, run) = building_run();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.fake.set_labels(REPO, ISSUE, &[]);
        stopped(&rig, &run, LABEL_REMOVED);
        assert!(
            rig.fake.assignees(REPO, ISSUE).is_empty(),
            "{:?}",
            rig.fake.assignees(REPO, ISSUE)
        );
        assert!(
            !rig.fake
                .calls()
                .contains(&(Op::Unassign, format!("{ISSUE} second"))),
            "{:?}",
            rig.fake.writes()
        );
    }

    #[test]
    fn a_snapshot_whose_labels_trail_the_factorys_own_move_stops_nothing() {
        let (mut rig, run) = building_run();
        rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(!rig.finished(&run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn a_snapshot_whose_assignees_trail_github_stops_nothing() {
        let (mut rig, run) = building_run();
        rig.snapshot = Some(snapshot_holding(
            &["factory:building"],
            &[LOGIN, "mallory"],
            UPDATED,
        ));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(!rig.finished(&run));
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn a_label_removed_in_the_snapshot_and_on_github_stops_the_run() {
        let (mut rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.snapshot = Some(snapshot_holding(&["bug"], &[LOGIN], UPDATED));
        stopped(&rig, &run, LABEL_REMOVED);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 2);
    }

    #[test]
    fn an_assignee_in_the_snapshot_and_on_github_stops_the_run() {
        let (mut rig, run) = building_run();
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
        rig.snapshot = Some(snapshot_holding(
            &["factory:building"],
            &[LOGIN, "mallory"],
            UPDATED,
        ));
        stopped(&rig, &run, ASSIGNEE_CHANGED);
    }

    #[test]
    fn a_live_read_made_to_judge_a_stop_that_finds_the_issue_closed_abandons_the_run() {
        let (mut rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(rig.finished(&run));
        assert_eq!(stuck_comments(&rig), 0);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    #[test]
    fn a_live_read_made_to_judge_a_stop_that_finds_the_runs_own_merge_ends_the_run() {
        let (mut rig, run) = building_run();
        rig.write(&run, pr_opened());
        rig.fake.set_pull(REPO, pull(PullState::Merged));
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ReconcileStep::Ended);
        assert!(rig.finished(&run));
        assert_eq!(stuck_comments(&rig), 0);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
    }

    fn stopped_in_the_round(rig: &Rig, run: &RunId, reason: &str) {
        assert_eq!(
            pass(rig, run),
            ReconcileStep::Stopped {
                reason: reason.into()
            }
        );
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert!(rig.finished(run));
        assert_eq!(calls(rig), vec![Call::EndSessions { workspace: fws() }]);
        assert_eq!(stuck_comments(rig), 1);
    }

    #[test]
    fn a_removed_label_stops_a_run_whose_feedback_round_has_launched() {
        let (rig, run) = round_launched();
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        rig.fake.set_labels(REPO, ISSUE, &[]);
        stopped_in_the_round(&rig, &run, LABEL_REMOVED);
    }

    #[test]
    fn an_assignee_other_than_the_login_stops_a_run_whose_feedback_round_has_launched() {
        let (rig, run) = round_launched();
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN, "mallory"]);
        stopped_in_the_round(&rig, &run, ASSIGNEE_CHANGED);
    }

    #[test]
    fn a_text_stop_begun_while_a_round_is_set_up_is_left_to_feedback() {
        let (rig, run) = round_moved();
        rig.step(
            &run,
            "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
        );
        let events = rig.events(&run).len();
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped { why: "relaunching" }
        );
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        assert!(rig.fake.writes().is_empty());
    }

    const TEXT_STOP: &str =
        "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}";

    fn text_stop_finished(rig: &Rig, run: &RunId, workspace: WorkspaceId) {
        assert_eq!(
            pass(rig, run),
            ReconcileStep::Stopped {
                reason: "said so".into()
            }
        );
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert!(rig.finished(run));
        assert_eq!(calls(rig), vec![Call::EndSessions { workspace }]);
        assert_eq!(stuck_comments(rig), 1);
    }

    #[test]
    fn a_text_stop_begun_with_no_feedback_round_is_finished() {
        let (rig, run) = building_run();
        rig.step(&run, TEXT_STOP);
        text_stop_finished(&rig, &run, ws());
    }

    #[test]
    fn a_text_stop_begun_after_a_feedback_rounds_session_launched_is_finished() {
        let (rig, run) = round_launched();
        rig.step(&run, TEXT_STOP);
        text_stop_finished(&rig, &run, fws());
    }

    #[test]
    fn a_stuck_path_of_a_round_cut_after_its_move_to_stuck_is_left_to_feedback() {
        for (code, skipped) in [
            ("text-changed-during-build", "relaunching"),
            ("feedback-setup-failed", "not-building"),
            ("feedback-launch-failed", "not-building"),
        ] {
            let (rig, run) = round_moved();
            rig.step(
                &run,
                &format!("stuck-stop {{\"code\":\"{code}\",\"stop\":{{\"reason\":\"said so\"}}}}"),
            );
            rig.write(
                &run,
                Event::Stuck {
                    reason: "said so".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.moved(&run, State::Building, State::Stuck);
            let events = rig.events(&run).len();
            assert_eq!(
                pass(&rig, &run),
                ReconcileStep::Skipped { why: skipped },
                "{code}"
            );
            assert_eq!(rig.events(&run).len(), events, "{code}");
            assert!(calls(&rig).is_empty(), "{code}");
            assert!(rig.fake.writes().is_empty(), "{code}");
        }
    }

    #[test]
    fn the_projects_own_login_assigned_is_what_a_claim_leaves() {
        let (rig, run) = building_run();
        rig.fake.set_assignees(REPO, ISSUE, &["Softfac-Bot"]);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        rig.fake.set_assignees(REPO, ISSUE, &[]);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn a_transition_in_flight_is_not_judged() {
        type Arrange = fn(&Rig, &RunId);
        let cases: Vec<(&str, Arrange)> = vec![
            ("questions being posted", |rig, run| {
                rig.step(run, "questions-commenting 0")
            }),
            ("questions posted", |rig, run| {
                rig.write(
                    run,
                    Event::QuestionsPosted {
                        questions: "1. Which?".into(),
                    },
                )
            }),
            ("stuck decided by another step", |rig, run| {
                rig.step(
                    run,
                    "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
                )
            }),
            ("approval withdrawn", |rig, run| {
                rig.step(run, "approval-withdrawn")
            }),
            ("stop requested", |rig, run| rig.write(run, stop_line())),
            ("a resume owed", |rig, run| {
                rig.write(
                    run,
                    Event::SessionInterrupted {
                        resumes: 1,
                        relaunch: false,
                        run_ordinal: None,
                        branch: Some(BRANCH.into()),
                        t3_error: None,
                        ended_in_pass: 1,
                    },
                )
            }),
            ("a feedback round decided and not launched", |rig, run| {
                rig.write(run, pr_opened());
                rig.moved(run, State::Building, State::PrOpen);
                rig.write(run, round_decision());
                rig.moved(run, State::PrOpen, State::Building);
                rig.write(run, round_decision());
            }),
            (
                "a feedback round whose move to building was written and whose decision was not written again",
                |rig, run| {
                    rig.write(run, pr_opened());
                    rig.moved(run, State::Building, State::PrOpen);
                    rig.write(run, round_decision());
                    rig.moved(run, State::PrOpen, State::Building);
                },
            ),
            ("a re-gate relaunch decided and not launched", |rig, run| {
                rig.write(run, pr_opened());
                rig.write(
                    run,
                    Event::RegateRelaunching {
                        attempt: 1,
                        branch: BRANCH.into(),
                        message: "The gate failed.".into(),
                    },
                );
            }),
            ("a gate pass recorded", |rig, run| {
                rig.ledger
                    .write(
                        run,
                        &Event::StepChanged {
                            step: format!("gate-passed {SHA} 1"),
                        },
                        &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
                    )
                    .unwrap();
            }),
        ];
        for (name, arrange) in cases {
            let (rig, run) = building_run();
            arrange(&rig, &run);
            rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
            rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
            let events = rig.events(&run).len();
            let step = pass(&rig, &run);
            assert!(
                matches!(
                    step,
                    ReconcileStep::Skipped { .. } | ReconcileStep::Unchanged
                ),
                "{name}: {step:?}"
            );
            assert!(!rig.finished(&run), "{name}");
            assert_eq!(rig.events(&run).len(), events, "{name}");
            assert!(calls(&rig).is_empty(), "{name}");
            assert!(rig.fake.writes().is_empty(), "{name}");
        }
    }

    #[test]
    fn a_run_in_triage_is_not_judged_for_its_label_or_assignee() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.fake.set_labels(REPO, ISSUE, &["factory:triage"]);
        rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Skipped {
                why: "not-building"
            }
        );
        assert!(rig.fake.calls().is_empty());
    }

    #[test]
    fn a_closed_issue_is_a_closing_and_not_a_removed_label() {
        let (rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn a_stop_cut_short_is_finished_once_from_the_ledger() {
        let (rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &[]);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert!(
            rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("stuck-commenting"))
        );
        assert_eq!(stuck_comments(&rig), 0);
        assert!(!rig.finished(&run));
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Stopped {
                reason: LABEL_REMOVED.into()
            }
        );
        assert_eq!(stuck_comments(&rig), 1);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert_eq!(
            rig.events(&run)
                .iter()
                .filter(|e| e.event == "finished")
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_read_of_the_issue_is_an_error_with_nothing_written() {
        let (rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &["bug"]);
        rig.fake.fail(Op::Issue, 1);
        let events = rig.events(&run).len();
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(rig.events(&run).len(), events);
        assert!(calls(&rig).is_empty());
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn a_lost_lease_stops_nothing() {
        let (mut rig, run) = building_run();
        rig.fake.set_labels(REPO, ISSUE, &["bug"]);
        rig.guard = Box::new(Lost);
        let error = reconcile(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
        assert!(!rig.finished(&run));
        assert!(calls(&rig).is_empty());
    }
}

mod sweeping_a_resumed_run {
    use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeState};
    use foundry_proto::ids::SessionId;

    use super::*;
    use crate::factory::ledger::events::ResumedFrom;
    use crate::factory::ledger::testing::put_resume_ask;

    fn stuck_run() -> (Rig, RunId) {
        let (rig, run) = building_run();
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        (rig, run)
    }

    fn archives(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(|call| matches!(call, Call::Archive { .. }))
            .count()
    }

    fn ask_for(rig: &Rig, run: &RunId, state: ResumeState) {
        put_resume_ask(
            &rig.ledger,
            rig.machine,
            1,
            ResumeAsk {
                run: run.clone(),
                generation: 1,
                session: SessionId::random(),
                asked_by: ResumeAsker::Card {
                    machine: rig.machine,
                },
                message: None,
                state,
                used: Vec::new(),
                public_reason: false,
            },
        );
    }

    fn resume_in_place(rig: &Rig, from: &RunId, next: &RunId) {
        rig.write(
            next,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.write(
            next,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(WS.into()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: from.to_string(),
                    branch: BRANCH.into(),
                }),
                base: None,
                title: None,
            },
        );
    }

    #[test]
    fn sweep_keeps_n_workspace_while_ask_starting() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        ask_for(&rig, &run, ResumeState::Starting);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn sweep_archives_once_the_ask_is_deleted() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        ask_for(&rig, &run, ResumeState::Deleted);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
    }

    #[test]
    fn sweep_keeps_n_workspace_while_n_plus_one_unfinished() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        resume_in_place(&rig, &run, &run_id(2));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn sweep_keeps_the_workspace_a_later_attempt_of_the_chain_runs_in() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        resume_in_place(&rig, &run, &run_id(2));
        finish(&rig, &run_id(2));
        resume_in_place(&rig, &run_id(2), &run_id(3));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(pass(&rig, &run_id(2)), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
        finish(&rig, &run_id(3));
        assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
    }

    #[test]
    fn sweep_keeps_the_workspace_a_later_attempt_is_being_resumed_in() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        resume_in_place(&rig, &run, &run_id(2));
        finish(&rig, &run_id(2));
        ask_for(&rig, &run_id(2), ResumeState::Starting);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(pass(&rig, &run_id(2)), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn sweep_archives_once_n_plus_one_has_finished() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        let next = run_id(2);
        resume_in_place(&rig, &run, &next);
        finish(&rig, &next);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
    }

    #[test]
    fn sweep_archives_a_replacement_left_behind_when_a_retry_won_first() {
        let (mut rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        ask_for(
            &rig,
            &run,
            ResumeState::Failed {
                cause: foundry_proto::factory::ResumeFailure::Unreachable,
                reason: None,
            },
        );
        let next = run_id(2);
        rig.write(
            &next,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.write(
            &next,
            Event::SessionLaunched {
                thread_id: SessionId::random().to_string(),
                worktree: Some(foundry_proto::ids::WorkspaceId::random().to_string()),
                branch: Some("fac/7-2".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
        );
        let mut left = session_record(
            rig.machine,
            SessionId(uuid::Uuid::from_u128(0xc1)),
            ws(),
            foundry_proto::state::SessionState::Idle,
        );
        left.body.resumed_from = Some(SessionId(uuid::Uuid::parse_str(SESSION).unwrap()));
        left.body.run = Some(next);
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .session(left)
            .build();
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
        assert_eq!(archives(&rig), 1);
    }

    #[test]
    fn end_kept_session_spares_resumed_session() {
        let (mut rig, run) = building_run();
        rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(calls(&rig).is_empty());
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .session(session_record(
                rig.machine,
                foundry_proto::ids::SessionId(uuid::Uuid::parse_str(SESSION).unwrap()),
                ws(),
                foundry_proto::state::SessionState::Working,
            ))
            .build();
        ask_for(&rig, &run, ResumeState::Starting);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(calls(&rig).is_empty());
    }
}

mod a_stuck_runs_workspace {
    use super::*;

    fn stuck_run() -> (Rig, RunId) {
        let (rig, run) = building_run();
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        (rig, run)
    }

    fn archives(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(|call| matches!(call, Call::Archive { .. }))
            .count()
    }

    #[test]
    fn is_kept_while_the_issue_is_labelled_stuck() {
        let (rig, run) = stuck_run();
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        for _ in 0..3 {
            assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        }
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn is_archived_by_force_once_the_label_leaves() {
        let (mut rig, run) = stuck_run();
        let events = rig.events(&run).len();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
        assert_eq!(archives(&rig), 1);
        assert_eq!(rig.events(&run).len(), events);
        rig.view = StoreView::builder().online(rig.machine).build();
        let reads = counted(&rig.fake, Op::Issue, ISSUE);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 1);
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), reads);
    }

    #[test]
    fn is_archived_once_the_issue_is_closed() {
        let (rig, run) = stuck_run();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
    }

    #[test]
    fn is_archived_when_the_issue_is_gone() {
        use crate::factory::github::{Answer, FakeTracker, Hiding};
        let (rig, run) = stuck_run();
        let gone = Hiding::new(
            std::sync::Arc::new(FakeTracker::answering([Answer::fail(
                1,
                "HTTP 404: Not Found",
            )])),
            std::sync::Arc::new(|text: &str| text.to_owned()),
        );
        let ctx = RunContext {
            calls: Calls::new(&gone, &rig.worker, rig.guard.as_ref()),
            ..rig.ctx()
        };
        assert_eq!(
            reconcile(&ctx, &run).unwrap(),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
    }

    #[test]
    fn a_refused_read_of_the_issue_is_an_error_and_keeps_it() {
        let (rig, run) = stuck_run();
        rig.fake.fail(Op::Issue, 1);
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn a_failed_read_of_the_issue_keeps_it() {
        let (rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        rig.fake.fail(Op::Issue, 1);
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(archives(&rig), 0);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
    }

    #[test]
    fn is_not_asked_of_a_machine_given_up_on_and_waits_for_one_that_does_not_answer() {
        let (mut rig, run) = stuck_run();
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
        rig.view = cut_off(&rig, Duration::from_secs(60));
        rig.worker
            .on_archive(Err(crate::factory::worker::WorkerError::Unreachable(
                "timed out".into(),
            )));
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Waiting {
                workspaces: vec![ws()]
            }
        );
    }

    fn stuck_vims_run() -> (Rig, RunId) {
        let mut rig = Rig::on_fake();
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        let run = run_id(1);
        built_at(&mut rig, &run, "vims");
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        (rig, run)
    }

    fn on_host_at(rig: &mut Rig, run: &RunId) -> (u64, Arc<AtomicU64>) {
        let stopped = rig
            .events(run)
            .iter()
            .rev()
            .find(|e| e.event == "finished")
            .expect("a finished stuck run")
            .ms;
        let now = Arc::new(AtomicU64::new(stopped));
        let read = now.clone();
        rig.ledger = rig
            .ledger
            .clone()
            .with_wall(Arc::new(move || read.load(AtomicOrdering::SeqCst)));
        (stopped, now)
    }

    const DAYS_14: u64 = 14 * 24 * 60 * 60 * 1000;

    #[test]
    fn on_a_host_is_removed_14_days_after_the_stop_though_the_issue_is_still_stuck() {
        let (mut rig, run) = stuck_vims_run();
        let (stopped, now) = on_host_at(&mut rig, &run);
        now.store(stopped + DAYS_14 - 1, AtomicOrdering::SeqCst);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
        now.store(stopped + DAYS_14, AtomicOrdering::SeqCst);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
        assert_eq!(archives(&rig), 1);
    }

    #[test]
    fn on_a_host_is_removed_before_14_days_once_the_issue_leaves_stuck() {
        let (mut rig, run) = stuck_vims_run();
        on_host_at(&mut rig, &run);
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        assert!(matches!(pass(&rig, &run), ReconcileStep::Archived { .. }));
    }

    #[test]
    fn on_the_fleet_is_kept_past_14_days_while_the_issue_is_stuck_though_the_project_is_now_on_vims()
     {
        let (mut rig, run) = stuck_run();
        let (stopped, now) = on_host_at(&mut rig, &run);
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        now.store(stopped + 30 * DAYS_14, AtomicOrdering::SeqCst);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn a_run_ended_by_closing_its_issue_is_not_a_kept_stuck_run() {
        let (rig, run) = building_run();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ReconcileStep::Abandoned);
        assert_eq!(archives(&rig), 1);
    }

    #[test]
    fn a_finished_run_that_did_not_go_stuck_has_its_leftovers_archived() {
        let (mut rig, run) = pr_open_run();
        with_feedback_workspace(&mut rig, None);
        finish(&rig, &run);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![fws()]
            }
        );
        assert_eq!(rig.fake.calls().len(), 0, "no read of GitHub for it");
    }
}

mod a_stuck_run_whose_machine_returns {
    use super::*;
    use foundry_proto::ids::SessionId;
    use foundry_proto::state::SessionState;

    fn session() -> SessionId {
        SessionId(uuid::Uuid::parse_str(SESSION).unwrap())
    }

    fn stuck_while_gone() -> (Rig, RunId) {
        let (mut rig, run) = building_run();
        rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        assert!(calls(&rig).is_empty());
        (rig, run)
    }

    fn back_with(rig: &Rig, state: SessionState) -> StoreView {
        StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .session(session_record(rig.machine, session(), ws(), state))
            .build()
    }

    fn still_gone(rig: &Rig, span: Duration) -> StoreView {
        StoreView::builder()
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .session(session_record(
                rig.machine,
                session(),
                ws(),
                SessionState::Working,
            ))
            .unreachable(rig.machine, span)
            .build()
    }

    fn ended(rig: &Rig) -> Vec<WorkspaceId> {
        calls(rig)
            .iter()
            .filter_map(|call| match call {
                Call::EndSessions { workspace } => Some(*workspace),
                _ => None,
            })
            .collect()
    }

    fn archives(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(|call| matches!(call, Call::Archive { .. }))
            .count()
    }

    #[test]
    fn has_its_session_ended_once_and_its_workspace_kept() {
        let (mut rig, run) = stuck_while_gone();
        let events = rig.events(&run).len();
        rig.view = back_with(&rig, SessionState::Working);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig), vec![ws()]);
        rig.view = back_with(&rig, SessionState::Finished);
        for _ in 0..3 {
            assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        }
        assert_eq!(ended(&rig), vec![ws()]);
        assert_eq!(archives(&rig), 0);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert_eq!(rig.events(&run).len(), events);
    }

    #[test]
    fn asks_nothing_of_a_machine_still_unreachable() {
        let (mut rig, run) = stuck_while_gone();
        for span in [
            crate::factory::runs::progress::UNREACHABLE_FOR,
            Duration::from_secs(60),
        ] {
            rig.view = still_gone(&rig, span);
            assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        }
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn waits_for_a_machine_that_does_not_answer_and_asks_again() {
        let (mut rig, run) = stuck_while_gone();
        rig.view = back_with(&rig, SessionState::Idle);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                "timed out".into(),
            )));
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Waiting {
                workspaces: vec![ws()]
            }
        );
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig), vec![ws(), ws()]);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn asks_nothing_when_the_stop_ended_the_session() {
        let (mut rig, run) = building_run();
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert_eq!(ended(&rig), vec![ws()]);
        rig.view = back_with(&rig, SessionState::Finished);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig), vec![ws()]);
    }

    #[test]
    fn is_archived_with_no_session_call_once_the_issue_leaves_stuck() {
        let (mut rig, run) = stuck_while_gone();
        rig.view = back_with(&rig, SessionState::Working);
        rig.fake.set_labels(REPO, ISSUE, &["factory:ready"]);
        assert_eq!(
            pass(&rig, &run),
            ReconcileStep::Archived {
                workspaces: vec![ws()]
            }
        );
        assert!(ended(&rig).is_empty());
    }

    #[test]
    fn counts_a_workspace_the_machine_no_longer_holds_as_done() {
        let (mut rig, run) = stuck_while_gone();
        rig.view = back_with(&rig, SessionState::Working);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Gone(
                "workspace is not a live workspace of this machine".into(),
            )));
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig), vec![ws()]);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn is_an_error_when_the_machine_refuses_the_end_for_another_reason() {
        let (mut rig, run) = stuck_while_gone();
        rig.view = back_with(&rig, SessionState::Working);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
                "the holder is gone".into(),
            )));
        assert!(reconcile(&rig.ctx(), &run).is_err());
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn asks_nothing_when_the_returned_machine_holds_no_record_of_the_session() {
        let (mut rig, run) = stuck_while_gone();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .build();
        for _ in 0..3 {
            assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        }
        assert!(calls(&rig).is_empty());
    }

    fn sent_while_gone() -> (Rig, RunId) {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, &format!("workspace-created {WS}"));
        rig.step(&run, "approval-rechecked");
        rig.step(&run, "launch-sending");
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        assert!(calls(&rig).is_empty());
        (rig, run)
    }

    fn back_with_turn(rig: &Rig, turn: bool) -> StoreView {
        let builder = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws(), BRANCH))
            .session(session_record(
                rig.machine,
                session(),
                ws(),
                SessionState::Working,
            ));
        if turn {
            builder
                .turn(foundry_proto::factory::SessionTurn {
                    session: session(),
                    workspace: ws(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build()
        } else {
            builder.build()
        }
    }

    #[test]
    fn ends_the_workspaces_factory_session_of_a_launch_sent_with_no_session_recorded() {
        let (mut rig, run) = sent_while_gone();
        rig.view = back_with_turn(&rig, true);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig), vec![ws()]);
        assert_eq!(archives(&rig), 0);
    }

    #[test]
    fn asks_nothing_for_a_persons_session_in_the_workspace_of_a_launch_with_no_session_recorded() {
        let (mut rig, run) = sent_while_gone();
        rig.view = back_with_turn(&rig, false);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert!(calls(&rig).is_empty());
    }

    #[test]
    fn asks_nothing_of_a_host_for_a_run_claimed_at_it() {
        let mut rig = Rig::on_fake();
        rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
        let run = run_id(1);
        built_at(&mut rig, &run, "vims");
        rig.write(&run, stop_line());
        advance(&rig.ctx(), &run).unwrap();
        assert!(rig.finished(&run));
        let before = ended(&rig).len();
        rig.view = back_with(&rig, SessionState::Working);
        assert_eq!(pass(&rig, &run), ReconcileStep::Unchanged);
        assert_eq!(ended(&rig).len(), before);
        assert_eq!(archives(&rig), 0);
    }
}
