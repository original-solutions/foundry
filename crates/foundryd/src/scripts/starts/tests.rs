use serde_json::json;

use super::*;

fn started(at: u64) -> Start {
    Start {
        version: "1".into(),
        digest: "d".into(),
        run: RunId::new("you/shop", 7, 1).unwrap(),
        event: "build.pull_request".into(),
        event_id: format!("event-{at}"),
        at: EpochMs(at),
        ended: None,
    }
}

fn over(at: u64, outcome: Outcome) -> Start {
    Start {
        ended: Some(Ended {
            at: EpochMs(at),
            outcome,
            log: String::new(),
        }),
        ..started(at)
    }
}

fn failed(at: u64) -> Start {
    over(at, Outcome::Failed(format!("it exited with {at}")))
}

fn good(at: u64) -> Start {
    over(at, Outcome::Answered(json!({})))
}

#[test]
fn the_last_twenty_starts_of_each_script_are_kept_newest_first() {
    let home = tempfile::tempdir().unwrap();
    for at in 1..=23 {
        begin(home.path(), "previews", &started(at)).unwrap();
    }
    begin(home.path(), "tally", &started(1)).unwrap();
    let kept: Vec<u64> = last(home.path(), "previews")
        .unwrap()
        .iter()
        .map(|start| start.at.0)
        .collect();
    assert_eq!(kept, (4..=23).rev().collect::<Vec<_>>());
    assert_eq!(last(home.path(), "tally").unwrap().len(), 1);
    assert_eq!(last(home.path(), "unknown").unwrap(), Vec::new());
}

#[test]
fn a_start_is_kept_with_how_it_ended_and_one_that_was_cut_off_is_a_failure() {
    let home = tempfile::tempdir().unwrap();
    let ended = Ended {
        at: EpochMs(5),
        outcome: Outcome::Answered(json!({ "message": "Built" })),
        log: "one line\n".into(),
    };
    let first = begin(home.path(), "previews", &started(1)).unwrap();
    end(&first, &started(1), ended.clone()).unwrap();
    begin(home.path(), "previews", &started(2)).unwrap();
    cut_off(home.path(), EpochMs(9)).unwrap();
    let kept = last(home.path(), "previews").unwrap();
    assert_eq!(kept[1].ended, Some(ended));
    let cut = kept[0].ended.as_ref().unwrap();
    assert_eq!(cut.at, EpochMs(9));
    assert_eq!(cut.outcome, Outcome::Failed(CUT_OFF.into()));
}

#[test]
fn three_failures_in_a_row_are_failing_and_a_good_answer_ends_it() {
    let none = EpochMs(0);
    assert_eq!(failing(&[failed(2), failed(1)], none), None);
    assert_eq!(
        failing(&[failed(3), failed(2), failed(1)], none),
        Some(("it exited with 3", EpochMs(3)))
    );
    assert_eq!(
        failing(
            &[failed(5), failed(4), failed(3), failed(2), failed(1)],
            none
        ),
        Some(("it exited with 5", EpochMs(3))),
        "a later failure is the same item"
    );
    assert_eq!(
        failing(&[good(4), failed(3), failed(2), failed(1)], none),
        None
    );
    assert_eq!(
        failing(&[failed(4), good(3), failed(2), failed(1)], none),
        None
    );
}

#[test]
fn a_start_that_was_stopped_or_runs_is_passed_over_and_an_earlier_listing_is_not_counted() {
    let stopped = over(3, Outcome::Stopped);
    let starts = [started(5), failed(4), stopped, failed(2), failed(1)];
    assert_eq!(
        failing(&starts, EpochMs(0)),
        Some(("it exited with 4", EpochMs(4)))
    );
    assert_eq!(failing(&starts, EpochMs(2)), None);
}
