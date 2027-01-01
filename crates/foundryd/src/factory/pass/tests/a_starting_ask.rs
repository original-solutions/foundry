use super::*;
use crate::factory::ledger::events::Outcome;
use crate::factory::resume_asks::New;
use foundry_proto::factory::{ResumeAsker, ResumeFailure, ResumeState};

mod stuck_comments;

fn taken_over(rig: &mut Rig) {
    rig.me = MachineId(uuid::Uuid::from_u128(0xe1));
    rig.ledger = Ledger::new(
        rig.store.clone(),
        rig.me,
        2,
        crate::factory::ledger::testing::shown(),
    );
    rig.lease = LeaseState::Held { generation: 2 };
    rig.guard = Box::new(AlwaysHeld(2));
    rig.book = Arc::new(seeded(rig));
}

fn stuck(rig: &Rig, issue: u64, attempt: u32) -> RunId {
    let run = rig.run_in(issue, attempt, State::Building);
    rig.ledger
        .finish(
            &run,
            Outcome::Stuck,
            None,
            None,
            &Cause::new(CauseStep::Start, "test"),
            None,
        )
        .unwrap();
    run
}

fn asked(rig: &Rig, run: &RunId) {
    rig.ledger
        .resume_asks()
        .write(New {
            run: run.clone(),
            session: SessionId::random(),
            asked_by: ResumeAsker::Card { machine: me() },
            message: None,
        })
        .unwrap();
}

fn seeded(rig: &Rig) -> Book {
    let book = Book::default();
    seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    book
}

const WORKSPACE: u128 = 0xa1;
const BUILD: u128 = 0xb1;
const REPLACEMENT: u128 = 0xc1;

fn build_session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(BUILD))
}

fn replacement() -> SessionId {
    SessionId(uuid::Uuid::from_u128(REPLACEMENT))
}

fn stuck_after_a_pull_request(rig: &Rig, issue: u64) -> RunId {
    stuck_after_a_pull_request_with(rig, issue, Vec::new())
}

fn stuck_after_a_pull_request_with(rig: &Rig, issue: u64, extra: Vec<Event>) -> RunId {
    let cause = Cause::new(CauseStep::Start, "test");
    let extra = extra.into_iter().map(|event| (event, cause.clone()));
    stuck_after_a_pull_request_caused(rig, issue, extra.collect())
}

fn stuck_after_a_pull_request_caused(rig: &Rig, issue: u64, extra: Vec<(Event, Cause)>) -> RunId {
    rig.hub.issue(issue, &["factory:stuck"]);
    let run = rig.run_in(issue, 1, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    for (event, caused) in [
        Event::SessionLaunched {
            thread_id: build_session().to_string(),
            worktree: Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string()),
            branch: Some(format!("fac/{issue}-1")),
            model_instance: None,
            model: Some("sonnet".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Fix it".into()),
        },
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    ]
    .map(|event| (event, cause.clone()))
    .into_iter()
    .chain(extra)
    .chain([(
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
        cause.clone(),
    )]) {
        rig.ledger.write(&run, &event, &caused).unwrap();
    }
    rig.ledger
        .finish(&run, Outcome::Stuck, None, None, &cause, None)
        .unwrap();
    run
}

fn ask_with(rig: &Rig, run: &RunId, message: Option<&str>) {
    rig.ledger
        .resume_asks()
        .write(New {
            run: run.clone(),
            session: build_session(),
            asked_by: ResumeAsker::Card { machine: me() },
            message: message.map(str::to_owned),
        })
        .unwrap();
}

fn resumed() -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
    resumed_for(None)
}

fn resumed_for(
    comment: Option<u64>,
) -> Result<crate::factory::worker::Resumed, crate::factory::worker::ResumeRefused> {
    Ok(crate::factory::worker::Resumed {
        session: replacement(),
        terminal: TerminalId(uuid::Uuid::from_u128(0xd1)),
        comment,
    })
}

fn replacement_runs(rig: &mut Rig, issue: u64, state: SessionState) {
    replacement_runs_at(rig, issue, state, 0);
}

fn replacement_runs_at(rig: &mut Rig, issue: u64, state: SessionState, turn: u64) {
    replacement_runs_speaking(rig, issue, state, turn, None);
}

fn replacement_runs_speaking(
    rig: &mut Rig,
    issue: u64,
    state: SessionState,
    turn: u64,
    protocol: Option<u16>,
) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(WORKSPACE));
    let view = StoreView::builder();
    let view = match protocol {
        Some(protocol) => view.speaks(builder_machine(), protocol),
        None => view,
    };
    rig.view = view
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(
            builder_machine(),
            workspace,
            &format!("fac/{issue}-1"),
        ))
        .session(session_record(builder_machine(), replacement(), workspace, state).at(2))
        .turn(SessionTurn {
            session: replacement(),
            workspace,
            project: project_id(),
            turn,
            prompts: turn,
            question: false,
        })
        .build();
}

fn next_run(run: &RunId) -> RunId {
    RunId::new(REPO, run.issue(), run.attempt() + 1).unwrap()
}

fn names(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .map(|event| event.event)
        .collect()
}

#[test]
fn a_resumed_session_writes_run_n_plus_one_in_order() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        names(&rig, &next_run(&run)),
        [
            "claimed",
            "step_changed",
            "pr_opened",
            "session_launched",
            "comment_floor",
            "state_changed"
        ]
    );
}

mod feedback_a_stuck_run_left {
    use super::an_attempt_written_at_once::{resumed_events, written};
    use super::*;
    use crate::factory::runs::progress::read_progress;

    const EDITED: &str = "2026-10-04T10:16:00Z";
    const EDITED_LATER: &str = "2026-10-04T10:17:00Z";

    fn opened() -> Event {
        Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        }
    }

    fn decided(n: u32, items: &[&str], left: &[&str]) -> Event {
        let named = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        Event::FeedbackRelaunching {
            n,
            branch: "fac/7-1".into(),
            items: named(items),
            left: named(left),
            message: "Feedback 1 of 1".into(),
        }
    }

    fn launched() -> [Event; 2] {
        [
            Event::SessionLaunched {
                thread_id: build_session().to_string(),
                worktree: Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string()),
                branch: Some("fac/7-1".into()),
                model_instance: None,
                model: Some("sonnet".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Fix it".into()),
            },
            Event::StateChanged {
                from: State::PrOpen,
                to: State::Building,
            },
        ]
    }

    fn stuck_with_left(rig: &Rig, left: &[&str], since: Vec<Event>) -> RunId {
        let round = [opened(), decided(1, &["pr-comment:1"], left)];
        let extra = round.into_iter().chain(launched()).chain(since).collect();
        stuck_after_a_pull_request_with(rig, 7, extra)
    }

    fn resume(rig: &mut Rig, run: &RunId) -> Vec<RunEvent> {
        ask_with(rig, run, None);
        replacement_runs(rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.ledger.read(&next_run(run)).unwrap()
    }

    fn carried(events: &[RunEvent]) -> usize {
        events
            .iter()
            .filter(|event| event.event == "feedback_left")
            .count()
    }

    #[test]
    fn is_carried_into_the_run_that_resumes_it_with_the_report_it_was_read_from() {
        let mut rig = Rig::new();
        let left = ["pr-comment:2", "review:3", "issue-comment:41"];
        let run = stuck_with_left(&rig, &left, vec![]);
        let before = read_progress(&rig.ledger.read(&run).unwrap());
        assert!(before.feedback_left_since.is_some());
        let events = resume(&mut rig, &run);
        assert_eq!(carried(&events), 1);
        let after = read_progress(&events);
        assert_eq!(after.feedback_left, left);
        assert_eq!(after.feedback_left_since, before.feedback_left_since);
    }

    mod with_a_comment_of_the_director_s {
        use super::*;

        const SAID: &str = "director:4-m1-0";

        fn resumed_round(since: Vec<Event>) -> Vec<RunEvent> {
            let mut rig = Rig::new();
            let item = format!("issue-comment:{SAID}");
            let extra = [opened(), decided(1, &[&item], &[])]
                .into_iter()
                .chain(since)
                .collect();
            let run = stuck_after_a_pull_request_with(&rig, 7, extra);
            resume(&mut rig, &run)
        }

        #[test]
        fn is_not_taken_as_had_when_no_session_of_its_round_started() {
            let after = read_progress(&resumed_round(vec![]));
            assert_eq!(after.feedback_left, [format!("issue-comment:{SAID}")]);
            assert!(!after.forwarded.contains(SAID), "{:?}", after.forwarded);
        }

        #[test]
        fn is_taken_as_had_when_a_session_of_its_round_started() {
            let after = read_progress(&resumed_round(launched().into()));
            assert_eq!(after.feedback_left, Vec::<String>::new());
            assert!(after.forwarded.contains(SAID), "{:?}", after.forwarded);
        }

        fn resumed_after_a_launch_message(started: bool) -> std::collections::BTreeSet<String> {
            let mut rig = Rig::new();
            let given = (
                Event::CommentForwarded {
                    comment_id: SAID.into(),
                },
                Cause::new(CauseStep::Start, "comment-forwarded"),
            );
            let since = launched()
                .into_iter()
                .filter(|_| started)
                .map(|event| (event, Cause::new(CauseStep::Start, "test")));
            let extra = [given].into_iter().chain(since).collect();
            let run = stuck_after_a_pull_request_caused(&rig, 7, extra);
            read_progress(&resume(&mut rig, &run)).forwarded
        }

        #[test]
        fn is_not_taken_as_had_from_a_launch_message_no_session_started_with() {
            let forwarded = resumed_after_a_launch_message(false);
            assert!(!forwarded.contains(SAID), "{forwarded:?}");
        }

        #[test]
        fn is_taken_as_had_from_the_launch_message_of_a_session_that_started() {
            let forwarded = resumed_after_a_launch_message(true);
            assert!(forwarded.contains(SAID), "{forwarded:?}");
        }
    }

    #[test]
    fn is_carried_without_what_reached_the_session_after_the_round() {
        let mut rig = Rig::new();
        let edited = format!("issue-body:{EDITED}");
        let edited_later = format!("issue-body:{EDITED_LATER}");
        let run = stuck_with_left(
            &rig,
            &[
                "pr-comment:2",
                "pr-comment:41",
                "issue-comment:41",
                "issue-comment:42",
                "issue-comment:43",
                &edited,
                &edited_later,
            ],
            vec![
                Event::CommentForwarded {
                    comment_id: "41".into(),
                },
                Event::StepChanged {
                    step: "comment-dropped 42".into(),
                },
                Event::StepChanged {
                    step: format!("body-edit-forwarded {EDITED}"),
                },
                Event::FeedbackForwarding {
                    n: 1,
                    run_ordinal: Some(1),
                    items: vec!["pr-comment:2".into()],
                    message: "the block".into(),
                },
            ],
        );
        let events = resume(&mut rig, &run);
        assert_eq!(
            read_progress(&events).feedback_left,
            ["pr-comment:41", "issue-comment:43", edited_later.as_str()]
        );
    }

    #[test]
    fn writes_nothing_when_all_of_it_reached_the_session() {
        let mut rig = Rig::new();
        let run = stuck_with_left(
            &rig,
            &["issue-comment:41"],
            vec![Event::CommentForwarded {
                comment_id: "41".into(),
            }],
        );
        assert_eq!(carried(&resume(&mut rig, &run)), 0);
    }

    #[test]
    fn is_carried_with_the_items_of_a_later_round_whose_session_never_started() {
        let mut rig = Rig::new();
        let first = [
            opened(),
            decided(1, &["pr-comment:1"], &["pr-comment:2", "issue-comment:41"]),
        ];
        let later = [
            opened(),
            decided(2, &["pr-comment:2"], &["issue-comment:41"]),
        ];
        let extra = first.into_iter().chain(launched()).chain(later).collect();
        let run = stuck_after_a_pull_request_with(&rig, 7, extra);
        let before = read_progress(&rig.ledger.read(&run).unwrap());
        assert!(before.feedback_left_since.is_some());
        let after = read_progress(&resume(&mut rig, &run));
        assert_eq!(after.feedback_left, ["pr-comment:2", "issue-comment:41"]);
        assert_eq!(after.feedback_left_since, before.feedback_left_since);
    }

    #[test]
    fn is_all_of_a_first_round_whose_session_never_started_but_a_request_to_resolve_conflicts() {
        let mut rig = Rig::new();
        let items = ["resolve-conflicts", "pr-comment:1", "issue-comment:41"];
        let run = stuck_after_a_pull_request_with(&rig, 7, vec![opened(), decided(1, &items, &[])]);
        let stuck = rig.ledger.read(&run).unwrap();
        let decision = stuck
            .iter()
            .position(|event| event.event == "feedback_relaunching")
            .unwrap();
        let report = read_progress(&stuck[..decision]).pr_open_since;
        assert!(report.is_some());
        let after = read_progress(&resume(&mut rig, &run));
        assert_eq!(after.feedback_left, items[1..]);
        assert_eq!(after.feedback_left_since, report);
    }

    #[test]
    fn is_nothing_when_a_round_that_never_started_only_asked_to_resolve_conflicts() {
        let mut rig = Rig::new();
        let round = vec![opened(), decided(1, &["resolve-conflicts"], &[])];
        let run = stuck_after_a_pull_request_with(&rig, 7, round);
        assert_eq!(carried(&resume(&mut rig, &run)), 0);
    }

    #[test]
    fn a_director_s_comment_the_resumed_session_had_is_not_owed_to_it_again() {
        let mut rig = Rig::new();
        let live = "director:4-a-0";
        let run = stuck_with_left(
            &rig,
            &[],
            vec![
                Event::CommentForwarded {
                    comment_id: live.into(),
                },
                Event::CommentForwarded {
                    comment_id: "41".into(),
                },
            ],
        );
        let forwarded = read_progress(&resume(&mut rig, &run)).forwarded;
        assert!(forwarded.contains(live), "{forwarded:?}");
        assert!(!forwarded.contains("41"), "{forwarded:?}");
    }

    #[test]
    fn is_nothing_when_the_session_of_a_round_that_left_none_started() {
        let mut rig = Rig::new();
        let run = stuck_with_left(&rig, &[], vec![]);
        assert_eq!(carried(&resume(&mut rig, &run)), 0);
    }

    #[test]
    fn is_carried_once_by_a_resume_cut_short_before_or_after_writing_it() {
        for wrote_it in [false, true] {
            let mut rig = Rig::new();
            let run = stuck_with_left(&rig, &["pr-comment:2"], vec![]);
            let next = next_run(&run);
            let since_ms = read_progress(&rig.ledger.read(&run).unwrap())
                .feedback_left_since
                .unwrap();
            let mut begun = resumed_events(&next, Some(&run));
            begun.pop();
            if wrote_it {
                begun.push(Event::FeedbackLeft {
                    items: vec!["pr-comment:2".into()],
                    since_ms,
                });
            }
            written(&rig, &next, &begun);
            let events = resume(&mut rig, &run);
            assert_eq!(carried(&events), 1, "{wrote_it}");
            assert_eq!(
                read_progress(&events).feedback_left,
                ["pr-comment:2"],
                "{wrote_it}"
            );
            assert_eq!(resume_calls(&rig).len(), 0, "{wrote_it}");
        }
    }
}

mod codex_builds;

mod whole_suite_elsewhere {
    use super::*;
    use foundry_proto::messages::SUITE_ELSEWHERE_SINCE;

    fn told_on(protocol: u16, review: bool) -> Vec<bool> {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review_gate: {review}\n");
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs_speaking(&mut rig, 7, SessionState::Working, 0, Some(protocol));
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        rig.worker.inner.started_suites_elsewhere()
    }

    #[test]
    fn a_stuck_builds_resume_is_told_when_review_is_on() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, true), [true]);
    }

    #[test]
    fn a_stuck_builds_resume_is_not_told_when_review_is_off() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, false), [false]);
    }

    #[test]
    fn a_stuck_builds_resume_on_an_older_machine_is_not_told() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE - 1, true), [false]);
    }
}

#[test]
fn a_resumed_run_is_still_one_the_director_answered() {
    let mut rig = Rig::new();
    let answered = RunId::new(REPO, 7, 9).unwrap();
    let step = format!("director-accepted {answered}");
    let run =
        stuck_after_a_pull_request_with(&rig, 7, vec![Event::StepChanged { step: step.clone() }]);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let copied: Vec<bool> = rig
        .ledger
        .read(&next_run(&run))
        .unwrap()
        .iter()
        .filter(|event| event.data["step"] == step.as_str())
        .map(crate::factory::runs::resumed::copied)
        .collect();
    assert_eq!(copied, [true]);
}

#[test]
fn a_starting_ask_keeps_its_slot_across_a_pass_and_a_restart_seed() {
    let mut rig = Rig::new();
    let run = stuck(&rig, 7, 1);
    assert_eq!(seeded(&rig).runs_free(3), 3, "a stuck run holds no slot");
    asked(&rig, &run);
    assert_eq!(seeded(&rig).runs_free(3), 2, "the restart seed");
    rig.hub.issue(7, &["factory:stuck"]);
    rig.worker
        .inner
        .on_resume_session(Err(crate::factory::worker::ResumeRefused::Unreachable(
            "no answer".into(),
        )));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.book.runs_free(3), 2, "the pass");
}

#[test]
fn the_slot_is_counted_once_when_the_next_attempt_is_in_the_ledger() {
    let rig = Rig::new();
    let run = stuck(&rig, 7, 1);
    asked(&rig, &run);
    rig.run_in(7, 2, State::Building);
    assert_eq!(seeded(&rig).runs_free(3), 2);
}

#[test]
fn a_failed_ask_holds_no_slot() {
    let rig = Rig::new();
    let run = stuck(&rig, 7, 1);
    asked(&rig, &run);
    let mut failed = rig.ledger.resume_asks().read(&run).unwrap().unwrap().record;
    failed.state = ResumeState::Failed {
        cause: ResumeFailure::Gone,
        reason: None,
    };
    rig.store
        .lock()
        .unwrap()
        .write_own_factory(me(), foundry_proto::factory::FactoryBody::ResumeAsk(failed))
        .unwrap();
    assert_eq!(seeded(&rig).runs_free(3), 3);
}

fn started(rig: &mut Rig, message: Option<&str>) -> RunId {
    let run = stuck_after_a_pull_request(rig, 7);
    ask_with(rig, &run, message);
    replacement_runs(rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    run
}

fn resume_calls(rig: &Rig) -> Vec<crate::factory::messages::Message> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            crate::factory::worker::Call::ResumeSession { first, .. } => Some(first),
            _ => None,
        })
        .collect()
}

fn launched_of(rig: &Rig, run: &RunId) -> Vec<Event> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter(|event| event.event == "session_launched")
        .filter_map(|event| Event::from_parts(&event.event, &event.data))
        .collect()
}

fn ask_state(rig: &Rig, run: &RunId) -> Option<ResumeState> {
    rig.ledger
        .resume_asks()
        .read_any(run)
        .unwrap()
        .map(|stored| stored.record.state)
}

#[test]
fn run_n_plus_one_uses_n_workspace_branch_and_pr() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let next = next_run(&run);
    let launched = launched_of(&rig, &next);
    assert_eq!(launched.len(), 1);
    let Event::SessionLaunched {
        thread_id,
        worktree,
        branch,
        resumed_from,
        ..
    } = &launched[0]
    else {
        unreachable!()
    };
    assert_eq!(thread_id, &replacement().to_string());
    assert_eq!(
        worktree,
        &Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string())
    );
    assert_eq!(branch.as_deref(), Some("fac/7-1"));
    assert_eq!(
        resumed_from,
        &Some(crate::factory::ledger::events::ResumedFrom {
            run: run.to_string(),
            branch: "fac/7-1".into()
        })
    );
    let events = rig.ledger.read(&next).unwrap();
    assert!(events.iter().any(|event| event.event == "pr_opened"));
    assert!(
        !events
            .iter()
            .any(|event| format!("{:?}", event.data).contains("workspace-requested")),
        "{events:?}"
    );
}

#[test]
fn the_label_moves_stuck_to_building_and_ready_is_removed() {
    let mut rig = Rig::new();
    started(&mut rig, None);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
}

#[test]
fn the_status_comment_names_who_resumed() {
    let mut rig = Rig::new();
    started(&mut rig, None);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let comments = rig.hub.lock().comments.clone();
    let status: Vec<_> = comments
        .iter()
        .filter(|(_, issue, _, body)| *issue == 7 && body.contains("- Resumed by: "))
        .collect();
    assert_eq!(status.len(), 1, "{comments:?}");
}

#[test]
fn the_ask_is_deleted_when_done() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    rig.pass();
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    assert!(rig.ledger.resume_asks().read(&run).unwrap().is_none());
}

fn left_alone_when(change: impl FnOnce(&mut crate::factory::pass::testing::HubIssue)) {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    rig.hub.edit(7, change);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    assert_eq!(resume_calls(&rig), vec![]);
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
}

#[test]
fn a_starting_ask_of_a_closed_issue_is_deleted_and_resumes_nothing() {
    left_alone_when(|issue| issue.closed = true);
}

#[test]
fn a_starting_ask_of_an_issue_moved_off_stuck_is_deleted_and_resumes_nothing() {
    left_alone_when(|issue| issue.labels = vec!["factory:building".into()]);
}

#[test]
fn the_comment_floor_of_run_n_plus_one_is_one_second_before_run_n_went_stuck() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request_with(
        &rig,
        7,
        vec![Event::Stuck {
            reason: "it broke".into(),
            branch: None,
            commits_ahead: None,
        }],
    );
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let stuck_ms = rig
        .ledger
        .read(&run)
        .unwrap()
        .into_iter()
        .rfind(|event| event.event == "stuck")
        .expect("run N went stuck")
        .ms;
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let floor = rig
        .ledger
        .read(&next_run(&run))
        .unwrap()
        .into_iter()
        .find(|event| event.event == "comment_floor")
        .and_then(|event| Event::from_parts(&event.event, &event.data));
    let expected = jiff::Timestamp::from_millisecond(i64::try_from(stuck_ms).unwrap())
        .unwrap()
        .checked_sub(jiff::SignedDuration::from_secs(1))
        .unwrap()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    assert_eq!(floor, Some(Event::CommentFloor { at: expected }));
}

fn floor_after(comments: &[(&str, &str)]) -> (Option<Event>, u64) {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request_with(
        &rig,
        7,
        vec![Event::Stuck {
            reason: "it broke".into(),
            branch: None,
            commits_ahead: None,
        }],
    );
    for (body, at) in comments {
        rig.hub
            .comment_at(7, LOGIN, &format!("{body}\n\n<!-- softfac -->"), at);
    }
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let stuck_ms = rig
        .ledger
        .read(&run)
        .unwrap()
        .into_iter()
        .rfind(|event| event.event == "stuck")
        .expect("run N went stuck")
        .ms;
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let floor = rig
        .ledger
        .read(&next_run(&run))
        .unwrap()
        .into_iter()
        .find(|event| event.event == "comment_floor")
        .and_then(|event| Event::from_parts(&event.event, &event.data));
    (floor, stuck_ms)
}

fn second_before(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap())
        .unwrap()
        .checked_sub(jiff::SignedDuration::from_secs(1))
        .unwrap()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

const STUCK_SAID: &str = "The factory could not finish this issue and has released it.\n\nit broke";

#[test]
fn the_comment_floor_is_one_second_before_githubs_time_of_the_stuck_comment() {
    let (floor, _) = floor_after(&[
        ("The factory asks a question.", "2031-05-06T07:08:00Z"),
        (STUCK_SAID, "2031-05-06T07:09:10Z"),
    ]);
    assert_eq!(
        floor,
        Some(Event::CommentFloor {
            at: "2031-05-06T07:09:09Z".into()
        })
    );
}

#[test]
fn the_comment_floor_is_the_ledgers_time_when_the_newest_own_comment_is_not_the_stuck_one() {
    let (floor, stuck_ms) = floor_after(&[
        (STUCK_SAID, "2031-05-06T07:09:10Z"),
        ("The factory asks a question.", "2031-05-06T07:10:00Z"),
    ]);
    assert_eq!(
        floor,
        Some(Event::CommentFloor {
            at: second_before(stuck_ms)
        })
    );
}

fn mover() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn moved_to_another_machine() -> Vec<Event> {
    [
        format!("resume-machine 1 {}", mover()),
        format!(
            "resume-workspace 1 {}",
            WorkspaceId(uuid::Uuid::from_u128(WORKSPACE))
        ),
    ]
    .map(|step| Event::StepChanged { step })
    .into()
}

#[test]
fn run_n_plus_one_is_claimed_on_the_machine_the_session_is_on() {
    for (extra, wanted) in [
        (Vec::new(), builder_machine()),
        (moved_to_another_machine(), mover()),
    ] {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request_with(&rig, 7, extra);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let claimed = rig
            .ledger
            .read(&next_run(&run))
            .unwrap()
            .into_iter()
            .filter_map(|event| Event::from_parts(&event.event, &event.data))
            .find_map(|event| match event {
                Event::Claimed { machine, .. } => Some(machine),
                _ => None,
            });
        assert_eq!(claimed, Some(wanted.to_string()));
        let comments = rig.hub.lock().comments.clone();
        let status = comments
            .iter()
            .find(|(_, issue, _, body)| *issue == 7 && body.contains("- Resumed by: "))
            .expect("a status comment");
        let other = [builder_machine(), mover()]
            .into_iter()
            .find(|machine| *machine != wanted)
            .unwrap();
        assert!(!status.3.contains(&other.to_string()), "{status:?}");
    }
}

#[test]
fn the_quarter_hour_counts_the_machine_the_session_is_on() {
    for (minutes, failed) in [(14, false), (15, true)] {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request_with(&rig, 7, moved_to_another_machine());
        ask_with(&rig, &run, None);
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .unreachable(mover(), Duration::from_secs(minutes * 60))
            .build();
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Unreachable,
                    ..
                })
            ),
            failed,
            "{minutes}"
        );
    }
}

#[test]
fn the_first_prompt_carries_the_message() {
    let mut rig = Rig::new();
    started(&mut rig, Some("take the other approach"));
    rig.pass();
    assert_eq!(
        resume_calls(&rig),
        vec![crate::factory::messages::resume_first(Some(
            "take the other approach"
        ))]
    );
}

#[test]
fn the_first_prompt_without_message() {
    let mut rig = Rig::new();
    started(&mut rig, None);
    rig.pass();
    assert_eq!(
        resume_calls(&rig),
        vec![crate::factory::messages::resume_first(None)]
    );
}

fn refused_with(answer: crate::factory::worker::ResumeRefused, cause: ResumeFailure) {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    rig.worker.inner.on_resume_session(Err(answer));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(matches!(
        ask_state(&rig, &run),
        Some(ResumeState::Failed { cause: got, .. }) if got == cause
    ));
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
    assert_eq!(seeded(&rig).runs_free(3), 3, "a failed ask holds no slot");
}

#[test]
fn an_answered_refusal_fails_the_ask_and_frees_the_slot() {
    use crate::factory::worker::ResumeRefused as R;
    refused_with(R::Gone("gone".into()), ResumeFailure::Gone);
    refused_with(R::Unknown("unknown".into()), ResumeFailure::Unknown);
    refused_with(R::Failed("broke".into()), ResumeFailure::Error);
    refused_with(R::Refused("no".into()), ResumeFailure::Refused);
}

fn unreachable_for_a_while(rig: &mut Rig, minutes: u64) {
    rig.view = StoreView::builder()
        .online(me())
        .sample(sample(builder_machine(), 1))
        .unreachable(builder_machine(), Duration::from_secs(minutes * 60))
        .build();
}

fn silent() -> crate::factory::worker::ResumeRefused {
    crate::factory::worker::ResumeRefused::Unreachable("no answer".into())
}

#[test]
fn no_answer_keeps_the_ask_starting() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    unreachable_for_a_while(&mut rig, 14);
    rig.worker.inner.on_resume_session(Err(silent()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    assert_eq!(rig.book.runs_free(3), 2);
}

#[test]
fn fifteen_minutes_unreachable_fails_the_ask() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    unreachable_for_a_while(&mut rig, 15);
    rig.worker.inner.on_resume_session(Err(silent()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(matches!(
        ask_state(&rig, &run),
        Some(ResumeState::Failed {
            cause: ResumeFailure::Unreachable,
            ..
        })
    ));
}

#[test]
fn a_lost_reply_after_handover_becomes_n_plus_one_when_the_machine_is_back() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(Err(silent()));
    rig.worker.inner.on_resume_session(resumed());
    rig.pass();
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(resume_calls(&rig).len(), 2);
}

#[test]
fn a_takeover_after_state_changed_and_before_the_label_move_makes_one_attempt() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    rig.hub.fail("--add-label factory:building", 1);
    let first = rig.pass();
    assert!(first.failed.is_some(), "{first:?}");
    let next = next_run(&run);
    assert_eq!(
        names(&rig, &next).last().map(String::as_str),
        Some("state_changed")
    );
    assert!(!names(&rig, &next).contains(&"finished".to_string()));
    assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
    taken_over(&mut rig);
    let second = rig.pass();
    assert_eq!(second.failed, None, "{second:?}");
    assert_eq!(launched_of(&rig, &next).len(), 1);
    assert_eq!(resume_calls(&rig).len(), 1);
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    assert_eq!(rig.ledger.next_attempt(REPO, 7.into()).unwrap(), 3);
}

#[test]
fn a_takeover_after_the_label_move_and_before_the_ask_is_deleted_makes_one_attempt() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    rig.hub.fail("Resumed by", 1);
    let first = rig.pass();
    assert!(first.failed.is_some(), "{first:?}");
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    taken_over(&mut rig);
    let second = rig.pass();
    assert_eq!(second.failed, None, "{second:?}");
    assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
    assert_eq!(resume_calls(&rig).len(), 1);
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    assert_eq!(rig.ledger.next_attempt(REPO, 7.into()).unwrap(), 3);
}

fn sends_to(
    rig: &Rig,
    session: SessionId,
) -> Vec<(crate::factory::messages::Message, Option<u64>)> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            crate::factory::worker::Call::Send {
                session: to,
                message,
                only_if_prompts,
            } if to == session => Some((message, only_if_prompts)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_launch_resend_does_not_type_factory_build() {
    let mut rig = Rig::new();
    let run = started(&mut rig, Some("take the other approach"));
    replacement_runs(&mut rig, 7, SessionState::Idle);
    for _ in 0..2 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }
    let sent = sends_to(&rig, replacement());
    assert_eq!(
        sent,
        vec![(
            crate::factory::messages::resume_first(Some("take the other approach")),
            Some(0)
        )],
        "{sent:?} on {:?}",
        names(&rig, &next_run(&run))
    );
}

#[test]
fn a_resumed_session_that_ends_before_its_first_turn_sticks_the_new_run() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    replacement_runs(&mut rig, 7, SessionState::Failed);
    rig.worker
        .inner
        .on_turn(Err(crate::factory::worker::WorkerError::NotWritten(
            "turn 1 will not be written".into(),
        )));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    for _ in 0..4 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    let events = names(&rig, &next_run(&run));
    assert!(events.iter().any(|name| name == "stuck"), "{events:?}");
    let code = rig
        .ledger
        .read(&next_run(&run))
        .unwrap()
        .into_iter()
        .find(|event| event.event == "stuck")
        .and_then(|event| event.cause)
        .map(|cause| cause["reason"].clone());
    assert!(
        format!("{code:?}").contains("session-failed-at-launch"),
        "{code:?}"
    );
}

#[test]
fn a_ready_label_that_arrives_while_starting_is_removed_when_the_resume_succeeds() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    rig.hub.issue(7, &["factory:stuck", "factory:ready"]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
    assert_eq!(rig.ledger.next_attempt(REPO, 7.into()).unwrap(), 3);
}

#[test]
fn a_ready_label_that_arrives_while_starting_is_claimed_when_the_ask_fails() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    rig.hub.issue(7, &["factory:stuck", "factory:ready"]);
    rig.worker
        .inner
        .on_resume_session(Err(crate::factory::worker::ResumeRefused::Refused(
            "no".into(),
        )));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(matches!(
        ask_state(&rig, &run),
        Some(ResumeState::Failed { .. })
    ));
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    rig.hub.issue(7, &["factory:ready"]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let claimed = rig.ledger.read(&next_run(&run)).unwrap();
    assert!(
        claimed.iter().any(|event| event.event == "claimed"),
        "{claimed:?}"
    );
}

mod the_failure_run_n_could_not_send {
    use super::*;
    use crate::factory::ledger::steps::Step;
    use crate::factory::messages::{Message, resume_first};
    use crate::factory::runs::{Stop, StuckCode, StuckStop};
    use crate::sessions::factory::{BODY_PATH, SendRefused};

    fn ended_with(code: StuckCode) -> Vec<Event> {
        let decision = StuckStop {
            code,
            stop: Stop::new("the session ended"),
        };
        vec![
            Event::StepChanged {
                step: "gate-failing 1 conflict".into(),
            },
            Event::StepChanged {
                step: Step::StuckStop {
                    decision: serde_json::to_string(&decision).unwrap(),
                }
                .to_string(),
            },
        ]
    }

    fn started_after(rig: &mut Rig, code: StuckCode, message: Option<&str>) -> RunId {
        let run = stuck_after_a_pull_request_with(rig, 7, ended_with(code));
        rig.hub.lock().pulls.insert(12, "fac/7-1".into());
        ask_with(rig, &run, message);
        replacement_runs(rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        run
    }

    fn passes(rig: &mut Rig) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    fn ended_turn(rig: &mut Rig, state: SessionState, turn: u64) {
        replacement_runs_at(rig, 7, state, turn);
        rig.worker.inner.on_turn(Ok(done_with_pull_12()));
        passes(rig);
    }

    fn gated(rig: &Rig, run: &RunId) -> bool {
        rig.ledger
            .read(run)
            .unwrap()
            .iter()
            .filter_map(|event| event.data["step"].as_str())
            .any(|step| step.starts_with("gate"))
    }

    fn assert_the_conflict(sent: &[(Message, Option<u64>)], counts: &[u64]) {
        let under: Vec<_> = sent.iter().map(|(_, count)| *count).collect();
        assert_eq!(
            under,
            counts.iter().copied().map(Some).collect::<Vec<_>>(),
            "{sent:?}"
        );
        for (message, _) in sent {
            let body = message.body.as_deref().unwrap_or_default();
            assert!(message.line.contains(BODY_PATH), "{message:?}");
            assert!(body.contains("conflicts with"), "{message:?}");
        }
    }

    #[test]
    fn the_first_prompt_carries_the_persons_words_alone() {
        for message in [None, Some("carry on")] {
            let mut rig = Rig::new();
            started_after(&mut rig, StuckCode::GateFailureUnsent, message);
            passes(&mut rig);
            assert_eq!(resume_calls(&rig), [resume_first(message)]);
            assert_eq!(sends_to(&rig, replacement()), []);
        }
    }

    #[test]
    fn a_failure_an_interruption_followed_is_not_in_the_first_prompt_and_is_sent_after_it() {
        let mut rig = Rig::new();
        let mut ended = ended_with(StuckCode::GateFailureUnsent);
        ended.insert(
            1,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 1,
            },
        );
        let run = stuck_after_a_pull_request_with(&rig, 7, ended);
        rig.hub.lock().pulls.insert(12, "fac/7-1".into());
        ask_with(&rig, &run, Some("carry on"));
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        passes(&mut rig);
        assert_eq!(resume_calls(&rig), [resume_first(Some("carry on"))]);
        rig.worker.inner.on_send(Ok(2));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
    }

    #[test]
    fn the_first_prompt_sent_again_by_count_carries_the_persons_words_alone() {
        let mut rig = Rig::new();
        started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        replacement_runs(&mut rig, 7, SessionState::Idle);
        passes(&mut rig);
        passes(&mut rig);
        assert_eq!(
            sends_to(&rig, replacement()),
            [(resume_first(None), Some(0))]
        );
    }

    #[test]
    fn it_is_sent_after_the_first_turn_and_before_that_turns_done_line_is_acted_on() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Ok(2));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
        let next = next_run(&run);
        assert!(!gated(&rig, &next));
        passes(&mut rig);
        assert!(!gated(&rig, &next));
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);

        ended_turn(&mut rig, SessionState::Idle, 2);
        assert!(gated(&rig, &next));
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
    }

    #[test]
    fn it_is_not_sent_once_its_pull_request_is_gone_and_the_run_ends_stuck_on_that() {
        for (gone, sent) in [(false, 1), (true, 0)] {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Ok(2));
            if gone {
                rig.hub.lock().pulls.remove(&12);
            }
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_eq!(sends_to(&rig, replacement()).len(), sent, "gone: {gone}");
            let stuck = rig
                .ledger
                .read(&next_run(&run))
                .unwrap()
                .iter()
                .filter(|event| event.event == "stuck")
                .any(|event| {
                    event
                        .data
                        .to_string()
                        .contains("PR #12 but it does not exist")
                });
            assert_eq!(stuck, gone);
        }
    }

    #[test]
    fn a_send_whose_answer_was_lost_is_settled_by_the_turn_that_followed_it() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Err(SendRefused::Failed {
            reason: "no answer".into(),
            prompts: Some(1),
        }));
        replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
        rig.worker.inner.on_turn(Ok(done_with_pull_12()));
        rig.pass();
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
        let next = next_run(&run);
        assert!(!gated(&rig, &next));

        ended_turn(&mut rig, SessionState::Idle, 2);
        assert!(gated(&rig, &next));
        assert_the_conflict(&sends_to(&rig, replacement()), &[1]);
    }

    #[test]
    fn a_send_whose_answer_was_lost_is_made_again_under_its_count_while_no_turn_followed() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Err(SendRefused::Failed {
            reason: "no answer".into(),
            prompts: Some(1),
        }));
        replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
        rig.worker.inner.on_turn(Ok(done_with_pull_12()));
        rig.pass();
        rig.worker.inner.on_send(Ok(2));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_the_conflict(&sends_to(&rig, replacement()), &[1, 1]);
        assert!(!gated(&rig, &next_run(&run)));
    }

    #[test]
    fn a_session_that_ended_on_a_done_line_before_it_was_sent_is_resumed_and_not_gated() {
        for state in [SessionState::Finished, SessionState::Failed] {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            replacement_runs_at(&mut rig, 7, state, 1);
            rig.worker.inner.on_turn(Ok(done_with_pull_12()));
            rig.worker.inner.on_turn(Ok(done_with_pull_12()));
            rig.pass();
            let next = next_run(&run);
            assert!(!gated(&rig, &next), "{state:?}");
            assert!(
                names(&rig, &next)
                    .iter()
                    .any(|name| name == "session_interrupted"),
                "{state:?}: {:?}",
                names(&rig, &next)
            );
        }
    }

    #[test]
    fn a_run_that_went_stuck_for_another_reason_owes_nothing() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::SessionStuck, None);
        passes(&mut rig);
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_eq!(sends_to(&rig, replacement()), []);
        assert!(gated(&rig, &next_run(&run)));
    }

    #[test]
    fn a_session_gone_when_it_is_sent_sticks_the_run_as_gone() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Err(SendRefused::NoSuchSession));
        ended_turn(&mut rig, SessionState::Idle, 1);
        let seen = crate::factory::runs::progress::read_progress(
            &rig.ledger.read(&next_run(&run)).unwrap(),
        );
        assert_eq!(
            crate::factory::runs::recorded_code(&seen),
            Some(StuckCode::SessionGone)
        );
    }

    #[test]
    fn a_failure_run_n_plus_one_never_sent_goes_to_run_n_plus_two() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Err(SendRefused::NoSuchSession));
        ended_turn(&mut rig, SessionState::Idle, 1);
        let next = next_run(&run);
        let sent = sends_to(&rig, replacement()).len();
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);

        ask_with(&rig, &next, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        passes(&mut rig);
        assert!(!launched_of(&rig, &next_run(&next)).is_empty());
        rig.worker.inner.on_send(Ok(2));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_the_conflict(&sends_to(&rig, replacement())[sent..], &[1]);
        assert!(!gated(&rig, &next_run(&next)));
    }

    #[test]
    fn a_send_typed_before_a_crash_is_not_made_again_and_that_turns_done_line_is_not_gated() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        let next = next_run(&run);
        let key = "owed-gate-failure 1".to_string();
        for step in [
            Step::SendIntent {
                key: key.clone(),
                count: 1,
            },
            Step::SendTyped { key },
        ] {
            rig.ledger
                .write(
                    &next,
                    &Event::StepChanged {
                        step: step.to_string(),
                    },
                    &Cause::new(CauseStep::Advance, "test"),
                )
                .unwrap();
        }
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert!(!gated(&rig, &next));
        assert_eq!(sends_to(&rig, replacement()), []);

        ended_turn(&mut rig, SessionState::Idle, 2);
        assert!(gated(&rig, &next));
        assert_eq!(sends_to(&rig, replacement()), []);
    }

    #[test]
    fn a_send_refused_as_not_idle_is_made_again() {
        let mut rig = Rig::new();
        let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
        passes(&mut rig);
        rig.worker.inner.on_send(Err(SendRefused::NotIdle));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert!(!gated(&rig, &next_run(&run)));
        rig.worker.inner.on_send(Ok(2));
        ended_turn(&mut rig, SessionState::Idle, 1);
        assert_the_conflict(&sends_to(&rig, replacement()), &[1, 1]);
        assert!(!gated(&rig, &next_run(&run)));
    }

    mod base_merge {
        use super::*;
        use crate::workspaces::BaseMerge;

        #[test]
        fn a_carried_conflict_is_sent_after_the_merge_in_the_new_runs_worktree() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            assert_eq!(rig.worker.inner.base_merges(), vec![]);
            rig.worker.inner.on_merge_base(Ok(BaseMerge::InProgress {
                paths: vec!["src/lib.rs".into()],
            }));
            rig.worker.inner.on_send(Ok(2));
            ended_turn(&mut rig, SessionState::Idle, 1);
            let merges = rig.worker.inner.base_merges();
            assert_eq!(merges.len(), 1, "{merges:?}");
            let worktree = crate::factory::runs::progress::read_progress(
                &rig.ledger.read(&next_run(&run)).unwrap(),
            )
            .worktree
            .unwrap();
            assert_eq!(
                (merges[0].1.to_string(), merges[0].2.as_str()),
                (worktree, "main")
            );
            let sent = sends_to(&rig, replacement());
            assert_the_conflict(&sent, &[1]);
            let body = sent[0].0.body.clone().unwrap();
            assert!(
                body.contains("The factory has already started merging origin/main"),
                "{body}"
            );
            assert!(body.ends_with("\n  src/lib.rs"), "{body}");
        }

        #[test]
        fn a_carried_conflict_in_a_closed_folder_ends_the_new_run_stuck_naming_the_file() {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_merge_base(Ok(BaseMerge::Closed {
                paths: vec![".agents/skills/release/SKILL.md".into()],
            }));
            ended_turn(&mut rig, SessionState::Idle, 1);
            assert_eq!(sends_to(&rig, replacement()), []);
            let seen = crate::factory::runs::progress::read_progress(
                &rig.ledger.read(&next_run(&run)).unwrap(),
            );
            assert_eq!(
                crate::factory::runs::recorded_code(&seen),
                Some(StuckCode::SessionStuck)
            );
            assert!(
                format!("{:?}", rig.ledger.read(&next_run(&run)).unwrap())
                    .contains("skills/release/SKILL.md")
            );
        }
    }

    #[test]
    fn a_send_foundry_can_never_make_sticks_the_run_with_the_failure_still_unsent() {
        for refused in [SendRefused::BodyWithoutPath, SendRefused::SecretsUnreadable] {
            let mut rig = Rig::new();
            let run = started_after(&mut rig, StuckCode::GateFailureUnsent, None);
            passes(&mut rig);
            rig.worker.inner.on_send(Err(refused.clone()));
            ended_turn(&mut rig, SessionState::Idle, 1);
            let seen = crate::factory::runs::progress::read_progress(
                &rig.ledger.read(&next_run(&run)).unwrap(),
            );
            assert_eq!(
                crate::factory::runs::recorded_code(&seen),
                Some(StuckCode::GateFailureUnsent),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn a_resumed_run_that_had_opened_its_pull_request_binds_and_gates_its_done_line() {
    let mut rig = Rig::new();
    let run = started(&mut rig, None);
    replacement_runs_at(&mut rig, 7, SessionState::Idle, 1);
    rig.hub.lock().pulls.insert(12, "fac/7-1".into());
    rig.worker.inner.on_turn(Ok(done_with_pull_12()));
    for _ in 0..2 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }
    let steps: Vec<String> = rig
        .ledger
        .read(&next_run(&run))
        .unwrap()
        .iter()
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .collect();
    assert!(
        steps.iter().any(|step| step.starts_with("gate")),
        "{steps:?}"
    );
}

#[test]
fn taken_over_between_the_workers_answer_and_the_first_ledger_write() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(Err(silent()));
    rig.worker.inner.on_resume_session(resumed());
    let before = rig.pass();
    assert_eq!(before.failed, None, "{before:?}");
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
    taken_over(&mut rig);
    let after = rig.pass();
    assert_eq!(after.failed, None, "{after:?}");
    let next = next_run(&run);
    let launched = launched_of(&rig, &next);
    assert_eq!(launched.len(), 1, "{launched:?}");
    let sessions: Vec<_> = rig
        .worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            crate::factory::worker::Call::ResumeSession { session, .. } => Some(session),
            _ => None,
        })
        .collect();
    assert_eq!(sessions, vec![build_session(), build_session()]);
    assert_eq!(rig.ledger.next_attempt(REPO, 7.into()).unwrap(), 3);
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
}

#[test]
fn a_new_holder_marks_the_ask_an_earlier_holder_wrote_failed_and_gives_the_slot_back() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    taken_over(&mut rig);
    rig.worker
        .inner
        .on_resume_session(Err(crate::factory::worker::ResumeRefused::Gone(
            "gone".into(),
        )));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Gone,
                ..
            })
        ),
        "{:?}",
        ask_state(&rig, &run)
    );
    assert_eq!(resume_calls(&rig).len(), 1);
    rig.pass();
    assert_eq!(resume_calls(&rig).len(), 1);
}

mod an_attempt_written_at_once {
    use super::*;

    const WHOLE: [&str; 6] = [
        "claimed",
        "step_changed",
        "pr_opened",
        "session_launched",
        "comment_floor",
        "state_changed",
    ];

    pub(super) fn resumed_events(run: &RunId, resumed_from: Option<&RunId>) -> Vec<Event> {
        vec![
            Event::Claimed {
                machine: Target::Machine(builder_machine()).to_string(),
                github_user: LOGIN.into(),
            },
            Event::StepChanged {
                step: format!("approved {LABELED_AT}"),
            },
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
            Event::SessionLaunched {
                thread_id: replacement().to_string(),
                worktree: Some(WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)).to_string()),
                branch: Some(format!("fac/{}-1", run.issue())),
                model_instance: None,
                model: Some("sonnet".into()),
                model_options: None,
                resumed_from: resumed_from.map(|from| {
                    crate::factory::ledger::events::ResumedFrom {
                        run: from.to_string(),
                        branch: format!("fac/{}-1", run.issue()),
                    }
                }),
                base: Some("main".into()),
                title: Some("Fix it".into()),
            },
            Event::CommentFloor {
                at: "2026-01-01T00:00:00Z".into(),
            },
            Event::StateChanged {
                from: State::Stuck,
                to: State::Building,
            },
        ]
    }

    pub(super) fn written(rig: &Rig, run: &RunId, events: &[Event]) {
        let cause = Cause::new(CauseStep::Start, "resumed");
        for event in events {
            rig.ledger.write(run, event, &cause).unwrap();
        }
    }

    #[test]
    fn a_failed_read_of_the_comments_writes_none_of_run_n_plus_one() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.worker.inner.on_resume_session(resumed());
        rig.hub.fail("issues/7/comments", 1);
        rig.pass();
        assert_eq!(resume_calls(&rig).len(), 1);
        assert_eq!(names(&rig, &next_run(&run)), Vec::<String>::new());
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(names(&rig, &next_run(&run)), WHOLE);
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
    }

    #[test]
    fn a_launched_attempt_gets_only_its_missing_events_and_no_second_call() {
        for held in 4..=6 {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            let next = next_run(&run);
            written(&rig, &next, &resumed_events(&next, Some(&run))[..held]);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{held}: {report:?}");
            assert_eq!(names(&rig, &next), WHOLE, "{held}");
            assert_eq!(resume_calls(&rig), vec![], "{held}");
            assert_eq!(
                rig.hub.labels(7),
                vec!["factory:building".to_string()],
                "{held}"
            );
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted), "{held}");
            let said = rig.hub.lock().comments.clone();
            assert_eq!(
                said.iter()
                    .filter(|(_, issue, _, body)| *issue == 7 && body.contains("- Resumed by: "))
                    .count(),
                1,
                "{held}: {said:?}"
            );
        }
    }

    #[test]
    fn an_attempt_cut_before_its_launch_asks_the_worker_and_is_completed() {
        for held in 1..=3 {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            let next = next_run(&run);
            written(&rig, &next, &resumed_events(&next, Some(&run))[..held]);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{held}: {report:?}");
            assert_eq!(names(&rig, &next), WHOLE, "{held}");
            assert_eq!(resume_calls(&rig).len(), 1, "{held}");
        }
    }

    #[test]
    fn an_attempt_that_is_not_the_asks_is_left_alone() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        let next = next_run(&run);
        written(&rig, &next, &resumed_events(&next, None)[..4]);
        rig.pass();
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(resume_calls(&rig), vec![]);
        assert!(!names(&rig, &next).contains(&"comment_floor".to_string()));
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
        let said = rig.hub.lock().comments.clone();
        assert!(
            !said
                .iter()
                .any(|(_, _, _, body)| body.contains("- Resumed by: ")),
            "{said:?}"
        );
    }

    #[test]
    fn an_attempt_that_finished_before_a_launch_asks_the_worker_nothing() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        let next = next_run(&run);
        written(&rig, &next, &resumed_events(&next, None)[..1]);
        rig.ledger
            .finish(
                &next,
                Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            )
            .unwrap();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(resume_calls(&rig), vec![]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
    }

    #[test]
    fn an_attempt_that_has_finished_gets_nothing_more() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        let next = next_run(&run);
        written(&rig, &next, &resumed_events(&next, Some(&run))[..4]);
        rig.ledger
            .finish(
                &next,
                Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            )
            .unwrap();
        let before = names(&rig, &next);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(names(&rig, &next), before);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
        assert_eq!(rig.hub.labels(7), vec!["factory:stuck".to_string()]);
    }
}

#[test]
fn a_reply_lost_until_the_ask_failed_is_asked_again_and_its_session_becomes_n_plus_one() {
    let mut rig = Rig::new();
    let run = stuck_after_a_pull_request(&rig, 7);
    ask_with(&rig, &run, None);
    unreachable_for_a_while(&mut rig, 15);
    rig.worker.inner.on_resume_session(Err(silent()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(matches!(
        ask_state(&rig, &run),
        Some(ResumeState::Failed {
            cause: ResumeFailure::Unreachable,
            ..
        })
    ));
    let workspace = WorkspaceId(uuid::Uuid::from_u128(WORKSPACE));
    let mut left = session_record(
        builder_machine(),
        replacement(),
        workspace,
        SessionState::Working,
    );
    left.body.resumed_from = Some(build_session());
    left.body.run = Some(next_run(&run));
    left.body.conversation = Some("conversation-1".into());
    {
        let mut store = rig.store.lock().unwrap();
        store
            .apply(
                &foundry_proto::record::AnyRecord::Session(left),
                builder_machine(),
            )
            .unwrap();
        assert_eq!(
            crate::factory::runs::resumed::build_session(
                &store,
                &run,
                workspace,
                build_session(),
                0
            )
            .unwrap(),
            Ok(builder_machine())
        );
    }
    ask_with(&rig, &run, None);
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let launched = launched_of(&rig, &next_run(&run));
    assert_eq!(launched.len(), 1, "{launched:?}");
    assert!(matches!(
        &launched[0],
        Event::SessionLaunched { thread_id, .. } if *thread_id == replacement().to_string()
    ));
    assert_eq!(resume_calls(&rig).len(), 2);
    assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    assert_eq!(rig.ledger.next_attempt(REPO, 7.into()).unwrap(), 3);
}

mod a_view_older_than_the_resume {
    use super::*;

    fn the_view_shows_neither(rig: &mut Rig) {
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1))
            .held(builder_machine(), builder_held())
            .build();
    }

    fn passes(rig: &mut Rig) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    fn ended(rig: &Rig, run: &RunId) -> bool {
        names(rig, run)
            .iter()
            .any(|name| ["session_interrupted", "stuck", "finished"].contains(&name.as_str()))
    }

    fn assert_untouched(rig: &Rig, run: &RunId) {
        assert!(!ended(rig, run), "{:?}", names(rig, run));
        assert!(
            !rig.worker.inner.calls().contains(&Call::Archive {
                workspace: WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)),
            }),
            "{:?}",
            rig.worker.inner.calls()
        );
        assert_eq!(rig.hub.labels(7), vec!["factory:building".to_string()]);
    }

    #[test]
    fn a_resumed_run_waits_for_the_next_pass_and_its_restored_workspace_is_left_alone() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        assert_eq!(launched_of(&rig, &next).len(), 1);
        assert_untouched(&rig, &next);
        replacement_runs(&mut rig, 7, SessionState::Working);
        passes(&mut rig);
        assert_untouched(&rig, &next);
    }

    #[test]
    fn a_next_pass_that_still_shows_neither_waits_a_minute_before_it_reads_them_as_gone() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        passes(&mut rig);
        assert_untouched(&rig, &next);
        rig.clock.advance(Duration::from_secs(59));
        passes(&mut rig);
        assert_untouched(&rig, &next);
        rig.clock.advance(Duration::from_secs(1));
        passes(&mut rig);
        assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
    }

    #[test]
    fn a_new_holder_whose_view_shows_neither_waits_too() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        taken_over(&mut rig);
        rig.memo = Memo::default();
        passes(&mut rig);
        assert_untouched(&rig, &next_run(&run));
    }

    #[test]
    fn a_machine_that_goes_away_before_it_shows_them_has_its_fifteen_minutes() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        let away = |minutes: u64| {
            StoreView::builder()
                .online(me())
                .unreachable(builder_machine(), Duration::from_secs(minutes * 60))
                .build()
        };
        for minutes in [1, 14] {
            rig.clock.advance(Duration::from_secs(7 * 60));
            rig.view = away(minutes);
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }
        rig.clock.advance(Duration::from_secs(60));
        rig.view = away(15);
        passes(&mut rig);
        assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
    }

    #[test]
    fn a_machine_back_from_being_away_has_a_minute_of_its_own_to_show_them() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(5 * 60));
        rig.view = StoreView::builder()
            .online(me())
            .unreachable(builder_machine(), Duration::from_secs(5 * 60))
            .build();
        passes(&mut rig);
        assert_untouched(&rig, &next);
        the_view_shows_neither(&mut rig);
        for seconds in [30, 59] {
            rig.clock.advance(Duration::from_secs(seconds));
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }
        rig.clock.advance(Duration::from_secs(1));
        passes(&mut rig);
        assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
    }

    fn just_found_offline(rig: &mut Rig) {
        rig.view = StoreView::builder()
            .online(me())
            .unreachable(builder_machine(), Duration::ZERO)
            .build();
    }

    #[test]
    fn the_first_look_that_finds_the_machine_offline_does_not_end_the_minute() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(60));
        just_found_offline(&mut rig);
        passes(&mut rig);
        assert_untouched(&rig, &next);
    }

    #[test]
    fn a_single_pass_with_the_machine_offline_starts_the_minute_again() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(30));
        just_found_offline(&mut rig);
        passes(&mut rig);
        the_view_shows_neither(&mut rig);
        for seconds in [30, 59] {
            rig.clock.advance(Duration::from_secs(seconds));
            passes(&mut rig);
            assert_untouched(&rig, &next);
        }
        rig.clock.advance(Duration::from_secs(1));
        passes(&mut rig);
        assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
    }

    #[test]
    fn a_machine_taken_out_of_the_fleet_has_fifteen_minutes_and_no_longer() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        let next = next_run(&run);
        rig.view = StoreView::builder().online(me()).build();
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(15 * 60 - 1));
        passes(&mut rig);
        assert_untouched(&rig, &next);
        rig.clock.advance(Duration::from_secs(1));
        passes(&mut rig);
        assert!(ended(&rig, &next), "{:?}", names(&rig, &next));
    }

    #[test]
    fn a_session_and_workspace_shown_again_start_the_wait_afresh() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        passes(&mut rig);
        let next = next_run(&run);
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(59));
        replacement_runs(&mut rig, 7, SessionState::Working);
        passes(&mut rig);
        rig.clock.advance(Duration::from_secs(59));
        the_view_shows_neither(&mut rig);
        passes(&mut rig);
        assert_untouched(&rig, &next);
    }
}

mod an_online_machine_that_never_answers {
    use super::*;

    fn unanswered_after(rig: &mut Rig, minutes: u64) {
        rig.clock.advance(Duration::from_secs(minutes * 60));
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    #[test]
    fn fifteen_minutes_unanswered_fail_the_ask_and_give_its_slot_back() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        unanswered_after(&mut rig, 0);
        unanswered_after(&mut rig, 14);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.book.runs_free(3), 2);
        unanswered_after(&mut rig, 1);
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Unreachable,
                ..
            })
        ));
        assert_eq!(rig.book.runs_free(3), 3);
    }

    #[test]
    fn a_second_ask_of_the_run_waits_its_own_fifteen_minutes() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        unanswered_after(&mut rig, 0);
        unanswered_after(&mut rig, 15);
        assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
        ask_with(&rig, &run, None);
        unanswered_after(&mut rig, 0);
        unanswered_after(&mut rig, 14);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        unanswered_after(&mut rig, 1);
        assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
    }
}

mod a_store_that_fails {
    use super::*;

    fn on_the_store(rig: &Rig, sql: &str) {
        rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    #[test]
    fn an_ask_that_cannot_be_read_fails_the_pass_and_keeps_its_slot() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(Err(silent()));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.book.runs_free(3), 2);
        on_the_store(
            &rig,
            "UPDATE factory_records SET record = '{' WHERE kind = 'resume_ask'",
        );
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert_eq!(rig.book.runs_free(3), 2, "the slot stays counted");
        let book = Book::default();
        assert!(seed(&book, &rig.ledger, project_id(), REPO, LOGIN).is_err());
    }

    #[test]
    fn an_ask_whose_end_cannot_be_written_fails_the_pass_and_is_ended_by_a_later_one() {
        let mut rig = Rig::new();
        let run = stuck_after_a_pull_request(&rig, 7);
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        for _ in 0..2 {
            rig.worker
                .inner
                .on_resume_session(Err(crate::factory::worker::ResumeRefused::Gone(
                    "gone".into(),
                )));
        }
        on_the_store(
            &rig,
            "CREATE TRIGGER no_end BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'resume_ask' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
        );
        let report = rig.pass();
        assert!(
            report
                .failed
                .as_deref()
                .is_some_and(|why| why.contains("the write failed")),
            "{report:?}"
        );
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(rig.book.runs_free(3), 2, "the slot stays counted");
        on_the_store(&rig, "DROP TRIGGER no_end");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Gone,
                ..
            })
        ));
        assert_eq!(rig.book.runs_free(3), 3);
    }
}

mod project_builder {
    use super::*;

    #[test]
    fn a_resumed_run_keeps_the_builder_of_the_run_it_takes_up() {
        let mut rig = Rig::new();
        let step = "builder acme-build".to_owned();
        let run = stuck_after_a_pull_request_with(
            &rig,
            7,
            vec![Event::StepChanged { step: step.clone() }],
        );
        ask_with(&rig, &run, None);
        replacement_runs(&mut rig, 7, SessionState::Working);
        rig.worker.inner.on_resume_session(resumed());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let events = rig.ledger.read(&next_run(&run)).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.data["step"] == step.as_str())
        );
        assert_eq!(rig.worker.inner.started_builders(), ["acme-build"]);
    }
}
