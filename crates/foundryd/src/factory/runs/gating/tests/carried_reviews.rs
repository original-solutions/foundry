use super::council::{BOT, Flow, NEXT, begin, checks, configure, one_small_change, passed};
use super::review_sessions::review_session::result;
use super::*;
use crate::factory::config::Review;
use crate::factory::github::read::{CheckState, Comparison, Feedback, FeedbackKind};
use crate::factory::placing::Reserved;
use crate::factory::runs::feedback::{self, FeedbackStep};
use crate::factory::runs::gating::{gate_pass, reviewed_files};
use crate::factory::worker::{FileRead, ReviewRead, ReviewState};

const THIRD: &str = "0000000000000000000000000000000000000003";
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

fn sent_to_resolve(flow: &Flow) {
    flow.rig.step(&flow.run, "resolve-conflicts-asked");
    decided(flow);
}

fn compared(flow: &Flow, base: &str, head: &str, holds_base: bool) {
    flow.rig.fake.put_comparison(
        REPO,
        base,
        head,
        Comparison {
            files: vec![],
            complete: true,
            holds_base,
        },
    );
}

fn resolved_to(flow: &mut Flow, head: &str) {
    compared(flow, &flow.head, head, true);
    compared(flow, BASE_TIP, head, true);
    flow.pushes(head);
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
        compared(&flow, HEAD, THIRD, true);
        compared(&flow, NEXT, THIRD, true);
        compared(&flow, BASE_TIP, THIRD, true);
        flow.pushes(THIRD);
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
        let words = [
            Reached::Step("body-edit-forwarded 2126-10-04T11:00:00Z"),
            Reached::Comment("31"),
            Reached::Step("send-intent forward-comment 31 1"),
        ];
        for reached in words {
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

    #[test]
    fn and_words_that_come_after_the_review_was_carried_take_it_back() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        resolved_to(&mut flow, NEXT);
        checks(&flow.rig.fake, NEXT, CheckState::Pending);
        flow.gate_passes();
        let step = settles(&mut flow);
        assert!(!matches!(step, GateStep::Passed { .. }), "{step:?}");
        assert!(flow.has("review-carried 2 "), "{:#?}", flow.steps());
        flow.rig.write(
            &flow.run,
            Event::CommentForwarded {
                comment_id: "31".into(),
            },
        );
        let before = flow.count("council-requested ");
        flow.until("council-requested ", before);
        assert_eq!(flow.count("review-carried "), 1);
    }

    enum Reached {
        Step(&'static str),
        Comment(&'static str),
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
            }
        }
    }
}

mod a_head_that_does_not_hold_both {
    use super::*;

    #[test]
    fn the_reviewed_head_and_the_merged_base_is_reviewed() {
        for (reviewed, base) in [(false, true), (true, false), (false, false)] {
            let mut flow = reviewed_by(Review::Council);
            sent_to_resolve(&flow);
            compared(&flow, HEAD, NEXT, reviewed);
            compared(&flow, BASE_TIP, NEXT, base);
            flow.pushes(NEXT);
            is_reviewed_again(&mut flow);
        }
    }

    #[test]
    fn because_github_no_longer_knows_a_commit_is_reviewed() {
        let mut flow = reviewed_by(Review::Council);
        sent_to_resolve(&flow);
        compared(&flow, HEAD, NEXT, true);
        flow.pushes(NEXT);
        is_reviewed_again(&mut flow);
    }
}
