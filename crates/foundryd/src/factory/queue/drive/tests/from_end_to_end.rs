use super::*;
use crate::factory::github::read::{Feedback, FeedbackKind};
use crate::factory::placing::{Reserved, Slots};
use crate::factory::runs::feedback::{self, FeedbackStep};

const LIB: &str = "7372632f6c69622e7273";
const REVIEW_RULES: &str = "2e7265766965772e6d64";
const RULING: &str = r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#;
const ASKS_A_PERSON: &str =
    r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#;

const DECISION: &str = "<!-- foundry-decision 8-1 -->\nWhich one should it be?";
const EDITS: [(&str, &str); 3] = [
    ("2026-10-04T10:20:00Z", "tom"),
    ("2026-10-04T10:21:00Z", "tom"),
    ("2026-10-04T10:22:00Z", "tom"),
];

fn comment(kind: FeedbackKind, id: &str, created_at: &str, body: &str) -> Feedback {
    Feedback {
        id: id.into(),
        author: "tom".into(),
        kind,
        created_at: created_at.into(),
        body: body.into(),
        inline: vec![],
        inline_unread: 0,
    }
}

fn an_instructor_has_written_everywhere(queue: &Queue, pr: u64) {
    let fake = &queue.rig.fake;
    let issue = issue_of(pr);
    fake.set_history(REPO, issue, approval_history(LABELED_AT, "tom", &EDITS));
    fake.add_comment(REPO, issue, Some("tom"), "Use the short name.");
    fake.add_comment(REPO, issue, Some("tom"), DECISION);
    fake.add_comment(REPO, pr, Some("tom"), "Looks close.");
    let early = "2026-10-04T10:23:00Z";
    fake.set_feedback(
        REPO,
        pr,
        vec![
            comment(
                FeedbackKind::PrComment,
                "pr-comment:1",
                early,
                "Looks close.",
            ),
            comment(
                FeedbackKind::IssueComment,
                "issue-comment:2",
                early,
                DECISION,
            ),
        ],
    );
}

fn never_waits_for_a_person(queue: &Queue, pulls: &[u64]) {
    let mut said = BTreeSet::new();
    for _ in 0..4 * pulls.len() + 1 {
        let board = queue.pass();
        for pull in pulls {
            if let Some(landed) = queue.landed_as(*pull) {
                if said.insert(landed.clone()) {
                    queue.main_says(&landed, "success");
                }
                continue;
            }
            let card = queue.card(&board, *pull);
            assert_ne!(card.state, RunQueueState::Person, "#{pull}: {card:?}");
            if queue
                .built(*pull)
                .is_some_and(|(_, commit, ..)| said.insert(commit))
            {
                queue.candidate_says(*pull, "success");
            }
        }
    }
}

fn merged(queue: &Queue, pulls: &[u64]) -> Vec<u64> {
    let landed = pulls
        .iter()
        .filter(|pull| queue.landed_as(**pull).is_some());
    landed.copied().collect()
}

fn green_until_nothing_moves(queue: &Queue, pulls: &[u64]) -> Board {
    let mut said = BTreeSet::new();
    for _ in 0..4 * pulls.len() {
        queue.pass();
        for pull in pulls {
            if let Some(landed) = queue.landed_as(*pull) {
                if said.insert(landed.clone()) {
                    queue.main_says(&landed, "success");
                }
            } else if queue
                .built(*pull)
                .is_some_and(|(_, commit, ..)| said.insert(commit))
            {
                queue.candidate_says(*pull, "success");
            }
        }
    }
    queue.pass()
}

#[test]
fn criterion_2_of_two_that_break_together_the_first_merges_and_the_second_goes_back() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "failure");
    queue.pass();
    let landed = queue.landed_as(12).unwrap();
    queue.main_says(&landed, "success");
    queue.passes(2);
    queue.candidate_says(13, "failure");
    let board = queue.passes(3);
    let back = queue.steps(13);
    let back = back
        .iter()
        .find(|step| step.starts_with("queue-sent-back "));
    assert!(back.is_some_and(|step| step.contains("lint")), "{back:?}");
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Out);
    assert_eq!(merged(&queue, &[12, 13]), [12]);
    assert_eq!(board.line, None);
}

#[test]
fn criterion_4_under_auto_each_that_passed_its_gate_and_review_merges_unpressed() {
    let pulls = [12, 13, 14, 15, 16];
    let queue = Queue::with(&pulls);
    let step = |pr: u64, text: &str| queue.rig.step(&run_of(pr, 1), text);
    let touches = COUNCIL.replace(LIB, REVIEW_RULES);
    step(12, &format!("council-ended 2 {touches}"));
    step(13, ASKS_A_PERSON);
    an_instructor_has_written_everywhere(&queue, 14);
    step(15, RULING);
    step(16, &format!("council-ended 2 {touches}"));
    step(16, ASKS_A_PERSON);
    step(16, RULING);
    an_instructor_has_written_everywhere(&queue, 16);
    never_waits_for_a_person(&queue, &pulls);
    assert_eq!(merged(&queue, &pulls), pulls);
}

#[test]
fn a_pull_request_with_old_comments_edits_and_a_decision_joins_by_itself_and_merges() {
    let queue = Queue::new();
    queue.opened(12);
    an_instructor_has_written_everywhere(&queue, 12);
    queue.passed(12, 1);
    never_waits_for_a_person(&queue, &[12]);
    let joined = format!("queue-joined {} itself", queue.head(12));
    assert!(queue.steps(12).contains(&joined), "{:?}", queue.steps(12));
    assert_eq!(merged(&queue, &[12]), [12]);
}

#[test]
fn an_instructors_comment_starts_a_round_and_the_old_head_is_not_merged() {
    for runs_free in [0, 1] {
        let queue = Queue::with(&[12]);
        queue.passes(2);
        queue.candidate_says(12, "success");
        queue.later(10 * MINUTE);
        let wrote = comment(
            FeedbackKind::PrComment,
            "pr-comment:9",
            "2030-03-17T17:55:00Z",
            "Please rename it.",
        );
        queue.rig.fake.set_feedback(REPO, 12, vec![wrote]);
        let round = feedback::advance(
            &queue.rig.ctx(),
            &run_of(12, 1),
            &queue.shared,
            &mut Slots {
                runs_free,
                gates_free: 2,
            },
            &mut Reserved::default(),
        )
        .unwrap();
        if runs_free == 0 {
            assert!(matches!(round, FeedbackStep::Waiting { .. }), "{round:?}");
        } else {
            assert!(!matches!(round, FeedbackStep::None), "{round:?}");
        }
        assert_eq!(queue.calls(Op::PrFeedback).len(), 1);
        for _ in 0..3 {
            let board = queue.pass();
            assert_eq!(queue.card(&board, 12).state, RunQueueState::Out);
        }
        assert_eq!(queue.landed_as(12), None);
        assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());
        let words = queue.words(12);
        assert!(words.contains(&"queue-left".to_owned()), "{words:?}");
    }
}

#[test]
fn a_comment_that_was_read_still_stops_the_merge_after_a_later_read_fails() {
    let queue = Queue::with(&[12]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    let read_feedback = |runs_free| {
        queue.later(10 * MINUTE);
        queue
            .rig
            .clock
            .advance(std::time::Duration::from_millis(10 * MINUTE));
        let mut slots = Slots {
            runs_free,
            gates_free: 2,
        };
        feedback::advance(
            &queue.rig.ctx(),
            &run_of(12, 1),
            &queue.shared,
            &mut slots,
            &mut Reserved::default(),
        )
    };
    let wrote = comment(
        FeedbackKind::PrComment,
        "pr-comment:9",
        "2030-03-17T17:55:00Z",
        "Please rename it.",
    );
    queue.rig.fake.set_feedback(REPO, 12, vec![wrote]);
    let round = read_feedback(0).unwrap();
    assert!(matches!(round, FeedbackStep::Waiting { .. }), "{round:?}");
    queue.rig.fake.fail(Op::PrFeedback, 1);
    assert!(read_feedback(1).is_err());
    for _ in 0..3 {
        let board = queue.pass();
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Out);
    }
    assert_eq!(queue.landed_as(12), None);
    assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());

    queue.rig.fake.set_feedback(REPO, 12, vec![]);
    assert_eq!(read_feedback(1).unwrap(), FeedbackStep::None);
    green_until_nothing_moves(&queue, &[12]);
    assert_eq!(merged(&queue, &[12]), [12]);
}

#[test]
fn criterion_5_under_press_one_press_on_the_head_merges_it_whatever_is_written_later() {
    let mut queue = Queue::with(&[12, 13]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    for pr in [12, 13] {
        an_instructor_has_written_everywhere(&queue, pr);
        queue.rig.step(&run_of(pr, 1), ASKS_A_PERSON);
        queue.rig.step(&run_of(pr, 1), RULING);
    }
    let board = green_until_nothing_moves(&queue, &[12, 13]);
    assert_eq!(merged(&queue, &[12, 13]), Vec::<u64>::new());
    assert_eq!(queue.calls(Op::CreateQueueRef), Vec::<String>::new());
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    let texts: Vec<_> = card.holds.iter().map(|hold| hold.text.as_str()).collect();
    assert_eq!(texts, ["Ready. Add it to the queue to merge it."]);
    assert_eq!(keys(&card), ["press"]);

    queue.press(12, &["press"]);
    queue.pass();
    queue.candidate_says(12, "success");
    let later = [
        EDITS[0],
        EDITS[1],
        EDITS[2],
        ("2030-03-17T17:55:00Z", "tom"),
    ];
    let history = approval_history(LABELED_AT, "tom", &later);
    queue.rig.fake.set_history(REPO, issue_of(12), history);
    green_until_nothing_moves(&queue, &[12, 13]);
    assert_eq!(merged(&queue, &[12, 13]), [12]);
}

#[test]
fn criterion_7_the_one_that_fixes_a_red_branch_merges_from_fourth_in_line() {
    let pulls = [12, 13, 14, 15];
    let queue = Queue::with(&pulls);
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "failure");
    let mut tried = BTreeSet::new();
    for _ in 0..12 {
        queue.pass();
        for pull in pulls {
            let Some((_, commit, _, on)) = queue.built(pull) else {
                continue;
            };
            if queue.landed_as(15).is_none() && tried.insert(commit) {
                assert_eq!(on, MOVED, "#{pull} is built alone");
                let conclusion = if pull == 15 { "success" } else { "failure" };
                queue.candidate_says(pull, conclusion);
            }
        }
    }
    let fixed = queue.landed_as(15).unwrap_or_else(|| {
        panic!("{:?}", pulls.map(|pull| queue.steps(pull)));
    });
    for pull in [12, 13, 14] {
        let words = queue.words(pull);
        assert!(!words.contains(&"queue-sent-back".to_owned()), "{words:?}");
    }
    queue.main_says(&fixed, "success");
    let board = green_until_nothing_moves(&queue, &pulls);
    assert_eq!(merged(&queue, &pulls), pulls);
    assert_eq!(board.line, None);
}

#[test]
fn criterion_8_pull_requests_merge_in_the_order_the_release_manager_gives() {
    let pulls = [12, 13, 14, 15, 16];
    let queue = Queue::with(&pulls);
    queue.pass();
    queue.manager.orders(&[16, 14, 15, 13]);
    let mut landed: Vec<u64> = Vec::new();
    let mut said = BTreeSet::new();
    for _ in 0..24 {
        queue.pass();
        for pull in pulls {
            if let Some(sha) = queue.landed_as(pull) {
                if !landed.contains(&pull) {
                    landed.push(pull);
                    queue.main_says(&sha, "success");
                }
            } else if queue
                .built(pull)
                .is_some_and(|(_, commit, ..)| said.insert(commit))
            {
                queue.candidate_says(pull, "success");
            }
        }
    }
    assert_eq!(landed, [12, 16, 14, 15, 13]);
}

#[test]
fn criterion_18_a_ruling_in_an_earlier_run_does_not_hold_the_next_one() {
    let queue = Queue::with(&[12]);
    queue.rig.step(&run_of(12, 1), RULING);
    queue.next_run(12);
    never_waits_for_a_person(&queue, &[12]);
    assert_eq!(merged(&queue, &[12]), [12]);
}
