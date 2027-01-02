use super::direct::landed;
use super::*;
use crate::factory::github::fake::FakeMerge;

fn resolved() -> String {
    "e".repeat(40)
}

fn conflicts(queue: &Queue, tip: &str, head: &str) {
    queue
        .rig
        .fake
        .put_merge(REPO, tip, head, FakeMerge::Conflict);
    let board = queue.passes(3);
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Out);
    let steps = queue.rig.steps(&queue.run(12));
    assert!(
        steps.contains(&format!("queue-sent-back {head} conflict")),
        "{steps:?}"
    );
    assert!(
        steps.contains(&"resolve-conflicts-asked".to_owned()),
        "{steps:?}"
    );
}

pub(super) fn resolved_in_a_round(queue: &Queue, review: &str) -> RunId {
    let (run, was, now) = (queue.run(12), queue.head(12), resolved());
    let branch = format!("fac/{}-1", issue_of(12));
    let step = |text: String| queue.rig.step(&run, &text);
    queue.heads.borrow_mut().insert(12, now.clone());
    queue.opened(12);
    step(format!("resolve-conflicts-from 1 {was} {TIP}"));
    queue.rig.write(
        &run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: branch.clone(),
            items: vec!["resolve-conflicts".into()],
            left: vec![],
            message: "Resolve the conflicts.".into(),
        },
    );
    queue.told(
        &run,
        "session_launched",
        json!({
            "base": "main", "branch": branch, "model": "opus", "model_instance": null,
            "model_options": null, "resumed_from": null,
            "thread_id": "00000000-0000-0000-0000-0000000005e6", "title": "Make it faster",
            "worktree": "00000000-0000-0000-0000-000000000a11",
        }),
    );
    queue.rig.moved(&run, State::PrOpen, State::Building);
    step(format!("ci-waiting 2 {now} 1 0 main"));
    step(format!(
        "gate-session-requested 2 3 {now} main 00000000-0000-0000-0000-000000000002 [\"It works.\"]"
    ));
    step("gate-created 3 00000000-0000-0000-0000-000000000b02".into());
    step("gate-session-started 3 00000000-0000-0000-0000-0000000006e2".into());
    step("gate-receipt-passed 3".into());
    if !review.is_empty() {
        step(review.to_owned());
    }
    queue.told(
        &run,
        "gate_command",
        json!({"attempt": 2, "command": "required check lint", "duration_ms": 0, "exit_code": 0}),
    );
    queue.told(&run, "gate_finished", json!({"attempt": 2, "total_ms": 0}));
    step(format!("gate-passed {now} 3"));
    step("gate-ready-marked 2".into());
    step("build-session-ended".into());
    queue.rig.moved(&run, State::Building, State::PrOpen);
    run
}

#[test]
fn a_conflict_that_was_resolved_joins_again_and_merges_with_no_review_and_no_press() {
    let queue = Queue::with(&[12]);
    conflicts(&queue, TIP, &head(12));
    let run = resolved_in_a_round(
        &queue,
        &format!("review-carried 2 {} {}", head(12), resolved()),
    );
    queue.pass();
    assert_eq!(landed(&queue), [12], "{:?}", queue.steps(12));
    let sent = queue.calls(Op::SquashMerge);
    assert!(sent.len() == 1 && sent[0].contains(&resolved()), "{sent:?}");
    let joined = format!("queue-joined {} itself", resolved());
    assert!(queue.steps(12).contains(&joined), "{:?}", queue.steps(12));
    for asked in ["review-session-requested ", "council-requested "] {
        assert!(
            !queue
                .rig
                .steps(&run)
                .iter()
                .any(|step| step.starts_with(asked) && step.contains(&resolved())),
            "{asked}"
        );
    }
}

#[test]
fn a_resolved_head_with_no_carried_review_does_not_join() {
    let queue = Queue::with(&[12]);
    conflicts(&queue, TIP, &head(12));
    resolved_in_a_round(&queue, "");
    queue.passes(3);
    let joined = format!("queue-joined {}", resolved());
    assert!(
        !queue.steps(12).iter().any(|step| step.starts_with(&joined)),
        "{:?}",
        queue.steps(12)
    );
    assert_eq!(landed(&queue), Vec::<u64>::new());
}
