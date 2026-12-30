use super::direct::{github_says, that_wait};
use super::*;
use crate::factory::github::read::Mergeable;
use crate::factory::github::{Word, WordsRead};

const LIB: &str = "7372632f6c69622e7273";
const REVIEW_RULES: &str = "2e7265766965772e6d64";
const RULING: &str = r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#;
const ASKS_A_PERSON: &str =
    r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#;

fn somebody_writes(queue: &Queue, pr: u64, key: &str, text: &str) {
    let words = WordsRead {
        words: vec![Word {
            key: key.into(),
            text: text.into(),
        }],
        ready_shown: true,
    };
    queue.rig.fake.put_instructor_words(REPO, pr, words);
}

fn merged(queue: &Queue, pulls: &[u64]) -> Vec<u64> {
    let landed = pulls
        .iter()
        .filter(|pull| queue.landed_as(**pull).is_some());
    landed.copied().collect()
}

fn until_nothing_moves(queue: &Queue) -> Board {
    queue.passes(4)
}

fn why(queue: &Queue, board: &Board, pr: u64) -> (RunQueueState, Vec<String>) {
    let card = queue.card(board, pr);
    let texts = card.holds.iter().map(|hold| hold.text.clone()).collect();
    (card.state, texts)
}

#[test]
fn criterion_4_under_auto_one_with_no_hold_merges_unpressed_and_each_hold_waits_and_says_why() {
    let pulls = [12, 13, 14, 15, 16, 17];
    let queue = Queue::with(&pulls);
    let step = |pr: u64, text: &str| queue.rig.step(&run_of(pr, 1), text);
    let touches = COUNCIL.replace(LIB, REVIEW_RULES);
    step(12, &format!("council-ended 2 {touches}"));
    step(13, ASKS_A_PERSON);
    somebody_writes(
        &queue,
        14,
        "comment:9@now",
        "tom commented on the pull request.",
    );
    step(15, RULING);
    let asked = "dir posted a decision for a person on issue #12.";
    somebody_writes(&queue, 16, "comment:10@now", asked);
    let board = until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &pulls), [17]);
    let holds = [
        (12, "It changes the protected file .review.md."),
        (
            13,
            "The criterion \"It works.\" needs a person: a person opens the page",
        ),
        (14, "tom commented on the pull request."),
        (15, "Ruling 1 of attempt 1 settled the finding F1."),
        (16, asked),
    ];
    for (pr, text) in holds {
        let said = (RunQueueState::Person, vec![text.to_owned()]);
        assert_eq!(why(&queue, &board, pr), said, "#{pr}");
        assert_eq!(queue.steps(pr), Vec::<String>::new(), "#{pr}");
    }
}

#[test]
fn criterion_5_under_press_nothing_merges_unpressed_and_words_it_did_not_name_stop_it() {
    let mut queue = Queue::with(&[12, 13]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    let board = until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &[12, 13]), Vec::<u64>::new());
    assert_eq!(keys(&queue.card(&board, 12)), ["press"]);

    queue.press(12, &["press"]);
    let wrote = "tom commented on the pull request.";
    somebody_writes(&queue, 12, "comment:9@now", wrote);
    let board = until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &[12, 13]), Vec::<u64>::new());
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert!(card.holds.iter().any(|hold| hold.text == wrote), "{card:?}");

    queue.press(12, &keys(&card));
    until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &[12, 13]), [12]);
}

#[test]
fn criterion_8_pull_requests_merge_in_the_order_the_release_manager_gives() {
    let pulls = [12, 13, 14, 15, 16];
    let queue = that_wait(&pulls);
    queue.pass();
    queue.manager.orders(&[16, 14, 15, 13, 12]);
    queue.pass();
    for pull in pulls {
        github_says(&queue, pull, Mergeable::Mergeable);
    }
    queue.pass();
    let sent = queue.calls(Op::SquashMerge);
    let sent: Vec<&str> = sent
        .iter()
        .filter_map(|line| line.split(' ').next())
        .collect();
    assert_eq!(sent, ["16", "14", "15", "13", "12"]);
}

#[test]
fn criterion_18_a_ruling_in_an_earlier_run_and_a_marked_decision_wait_for_a_press() {
    let queue = Queue::with(&[12, 13]);
    queue.rig.step(&run_of(12, 1), RULING);
    queue.next_run(12);
    let asked = "dir posted a decision for a person on the pull request.";
    somebody_writes(&queue, 13, "comment:10@now", asked);
    let board = until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &[12, 13]), Vec::<u64>::new());
    let ruled = "Ruling 1 of attempt 1 settled the finding F1.";
    for (pr, text) in [(12, ruled), (13, asked)] {
        let said = (RunQueueState::Person, vec![text.to_owned()]);
        assert_eq!(why(&queue, &board, pr), said, "#{pr}");
        queue.press(pr, &keys(&queue.card(&board, pr)));
    }
    until_nothing_moves(&queue);
    assert_eq!(merged(&queue, &[12, 13]), [12, 13]);
}
