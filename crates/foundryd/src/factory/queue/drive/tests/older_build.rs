use super::direct::{github_says, landed, that_wait};
use super::*;
use crate::factory::github::read::Mergeable;
use foundry_proto::factory::{FactoryBody, QueueRecord, QueueStop, QueueStopWhy};

const TREE: &str = "dddddddddddddddddddddddddddddddddddddddd";

fn left_at() -> Vec<(&'static str, Vec<String>)> {
    let head = head(12);
    let window = format!("queue-window {head} 1 1 {TIP} 0");
    let building = format!("queue-building {head} 1");
    let built = format!("queue-built {head} 1 {MOVED} {TREE} {TIP}");
    let made = |last: String| vec![window.clone(), building.clone(), built.clone(), last];
    vec![
        ("in the window", vec![window.clone()]),
        ("being built", vec![window.clone(), building.clone()]),
        (
            "built",
            vec![window.clone(), building.clone(), built.clone()],
        ),
        ("passed", made(format!("queue-result {head} 1 passed"))),
        ("failed", made(format!("queue-result {head} 1 failed lint"))),
        (
            "with no result",
            made(format!(
                "queue-result {head} 1 no-result no checks after 60 minutes"
            )),
        ),
        (
            "with nothing built",
            vec![
                window.clone(),
                building.clone(),
                format!("queue-unbuilt {head} 1 conflict"),
            ],
        ),
        (
            "stepped out after a failure",
            made(format!(r#"queue-stepped-out {head} 1 failed ["lint"]"#)),
        ),
        (
            "stepped out beside another",
            made(format!("queue-stepped-out {head} 1 beside 13")),
        ),
        (
            "stepped out on a red tip",
            made(format!(r#"queue-stepped-out {head} 1 tip-red ["lint"]"#)),
        ),
        (
            "stepped out unanswered",
            made(format!("queue-stepped-out {head} 1 unanswered")),
        ),
        (
            "refused",
            made(format!(
                "queue-refused {head} 1 {TIP} Base branch was modified."
            )),
        ),
        (
            "held after two rounds",
            made(format!(
                "queue-held {head} 1 sent-back-twice It was sent back twice."
            )),
        ),
        (
            "held with nothing to merge",
            made(format!(
                "queue-held {head} 1 nothing-to-merge It adds nothing."
            )),
        ),
        (
            "held for a refused build",
            made(format!("queue-held {head} 1 build-refused No writes.")),
        ),
        (
            "held for no landing",
            made(format!("queue-held {head} 1 no-landing It could not land.")),
        ),
        (
            "held for another tree",
            made(format!(
                "queue-held {head} 1 other-tree It would land as other content."
            )),
        ),
    ]
}

fn left(steps: &[String]) -> Queue {
    let queue = that_wait(&[12, 13]);
    queue.step(12, &format!("queue-joined {} itself", head(12)));
    for step in steps {
        queue.step(12, step);
    }
    queue.has_branch("foundry-queue/12-1", MOVED);
    queue.has_branch("foundry-queue-build/12-1", MOVED);
    queue
}

#[test]
fn a_pull_request_an_older_build_left_anywhere_merges_by_the_new_rule() {
    for (what, steps) in left_at() {
        let queue = left(&steps);
        github_says(&queue, 12, Mergeable::Mergeable);
        queue.pass();
        assert_eq!(landed(&queue), [12], "{what}: {:?}", queue.steps(12));
        for op in [Op::CreateQueueRef, Op::MergeIntoQueueRef, Op::CommitTree] {
            assert_eq!(queue.calls(op), Vec::<String>::new(), "{what}");
        }
    }
}

#[test]
fn its_branches_are_deleted_wherever_the_ledger_names_one() {
    for (what, steps) in left_at().into_iter().skip(1) {
        let queue = left(&steps);
        queue.passes(2);
        assert_eq!(queue.refs(), Vec::<String>::new(), "{what}");
    }
}

#[test]
fn a_card_of_this_build_never_says_testing() {
    for (what, steps) in left_at() {
        let queue = left(&steps);
        for _ in 0..2 {
            let board = queue.pass();
            for (pr, place) in [(12, 1), (13, 2)] {
                let card = queue.card(&board, pr);
                assert_eq!(card.state, RunQueueState::Waiting, "{what}: {pr}");
                assert_eq!(card.place, Some(place), "{what}: {pr}");
            }
        }
    }
}

#[test]
fn a_stop_an_older_build_recorded_stops_nobody() {
    let stops = [
        QueueStopWhy::Check {
            check: "lint".into(),
            candidates: vec!["foundry-queue/12-1".into(), "foundry-queue/13-1".into()],
        },
        QueueStopWhy::TipCheck {
            check: "lint".into(),
            candidates: vec!["foundry-queue/12-1".into()],
        },
        QueueStopWhy::OtherContent {
            pull: 12,
            commit: MOVED.into(),
        },
    ];
    for why in stops {
        for try_again in [false, true] {
            let queue = Queue::with(&[12, 13]);
            let mut record = QueueRecord::new(project_id(), queue.generation);
            record.try_again = try_again;
            record.stops = vec![QueueStop {
                why: why.clone(),
                tip: TIP.into(),
                tried_again: false,
            }];
            queue
                .rig
                .ledger
                .lock()
                .write_own_factory(me(), FactoryBody::Queue(record))
                .unwrap();
            queue.pass();
            assert_eq!(landed(&queue), [12, 13], "{why:?}");
        }
    }
}

#[test]
fn a_try_again_press_is_dropped_by_the_next_pass_and_left_to_no_later_build() {
    let queue = Queue::with(&[12, 13]);
    let records = || queue.rig.ledger.queue_records();
    let mut pressed = QueueRecord::new(project_id(), queue.generation - 1);
    pressed.try_again = true;
    queue
        .rig
        .ledger
        .lock()
        .write_own_factory(me(), FactoryBody::Queue(pressed))
        .unwrap();
    queue.pass();
    assert!(!records().read(project_id()).unwrap().unwrap().try_again);
    assert_eq!(landed(&queue), [12, 13]);
    records().ask_try_again(project_id()).unwrap();
    queue.pass();
    assert!(!records().read(project_id()).unwrap().unwrap().try_again);
}
