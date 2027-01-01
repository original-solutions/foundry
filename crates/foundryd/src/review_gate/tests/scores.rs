use super::super::finding::Severity::{Action, Blocker, Nit};
use super::super::score::score;

#[test]
fn two_blockers_or_more_score_one() {
    assert_eq!(score([Blocker, Blocker]), 1);
    assert_eq!(score([Blocker, Action, Blocker, Nit, Blocker]), 1);
}

#[test]
fn one_blocker_scores_two() {
    assert_eq!(score([Blocker]), 2);
    assert_eq!(score([Action, Action, Blocker, Action, Nit]), 2);
}

#[test]
fn three_actions_or_more_score_three() {
    assert_eq!(score([Action, Action, Action]), 3);
    assert_eq!(score([Action, Action, Action, Nit, Action]), 3);
}

#[test]
fn one_or_two_actions_score_four() {
    assert_eq!(score([Action]), 4);
    assert_eq!(score([Nit, Action, Action]), 4);
}

#[test]
fn no_blocker_and_no_action_score_five() {
    assert_eq!(score([]), 5);
    assert_eq!(score([Nit]), 5);
    assert_eq!(score([Nit; 9]), 5);
}

#[test]
fn a_blocker_or_an_action_more_never_raises_the_score() {
    let kinds = [Nit, Action, Blocker];
    for shape in 0..3_usize.pow(6) {
        for length in 0..=6 {
            let list: Vec<_> = (0..length)
                .map(|at| kinds[shape / 3_usize.pow(at) % 3])
                .collect();
            let before = score(list.clone());
            for more in [Action, Blocker] {
                let after = score(list.iter().copied().chain([more]));
                assert!(
                    after <= before,
                    "{list:?} and {more:?}: {before} to {after}"
                );
            }
            assert_eq!(score(list.iter().copied().chain([Nit])), before);
        }
    }
}
