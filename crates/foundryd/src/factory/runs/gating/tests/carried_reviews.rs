use super::council::{
    BOT, Flow, NEXT, begin, checks, configure, one_small_change, passed, publish,
};
use super::gate_sessions::gate_session_in_ci::{
    PASSING, built_at, gate_machine, gsession, receipt_on,
};
use super::review_sessions::review_session::result;
use super::*;
use crate::factory::config::Review;
use crate::factory::github::fake::{FakeMerge, FakePull, Op};
use crate::factory::github::read::{
    ChangedFile, CheckState, ComparedFile, Comparison, Feedback, FeedbackKind, MAX_COMPARED_FILES,
};
use crate::factory::placing::Reserved;
use crate::factory::runs::RunReads;
use crate::factory::runs::feedback::{self, FeedbackStep};
use crate::factory::runs::gating::{gate_pass, reviewed_files};
use crate::factory::worker::{FileRead, ReviewRead, ReviewState};

const THIRD: &str = "0000000000000000000000000000000000000003";
const LATER: &str = "cccccccccccccccccccccccccccccccccccccccc";
const STRANGER: &str = "dddddddddddddddddddddddddddddddddddddddd";
const REVIEWS: [Review; 3] = [Review::ReviewGate, Review::Shadow, Review::Council];

fn asks(review: Review) -> &'static str {
    match review {
        Review::Council => "council-requested ",
        _ => "review-session-requested ",
    }
}

fn settles(flow: &mut Flow) -> GateStep {
    let mut last = GateStep::Running;
    for _ in 0..8 {
        last = flow.go();
        match last {
            GateStep::Running | GateStep::NotReady | GateStep::ChecksPending => {
                flow.gate_is(SessionState::Finished);
            }
            _ => break,
        }
    }
    last
}

fn review_gate_passes(flow: &mut Flow) -> GateStep {
    let before = flow.count("review-session-started ");
    flow.gate_passes();
    flow.until("review-session-started ", before);
    flow.gate_is(SessionState::Finished);
    let head = flow.head.clone();
    flow.rig.worker.on_review_read(Ok(ReviewRead {
        diff_facts: Some(one_small_change()),
        ..ReviewRead::from(ReviewState::Done)
    }));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        text: Some(result(0, "done", 1, (0, 0)).replace(HEAD, &head)),
        head: head.clone(),
        ..FileRead::default()
    }));
    let body = format!(
        "{}\nscore **5/5** · done\n\n{}",
        crate::factory::review::POSTED_MARKER,
        crate::factory::review::posted_state_block(&crate::factory::review::posted_round_state(
            "done", 5, &head
        ))
    );
    flow.says(BOT, "Bot", flow.after_now(), &body);
    settles(flow)
}

fn reviewed_by(review: Review) -> Flow {
    let mut flow = begin(review);
    let step = match review {
        Review::Council => flow.reviewed(passed()),
        _ => review_gate_passes(&mut flow),
    };
    assert_eq!(step, GateStep::Passed { pr: 12 }, "{:#?}", flow.steps());
    assert_eq!(flow.count(asks(review)), 1);
    flow
}

fn decided(flow: &Flow) {
    let step = feedback::advance(
        &flow.rig.ctx(),
        &flow.run,
        &flow.settings,
        &mut open_slots(),
        &mut Reserved::default(),
    )
    .unwrap();
    assert!(
        matches!(step, FeedbackStep::Decided { .. }),
        "{step:?} {:#?}",
        flow.steps()
    );
    launched(flow);
}

fn launched(flow: &Flow) {
    flow.rig.write(
        &flow.run,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WORKSPACE.into()),
            branch: Some(BRANCH.into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        },
    );
}

fn recorded_from(flow: &Flow, base: &str) {
    flow.rig.step(
        &flow.run,
        &format!("resolve-conflicts-from 1 {HEAD} {base}"),
    );
}

fn decided_by_hand(flow: &Flow, items: &[&str]) {
    flow.rig.write(
        &flow.run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: BRANCH.into(),
            left: vec![],
            items: items.iter().map(|&item| item.to_owned()).collect(),
            message: String::new(),
        },
    );
    flow.rig.write(
        &flow.run,
        Event::StateChanged {
            from: State::PrOpen,
            to: State::Building,
        },
    );
    launched(flow);
}

fn sent_to_resolve(flow: &Flow) {
    flow.rig.step(&flow.run, "resolve-conflicts-asked");
    decided(flow);
}

fn merged(flow: &Flow, head: &str, branch: &str, base: &str) {
    flow.rig.fake.put_commit(REPO, head, &[branch, base]);
}

fn resolved_to(flow: &mut Flow, head: &str) {
    merged(flow, head, &flow.head, BASE_TIP);
    flow.pushes(head);
}

fn the_base_moved_to(flow: &Flow, tip: &str) {
    let fake = &flow.rig.fake;
    fake.put_commit(REPO, tip, &[BASE_TIP]);
    fake.put_file(REPO, ".dw/config.yml", tip, DEFAULT_CONFIG);
    fake.set_tip(REPO, "main", tip);
}

fn conflicts_again(flow: &mut Flow) {
    the_base_moved_to(flow, LATER);
    flow.rig
        .fake
        .put_merge(REPO, LATER, HEAD, FakeMerge::Conflict);
    flow.rig
        .fake
        .put_merge(REPO, LATER, NEXT, FakeMerge::Conflict);
    flow.rig.worker.on_send(Ok(1));
    let step = settles(flow);
    assert!(
        matches!(step, GateStep::SentBack { .. }),
        "{step:?} {:#?}",
        flow.steps()
    );
    assert!(flow.has("gate-failing 2 conflict"), "{:#?}", flow.steps());
    flow.rig.fake.forget_merges(REPO);
}

fn changed(flow: &Flow, base: &str, head: &str, files: Vec<ComparedFile>) {
    flow.rig.fake.put_comparison(
        REPO,
        base,
        head,
        Comparison {
            files,
            complete: true,
            holds_base: head == NEXT,
        },
    );
}

fn file(name: &str) -> ComparedFile {
    ComparedFile {
        filename: name.into(),
        previous_filename: None,
        status: "modified".into(),
    }
}

fn carried_to(flow: &mut Flow, head: &str) {
    sent_to_resolve(flow);
    resolved_to(flow, head);
    flow.gate_passes();
    assert_eq!(
        settles(flow),
        GateStep::Passed { pr: 12 },
        "{:#?}",
        flow.steps()
    );
}

#[track_caller]
fn is_reviewed_again(flow: &mut Flow) {
    flow.gate_passes();
    is_asked_for_review(flow);
}

#[track_caller]
fn is_asked_for_review(flow: &mut Flow) {
    let before = flow.count("council-requested ");
    flow.until("council-requested ", before);
    assert!(!flow.has("review-carried "), "{:#?}", flow.steps());
}

#[track_caller]
fn is_carried(mut flow: Flow) {
    flow.gate_passes();
    assert_eq!(
        settles(&mut flow),
        GateStep::Passed { pr: 12 },
        "{:#?}",
        flow.steps()
    );
    assert_eq!(flow.count("council-requested "), 1);
    assert!(flow.has(&format!("review-carried 2 {HEAD} {NEXT}")));
}

fn feedback_of(id: &str) -> Feedback {
    Feedback {
        id: id.into(),
        author: "tom".into(),
        kind: FeedbackKind::PrComment,
        created_at: "2126-10-04T11:00:00Z".into(),
        body: "Please rename it.".into(),
        inline: vec![],
        inline_unread: 0,
    }
}

mod a_resolved_conflict {
    use super::*;

    #[test]
    fn keeps_the_review_and_passes_with_no_second_one() {
        for review in REVIEWS {
            let mut flow = reviewed_by(review);
            carried_to(&mut flow, NEXT);
            for asked in ["review-session-requested ", "council-requested "] {
                let of_the_new_head: Vec<String> = flow
                    .steps()
                    .into_iter()
                    .filter(|step| step.starts_with(asked) && step.contains(NEXT))
                    .collect();
                assert_eq!(of_the_new_head, Vec::<String>::new(), "{review:?}");
            }
            assert_eq!(flow.count(asks(review)), 1, "{review:?}");
            assert!(flow.has(&format!("review-carried 2 {HEAD} {NEXT}")));
            assert!(flow.has(&format!("gate-passed {NEXT}")));
            assert!(flow.rig.fake.labels(REPO, 8) == ["factory:pr-open"]);
        }
    }

    #[test]
    fn counts_as_reviewed_under_every_review_that_is_on() {
        for review in REVIEWS {
            let mut flow = reviewed_by(review);
            carried_to(&mut flow, NEXT);
            let events = flow.rig.events(&flow.run);
            for configured in REVIEWS {
                let pass = gate_pass(&events, configured).unwrap();
                assert_eq!((pass.head.as_str(), pass.reviewed), (NEXT, true));
            }
            assert!(!gate_pass(&events, Review::Off).unwrap().reviewed);
        }
    }

    #[test]
    fn is_not_reviewed_for_a_build_that_does_not_know_the_step() {
        let mut flow = reviewed_by(Review::Council);
        carried_to(&mut flow, NEXT);
        let mut events = flow.rig.events(&flow.run);
        let mut changed = 0;
        for event in &mut events {
            let Some(step) = event.data["step"].as_str() else {
                continue;
            };
            if let Some(rest) = step.strip_prefix("review-carried ") {
                let later = format!("review-carried-by-a-later-build {rest}");
                assert_eq!(Step::parse(&later), Step::Unknown(later.clone()));
                event.data["step"] = later.into();
                changed += 1;
            }
        }
        assert_eq!(changed, 1);
        for review in REVIEWS {
            let pass = gate_pass(&events, review).unwrap();
            assert_eq!((pass.head.as_str(), pass.reviewed), (NEXT, false));
        }
    }

    #[test]
    fn is_judged_by_the_base_branch_its_session_was_launched_on() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        assert_eq!(
            read_progress(&flow.rig.events(&flow.run)).base.as_deref(),
            Some("main")
        );
        flow.rig.config.base = "release-7".into();
        resolved_to(&mut flow, NEXT);
        is_carried(flow);
    }

    #[test]
    fn is_carried_again_after_a_second_conflict_from_the_head_really_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        carried_to(&mut flow, NEXT);
        carried_to(&mut flow, THIRD);
        assert!(flow.has(&format!("review-carried 3 {HEAD} {THIRD}")));
        assert_eq!(flow.count("council-requested "), 1);
        let events = flow.rig.events(&flow.run);
        let pass = gate_pass(&events, Review::Council).unwrap();
        assert_eq!((pass.head.as_str(), pass.reviewed), (THIRD, true));
    }

    #[test]
    fn is_carried_when_the_first_head_pushed_conflicts_again() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        merged(&flow, NEXT, HEAD, BASE_TIP);
        flow.pushes(NEXT);
        conflicts_again(&mut flow);
        merged(&flow, THIRD, NEXT, LATER);
        flow.pushes(THIRD);
        the_base_moved_to(&flow, LATER);
        flow.gate_passes();
        assert_eq!(
            settles(&mut flow),
            GateStep::Passed { pr: 12 },
            "{:#?}",
            flow.steps()
        );
        assert!(flow.has(&format!("review-carried 3 {HEAD} {THIRD}")));
        assert_eq!(flow.count("council-requested "), 1);
    }

    #[test]
    fn names_the_files_the_review_really_read() {
        let mut flow = reviewed_by(Review::Council);
        let read = reviewed_files(&flow.rig.events(&flow.run), 1, HEAD);
        assert!(read.is_some());
        for (attempt, head) in [(2, NEXT), (3, THIRD)] {
            carried_to(&mut flow, head);
            let events = flow.rig.events(&flow.run);
            assert_eq!(reviewed_files(&events, attempt, head), read);
            assert_eq!(reviewed_files(&events, attempt, HEAD), None);
        }
    }

    #[test]
    fn is_said_on_the_pull_request_to_be_carried_and_from_where() {
        let mut flow = reviewed_by(Review::Council);
        let carried = |flow: &Flow| -> Vec<String> {
            let mut comments = flow.rig.fake.pr_comments(REPO, 12);
            comments.retain(|body| body.contains("carried from"));
            comments
        };
        assert_eq!(carried(&flow), Vec::<String>::new());
        carried_to(&mut flow, NEXT);
        let said = carried(&flow);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains(&format!(
                "Review carried from `{}` after a conflict was resolved. No reviewer read `{}`.",
                &HEAD[..7],
                &NEXT[..7]
            )),
            "{}",
            said[0]
        );
    }

    #[test]
    fn does_not_let_the_factory_merge_as_a_council_pass_would() {
        let mut flow = reviewed_by(Review::Council);
        assert!(council_pass(&flow.rig.events(&flow.run)).is_some());
        carried_to(&mut flow, NEXT);
        assert_eq!(council_pass(&flow.rig.events(&flow.run)), None);
    }
}

mod required_checks {
    use super::*;

    fn resolved(flow: &mut Flow, state: Option<CheckState>) {
        sent_to_resolve(flow);
        resolved_to(flow, NEXT);
        match state {
            Some(state) => checks(&flow.rig.fake, NEXT, state),
            None => {
                flow.rig.fake.put_checks(REPO, NEXT, vec![]);
                flow.rig.fake.put_actions_checks(REPO, NEXT, vec![]);
            }
        }
        flow.gate_passes();
    }

    fn not_open(flow: &Flow) {
        assert!(!flow.has(&format!("gate-passed {NEXT}")));
        assert_eq!(
            read_progress(&flow.rig.events(&flow.run)).state,
            Some(State::Building)
        );
    }

    #[test]
    fn that_are_pending_or_missing_hold_a_carried_head_until_they_are_green() {
        for state in [Some(CheckState::Pending), None] {
            let mut flow = reviewed_by(Review::Council);
            resolved(&mut flow, state);
            let step = settles(&mut flow);
            assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
            assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
            not_open(&flow);
            checks(&flow.rig.fake, NEXT, CheckState::Passed);
            assert_eq!(settles(&mut flow), GateStep::Passed { pr: 12 });
            assert_eq!(flow.count("council-requested "), 1);
        }
    }

    fn sees(flow: &mut Flow, setup: G) {
        let mut view = built_at(&flow.run, SessionState::Idle, None, None, flow.turn);
        for (workspace, terminal) in gate_records(&flow.run, &[setup]) {
            view = view.workspace(workspace).terminal(terminal);
        }
        flow.rig.view = view.build();
    }

    fn gated_on_a_machine(flow: &mut Flow) {
        let setup = flow.last_k() + 1;
        flow.rig.worker.on_create(Ok(gate_ws(setup)));
        assert_eq!(flow.go(), GateStep::Running, "{:#?}", flow.steps());
        assert!(flow.has(&format!("gate-requested 2 {setup} {NEXT} ")));
        sees(flow, running(setup));
        assert_eq!(flow.go(), GateStep::Running, "{:#?}", flow.steps());
        sees(flow, exited(setup, 0));
        flow.rig.worker.on_tail(Ok(PASS_TAIL.into()));
        flow.k = setup + 1;
        flow.rig.worker.on_create(Ok(gate_ws(flow.k)));
        flow.rig.worker.on_start_session(Ok(gsession(flow.k)));
        assert_eq!(flow.go(), GateStep::Running, "{:#?}", flow.steps());
        flow.gate_is(SessionState::Working);
        flow.gate_is(SessionState::Idle);
        flow.rig
            .worker
            .on_factory_file(Ok(receipt_on(PASSING, NEXT)));
        flow.go();
    }

    #[test]
    fn hold_a_carried_head_whose_suite_ran_on_a_machine() {
        let set_ups: [fn(&mut Flow); 2] = [
            |flow| flow.rig.config.gate_in_ci = false,
            |flow| {
                let mut pull = FakePull::new(12, BRANCH, NEXT);
                pull.title = "Make it faster".into();
                pull.body = "Closes #8".into();
                pull.closes = vec![8];
                pull.files = vec![ChangedFile {
                    filename: ".github/workflows/x.yml".into(),
                    previous_filename: None,
                }];
                flow.rig.fake.put_pull(REPO, pull);
            },
        ];
        for on_a_machine in set_ups {
            for state in [CheckState::Passed, CheckState::Failed] {
                let mut flow = reviewed_by(Review::Council);
                sent_to_resolve(&flow);
                resolved_to(&mut flow, NEXT);
                on_a_machine(&mut flow);
                checks(&flow.rig.fake, NEXT, CheckState::Pending);
                gated_on_a_machine(&mut flow);
                let step = settles(&mut flow);
                assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
                assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
                still_building(&flow);
                checks(&flow.rig.fake, NEXT, state);
                flow.rig.worker.on_send(Ok(1));
                let step = settles(&mut flow);
                if state == CheckState::Passed {
                    assert_eq!(step, GateStep::Passed { pr: 12 });
                } else {
                    assert!(matches!(step, GateStep::SentBack { .. }), "{step:?}");
                    still_building(&flow);
                }
                assert_eq!(flow.count("council-requested "), 1);
            }
        }
    }

    fn still_building(flow: &Flow) {
        assert_eq!(flow.count("gate-ready-marked"), 1);
        assert_eq!(
            read_progress(&flow.rig.events(&flow.run)).state,
            Some(State::Building)
        );
    }

    fn carried_then_red() -> Flow {
        let mut flow = reviewed_by(Review::Council);
        resolved(&mut flow, Some(CheckState::Pending));
        settles(&mut flow);
        assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
        flow.rig.worker.on_send(Ok(1));
        checks(&flow.rig.fake, NEXT, CheckState::Failed);
        let step = settles(&mut flow);
        assert!(
            matches!(step, GateStep::SentBack { .. }),
            "{step:?} {:#?}",
            flow.steps()
        );
        flow
    }

    #[test]
    fn that_are_red_send_a_carried_head_back() {
        not_open(&carried_then_red());
    }

    #[test]
    fn that_are_red_from_the_start_send_the_head_back() {
        let mut flow = reviewed_by(Review::Council);
        flow.rig.worker.on_send(Ok(1));
        resolved(&mut flow, Some(CheckState::Failed));
        settles(&mut flow);
        assert!(flow.has("gate-failing 2 checks"), "{:#?}", flow.steps());
        not_open(&flow);
    }

    #[test]
    fn that_failed_and_were_answered_with_a_change_get_that_change_reviewed() {
        let mut flow = carried_then_red();
        let carried = flow.count("review-carried ");
        resolved_to(&mut flow, THIRD);
        let before = flow.count("council-requested ");
        flow.gate_passes();
        flow.until("council-requested ", before);
        assert_eq!(flow.count("review-carried "), carried);
    }
}

mod a_round_that_did_more {
    use super::*;

    #[test]
    fn with_an_instructors_feedback_in_it_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        flow.rig
            .fake
            .set_feedback(REPO, 12, vec![feedback_of("pr-comment:31")]);
        flow.rig.clock.advance(Duration::from_secs(3600));
        sent_to_resolve(&flow);
        let items = flow
            .rig
            .events(&flow.run)
            .into_iter()
            .rfind(|event| event.event == "feedback_relaunching")
            .unwrap()
            .data["items"]
            .clone();
        assert_eq!(items, json!(["resolve-conflicts", "pr-comment:31"]));
        resolved_to(&mut flow, NEXT);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn because_an_instructors_words_reached_the_session_is_reviewed() {
        for reached in WORDS {
            let mut flow = reviewed_by(Review::Council);
            sent_to_resolve(&flow);
            reached.write(&flow);
            resolved_to(&mut flow, NEXT);
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn because_the_checks_failed_on_the_tip_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        flow.rig
            .step(&flow.run, &format!("queue-sent-back {HEAD} checks lint"));
        sent_to_resolve(&flow);
        resolved_to(&mut flow, NEXT);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn because_its_turn_was_started_again_after_a_stop_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        for (from, to) in [
            (State::Building, State::Stuck),
            (State::Stuck, State::Building),
        ] {
            flow.rig.write(&flow.run, Event::StateChanged { from, to });
        }
        resolved_to(&mut flow, NEXT);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn on_a_head_that_had_not_passed_its_review_is_reviewed() {
        let mut flow = begin(Review::Off);
        assert_eq!(settles(&mut flow), GateStep::Passed { pr: 12 });
        configure(&mut flow.rig, Review::Council);
        sent_to_resolve(&flow);
        resolved_to(&mut flow, NEXT);
        is_reviewed_again(&mut flow);
    }

    fn carried_and_waiting_for_its_checks() -> Flow {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        resolved_to(&mut flow, NEXT);
        checks(&flow.rig.fake, NEXT, CheckState::Pending);
        flow.gate_passes();
        let step = settles(&mut flow);
        assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
        assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
        flow
    }

    #[test]
    fn and_words_that_come_after_the_review_was_carried_take_it_back() {
        for reached in WORDS {
            let mut flow = carried_and_waiting_for_its_checks();
            reached.write(&flow);
            flow.rig.write(
                &flow.run,
                Event::PrOpened {
                    pr: 12,
                    url: super::super::URL12.into(),
                },
            );
            let before = flow.count("council-requested ");
            flow.until("council-requested ", before);
            assert_eq!(flow.count("council-requested "), before + 1);
            assert_eq!(flow.count("review-carried "), 1);
        }
    }

    #[test]
    fn and_the_wait_for_its_checks_starts_again_after_the_review_words_asked_for() {
        for reached in WORDS {
            let flow = carried_and_waiting_for_its_checks();
            flow.rig.step(&flow.run, "checks-rereading 2 1 0");
            let reread_since = || Log::read(&flow.rig.events(&flow.run)).reread_since;
            assert!(reread_since().is_some(), "{:#?}", flow.steps());
            reached.write(&flow);
            assert_eq!(reread_since(), None);
        }
    }

    #[test]
    fn and_a_check_read_from_before_the_review_does_not_stand_for_one_after_it() {
        let mut flow = carried_and_waiting_for_its_checks();
        Reached::Comment("31").write(&flow);
        checks(&flow.rig.fake, NEXT, CheckState::Passed);
        let before = flow.count("council-started ");
        flow.until("council-started ", before);
        checks(&flow.rig.fake, NEXT, CheckState::Failed);
        let ready = flow.count("gate-ready-marked");
        flow.rig.worker.on_send(Ok(1));
        flow.rig.worker.on_council_state(Ok(passed()));
        let step = flow.go();
        assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
        assert_eq!(flow.count("gate-ready-marked"), ready);
        assert_eq!(
            read_progress(&flow.rig.events(&flow.run)).state,
            Some(State::Building)
        );
    }

    #[test]
    fn on_a_head_pushed_after_the_review_passed_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        publish(&mut flow.rig, THIRD);
        sent_to_resolve(&flow);
        merged(&flow, THIRD, HEAD, STRANGER);
        assert!(flow.has(&format!("resolve-conflicts-from 1 {THIRD} {BASE_TIP}")));
        merged(&flow, NEXT, THIRD, BASE_TIP);
        flow.pushes(NEXT);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn whose_earlier_head_was_sent_to_review_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        changed(&flow, BASE_TIP, NEXT, vec![file("src/stray.rs")]);
        resolved_to(&mut flow, NEXT);
        is_reviewed_again(&mut flow);
        conflicts_again(&mut flow);
        merged(&flow, THIRD, HEAD, BASE_TIP);
        flow.pushes(THIRD);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn whose_record_belongs_to_a_decision_never_made_is_reviewed() {
        for between in [None, Some("round-machine-noted")] {
            let mut flow = reviewed_by(Review::Council);
            recorded_from(&flow, BASE_TIP);
            if let Some(step) = between {
                flow.rig.step(&flow.run, step);
            }
            let items: &[&str] = match between {
                None => &["resolve-conflicts", "pr-comment:31"],
                Some(_) => &["resolve-conflicts"],
            };
            decided_by_hand(&flow, items);
            resolved_to(&mut flow, NEXT);
            is_reviewed_again(&mut flow);
        }
    }

    const WORDS: [Reached; 4] = [
        Reached::Step("body-edit-forwarded 2126-10-04T11:00:00Z"),
        Reached::Comment("31"),
        Reached::Step("send-intent forward-comment 31 1"),
        Reached::Feedback("pr-comment:31"),
    ];

    enum Reached {
        Step(&'static str),
        Comment(&'static str),
        Feedback(&'static str),
    }

    impl Reached {
        fn write(&self, flow: &Flow) {
            match self {
                Self::Step(step) => {
                    assert!(!matches!(Step::parse(step), Step::Unknown(_)), "{step}");
                    flow.rig.step(&flow.run, step);
                }
                Self::Comment(id) => flow.rig.write(
                    &flow.run,
                    Event::CommentForwarded {
                        comment_id: (*id).into(),
                    },
                ),
                Self::Feedback(id) => flow.rig.write(
                    &flow.run,
                    Event::FeedbackForwarding {
                        n: 1,
                        run_ordinal: None,
                        items: vec![(*id).into()],
                        message: "Please rename it.".into(),
                    },
                ),
            }
        }
    }
}

mod a_head_that_is_not_only_the_resolution {
    use super::*;

    fn pushed_as(shape: impl Fn(&Flow)) -> Flow {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        shape(&flow);
        flow.pushes(NEXT);
        flow
    }

    #[test]
    fn because_it_is_not_a_merge_of_the_reviewed_head_and_the_base_is_reviewed() {
        let shapes: [&[&str]; 6] = [
            &[],
            &[HEAD],
            &[BASE_TIP],
            &[STRANGER, BASE_TIP],
            &[HEAD, STRANGER],
            &[HEAD, BASE_TIP, STRANGER],
        ];
        for parents in shapes {
            let mut flow = pushed_as(|flow| flow.rig.fake.put_commit(REPO, NEXT, parents));
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn because_a_commit_was_added_before_or_after_the_merge_is_reviewed() {
        let mut after = pushed_as(|flow| {
            merged(flow, THIRD, HEAD, BASE_TIP);
            flow.rig.fake.put_commit(REPO, NEXT, &[THIRD]);
        });
        is_reviewed_again(&mut after);
        let mut before = pushed_as(|flow| {
            flow.rig.fake.put_commit(REPO, THIRD, &[HEAD]);
            merged(flow, NEXT, THIRD, BASE_TIP);
        });
        is_reviewed_again(&mut before);
    }

    #[test]
    fn because_it_merges_a_commit_that_is_not_on_the_base_branch_is_reviewed() {
        let mut flow = pushed_as(|flow| {
            flow.rig.fake.put_commit(REPO, STRANGER, &[BASE_TIP]);
            merged(flow, NEXT, HEAD, STRANGER);
        });
        is_reviewed_again(&mut flow);
    }

    fn aimed_at_a_strangers_branch(flow: &Flow) {
        let fake = &flow.rig.fake;
        fake.put_commit(REPO, STRANGER, &[BASE_TIP]);
        fake.set_tip(REPO, "strangers", STRANGER);
        fake.put_file(REPO, ".dw/config.yml", STRANGER, DEFAULT_CONFIG);
        let mut pull = FakePull::new(12, BRANCH, HEAD).pull;
        pull.is_draft = false;
        pull.base_ref = "strangers".into();
        fake.set_pull(REPO, pull);
    }

    #[test]
    fn because_its_pull_request_was_on_another_branch_for_the_round_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        aimed_at_a_strangers_branch(&flow);
        sent_to_resolve(&flow);
        merged(&flow, NEXT, HEAD, STRANGER);
        flow.pushes(NEXT);
        is_reviewed_again(&mut flow);
        assert!(!flow.has("resolve-conflicts-from "), "{:#?}", flow.steps());
    }

    #[test]
    fn because_its_pull_request_moved_to_another_branch_after_its_gate_passed_is_not_carried() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        assert!(flow.has(&format!("resolve-conflicts-from 1 {HEAD} {BASE_TIP}")));
        merged(&flow, THIRD, HEAD, BASE_TIP);
        merged(&flow, NEXT, THIRD, STRANGER);
        flow.pushes(NEXT);
        flow.gate_passes();
        assert!(!flow.has("review-carried "), "{:#?}", flow.steps());
        aimed_at_a_strangers_branch(&flow);
        let mut pull = FakePull::new(12, BRANCH, NEXT).pull;
        pull.base_ref = "strangers".into();
        flow.rig.fake.set_pull(REPO, pull);
        flow.gate_is(SessionState::Finished);
        let step = settles(&mut flow);
        assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
        assert!(!flow.has("review-carried "), "{:#?}", flow.steps());
    }

    #[test]
    fn because_the_commit_it_was_asked_to_merge_is_not_on_the_base_branch_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        aimed_at_a_strangers_branch(&flow);
        recorded_from(&flow, STRANGER);
        decided_by_hand(&flow, &["resolve-conflicts"]);
        merged(&flow, NEXT, HEAD, STRANGER);
        flow.pushes(NEXT);
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn because_an_earlier_merge_took_in_a_commit_not_on_the_base_branch_is_reviewed() {
        for (from, carried) in [(BASE_TIP, true), (STRANGER, false)] {
            let mut flow = pushed_as(|flow| {
                flow.rig.fake.put_commit(REPO, STRANGER, &[BASE_TIP]);
                merged(flow, THIRD, HEAD, from);
                merged(flow, NEXT, THIRD, BASE_TIP);
            });
            if carried {
                is_carried(flow);
            } else {
                is_reviewed_again(&mut flow);
            }
        }
    }

    #[test]
    fn because_an_earlier_merge_changed_a_file_its_sides_did_not_is_reviewed() {
        for stray in [None, Some("src/stray.rs")] {
            let mut flow = pushed_as(|flow| {
                merged(flow, THIRD, HEAD, BASE_TIP);
                merged(flow, NEXT, THIRD, BASE_TIP);
                let and_stray =
                    |name: &'static str| [Some(name), stray].into_iter().flatten().map(file);
                changed(flow, BASE_TIP, HEAD, vec![file("src/ours.rs")]);
                changed(flow, HEAD, BASE_TIP, vec![file("src/theirs.rs")]);
                changed(flow, BASE_TIP, THIRD, and_stray("src/ours.rs").collect());
                changed(flow, HEAD, THIRD, and_stray("src/theirs.rs").collect());
                changed(flow, BASE_TIP, NEXT, and_stray("src/ours.rs").collect());
                changed(flow, THIRD, NEXT, vec![]);
                changed(flow, THIRD, BASE_TIP, and_stray("src/ours.rs").collect());
            });
            if stray.is_none() {
                is_carried(flow);
            } else {
                is_reviewed_again(&mut flow);
            }
        }
    }

    #[test]
    fn because_the_reviewed_head_no_longer_merges_the_base_it_was_asked_to_is_reviewed() {
        let mut flow = pushed_as(|flow| {
            flow.rig.fake.put_commit(REPO, BASE_TIP, &[LATER]);
            merged(flow, NEXT, HEAD, LATER);
        });
        is_reviewed_again(&mut flow);
    }

    #[test]
    fn is_still_carried_when_it_merges_a_later_commit_of_the_base_branch() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        merged(&flow, NEXT, HEAD, LATER);
        flow.pushes(NEXT);
        the_base_moved_to(&flow, LATER);
        is_carried(flow);
    }

    #[test]
    fn is_still_carried_after_a_few_merges_and_reviewed_after_more() {
        for (merges, carried) in [(5, true), (6, false)] {
            let mut flow = pushed_as(|flow| {
                let mut from = HEAD.to_owned();
                for n in 1..merges {
                    let next = format!("{:040x}", 0xe000 + n);
                    merged(flow, &next, &from, BASE_TIP);
                    from = next;
                }
                merged(flow, NEXT, &from, BASE_TIP);
            });
            if carried {
                is_carried(flow);
            } else {
                is_reviewed_again(&mut flow);
            }
        }
    }

    struct Files {
        branch: Vec<ComparedFile>,
        base: Vec<ComparedFile>,
        left: Vec<ComparedFile>,
        brought: Vec<ComparedFile>,
    }

    impl Files {
        fn of_a_resolution() -> Self {
            let list = |names: [&str; 2]| names.map(file).to_vec();
            Self {
                branch: list(["src/ours.rs", "src/both.rs"]),
                base: list(["src/theirs.rs", "src/both.rs"]),
                left: list(["src/ours.rs", "src/both.rs"]),
                brought: list(["src/theirs.rs", "src/both.rs"]),
            }
        }

        fn pushed(self) -> Flow {
            pushed_as(move |flow| {
                merged(flow, NEXT, HEAD, BASE_TIP);
                changed(flow, BASE_TIP, HEAD, self.branch.clone());
                changed(flow, HEAD, BASE_TIP, self.base.clone());
                changed(flow, BASE_TIP, NEXT, self.left.clone());
                changed(flow, HEAD, NEXT, self.brought.clone());
            })
        }
    }

    type Change = fn(&mut Files, ComparedFile);

    #[test]
    fn is_still_carried_when_each_file_came_from_a_side_that_changed_it() {
        is_carried(Files::of_a_resolution().pushed());
    }

    #[test]
    fn because_it_changes_a_file_its_side_did_not_is_reviewed() {
        let renamed = ComparedFile {
            previous_filename: Some("src/theirs.rs".into()),
            ..file("src/both.rs")
        };
        let more: [(&str, Change, ComparedFile); 5] = [
            (
                "a file neither side changed",
                |files, more| {
                    files.left.push(more.clone());
                    files.brought.push(more);
                },
                file("src/stray.rs"),
            ),
            (
                "a file only the branch changed",
                |files, more| files.brought.push(more),
                file("src/ours.rs"),
            ),
            (
                "a file only the base changed",
                |files, more| files.left.push(more),
                file("src/theirs.rs"),
            ),
            (
                "the name a file had",
                |files, more| files.left.push(more),
                renamed.clone(),
            ),
            (
                "a file brought in under another name",
                |files, more| files.brought.push(more),
                ComparedFile {
                    previous_filename: Some("src/ours.rs".into()),
                    ..renamed
                },
            ),
        ];
        for (what, change, more) in more {
            let mut files = Files::of_a_resolution();
            change(&mut files, more);
            let mut flow = files.pushed();
            eprintln!("{what}");
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn because_github_cut_a_list_of_files_short_is_reviewed() {
        let many: Vec<ComparedFile> = (0..MAX_COMPARED_FILES)
            .map(|n| file(&format!("src/f{n}.rs")))
            .collect();
        let sides: [fn(&mut Files, Vec<ComparedFile>); 2] = [
            |files, many| files.branch = many,
            |files, many| files.base = many,
        ];
        for side in sides {
            let mut files = Files {
                left: vec![],
                brought: vec![],
                ..Files::of_a_resolution()
            };
            side(&mut files, many.clone());
            is_reviewed_again(&mut files.pushed());
        }
    }

    #[test]
    fn because_a_file_it_changes_is_a_link_is_reviewed() {
        for (at, links) in [
            (NEXT, Some(&["src/both.rs"][..])),
            (BASE_TIP, Some(&["src/ours.rs"][..])),
            (NEXT, None),
            (BASE_TIP, None),
        ] {
            let mut flow = Files::of_a_resolution().pushed();
            flow.rig.fake.put_links(REPO, at, links);
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn is_still_carried_when_the_links_are_files_it_leaves_alone() {
        let flow = Files::of_a_resolution().pushed();
        for at in [NEXT, BASE_TIP] {
            flow.rig
                .fake
                .put_links(REPO, at, Some(&["docs/link", "src/theirs.rs"]));
        }
        is_carried(flow);
    }

    #[test]
    fn because_github_cannot_compare_its_commits_is_reviewed() {
        for (base, head) in [
            (BASE_TIP, HEAD),
            (HEAD, BASE_TIP),
            (BASE_TIP, NEXT),
            (HEAD, NEXT),
        ] {
            let mut flow = Files::of_a_resolution().pushed();
            flow.rig.fake.lose_comparison(REPO, base, head);
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn is_carried_once_github_answers_again() {
        for op in [Op::CommitShape, Op::CompareCommits, Op::TreeLinks] {
            let mut flow = Files::of_a_resolution().pushed();
            flow.gate_passes();
            flow.gate_is(SessionState::Finished);
            flow.rig.fake.fail(op, 1);
            let mut failed = 0;
            for _ in 0..8 {
                match flow.try_go() {
                    Ok(GateStep::Passed { .. }) => break,
                    Ok(_) => flow.gate_is(SessionState::Finished),
                    Err(_) => failed += 1,
                }
            }
            assert_eq!(failed, 1, "{op:?}");
            assert!(flow.has(&format!("review-carried 2 {HEAD} {NEXT}")));
            assert_eq!(flow.count("council-requested "), 1);
        }
    }

    fn carry_reads(flow: &Flow) -> Vec<(Op, String)> {
        let mut calls = flow.rig.fake.calls();
        calls.retain(|(op, _)| matches!(op, Op::CommitShape | Op::CompareCommits | Op::TreeLinks));
        calls
    }

    #[test]
    fn has_each_of_its_comparisons_read_once() {
        let mut flow = Files::of_a_resolution().pushed();
        let before = carry_reads(&flow).len();
        flow.gate_passes();
        settles(&mut flow);
        assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
        let mut read = carry_reads(&flow).split_off(before);
        read.retain(|(op, _)| *op == Op::CompareCommits);
        let mut once = read.clone();
        once.sort_by(|(_, one), (_, other)| one.cmp(other));
        once.dedup();
        assert_eq!(once.len(), 4, "{read:?}");
        assert_eq!(read.len(), once.len(), "{read:?}");
    }

    fn refused_with_no_machine_for_its_council() -> Flow {
        let mut flow = Files::of_a_resolution().pushed();
        flow.rig.fake.put_links(REPO, NEXT, Some(&["src/both.rs"]));
        flow.gate_passes();
        flow.gate_is(SessionState::Finished);
        stops_hearing(&mut flow);
        waits(&flow);
        flow
    }

    fn stops_hearing(flow: &mut Flow) {
        flow.rig.view = built_at(
            &flow.run,
            SessionState::Idle,
            Some((flow.k, SessionState::Finished)),
            None,
            flow.turn,
        )
        .held(
            machine(),
            MachineHeld {
                unheard: vec![project_id()],
                ..gate_machine()
            },
        )
        .build();
    }

    fn waits(flow: &Flow) {
        let step = flow.go();
        assert!(
            matches!(step, GateStep::Waiting { .. }),
            "{step:?} {:#?}",
            flow.steps()
        );
    }

    #[test]
    fn is_judged_once_while_its_review_waits_for_a_machine() {
        let mut flow = refused_with_no_machine_for_its_council();
        let judged = carry_reads(&flow);
        assert!(judged.iter().any(|(op, _)| *op == Op::TreeLinks));
        for _ in 0..3 {
            waits(&flow);
        }
        assert_eq!(carry_reads(&flow), judged);
        flow.gate_is(SessionState::Finished);
        is_asked_for_review(&mut flow);
        assert_eq!(carry_reads(&flow), judged);
    }

    #[test]
    fn is_remembered_for_its_own_attempt_and_head_alone() {
        let flow = reviewed_by(Review::Council);
        let mut reads = RunReads::default();
        reads.keep_carry_refused(&flow.run, 2, NEXT);
        assert!(reads.carry_refused(&flow.run, 2, NEXT));
        assert!(!reads.carry_refused(&flow.run, 3, NEXT));
        assert!(!reads.carry_refused(&flow.run, 2, THIRD));
    }

    #[test]
    fn does_not_stop_a_later_head_from_being_judged() {
        let mut flow = refused_with_no_machine_for_its_council();
        conflicts_again(&mut flow);
        merged(&flow, THIRD, HEAD, LATER);
        flow.pushes(THIRD);
        the_base_moved_to(&flow, LATER);
        flow.gate_passes();
        assert_eq!(
            settles(&mut flow),
            GateStep::Passed { pr: 12 },
            "{:#?}",
            flow.steps()
        );
        assert!(flow.has(&format!("review-carried 3 {HEAD} {THIRD}")));
    }
}
