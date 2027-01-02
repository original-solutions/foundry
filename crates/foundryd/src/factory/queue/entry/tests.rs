use super::*;
use crate::factory::council::{CheckState, Ruleset};

mod the_project;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const OLD: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn check(name: &str, state: Option<CheckState>) -> RequiredCheck {
    RequiredCheck {
        name: name.into(),
        state,
        bound: true,
        branch_gone: false,
    }
}

fn pass() -> GatePass {
    GatePass {
        attempt: 1,
        head: HEAD.into(),
        reviewed: true,
    }
}

fn ready() -> Facts {
    Facts {
        standing: Standing {
            own: Some(true),
            open: Some(true),
            draft: Some(false),
            same_repo: Some(true),
            targets_default: Some(true),
        },
        head: Some(HEAD.into()),
        issue_closed: Some(false),
        round_waiting: false,
        pass: Some(pass()),
        review: Review::Council,
        checks: Some(vec![check("lint", Some(CheckState::Green))]),
        changes_requested: Some(0),
        fault: None,
    }
}

fn with(change: impl FnOnce(&mut Facts)) -> Facts {
    let mut facts = ready();
    change(&mut facts);
    facts
}

fn press(head: &str, waives: &[&str]) -> Press {
    Press {
        head: head.into(),
        waives: waives.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn auto(facts: &Facts) -> Answer {
    judge(facts, Mode::Auto, None)
}

fn holds(answer: Answer) -> Vec<Hold> {
    match answer {
        Answer::In => vec![],
        Answer::Held { holds } => holds,
        Answer::Out { why } => panic!("out: {why}"),
    }
}

#[test]
fn a_pull_request_that_meets_every_condition_is_in_under_auto() {
    assert_eq!(auto(&ready()), Answer::In);
}

#[test]
fn each_condition_that_fails_or_cannot_be_read_puts_it_out_with_its_reason() {
    type Change = fn(&mut Facts);
    let cases: Vec<(Change, &str)> = vec![
        (
            |f| f.standing.own = Some(false),
            "the pull request is not the factory's own",
        ),
        (
            |f| f.standing.open = Some(false),
            "the pull request is closed",
        ),
        (
            |f| f.standing.draft = Some(true),
            "the pull request is a draft",
        ),
        (
            |f| f.standing.same_repo = Some(false),
            "the pull request comes from another repository",
        ),
        (
            |f| f.standing.targets_default = Some(false),
            "the pull request does not target the default branch",
        ),
        (
            |f| f.standing = Standing::default(),
            "the pull request could not be read",
        ),
        (|f| f.issue_closed = Some(true), "the issue is closed"),
        (|f| f.issue_closed = None, "the issue could not be read"),
        (|f| f.pass = None, "the run is not at its open pull request"),
        (
            |f| f.round_waiting = true,
            "a round of feedback or a conflict is waiting",
        ),
        (
            |f| f.head = Some(OLD.into()),
            "the head is not the one the gate passed",
        ),
        (|f| f.head = None, "the head is not the one the gate passed"),
        (
            |f| f.pass.as_mut().unwrap().reviewed = false,
            "the project's review has not passed the head",
        ),
        (
            |f| f.checks = Some(vec![check("lint", Some(CheckState::Red))]),
            "the required check lint failed",
        ),
        (
            |f| {
                f.checks = Some(vec![check(
                    "lint",
                    Some(CheckState::Pending {
                        within_checks_minutes: true,
                    }),
                )]);
            },
            "the required check lint has not finished",
        ),
        (
            |f| f.checks = Some(vec![check("lint", None)]),
            "the required check lint could not be read",
        ),
        (
            |f| f.checks.as_mut().unwrap()[0].bound = false,
            "the required check lint is not from a workflow run of this pull request",
        ),
        (|f| f.checks = None, "the required checks could not be read"),
        (
            |f| f.changes_requested = Some(1),
            "a review requests changes",
        ),
        (
            |f| f.changes_requested = None,
            "the pull request's reviews could not be read",
        ),
    ];
    for (change, why) in cases {
        let facts = with(change);
        let pressed = press(HEAD, &["press"]);
        for (mode, press) in [
            (Mode::Auto, None),
            (Mode::Auto, Some(&pressed)),
            (Mode::Press, None),
            (Mode::Press, Some(&pressed)),
        ] {
            assert_eq!(
                judge(&facts, mode, press),
                Answer::Out { why: why.into() },
                "{mode:?} {press:?}"
            );
        }
    }
}

#[test]
fn the_head_is_the_same_whatever_the_case_of_its_letters() {
    let facts = with(|facts| facts.head = Some(HEAD.to_uppercase()));
    assert_eq!(auto(&facts), Answer::In);
}

fn waits(key: &str, text: &str) -> Vec<Hold> {
    vec![Hold {
        key: key.into(),
        text: text.into(),
    }]
}

fn waits_for_a_press() -> Vec<Hold> {
    waits("press", "Ready. Add it to the queue to merge it.")
}

fn unreviewed() -> Facts {
    with(|facts| {
        facts.review = Review::Off;
        facts.pass.as_mut().unwrap().reviewed = false;
    })
}

#[test]
fn a_project_with_no_review_waits_for_a_press_under_auto() {
    let facts = unreviewed();
    let held = waits(
        "review-off",
        "The project has `review: off`, so no review has read its diff.",
    );
    assert_eq!(holds(auto(&facts)), held);
    let of_the_old_head = press(OLD, &["review-off"]);
    assert_eq!(
        holds(judge(&facts, Mode::Auto, Some(&of_the_old_head))),
        held
    );
}

#[test]
fn under_press_all_it_waits_for_is_a_press() {
    for facts in [ready(), unreviewed()] {
        assert_eq!(holds(judge(&facts, Mode::Press, None)), waits_for_a_press());
    }
}

#[test]
fn one_press_on_the_head_lets_it_join_whatever_the_press_names() {
    let presses = [
        press(HEAD, &[]),
        press(HEAD, &["press"]),
        press(&HEAD.to_uppercase(), &["anything"]),
    ];
    for facts in [ready(), unreviewed()] {
        for mode in [Mode::Press, Mode::Auto] {
            for pressed in &presses {
                assert_eq!(
                    judge(&facts, mode, Some(pressed)),
                    Answer::In,
                    "{mode:?} {pressed:?}"
                );
            }
        }
    }
}

#[test]
fn a_press_on_another_head_does_not_let_the_new_one_join() {
    let pressed = press(OLD, &["press"]);
    assert_eq!(
        holds(judge(&ready(), Mode::Press, Some(&pressed))),
        waits_for_a_press()
    );
}

#[test]
fn a_ruleset_condition_is_a_reason_with_no_prefix_and_no_full_stop() {
    let silent = Ruleset {
        name: "main".into(),
        current_user_can_bypass: None,
    };
    assert_eq!(
        lacks(council::bypass_condition(Some(&[silent]))).unwrap(),
        "the ruleset main does not say whether the merging login can bypass it"
    );
}

mod failed_checks {
    use super::*;

    const PENDING: CheckState = CheckState::Pending {
        within_checks_minutes: true,
    };

    fn of(states: &[Option<CheckState>]) -> Facts {
        let checks = states
            .iter()
            .zip(["lint", "test", "web"])
            .map(|(state, name)| check(name, state.clone()))
            .collect();
        with(|facts| facts.checks = Some(checks))
    }

    #[test]
    fn a_check_that_failed_says_so_once_every_required_check_has_ended() {
        let (green, red) = (Some(CheckState::Green), Some(CheckState::Red));
        for (states, failed) in [
            (vec![red.clone()], true),
            (vec![green.clone(), red.clone()], true),
            (vec![red.clone(), red.clone()], true),
            (vec![green], false),
            (vec![Some(PENDING)], false),
            (vec![red.clone(), Some(PENDING)], false),
            (vec![Some(PENDING), red.clone()], false),
            (vec![red.clone(), None], false),
            (vec![None, red], false),
        ] {
            assert_eq!(checks_failed(&of(&states)), failed, "{states:?}");
        }
    }

    #[test]
    fn a_card_that_is_out_for_another_reason_first_does_not_say_a_check_failed() {
        let red = || of(&[Some(CheckState::Red)]);
        let changes: [fn(&mut Facts); 7] = [
            |f| f.head = Some(OLD.into()),
            |f| f.issue_closed = Some(true),
            |f| f.pass = None,
            |f| f.round_waiting = true,
            |f| f.standing.draft = Some(true),
            |f| f.pass.as_mut().unwrap().reviewed = false,
            |f| f.checks.as_mut().unwrap()[0].bound = false,
        ];
        for (at, change) in changes.into_iter().enumerate() {
            let mut facts = red();
            change(&mut facts);
            assert!(!checks_failed(&facts), "{at}");
        }
        assert!(!checks_failed(&with(|facts| facts.checks = None)));
        assert!(checks_failed(&red()));
    }
}
