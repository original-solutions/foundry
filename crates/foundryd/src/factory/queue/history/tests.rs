use serde_json::json;

use foundry_proto::factory::RunId;

use super::*;
use crate::factory::ledger::events::names;
use crate::factory::ledger::steps::{QueueFailure, QueueSentBack};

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

fn held(k: u32, kind: QueueHeldKind) -> Step {
    Step::QueueHeld {
        head: HEAD.into(),
        k,
        kind,
        words: "Its words.".into(),
    }
}

#[test]
fn a_pull_request_that_joined_has_made_nothing() {
    let History { past, now } = told(&[joined(HEAD)]);
    assert_eq!(now.joined, Some((HEAD.into(), QueueJoinedBy::Itself)));
    let once = Past {
        joins: 1,
        ..Past::default()
    };
    assert_eq!(past, once);
}

#[test]
fn a_branch_an_older_build_named_is_left_over_until_it_is_cleared() {
    let cleared = Step::QueueCleared {
        head: HEAD.into(),
        k: 1,
    };
    let steps = [
        joined(HEAD),
        window(1),
        building(1),
        built(1),
        window(2),
        building(2),
        cleared,
    ];
    let past = told(&steps[..6]).past;
    assert_eq!(past.left_over().collect::<Vec<_>>(), [(1, HEAD), (2, HEAD)]);
    let past = told(&steps).past;
    assert_eq!(past.left_over().collect::<Vec<_>>(), [(2, HEAD)]);
    assert_eq!(past.next(), 3);
}

#[test]
fn one_that_left_or_was_sent_back_is_not_joined() {
    let left = Step::QueueLeft {
        head: HEAD.into(),
        why: "lint has not finished".into(),
    };
    let sent = Step::QueueSentBack {
        head: HEAD.into(),
        why: QueueSentBack::Conflict,
    };
    for gone in [left, sent] {
        let History { past, now } = told(&[joined(HEAD), gone]);
        assert_eq!(now.joined, None);
        assert_eq!((past.joins, past.put_aside), (1, None));
    }
}

#[test]
fn one_put_aside_has_a_key_until_it_joins_again() {
    let refused = held(2, QueueHeldKind::MergeRefused);
    let History { past, now } = told(&[joined(HEAD), refused.clone()]);
    assert_eq!(now.joined, None);
    let aside = past.standing(HEAD).unwrap();
    assert_eq!(aside.key(), "merge-refused:2");
    assert_eq!(aside.words, "Its words.");
    assert_eq!(past.standing(NEXT), None);
    let again = told(&[joined(HEAD), refused, joined(NEXT)]);
    assert_eq!(again.past.put_aside, None);
    assert_eq!(again.now.joined, Some((NEXT.into(), QueueJoinedBy::Itself)));
}

#[test]
fn only_a_refused_merge_and_a_lost_answer_still_hold_one() {
    let kinds = [
        (QueueHeldKind::MergeRefused, true),
        (QueueHeldKind::AnswerLost, true),
        (QueueHeldKind::SentBackTwice, false),
        (QueueHeldKind::NothingToMerge, false),
        (QueueHeldKind::BuildRefused, false),
        (QueueHeldKind::NoLanding, false),
        (QueueHeldKind::OtherTree, false),
    ];
    for (kind, stands) in kinds {
        let past = told(&[joined(HEAD), held(3, kind)]).past;
        assert_eq!(past.standing(HEAD).is_some(), stands, "{kind:?}");
        assert_eq!(past.next(), 4, "{kind:?}");
    }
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
        sent,
        Step::MergeRecorded {
            head: HEAD.into(),
            sha: TIP.into(),
        },
    ])
    .past;
    first.add(&second);
    assert_eq!((first.next(), first.joins), (5, 2));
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
    let aside = gone.past.standing(HEAD).unwrap();
    assert_eq!(aside.key(), "answer-lost:5");
    assert_eq!(aside.words, "GitHub did not say whether it merged.");
    assert_eq!(gone.past.standing(NEXT), None);
    let mut again = steps.to_vec();
    again.push(joined(HEAD));
    assert_eq!(told(&again).past.standing(HEAD), None);
    let mut unsent = steps.to_vec();
    unsent.drain(4..6);
    assert_eq!(told(&unsent).past.standing(HEAD), None);
}
