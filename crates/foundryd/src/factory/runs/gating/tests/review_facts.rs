use super::review_session::{Flow, result};
use super::*;
use crate::factory::council::{FileFact, diff_facts};
use crate::factory::ledger::steps::Step;
use crate::factory::worker::{ReviewRead, ReviewState};
use foundry_proto::hex::decode as unhex;

fn hex(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn change_of(path: &str) -> String {
    hex(format!(":100644 100644 1111111 2222222 M\0{path}\u{0}3\t1\t{path}\0").as_bytes())
}

fn changed(path: &str) -> FileFact {
    FileFact {
        old_path: path.into(),
        new_path: path.into(),
        old_mode: "100644".into(),
        new_mode: "100644".into(),
        status: 'M',
        additions: Some(3),
        deletions: Some(1),
    }
}

fn read_with(facts: Option<String>, failed: &str) -> ReviewRead {
    ReviewRead {
        diff_facts: facts,
        diff_facts_failed: failed.into(),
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

fn facts_steps(flow: &Flow) -> Vec<String> {
    flow.rig
        .steps(&flow.run)
        .into_iter()
        .filter(|step| step.starts_with("review-facts "))
        .collect()
}

fn files_of(flow: &Flow) -> Option<Vec<FileFact>> {
    let recorded = facts_steps(flow);
    let [step] = &recorded[..] else {
        panic!("{recorded:?}");
    };
    let Step::ReviewFacts { diff, .. } = Step::parse(step) else {
        panic!("{step}");
    };
    diff_facts(&unhex(&diff.diff_facts?).unwrap()).ok()
}

mod written {
    use super::*;

    #[test]
    fn a_pass_writes_its_facts_once_with_the_round_and_the_head_before_the_review_is_saved() {
        let facts = change_of("src/lib.rs");
        let (flow, step) = reviewed(
            read_with(Some(facts.clone()), ""),
            &result(0, "done", 1, (0, 0)),
        );
        assert_eq!(step, GateStep::Passed { pr: 12 });
        flow.go();
        assert_eq!(
            facts_steps(&flow),
            [format!(
                r#"review-facts 2 {HEAD} {{"diff_facts":"{facts}"}}"#
            )]
        );
        let steps = flow.rig.steps(&flow.run);
        let at = |prefix: &str| steps.iter().position(|step| step.starts_with(prefix));
        assert!(at("review-facts 2 ") < at("review-saved 2 "), "{steps:#?}");
        assert_eq!(files_of(&flow), Some(vec![changed("src/lib.rs")]));
    }

    #[test]
    fn the_saved_review_reads_the_same_with_facts_and_without() {
        let saved = |read: ReviewRead| {
            let (flow, _) = reviewed(read, &result(0, "done", 1, (0, 0)));
            flow.rig
                .steps(&flow.run)
                .into_iter()
                .filter(|step| step.starts_with("review-saved "))
                .collect::<Vec<_>>()
        };
        let without = saved(ReviewRead::from(ReviewState::Done));
        assert_eq!(without.len(), 1);
        assert_eq!(saved(read_with(Some(change_of("src/lib.rs")), "")), without);
    }

    #[test]
    fn a_round_with_no_facts_records_why_and_still_passes() {
        for (read, why) in [
            (
                read_with(None, "the copy is shallow"),
                "the copy is shallow",
            ),
            (
                read_with(Some("ab".repeat(40 * 1024)), ""),
                "the diff's facts were too large to keep",
            ),
            (
                read_with(Some("not hex".into()), ""),
                "the worker's diff facts are not lowercase hex",
            ),
            (
                ReviewRead::from(ReviewState::Done),
                "the worker sent no diff facts",
            ),
        ] {
            let (flow, step) = reviewed(read, &result(0, "done", 1, (0, 0)));
            assert_eq!(step, GateStep::Passed { pr: 12 }, "{why}");
            assert_eq!(
                facts_steps(&flow),
                [format!(
                    r#"review-facts 2 {HEAD} {{"diff_facts":null,"diff_facts_failed":"{why}"}}"#
                )]
            );
            assert_eq!(files_of(&flow), None, "{why}");
        }
    }

    #[test]
    fn facts_already_written_by_a_pass_cut_short_are_kept_when_the_round_is_read_again() {
        let mut flow = Flow::ci();
        flow.started();
        let kept = Step::review_facts(2, HEAD, Ok(change_of("src/lib.rs"))).to_string();
        flow.rig.step(&flow.run, &kept);
        flow.rig
            .worker
            .on_review_read(Ok(ReviewRead::from(ReviewState::Done)));
        let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
        assert_eq!(step, GateStep::Passed { pr: 12 });
        assert_eq!(facts_steps(&flow), [kept]);
        assert_eq!(files_of(&flow), Some(vec![changed("src/lib.rs")]));
    }

    #[test]
    fn a_round_with_open_findings_writes_its_facts_too() {
        let (flow, step) = reviewed(
            read_with(Some(change_of("src/lib.rs")), ""),
            &result(10, "open", 1, (1, 0)),
        );
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(files_of(&flow), Some(vec![changed("src/lib.rs")]));
    }

    #[test]
    fn a_round_with_no_verdict_writes_no_facts() {
        let (flow, _) = reviewed(
            read_with(Some(change_of("src/lib.rs")), ""),
            &format!("commit: {HEAD}\nexit: 9\n"),
        );
        assert_eq!(facts_steps(&flow), Vec::<String>::new());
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
            for never in ["review-facts ", "gate-ended 2 ", "review-saved "] {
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

    fn unposted() -> ReviewRead {
        ReviewRead {
            posted: Some(false),
            ..read_with(Some(change_of("src/lib.rs")), "")
        }
    }
}
