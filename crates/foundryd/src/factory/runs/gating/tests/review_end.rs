use super::review_session::{Flow, result};
use super::*;
use crate::factory::worker::{ReviewRead, ReviewState};

fn unposted() -> ReviewRead {
    ReviewRead {
        posted: Some(false),
        ..ReviewRead::from(ReviewState::Done)
    }
}

fn reviewed(read: ReviewRead, text: &str) -> (Flow, GateStep) {
    let mut flow = Flow::ci();
    flow.started();
    flow.rig.worker.on_review_read(Ok(read));
    let step = flow.finishes(ReviewState::Done, Some(text.to_owned()));
    (flow, step)
}

fn has(flow: &Flow, prefix: &str) -> bool {
    flow.rig
        .steps(&flow.run)
        .iter()
        .any(|step| step.starts_with(prefix))
}

#[test]
fn a_round_with_a_verdict_is_saved_and_records_no_diff_facts() {
    for (text, ends) in [
        (result(0, "done", 1, (0, 0)), GateStep::Passed { pr: 12 }),
        (
            result(10, "open", 1, (1, 0)),
            GateStep::SentBack { attempt: 1 },
        ),
    ] {
        let (flow, step) = reviewed(ReviewRead::from(ReviewState::Done), &text);
        assert_eq!(step, ends);
        assert!(has(&flow, "review-saved 2 "));
        assert!(!has(&flow, "review-facts "));
    }
}

#[test]
fn a_round_whose_ledger_holds_diff_facts_from_an_older_build_ends_as_any_other() {
    let mut flow = Flow::ci();
    flow.started();
    let kept = format!(r#"review-facts 2 {HEAD} {{"diff_facts":"3a00"}}"#);
    flow.rig.step(&flow.run, &kept);
    flow.rig
        .worker
        .on_review_read(Ok(ReviewRead::from(ReviewState::Done)));
    let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
    assert_eq!(step, GateStep::Passed { pr: 12 });
    assert!(has(&flow, "review-saved 2 "));
    assert!(flow.rig.steps(&flow.run).contains(&kept));
}

#[test]
fn a_result_file_left_by_a_post_that_wrote_nothing_is_not_read_as_the_rounds_verdict() {
    for text in [
        result(10, "open", 1, (1, 0)),
        result(0, "done", 1, (0, 0)),
        "not a result file".to_owned(),
    ] {
        let (flow, step) = reviewed(unposted(), &text);
        assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
        let steps = flow.rig.steps(&flow.run);
        assert!(
            steps
                .iter()
                .any(|step| step.starts_with("review-could-not-run ")
                    && step.contains("the review was not posted: post wrote no result")),
            "{steps:?}"
        );
        for never in ["gate-ended 2 ", "review-saved "] {
            assert!(
                !steps.iter().any(|step| step.starts_with(never)),
                "{steps:?}"
            );
        }
    }
}

#[test]
fn a_session_that_wrote_outside_its_directory_still_sticks_when_post_wrote_nothing() {
    let mut flow = Flow::ci();
    flow.started();
    flow.show(SessionState::Finished);
    flow.rig.worker.on_review_read(Ok(unposted()));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(result(10, "open", 1, (1, 0))),
        status: vec!["src/lib.rs".into()],
        ..FileRead::default()
    }));
    assert!(matches!(flow.go(), GateStep::Stuck { .. }));
    assert!(
        flow.rig
            .steps(&flow.run)
            .iter()
            .all(|step| !step.starts_with("review-could-not-run "))
    );
}
