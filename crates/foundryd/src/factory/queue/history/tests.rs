use serde_json::json;

use foundry_proto::factory::RunId;

use super::*;
use crate::factory::ledger::events::names;
use crate::factory::ledger::steps::{QueueResult, QueueSentBack};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const NEXT: &str = "89abcdef0123456789abcdef0123456789abcdef";
const TIP: &str = "1111111111111111111111111111111111111111";
const TREE: &str = "2222222222222222222222222222222222222222";

fn made(k: u32) -> String {
    format!("{k:040x}")
}

fn told(steps: &[Step]) -> History {
    let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
    let events: Vec<RunEvent> = steps
        .iter()
        .enumerate()
        .map(|(at, step)| RunEvent {
            run: run.clone(),
            generation: 3,
            ts: String::new(),
            ms: 1000 + u64::try_from(at).unwrap(),
            event: names::STEP_CHANGED.into(),
            data: json!({"step": step.to_string()}),
            cause: None,
        })
        .collect();
    read(&events)
}

fn joined(head: &str) -> Step {
    Step::QueueJoined {
        head: head.into(),
        by: QueueJoinedBy::Itself,
    }
}

fn window(k: u32) -> Step {
    Step::QueueWindow {
        head: HEAD.into(),
        k,
        entered: 4,
        on: TIP.into(),
        misses: 1,
        failed: Some(QueueFailure {
            tree: TREE.into(),
            checks: vec!["lint".into()],
        }),
    }
}

fn building(k: u32) -> Step {
    Step::QueueBuilding {
        head: HEAD.into(),
        k,
    }
}

fn built(k: u32) -> Step {
    Step::QueueBuilt {
        head: HEAD.into(),
        k,
        commit: made(k),
        tree: TREE.into(),
        on: TIP.into(),
    }
}

fn content(k: u32) -> Content {
    Content {
        commit: made(k),
        tree: TREE.into(),
    }
}

#[test]
fn a_pull_request_that_joined_waits_and_has_no_candidate() {
    let History { past, now } = told(&[joined(HEAD)]);
    assert_eq!(now.joined, Some((HEAD.into(), QueueJoinedBy::Itself)));
    assert_eq!((now.place, now.candidate), (Place::Waiting, None));
    assert!(past.is_empty());
}

#[test]
fn a_candidate_with_no_built_step_is_still_being_built() {
    let History { past, now } = told(&[joined(HEAD), window(3), building(3)]);
    assert_eq!(now.place, Place::Window { entered: 4 });
    let candidate = now.candidate.unwrap();
    assert_eq!((candidate.build, candidate.result), (3, Built::Building));
    assert_eq!((candidate.on.as_str(), candidate.misses), (TIP, 1));
    assert_eq!(
        candidate.failed,
        Some(Failure {
            tree: TREE.into(),
            checks: vec!["lint".into()]
        })
    );
    assert_eq!((past.built, now.built_at), (3, None));
    assert_eq!(past.left_over().collect::<Vec<_>>(), [(3, HEAD)]);
}

#[test]
fn a_built_step_gives_its_own_candidate_the_commit_and_when() {
    let History { past, now } = told(&[joined(HEAD), window(3), building(3), built(3)]);
    assert_eq!(now.candidate.unwrap().result, Built::Made(content(3)));
    assert_eq!(
        now.built_at,
        Some(Written {
            generation: 3,
            ms: 1003
        })
    );
    assert_eq!(
        past.made,
        [Made {
            k: 3,
            head: HEAD.into(),
            content: content(3),
            on: TIP.into()
        }]
    );
    let late = told(&[joined(HEAD), window(4), building(4), built(3)]);
    assert_eq!(late.now.candidate.unwrap().result, Built::Building);
}

#[test]
fn a_build_that_made_nothing_says_why() {
    let said = [
        (QueueUnbuilt::Conflict, Built::Conflict),
        (QueueUnbuilt::Nothing, Built::Nothing),
        (
            QueueUnbuilt::Refused {
                words: "no writes".into(),
            },
            Built::Refused("no writes".into()),
        ),
    ];
    for (why, result) in said {
        let steps = [
            joined(HEAD),
            window(1),
            building(1),
            Step::QueueUnbuilt {
                head: HEAD.into(),
                k: 1,
                why,
            },
        ];
        assert_eq!(told(&steps).now.candidate.unwrap().result, result);
    }
}

#[test]
fn one_that_steps_out_keeps_its_candidate() {
    let said = [
        (
            QueueSteppedOut::Failed {
                checks: vec!["lint".into()],
            },
            StepOut::Failed {
                checks: vec!["lint".into()],
            },
        ),
        (
            QueueSteppedOut::Beside { pull: 7 },
            StepOut::Beside { pull: 7 },
        ),
        (
            QueueSteppedOut::TipRed {
                checks: vec!["test".into()],
            },
            StepOut::TipRed {
                checks: vec!["test".into()],
            },
        ),
    ];
    for (why, out) in said {
        let steps = [
            joined(HEAD),
            window(1),
            building(1),
            built(1),
            Step::QueueSteppedOut {
                head: HEAD.into(),
                k: 1,
                why,
            },
        ];
        let now = told(&steps).now;
        assert_eq!(now.place, Place::Out(out));
        assert_eq!(now.candidate.unwrap().result, Built::Made(content(1)));
        assert!(now.joined.is_some());
    }
}

#[test]
fn one_that_left_or_was_sent_back_is_in_no_place() {
    let left = Step::QueueLeft {
        head: HEAD.into(),
        why: "lint has not finished".into(),
    };
    let sent = Step::QueueSentBack {
        head: HEAD.into(),
        why: QueueSentBack::Conflict,
    };
    for (gone, sent_back) in [(left, 0), (sent, 1)] {
        let History { past, now } = told(&[joined(HEAD), window(1), building(1), built(1), gone]);
        assert_eq!((now.joined, now.place), (None, Place::Waiting));
        assert_eq!((now.candidate, now.built_at), (None, None));
        assert_eq!(
            (past.sent_back, past.built, past.made.len()),
            (sent_back, 1, 1)
        );
    }
}

#[test]
fn one_put_aside_has_a_key_until_it_joins_again() {
    let held = Step::QueueHeld {
        head: HEAD.into(),
        k: 2,
        kind: QueueHeldKind::NothingToMerge,
        words: "It adds nothing.".into(),
    };
    let now = told(&[joined(HEAD), window(2), building(2), held.clone()]).now;
    assert_eq!((now.joined, now.candidate), (None, None));
    let aside = now.put_aside.unwrap();
    assert_eq!(aside.key(), "nothing-to-merge:2");
    assert_eq!(
        (aside.head.as_str(), aside.words.as_str()),
        (HEAD, "It adds nothing.")
    );
    let again = told(&[joined(HEAD), window(2), building(2), held, joined(NEXT)]).now;
    assert_eq!(again.put_aside, None);
    assert_eq!(again.joined, Some((NEXT.into(), QueueJoinedBy::Itself)));
}

#[test]
fn a_cleared_candidate_is_not_left_over_and_a_result_is_known() {
    let steps = [
        joined(HEAD),
        window(1),
        building(1),
        built(1),
        Step::QueueResult {
            head: HEAD.into(),
            k: 1,
            result: QueueResult::Passed,
        },
        window(2),
        building(2),
        Step::QueueCleared {
            head: HEAD.into(),
            k: 1,
        },
    ];
    let History { past, now } = told(&steps);
    assert_eq!(past.left_over().collect::<Vec<_>>(), [(2, HEAD)]);
    assert_eq!(now.answered, BTreeSet::from([1]));
}

#[test]
fn the_past_of_two_runs_adds_up() {
    let sent = Step::QueueSentBack {
        head: HEAD.into(),
        why: QueueSentBack::Conflict,
    };
    let mut first = told(&[joined(HEAD), window(4), building(4), built(4), sent.clone()]).past;
    let second = told(&[
        joined(HEAD),
        window(2),
        building(2),
        sent,
        Step::MergeRecorded {
            head: HEAD.into(),
            sha: TIP.into(),
        },
    ])
    .past;
    first.add(&second);
    assert_eq!((first.built, first.sent_back, first.made.len()), (4, 2, 1));
    assert_eq!(first.merged.as_deref(), Some(TIP));
    assert_eq!(first.left_over().count(), 2);
}
