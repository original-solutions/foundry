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
    let once = Past {
        joins: 1,
        ..Past::default()
    };
    assert_eq!(past, once);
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
fn one_github_does_not_answer_for_is_out_since_its_step_until_it_enters_again() {
    let unanswered = Step::QueueSteppedOut {
        head: HEAD.into(),
        k: 1,
        why: QueueSteppedOut::Unanswered,
    };
    let steps = [joined(HEAD), window(1), building(1), unanswered, window(2)];
    let now = told(&steps[..4]).now;
    let out = StepOut::Unanswered { out_ms: 0 };
    assert_eq!(now.place, Place::Out(out));
    let at = Written {
        generation: 3,
        ms: 1003,
    };
    assert_eq!(now.out_at, Some(at));
    assert_eq!(told(&steps).now.out_at, None);
    let left = Step::QueueLeft {
        head: HEAD.into(),
        why: "lint has not finished".into(),
    };
    let gone = [&steps[..4], &[left]].concat();
    assert_eq!(told(&gone).now.out_at, None);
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
    let History { past, now } = told(&[joined(HEAD), window(2), building(2), held.clone()]);
    assert_eq!((now.joined, now.candidate), (None, None));
    let aside = past.put_aside.unwrap();
    assert_eq!(aside.key(), "nothing-to-merge:2");
    assert_eq!(
        (aside.head.as_str(), aside.words.as_str()),
        (HEAD, "It adds nothing.")
    );
    let again = told(&[joined(HEAD), window(2), building(2), held, joined(NEXT)]);
    assert_eq!(again.past.put_aside, None);
    assert_eq!(again.now.joined, Some((NEXT.into(), QueueJoinedBy::Itself)));
}

#[test]
fn one_sent_back_twice_stays_held_in_the_next_run_even_after_it_joins() {
    let held = Step::QueueHeld {
        head: HEAD.into(),
        k: 2,
        kind: QueueHeldKind::SentBackTwice,
        words: "It was sent back twice.".into(),
    };
    let first = told(&[joined(HEAD), held.clone()]).past;
    let with = |second: &[Step]| {
        let mut all = first.clone();
        all.add(&told(second).past);
        let keys: Vec<String> = all.standing(NEXT).map(PutAside::key).collect();
        keys
    };
    assert_eq!(with(&[]), ["sent-back-twice:2"]);
    assert_eq!(with(&[joined(NEXT)]), ["sent-back-twice:2"]);
    let later = Step::QueueHeld {
        head: NEXT.into(),
        k: 5,
        kind: QueueHeldKind::SentBackTwice,
        words: "It was sent back twice.".into(),
    };
    assert_eq!(with(&[joined(NEXT), later]), ["sent-back-twice:5"]);
    let nothing = Step::QueueHeld {
        head: NEXT.into(),
        k: 6,
        kind: QueueHeldKind::NothingToMerge,
        words: "It adds nothing.".into(),
    };
    assert_eq!(
        with(&[joined(NEXT), nothing.clone()]),
        ["sent-back-twice:2", "nothing-to-merge:6"]
    );
    assert_eq!(
        with(&[joined(NEXT), nothing, joined(NEXT)]),
        ["sent-back-twice:2"]
    );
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
    assert_eq!(past.passed, BTreeSet::from([1]));
}

#[test]
fn a_candidate_whose_landing_was_not_settled_is_left_over_again() {
    let cleared = || Step::QueueCleared {
        head: HEAD.into(),
        k: 1,
    };
    let waits = || {
        let failed = QueueSteppedOut::Failed {
            checks: vec!["lint".into()],
        };
        vec![
            joined(HEAD),
            window(1),
            building(1),
            built(1),
            Step::QueueSteppedOut {
                head: HEAD.into(),
                k: 1,
                why: failed,
            },
            cleared(),
        ]
    };
    let left = |more: Vec<Step>| {
        let steps: Vec<Step> = waits().into_iter().chain(more).collect();
        told(&steps).past.left_over().count()
    };
    assert_eq!(left(vec![]), 0);
    let held = || Step::QueueHeld {
        head: HEAD.into(),
        k: 1,
        kind: QueueHeldKind::NoLanding,
        words: "w".into(),
    };
    let went = Step::QueueLeft {
        head: HEAD.into(),
        why: "closed".into(),
    };
    let sent = Step::QueueSentBack {
        head: HEAD.into(),
        why: QueueSentBack::Conflict,
    };
    assert_eq!(left(vec![held()]), 1);
    assert_eq!(left(vec![held(), cleared()]), 0);
    assert_eq!(left(vec![went]), 1);
    assert_eq!(left(vec![window(2)]), 1);
    assert_eq!(left(vec![joined(NEXT)]), 1);
    assert_eq!(left(vec![sent]), 0);
    let mut ended = told(&waits()).past;
    ended.add(&told(&[joined(HEAD)]).past);
    assert_eq!(ended.left_over().count(), 1);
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
        built(2),
        Step::QueueResult {
            head: HEAD.into(),
            k: 2,
            result: QueueResult::Passed,
        },
        sent,
        Step::MergeRecorded {
            head: HEAD.into(),
            sha: TIP.into(),
        },
    ])
    .past;
    first.add(&second);
    assert_eq!((first.built, first.sent_back, first.made.len()), (4, 2, 2));
    assert_eq!(first.passed, BTreeSet::from([2]));
    assert_eq!(
        first.merged.as_ref().map(|(_, sha)| sha.as_str()),
        Some(TIP)
    );
    assert_eq!(first.left_over().count(), 2);
}

#[test]
fn a_lost_send_outlives_leaving_and_an_answered_one_does_not() {
    let sent = Step::MergeSent { head: HEAD.into() };
    let lost = Step::MergeHeld {
        head: HEAD.into(),
        held: MergeHeld::Lost,
    };
    let left = Step::QueueLeft {
        head: HEAD.into(),
        why: "the queue was turned off".into(),
    };
    let steps = [
        joined(HEAD),
        window(4),
        building(4),
        built(4),
        sent,
        lost,
        left,
    ];
    let gone = told(&steps);
    let aside = gone.past.standing(HEAD).next().unwrap();
    assert_eq!(aside.key(), "answer-lost:4");
    assert_eq!(aside.words, "GitHub did not say whether it merged.");
    assert_eq!(gone.past.standing(NEXT).count(), 0);
    let mut again = steps.to_vec();
    again.push(joined(HEAD));
    assert_eq!(told(&again).past.standing(HEAD).count(), 0);
    let mut unsent = steps.to_vec();
    unsent.drain(4..6);
    assert_eq!(told(&unsent).past.standing(HEAD).count(), 0);
}
