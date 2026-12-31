use super::direct::{joins_and_waits, that_wait};
use super::*;
use crate::test_log::Logged;

#[test]
fn a_ready_pull_request_joins_with_a_step_and_its_card_says_its_place() {
    let queue = that_wait(&[12]);
    let board = queue.pass();
    let card = queue.card(&board, 12);
    assert_eq!(
        queue.steps(12).first(),
        Some(&format!("queue-joined {} itself", head(12))),
        "{board:?}"
    );
    assert_eq!(card.state, RunQueueState::Waiting);
    assert_eq!(card.head, head(12));
    assert_eq!(card.place, Some(1));
    assert_eq!(board.line, None);
}

#[test]
fn one_that_stays_ready_joins_once() {
    let queue = that_wait(&[12]);
    queue.passes(4);
    let joined = queue.steps(12);
    let joined = joined
        .iter()
        .filter(|step| step.starts_with("queue-joined"));
    assert_eq!(joined.count(), 1);
}

#[test]
fn one_whose_check_is_not_done_is_out_with_no_step() {
    let queue = that_wait(&[12]);
    queue.head_says(12, CheckState::Pending);
    let board = queue.pass();
    assert!(queue.steps(12).is_empty());
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Out);
    assert_eq!(
        card.why.as_deref(),
        Some("the required check lint has not finished")
    );
}

#[test]
fn one_that_no_longer_may_be_in_leaves_with_a_step_that_says_why_and_joins_again_when_it_may() {
    let queue = that_wait(&[12]);
    queue.pass();
    queue.head_says(12, CheckState::Pending);
    let board = queue.pass();
    assert!(
        queue.steps(12).contains(&format!(
            "queue-left {} the required check lint has not finished",
            head(12)
        )),
        "{:?}",
        queue.steps(12)
    );
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Out);
    queue.head_says(12, CheckState::Passed);
    let board = queue.pass();
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
}

#[test]
fn a_new_head_leaves_at_once() {
    let queue = that_wait(&[12]);
    queue.pass();
    let mut pull = queue.rig.fake.pull_request(REPO, 12).unwrap().unwrap();
    pull.head_sha = head(99);
    queue.rig.fake.set_pull(REPO, pull);
    let board = queue.pass();
    assert!(queue.words(12).contains(&"queue-left".to_owned()));
    assert_eq!(
        queue.card(&board, 12).why.as_deref(),
        Some("the head is not the one the gate passed")
    );
}

#[test]
fn one_labelled_queue_out_is_not_in_the_queue() {
    let queue = that_wait(&[12, 13]);
    queue.pass();
    for pr in [12, 13] {
        queue
            .rig
            .fake
            .set_pull_label(REPO, pr, OUT_LABEL, pr == 12)
            .unwrap();
    }
    let board = queue.pass();
    assert!(
        queue.steps(12).contains(&format!(
            "queue-left {} it was taken out of the queue",
            head(12)
        )),
        "{:?}",
        queue.steps(12)
    );
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), [TAKEN_OUT]);
    assert_eq!(queue.card(&board, 13).place, Some(1));
}

#[test]
fn one_never_joined_and_labelled_queue_out_writes_nothing() {
    let queue = that_wait(&[12]);
    queue
        .rig
        .fake
        .set_pull_label(REPO, 12, OUT_LABEL, true)
        .unwrap();
    queue.passes(2);
    assert!(queue.steps(12).is_empty());
}

#[test]
fn under_press_it_waits_for_a_person_and_a_press_lets_it_join() {
    let mut queue = that_wait(&[12]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    let board = queue.pass();
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["press"]);
    assert!(queue.steps(12).is_empty());
    queue.press(12, &["press"]);
    let board = queue.pass();
    assert_eq!(
        queue.steps(12)[0],
        format!("queue-joined {} press", head(12))
    );
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
}

#[test]
fn one_that_joined_by_itself_waits_for_a_press_when_the_setting_becomes_press() {
    let mut queue = that_wait(&[12]);
    queue.pass();
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    let board = queue.pass();
    assert!(queue.words(12).contains(&"queue-left".to_owned()));
    assert_eq!(keys(&queue.card(&board, 12)), ["press"]);
}

#[test]
fn a_run_whose_state_moved_on_leaves() {
    let queue = that_wait(&[12]);
    queue.pass();
    queue
        .rig
        .moved(&run_of(12, 1), State::PrOpen, State::Building);
    queue.pass();
    assert!(
        queue.words(12).contains(&"queue-left".to_owned()),
        "{:?}",
        queue.steps(12)
    );
}

#[test]
fn a_fault_is_logged_once_until_a_pass_without_it() {
    let queue = that_wait(&[12]);
    queue.pass();
    let logged = Logged::default();
    let _capture = logged.capture();
    let said = || {
        logged
            .text()
            .matches("the merge queue waits for a later pass")
            .count()
    };
    let fails = || {
        queue.rig.fake.fail(Op::HasPullLabel, 1);
        queue.try_pass().unwrap();
        assert_eq!(queue.faults().len(), 1, "{:?}", queue.faults());
    };
    fails();
    fails();
    assert_eq!(said(), 1, "{}", logged.text());
    queue.pass();
    fails();
    assert_eq!(said(), 2, "{}", logged.text());
}

#[test]
fn a_fault_is_kept_and_logged_with_its_secrets_hidden() {
    let mut queue = that_wait(&[12]);
    queue.pass();
    queue.rig.tracker = Hiding::new(
        queue.rig.fake.clone(),
        Arc::new(|text: &str| text.replace("injected failure", "[hidden]")),
    )
    .with_council_poster(queue.rig.fake.council_posting());
    let logged = Logged::default();
    let _capture = logged.capture();
    queue.rig.fake.fail(Op::HasPullLabel, 1);
    queue.try_pass().unwrap();
    let kept = queue.faults().into_values().collect::<Vec<_>>().join("\n");
    for text in [kept, logged.text()] {
        assert!(text.contains("[hidden]"), "{text}");
        assert!(!text.contains("injected failure"), "{text}");
    }
}

#[test]
fn a_read_that_fails_keeps_the_place_of_one_in_the_queue_and_lets_no_other_join() {
    let queue = that_wait(&[12]);
    queue.pass();
    joins_and_waits(&queue, 13);
    queue.rig.fake.fail(Op::HasPullLabel, 2);
    let board = queue.try_pass().unwrap();
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
    assert!(queue.steps(13).is_empty());
    assert_eq!(queue.faults().len(), 2, "{:?}", queue.faults());
    let board = queue.pass();
    assert_eq!(queue.card(&board, 13).place, Some(2));
}

#[test]
fn a_tip_that_cannot_be_read_changes_nothing_and_the_next_pass_goes_on() {
    let queue = that_wait(&[12]);
    queue.pass();
    let before = queue.steps(12);
    queue.rig.fake.fail(Op::BranchTip, 9);
    queue.try_pass().unwrap();
    assert_eq!(queue.steps(12), before);
}
