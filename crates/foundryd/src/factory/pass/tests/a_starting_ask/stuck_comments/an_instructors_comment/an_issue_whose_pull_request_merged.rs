use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::factory::github::{Gh, OtherKind};

const MERGED: &str = "2031-05-06T08:00:00Z";
const AFTER: &str = "2031-05-06T08:05:00Z";
const LATER: &str = "2031-05-06T08:13:00Z";
const AGAIN: &str = "2031-05-06T09:00:00Z";
const LAST: &str = "2031-05-06T09:10:00Z";

fn relabel(rig: &Rig, label: &str) {
    rig.hub.edit(7, |issue| issue.labels = vec![label.into()]);
}

fn merged(rig: &Rig) -> RunId {
    let run = stuck_after_a_pull_request(rig, 7);
    rig.hub.merge_at(12, "fac/7-1", MERGED);
    relabel(rig, "factory:ready");
    run
}

fn again(rig: &mut Rig) {
    rig.clock.advance(SNAPSHOT_EVERY);
    clean(rig);
}

fn said(rig: &Rig) -> Vec<String> {
    posted(rig, "what is still owed")
}

fn runs(rig: &Rig) -> u32 {
    rig.ledger.next_attempt(REPO, 7.into()).unwrap() - 1
}

fn is_held(rig: &Rig, comments: usize) {
    assert_eq!(rig.hub.labels(7), ["factory:proposed"]);
    assert_eq!(said(rig).len(), comments, "{:?}", said(rig));
    assert_eq!(rig.claimed_issues(), Vec::<u64>::new());
    assert_eq!(runs(rig), 1);
}

fn waits_for(rig: &mut Rig) -> String {
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    report
        .waiting
        .iter()
        .find(|row| row.issue == 7)
        .map(|row| row.reason.clone())
        .unwrap_or_else(|| panic!("issue 7 does not wait: {report:?}"))
}

struct LostAnswer {
    hub: Arc<Hub>,
    lost: AtomicBool,
}

impl Gh for LostAnswer {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let answer = self.hub.gh(args)?;
        let moves = args.iter().any(|arg| arg == "--add-label")
            && args.iter().any(|arg| arg == "factory:proposed");
        if moves && !self.lost.swap(true, Ordering::SeqCst) {
            return Err(TrackerError::Other {
                kind: OtherKind::Failed,
                message: "the answer was lost".into(),
            });
        }
        Ok(answer)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        self.hub.label_writes(repo)
    }
}

fn the_answer_to_the_move_is_lost(rig: &mut Rig) {
    rig.tracker = Hiding::new(
        Arc::new(LostAnswer {
            hub: rig.hub.clone(),
            lost: AtomicBool::new(false),
        }),
        Arc::new(|text: &str| text.to_string()),
    );
}

fn reason_on_the_card(rig: &Rig, run: &RunId) -> String {
    let held_up = rig.status().held_up;
    held_up
        .iter()
        .find(|held| held.run == *run)
        .map(|held| held.reason.clone())
        .unwrap_or_else(|| panic!("run {run} is not held up: {held_up:?}"))
}

fn is_told_and_not_moved(rig: &mut Rig, run: &RunId) {
    rig.hub.merge_at(12, "fac/7-1", SECOND);
    rig.hub.fail("--add-label factory:proposed", 1);
    again(rig);
    assert_eq!(said(rig).len(), 1, "{:?}", said(rig));
    assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
    assert_eq!(ask_state(rig, run), Some(ResumeState::Starting));
}

type Move = (&'static str, fn(&Rig));

fn moves_that_are_not_the_holds() -> [Move; 5] {
    [
        ("is closed", |rig| {
            rig.hub.edit(7, |issue| issue.closed = true)
        }),
        ("is closed", |rig| {
            relabel(rig, "factory:proposed");
            rig.hub.edit(7, |issue| issue.closed = true);
        }),
        ("no longer carries factory:stuck", |rig| {
            relabel(rig, "factory:needs-info");
        }),
        ("no longer carries factory:stuck", |rig| {
            rig.hub.edit_body(7, "tom", AFTER);
            relabel(rig, "factory:proposed");
        }),
        ("no longer carries factory:stuck", |rig| {
            rig.hub.merge_at(31, "fac/7-1", MERGED);
            relabel(rig, "factory:proposed");
        }),
    ]
}

fn is_refused_for_the_merge(state: Option<ResumeState>) {
    let Some(ResumeState::Failed {
        cause: ResumeFailure::Refused,
        reason: Some(why),
    }) = &state
    else {
        panic!("{state:?}");
    };
    assert!(why.contains("#12") && why.contains("has merged"), "{why}");
}

mod set_ready {
    use super::*;

    #[test]
    fn is_moved_to_proposed_with_one_comment_and_not_claimed() {
        let mut rig = Rig::new();
        merged(&rig);
        clean(&mut rig);
        is_held(&rig, 1);
        let said = said(&rig).remove(0);
        assert!(said.contains("#12"), "{said}");
        assert!(
            said.contains("Edit the issue's body to what is still owed, then set `factory:ready`."),
            "{said}"
        );
    }

    #[test]
    fn is_held_for_a_branch_of_its_run_that_merged_as_a_pull_request_the_ledger_does_not_name() {
        let mut rig = Rig::new();
        stuck_after_a_pull_request(&rig, 7);
        rig.hub.merge_at(31, "fac/7-1", MERGED);
        relabel(&rig, "factory:ready");
        clean(&mut rig);
        is_held(&rig, 1);
        assert!(said(&rig)[0].contains("#31"), "{:?}", said(&rig));
    }

    #[test]
    fn is_not_held_for_a_pull_request_of_another_issue_that_merged() {
        let mut rig = Rig::new();
        stuck_after_a_pull_request(&rig, 7);
        rig.hub.merge_at(31, "fac/8-1", MERGED);
        relabel(&rig, "factory:ready");
        clean(&mut rig);
        assert_eq!(rig.claimed_issues(), [7]);
        assert_eq!(said(&rig), Vec::<String>::new());
    }

    type Change = fn(&Rig);

    #[test]
    fn stays_held_unless_an_instructor_edits_the_body_after_the_merge() {
        let cases: [(&str, Change); 6] = [
            ("a comment", |rig| {
                tom(rig, "This is out of the factory now.", AFTER);
            }),
            ("a label", |rig| {
                rig.hub
                    .edit(7, |issue| issue.labels.push("priority".into()));
            }),
            ("a title change", |rig| {
                rig.hub.edit(7, |issue| {
                    issue.title = "Another title".into();
                    issue.updated_at = AFTER.into();
                });
            }),
            ("an edit by somebody else", |rig| {
                rig.hub.edit_body(7, "mallory", AFTER);
            }),
            ("an edit before the merge", |rig| {
                rig.hub.edit_body(7, "tom", THIRD);
            }),
            ("an edit in the second of the merge", |rig| {
                rig.hub.edit_body(7, "tom", MERGED);
            }),
        ];
        for (name, change) in cases {
            let mut rig = Rig::new();
            merged(&rig);
            change(&rig);
            clean(&mut rig);
            assert!(
                rig.hub.labels(7).contains(&"factory:proposed".to_owned()),
                "{name}: {:?}",
                rig.hub.labels(7)
            );
            assert_eq!(rig.claimed_issues(), Vec::<u64>::new(), "{name}");
            assert_eq!(said(&rig).len(), 1, "{name}");
        }
    }

    #[test]
    fn is_not_built_again_as_issue_1933_was() {
        let mut rig = Rig::new();
        merged(&rig);
        tom(
            &rig,
            "The rest needs a person, so this is out of the factory.",
            AFTER,
        );
        rig.hub.edit(7, |issue| issue.updated_at = LATER.into());
        clean(&mut rig);
        is_held(&rig, 1);
    }

    #[test]
    fn starts_a_run_once_an_instructor_has_edited_the_body_and_a_second_merge_holds_it_again() {
        let mut rig = Rig::new();
        merged(&rig);
        clean(&mut rig);
        is_held(&rig, 1);

        rig.hub.edit_body(7, "tom", AFTER);
        rig.hub.edit_body(7, "mallory", LATER);
        relabel(&rig, "factory:ready");
        again(&mut rig);
        assert_eq!(rig.claimed_issues(), [7]);
        assert_eq!(runs(&rig), 2);
        assert_eq!(said(&rig).len(), 1);

        let second = RunId::new(REPO, 7, 2).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        rig.ledger
            .write(
                &second,
                &Event::PrOpened {
                    pr: 13,
                    url: format!("https://github.com/{REPO}/pull/13"),
                },
                &cause,
            )
            .unwrap();
        rig.ledger
            .finish(&second, Outcome::PrOpen, None, None, &cause, None)
            .unwrap();
        rig.hub.merge_at(13, "fac/7-2", AGAIN);
        relabel(&rig, "factory:ready");
        again(&mut rig);
        assert_eq!(rig.hub.labels(7), ["factory:proposed"]);
        assert_eq!(runs(&rig), 2);
        assert_eq!(said(&rig).len(), 2);
        assert!(said(&rig)[1].contains("#13"), "{:?}", said(&rig));

        rig.hub.edit_body(7, "tom", LAST);
        relabel(&rig, "factory:ready");
        rig.hub.edit(7, |issue| issue.assignees.clear());
        rig.clock.advance(SNAPSHOT_EVERY);
        let report = rig.pass();
        assert_eq!(runs(&rig), 3, "{report:?}");
    }

    #[test]
    fn waits_with_the_reason_while_the_merges_cannot_be_read_and_is_read_again() {
        let mut rig = Rig::new();
        merged(&rig);
        rig.hub.fail("mergedAt", 1);
        let reason = waits_for(&mut rig);
        assert!(reason.contains("could not be read"), "{reason}");
        assert_eq!(rig.hub.labels(7), ["factory:ready"]);
        assert_eq!(said(&rig), Vec::<String>::new());
        assert_eq!(runs(&rig), 1);

        again(&mut rig);
        is_held(&rig, 1);
    }

    #[test]
    fn waits_with_the_reason_while_the_list_of_edits_is_cut_off() {
        let mut rig = Rig::new();
        merged(&rig);
        rig.hub.edit_body(7, "tom", AFTER);
        rig.hub.lock().edits_total.insert(7, 150);
        let reason = waits_for(&mut rig);
        assert!(reason.contains("cut off"), "{reason}");
        assert_eq!(rig.hub.labels(7), ["factory:ready"]);
        assert_eq!(said(&rig), Vec::<String>::new());
        assert_eq!(runs(&rig), 1);

        rig.hub.lock().edits_total.clear();
        again(&mut rig);
        assert_eq!(runs(&rig), 2);
    }

    #[test]
    fn stays_ready_until_the_comment_is_on_the_issue() {
        let mut rig = Rig::new();
        merged(&rig);
        rig.hub.fail("what is still owed", 1);
        let reason = waits_for(&mut rig);
        assert!(reason.contains("#12"), "{reason}");
        assert_eq!(rig.hub.labels(7), ["factory:ready"]);
        assert_eq!(runs(&rig), 1);

        again(&mut rig);
        is_held(&rig, 1);
    }

    #[test]
    fn is_told_once_for_each_merge_after_a_restart_and_by_a_new_coordinator() {
        let mut rig = Rig::new();
        merged(&rig);
        clean(&mut rig);
        is_held(&rig, 1);

        rig.memo = Memo::default();
        relabel(&rig, "factory:ready");
        again(&mut rig);
        is_held(&rig, 1);

        taken_over(&mut rig);
        rig.memo = Memo::default();
        relabel(&rig, "factory:ready");
        again(&mut rig);
        is_held(&rig, 1);
    }

    #[test]
    fn is_told_even_when_somebody_else_wrote_the_same_comment() {
        let mut rig = Rig::new();
        merged(&rig);
        clean(&mut rig);
        let copied = said(&rig).remove(0);

        let mut rig = Rig::new();
        merged(&rig);
        rig.hub.comment_at(7, "mallory", &copied, AFTER);
        clean(&mut rig);
        is_held(&rig, 1);
    }

    #[test]
    fn for_the_first_time_costs_no_read_of_merges() {
        let mut rig = Rig::new();
        rig.hub.ready(7);
        clean(&mut rig);
        assert_eq!(rig.claimed_issues(), [7]);
        assert_eq!(calls_with(&rig, "mergedAt"), 0);
    }
}

mod asked_to_resume_by_a_comment {
    use super::*;

    #[test]
    fn is_held_with_one_comment_and_no_run_resumes() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.hub.merge_at(12, "fac/7-1", SECOND);
        tom(&rig, "try the other approach", THIRD);
        clean(&mut rig);
        again(&mut rig);
        is_held(&rig, 1);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(resume_calls(&rig), []);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn waits_while_the_merges_cannot_be_read_and_is_read_again() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "try the other approach", FIRST);
        rig.hub.fail("mergedAt", 1);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
        assert_eq!(failures(&rig), Vec::<String>::new());

        again(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    }

    #[test]
    fn is_held_when_the_merge_comes_between_the_ask_and_the_start() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "try the other approach", FIRST);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));

        rig.hub.merge_at(12, "fac/7-1", SECOND);
        again(&mut rig);
        again(&mut rig);
        is_held(&rig, 1);
        assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(resume_calls(&rig), []);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn stays_unused_until_the_comment_is_on_the_issue() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.hub.merge_at(12, "fac/7-1", SECOND);
        tom(&rig, "try the other approach", THIRD);
        rig.hub.fail("what is still owed", 1);
        clean(&mut rig);
        assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
        assert_eq!(said(&rig), Vec::<String>::new());
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(failures(&rig), Vec::<String>::new());

        again(&mut rig);
        is_held(&rig, 1);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn is_told_once_when_the_answer_to_the_move_is_lost() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "try the other approach", FIRST);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));

        rig.hub.merge_at(12, "fac/7-1", SECOND);
        the_answer_to_the_move_is_lost(&mut rig);
        again(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        again(&mut rig);
        again(&mut rig);
        is_held(&rig, 1);
        assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(resume_calls(&rig), []);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn is_told_it_failed_when_something_else_moved_the_issue() {
        for (why, moved) in moves_that_are_not_the_holds() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "try the other approach", FIRST);
            clean(&mut rig);
            is_told_and_not_moved(&mut rig, &run);
            moved(&rig);
            again(&mut rig);
            assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting), "{why}");
            assert_eq!(resume_calls(&rig), [], "{why}");
            let failures = failures(&rig);
            assert_eq!(failures.len(), 1, "{why}: {failures:?}");
            assert!(failures[0].contains(why), "{why}: {failures:?}");
        }
    }

    #[test]
    fn is_not_told_or_moved_when_the_lease_is_lost_while_the_merges_are_read() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.hub.merge_at(12, "fac/7-1", SECOND);
        tom(&rig, "try the other approach", THIRD);
        lost_after(&mut rig, "mergedAt");
        rig.pass();
        assert_eq!(calls_with(&rig, "mergedAt"), 1);
        assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
        assert_eq!(said(&rig), Vec::<String>::new());
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(rig.hub.late_writes(), Vec::<String>::new());
    }
}

mod asked_to_resume_on_the_card {
    use super::*;

    #[test]
    fn is_refused_with_the_reason_when_the_answer_to_the_move_is_lost() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.merge_at(12, "fac/7-1", MERGED);
        the_answer_to_the_move_is_lost(&mut rig);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        again(&mut rig);
        is_held(&rig, 1);
        assert_eq!(resume_calls(&rig), []);
        assert_eq!(failures(&rig), Vec::<String>::new());
        is_refused_for_the_merge(ask_state(&rig, &run));
    }

    #[test]
    fn says_on_the_card_why_it_waits() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.fail("mergedAt", 1);
        clean(&mut rig);
        let why = reason_on_the_card(&rig, &run);
        assert!(why.contains("could not be read"), "{why}");

        rig.hub.merge_at(12, "fac/7-1", MERGED);
        rig.hub.lock().edits_total.insert(7, 150);
        again(&mut rig);
        let why = reason_on_the_card(&rig, &run);
        assert!(why.contains("is cut off"), "{why}");

        rig.hub.lock().edits_total.clear();
        rig.hub.fail("what is still owed", 1);
        again(&mut rig);
        let why = reason_on_the_card(&rig, &run);
        assert!(why.contains("could not be put back"), "{why}");
        assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    }

    #[test]
    fn is_not_said_to_be_held_when_something_else_moved_the_issue() {
        for (why, moved) in moves_that_are_not_the_holds() {
            let mut rig = Rig::new();
            let run = started(&mut rig, None);
            is_told_and_not_moved(&mut rig, &run);
            moved(&rig);
            again(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted), "{why}");
            assert_eq!(resume_calls(&rig), [], "{why}");
        }
    }

    #[test]
    fn waits_when_whether_the_hold_moved_the_issue_cannot_be_read() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.merge_at(12, "fac/7-1", MERGED);
        the_answer_to_the_move_is_lost(&mut rig);
        clean(&mut rig);
        rig.hub.fail("mergedAt", 1);
        again(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        again(&mut rig);
        is_held(&rig, 1);
        is_refused_for_the_merge(ask_state(&rig, &run));
    }

    #[test]
    fn is_held_when_the_merge_comes_between_the_ask_and_the_start() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.merge_at(12, "fac/7-1", MERGED);
        clean(&mut rig);
        is_held(&rig, 1);
        assert_eq!(resume_calls(&rig), []);
        assert!(
            matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Refused,
                    ..
                })
            ),
            "{:?}",
            ask_state(&rig, &run)
        );
    }

    #[test]
    fn waits_to_start_while_the_merges_cannot_be_read() {
        let mut rig = Rig::new();
        let run = started(&mut rig, None);
        rig.hub.fail("mergedAt", 1);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(resume_calls(&rig), []);
        assert_eq!(rig.hub.labels(7), ["factory:stuck"]);

        again(&mut rig);
        assert_eq!(resume_calls(&rig).len(), 1);
    }
}
