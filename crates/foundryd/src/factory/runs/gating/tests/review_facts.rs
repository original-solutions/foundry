use super::council::{self as council_flow, done_with, one_small_change, verdict};
use super::review_session::{Flow, result};
use super::*;
use crate::factory::config::Review;
use crate::factory::council::FileFact;
use crate::factory::ledger::steps::{CouncilEnd, CouncilKind, CouncilSeatEnd, Step};
use crate::factory::runs::gating::reviewed_files;
use crate::factory::worker::{CouncilReviewRead, ReviewRead, ReviewState};
use foundry_proto::settings::CouncilLens;

const OTHER: &str = "0000000000000000000000000000000000000009";
const BASE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";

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
    reviewed_files(&flow.rig.events(&flow.run), 1, HEAD)
}

fn ledger(steps: &[Step]) -> Vec<RunEvent> {
    steps.iter().map(event).collect()
}

fn event(step: &Step) -> RunEvent {
    let (name, data) = Event::StepChanged {
        step: step.to_string(),
    }
    .parts();
    RunEvent {
        run: RunId::new("o/foundry", 7, 1).unwrap(),
        generation: 1,
        ts: String::new(),
        ms: 1,
        event: name.into(),
        data,
        cause: None,
    }
}

fn gate_round(k: u32, status: &str, score: &str, facts: Option<&str>) -> Vec<Step> {
    let mut steps = vec![
        Step::ReviewSessionRequested {
            attempt: 1,
            k,
            head: HEAD.into(),
            target: "machine".into(),
            workspace: "workspace".into(),
        },
        Step::ReviewSessionStarted { k },
    ];
    if let Some(facts) = facts {
        steps.push(Step::review_facts(k, HEAD, Ok(facts.to_owned())));
    }
    steps.push(Step::ReviewSaved {
        k,
        status: status.into(),
        round: 1,
        score: score.into(),
        head: HEAD.into(),
        blockers: 0,
        actions: 0,
        settled: 0,
        comment: "https://github.com/o/r/pull/12#issuecomment-77".into(),
        ids: Vec::new(),
    });
    if status == "done" {
        steps.push(Step::ReviewPassed { k });
    }
    steps
}

fn council_round(k: u32, ready: bool, facts: Option<&str>) -> Vec<Step> {
    vec![
        Step::CouncilRequested {
            attempt: 1,
            k,
            head: HEAD.into(),
            target: "machine".into(),
            workspace: "workspace".into(),
            review: 1,
        },
        Step::CouncilStarted { k },
        Step::council_ended(
            k,
            CouncilEnd {
                seats: CouncilLens::ALL
                    .into_iter()
                    .map(|lens| CouncilSeatEnd {
                        lens,
                        model: "opus".into(),
                        effort: "high".into(),
                        ready,
                        win: None,
                        risk: None,
                    })
                    .collect(),
                clean: ready,
                diff_facts: facts.map(str::to_owned),
                diff_facts_failed: String::new(),
            },
        ),
        Step::CouncilSaved {
            pr: 12,
            kind: CouncilKind::Review,
            review: 1,
            head: HEAD.into(),
            base: BASE.into(),
            clean: ready,
            open: if ready { Vec::new() } else { vec!["c1".into()] },
            closed: Vec::new(),
            settled: Vec::new(),
        },
        Step::CouncilPosted { k, comment: 99 },
    ]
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
    fn a_round_with_open_findings_writes_its_facts_and_answers_none() {
        let (flow, step) = reviewed(
            read_with(Some(change_of("src/lib.rs")), ""),
            &result(10, "open", 1, (1, 0)),
        );
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(facts_steps(&flow).len(), 1);
        assert_eq!(files_of(&flow), None);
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

mod read_back {
    use super::*;

    #[test]
    fn a_council_pass_answers_the_files_its_round_read() {
        let mut flow = council_flow::begin(Review::Council);
        let read = done_with(
            std::array::from_fn(|_| verdict(true, Vec::new(), &[])),
            true,
        );
        assert!(matches!(read, CouncilReviewRead::Done(_)));
        flow.reviewed(read);
        assert!(flow.has("council-posted "), "{:#?}", flow.steps());
        assert_eq!(
            reviewed_files(&flow.rig.events(&flow.run), 1, HEAD),
            Some(vec![changed("src/lib.rs")])
        );
        assert_eq!(change_of("src/lib.rs"), one_small_change());
    }

    #[test]
    fn a_passed_review_answers_and_any_other_head_or_attempt_does_not() {
        let facts = change_of("src/lib.rs");
        for steps in [
            gate_round(2, "done", "5", Some(&facts)),
            council_round(2, true, Some(&facts)),
        ] {
            let events = ledger(&steps);
            let files = Some(vec![changed("src/lib.rs")]);
            assert_eq!(reviewed_files(&events, 1, HEAD), files);
            assert_eq!(reviewed_files(&events, 1, &HEAD.to_uppercase()), files);
            assert_eq!(reviewed_files(&events, 1, OTHER), None);
            assert_eq!(reviewed_files(&events, 2, HEAD), None);
        }
    }

    #[test]
    fn a_review_that_did_not_pass_answers_none() {
        let facts = change_of("src/lib.rs");
        for steps in [
            gate_round(2, "open", "3", Some(&facts)),
            council_round(2, false, Some(&facts)),
        ] {
            assert_eq!(reviewed_files(&ledger(&steps), 1, HEAD), None);
        }
    }

    #[test]
    fn a_round_with_no_facts_or_a_ledger_from_before_them_answers_none() {
        for steps in [
            gate_round(2, "done", "5", None),
            council_round(2, true, None),
            Vec::new(),
        ] {
            assert_eq!(reviewed_files(&ledger(&steps), 1, HEAD), None);
        }
    }

    #[test]
    fn an_empty_diff_answers_an_empty_list() {
        for steps in [
            gate_round(2, "done", "5", Some("")),
            council_round(2, true, Some("")),
        ] {
            assert_eq!(reviewed_files(&ledger(&steps), 1, HEAD), Some(Vec::new()));
        }
    }

    #[test]
    fn truncated_or_malformed_facts_answer_none() {
        let whole = change_of("src/lib.rs");
        let cut = &whole[..whole.len() - 2];
        for facts in [cut, "3a00", "00", "ff"] {
            for steps in [
                gate_round(2, "done", "5", Some(facts)),
                council_round(2, true, Some(facts)),
            ] {
                assert_eq!(reviewed_files(&ledger(&steps), 1, HEAD), None, "{facts}");
            }
        }
    }

    #[test]
    fn the_newer_of_two_passes_answers_and_never_borrows_the_older_ones_facts() {
        let (old, new) = (change_of("old.rs"), change_of("new.rs"));
        let answer = |first: Vec<Step>, second: Vec<Step>| {
            reviewed_files(&ledger(&[first, second].concat()), 1, HEAD)
        };
        for (facts, wanted) in [(Some(&*new), Some(vec![changed("new.rs")])), (None, None)] {
            assert_eq!(
                answer(
                    council_round(2, true, Some(&old)),
                    gate_round(3, "done", "5", facts)
                ),
                wanted
            );
            assert_eq!(
                answer(
                    gate_round(2, "done", "5", Some(&old)),
                    council_round(3, true, facts)
                ),
                wanted
            );
            assert_eq!(
                answer(
                    gate_round(2, "done", "5", Some(&old)),
                    gate_round(3, "done", "5", facts)
                ),
                wanted
            );
        }
    }

    #[test]
    fn facts_of_another_head_than_the_rounds_answer_none() {
        let mut steps = gate_round(2, "done", "5", None);
        steps.insert(2, Step::review_facts(2, OTHER, Ok(change_of("src/lib.rs"))));
        assert_eq!(reviewed_files(&ledger(&steps), 1, HEAD), None);
    }
}
