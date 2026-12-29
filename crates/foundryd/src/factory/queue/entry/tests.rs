use foundry_proto::factory::RunId;

use super::*;
use crate::factory::council::{CheckState, Ruleset};
use crate::factory::github::read::{ComparedFile, Word};

mod the_project;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const OLD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const WAITING: &str = "press";

fn file(path: &str) -> FileFact {
    FileFact {
        old_path: path.into(),
        new_path: path.into(),
        old_mode: "100644".into(),
        new_mode: "100644".into(),
        status: 'M',
        additions: Some(1),
        deletions: Some(1),
    }
}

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
        needs_person: Some(vec![]),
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
        unresolved_threads: Some(0),
        changes_requested: Some(0),
        words: Some(WordsRead {
            words: vec![],
            ready_shown: true,
        }),
        files: Some(vec![file("src/lib.rs")]),
        protected: vec!["src/auth".into()],
        merge_problems: vec![],
        rulings: vec![],
        fault: None,
    }
}

fn with(change: impl FnOnce(&mut Facts)) -> Facts {
    let mut facts = ready();
    change(&mut facts);
    facts
}

fn needs(criterion: &str, what: &str) -> NeedsPerson {
    NeedsPerson {
        criterion: criterion.into(),
        what: what.into(),
    }
}

fn word(key: &str) -> Word {
    Word {
        key: key.into(),
        text: format!("An instructor wrote {key}."),
    }
}

fn settled(attempt: u32, ruling: u32, finding: &str) -> SettledByRuling {
    SettledByRuling {
        run: RunId::new("rawphp/softfac", 8, attempt).unwrap(),
        ruling,
        finding: finding.into(),
    }
}

fn problem(field: &str, reason: &str) -> MergeNote {
    MergeNote {
        field: field.into(),
        reason: reason.into(),
    }
}

fn press(head: &str, waives: &[&str]) -> Press {
    Press {
        head: head.into(),
        waives: waives.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn auto(facts: &Facts) -> Answer {
    judge(facts, Mode::Auto, None, Candidate::None)
}

fn holds(answer: Answer) -> Vec<Hold> {
    match answer {
        Answer::In => vec![],
        Answer::Held { holds } => holds,
        Answer::Out { why } => panic!("out: {why}"),
    }
}

fn keys(answer: Answer) -> Vec<String> {
    holds(answer).into_iter().map(|hold| hold.key).collect()
}

fn compared(paths: &[&str], complete: bool) -> Comparison {
    Comparison {
        files: paths
            .iter()
            .map(|path| ComparedFile {
                filename: (*path).into(),
                previous_filename: None,
                status: "modified".into(),
            })
            .collect(),
        complete,
        holds_base: true,
    }
}

fn everything() -> Facts {
    with(|facts| {
        facts.files = Some(vec![file("src/auth/key.rs")]);
        facts.pass.as_mut().unwrap().needs_person = Some(vec![needs("It works.", "open the page")]);
        facts.words.as_mut().unwrap().words = vec![word("comment:5@one")];
        facts.rulings = vec![settled(1, 2, "c1")];
    })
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
            |f| f.unresolved_threads = Some(1),
            "the pull request has an unresolved review thread",
        ),
        (
            |f| f.unresolved_threads = None,
            "the pull request's review threads could not be read",
        ),
        (
            |f| f.changes_requested = Some(1),
            "a review requests changes",
        ),
        (
            |f| f.changes_requested = None,
            "the pull request's reviews could not be read",
        ),
        (
            |f| f.words = None,
            "what the instructors wrote could not be read",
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
                judge(&facts, mode, press, Candidate::None),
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

#[test]
fn a_project_with_no_review_has_a_hold_in_place_of_a_reviewed_head() {
    let facts = with(|facts| {
        facts.review = Review::Off;
        facts.pass.as_mut().unwrap().reviewed = false;
        facts.files = None;
    });
    assert_eq!(
        holds(auto(&facts)),
        [Hold {
            key: "review-off".into(),
            text: "The project has `review: off`, so no review has read its diff.".into(),
        }]
    );
    let pressed = press(HEAD, &["review-off"]);
    assert_eq!(
        judge(&facts, Mode::Auto, Some(&pressed), Candidate::None),
        Answer::In
    );
}

#[test]
fn all_four_holds_that_stand_are_given_each_with_a_key_and_a_text() {
    let found = holds(auto(&everything()));
    let texts: Vec<&str> = found.iter().map(|hold| hold.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "It changes the protected file src/auth/key.rs.",
            "The criterion \"It works.\" needs a person: open the page",
            "Ruling 2 of attempt 1 settled the finding c1.",
            "An instructor wrote comment:5@one.",
        ]
    );
    let keys: BTreeSet<&str> = found.iter().map(|hold| hold.key.as_str()).collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.contains("path:src/auth/key.rs"));
    assert!(keys.contains("ruling:rawphp__softfac__8__1:2:c1"));
    assert!(keys.contains("comment:5@one"));
}

#[test]
fn each_of_the_four_holds_stands_alone() {
    type Change = fn(&mut Facts);
    let cases: Vec<(Change, &str)> = vec![
        (
            |f| f.files = Some(vec![file(".github/workflows/check.yml")]),
            "path:.github/workflows/check.yml",
        ),
        (
            |f| {
                f.files = Some(vec![FileFact {
                    new_mode: "120000".into(),
                    ..file("src/link")
                }]);
            },
            "link:src/link",
        ),
        (
            |f| f.words.as_mut().unwrap().words = vec![word("body:8@two")],
            "body:8@two",
        ),
        (
            |f| f.rulings = vec![settled(3, 1, "c9")],
            "ruling:rawphp__softfac__8__3:1:c9",
        ),
    ];
    for (change, key) in cases {
        assert_eq!(keys(auto(&with(change))), [key]);
    }
}

#[test]
fn every_protected_path_criterion_and_ruling_has_a_key_of_its_own() {
    let facts = with(|facts| {
        facts.files = Some(vec![file("src/auth/a.rs"), file("src/auth/b.rs")]);
        facts.pass.as_mut().unwrap().needs_person = Some(vec![
            needs("It works.", "open the page"),
            needs("It works.", "read the mail"),
            needs("It is fast.", "open the page"),
        ]);
        facts.rulings = vec![
            settled(1, 1, "c1"),
            settled(1, 2, "c1"),
            settled(2, 1, "c1"),
        ];
    });
    assert_eq!(keys(auto(&facts)).len(), 8);
}

#[test]
fn a_text_for_the_card_carries_no_control_character() {
    let facts = with(|facts| facts.files = Some(vec![file("src/auth/\u{1b}[31m\nkey")]));
    let found = holds(auto(&facts));
    assert_eq!(found.len(), 1);
    assert!(!found[0].text.chars().any(char::is_control), "{found:?}");
}

#[test]
fn a_press_waives_the_holds_it_names_and_leaves_the_others() {
    let facts = everything();
    let all = keys(auto(&facts));
    let judged = |waives: &[&str]| {
        keys(judge(
            &facts,
            Mode::Auto,
            Some(&press(HEAD, waives)),
            Candidate::None,
        ))
    };
    let named: Vec<&str> = all.iter().map(String::as_str).collect();
    assert!(judged(&named).is_empty());
    for left in &named {
        let waives: Vec<&str> = named.iter().copied().filter(|key| key != left).collect();
        assert_eq!(judged(&waives), [*left]);
    }
    assert_eq!(judged(&[]), all);
}

#[test]
fn on_a_new_head_nothing_is_waived() {
    let facts = everything();
    let all = keys(auto(&facts));
    let named: Vec<&str> = all.iter().map(String::as_str).collect();
    let old = press(OLD, &named);
    assert_eq!(
        keys(judge(&facts, Mode::Auto, Some(&old), Candidate::None)),
        all
    );
    assert_eq!(
        keys(judge(&facts, Mode::Press, Some(&old), Candidate::None)),
        [WAITING, "comment:5@one"]
    );
}

#[test]
fn a_new_comment_an_edited_one_and_a_later_ruling_hold_after_a_press() {
    let mut facts = everything();
    let all = keys(auto(&facts));
    let named: Vec<&str> = all.iter().map(String::as_str).collect();
    let pressed = press(HEAD, &named);
    facts.words.as_mut().unwrap().words = vec![word("comment:5@later"), word("comment:6@one")];
    facts.rulings.push(settled(1, 3, "c2"));
    assert_eq!(
        keys(judge(&facts, Mode::Auto, Some(&pressed), Candidate::None)),
        [
            "ruling:rawphp__softfac__8__1:3:c2",
            "comment:5@later",
            "comment:6@one"
        ]
    );
}

#[test]
fn under_press_a_pull_request_nobody_added_waits_with_the_words_beside_it() {
    assert_eq!(
        holds(judge(&ready(), Mode::Press, None, Candidate::None)),
        [Hold {
            key: WAITING.into(),
            text: "It waits to be added.".into(),
        }]
    );
    assert_eq!(
        keys(judge(&everything(), Mode::Press, None, Candidate::None)),
        [WAITING, "comment:5@one"]
    );
}

#[test]
fn after_a_press_only_words_it_did_not_name_and_the_candidates_paths_hold_it() {
    let facts = everything();
    let bare = press(HEAD, &[]);
    let named = press(&HEAD.to_uppercase(), &["comment:5@one"]);
    let candidate = compared(&["src/auth/key.rs", "src/auth/other.rs"], true);
    let judged = |press, candidate| keys(judge(&facts, Mode::Press, Some(press), candidate));
    assert_eq!(judged(&bare, Candidate::None), ["comment:5@one"]);
    assert!(judged(&named, Candidate::None).is_empty());
    assert_eq!(
        judged(&named, Candidate::Read(&candidate)),
        ["path:src/auth/other.rs"]
    );
}

#[test]
fn what_could_not_be_read_is_a_hold_under_press_too_until_a_press_names_it() {
    let facts = with(|facts| facts.files = None);
    let judged = |press: Option<&Press>| keys(judge(&facts, Mode::Press, press, Candidate::None));
    assert_eq!(judged(None), [WAITING, "unread:files"]);
    assert_eq!(judged(Some(&press(HEAD, &[]))), ["unread:files"]);
    assert!(judged(Some(&press(HEAD, &["unread:files"]))).is_empty());
}

#[test]
fn a_candidates_protected_path_the_reviewed_diff_did_not_touch_is_a_hold() {
    let facts = with(|facts| {
        facts.files = Some(vec![FileFact {
            old_path: "src/auth/old.rs".into(),
            ..file("src/lib.rs")
        }]);
    });
    let pressed = press(HEAD, &["path:src/auth/old.rs"]);
    let mut candidate = compared(&["src/auth/old.rs", "src/lib.rs", "src/auth/new.rs"], true);
    candidate.files.push(ComparedFile {
        filename: "src/moved.rs".into(),
        previous_filename: Some(".github/moved.yml".into()),
        status: "renamed".into(),
    });
    for mode in [Mode::Auto, Mode::Press] {
        let judged = |press: &Press| {
            keys(judge(
                &facts,
                mode,
                Some(press),
                Candidate::Read(&candidate),
            ))
        };
        assert_eq!(
            judged(&pressed),
            ["path:src/auth/new.rs", "path:.github/moved.yml"],
            "{mode:?}"
        );
        let all = press(
            HEAD,
            &[
                "path:src/auth/old.rs",
                "path:src/auth/new.rs",
                "path:.github/moved.yml",
            ],
        );
        assert!(judged(&all).is_empty(), "{mode:?}");
    }
    let text = &holds(judge(
        &facts,
        Mode::Auto,
        Some(&pressed),
        Candidate::Read(&candidate),
    ))[0]
        .text;
    assert_eq!(
        text,
        "Merged with the default branch, it changes the protected file src/auth/new.rs, which its own diff does not."
    );
}

#[test]
fn a_candidates_path_is_not_compared_with_a_diff_whose_files_are_not_known() {
    let facts = with(|facts| facts.files = None);
    let candidate = compared(&["src/auth/new.rs"], true);
    let found = holds(judge(&facts, Mode::Auto, None, Candidate::Read(&candidate)));
    assert_eq!(
        found.last(),
        Some(&Hold {
            key: "path:src/auth/new.rs".into(),
            text: "Merged with the default branch, it changes the protected file src/auth/new.rs."
                .into(),
        })
    );
}

#[test]
fn a_review_gate_pass_that_left_no_files_says_protected_files_were_not_checked() {
    for review in [Review::ReviewGate, Review::Shadow] {
        let facts = with(|facts| {
            facts.review = review;
            facts.files = None;
        });
        assert_eq!(
            holds(auto(&facts)),
            [Hold {
                key: "unrecorded:files".into(),
                text: "Its review left no record of the files it read, so protected files were not checked.".into(),
            }],
            "{review:?}"
        );
        let pressed = press(HEAD, &["unrecorded:files"]);
        assert_eq!(
            judge(&facts, Mode::Auto, Some(&pressed), Candidate::None),
            Answer::In
        );
    }
}

#[test]
fn a_candidate_list_that_is_cut_off_or_unread_is_a_hold_with_its_own_key() {
    let cut = compared(&["src/auth/new.rs"], false);
    for (candidate, keyed) in [
        (Candidate::Unread, vec!["candidate-unread"]),
        (
            Candidate::Read(&cut),
            vec!["path:src/auth/new.rs", "candidate-unread"],
        ),
    ] {
        assert_eq!(
            keys(judge(&ready(), Mode::Auto, None, candidate)),
            keyed,
            "{candidate:?}"
        );
        let pressed = press(HEAD, &keyed);
        for mode in [Mode::Auto, Mode::Press] {
            assert_eq!(
                judge(&ready(), mode, Some(&pressed), candidate),
                Answer::In,
                "{mode:?} {candidate:?}"
            );
        }
    }
}

#[test]
fn facts_a_receipt_or_a_merge_block_that_cannot_be_read_is_a_hold_a_press_waives() {
    type Change = fn(&mut Facts);
    let cases: Vec<(Change, &str, &str)> = vec![
        (
            |f| f.files = None,
            "unread:files",
            "The files its review read could not be read.",
        ),
        (
            |f| f.pass.as_mut().unwrap().needs_person = None,
            "unread:receipt",
            "The criteria that need a person could not be read.",
        ),
        (
            |f| f.merge_problems = vec![problem("factory.merge", "must be a mapping")],
            "merge-block:factory.merge:must be a mapping",
            "`factory.merge` in `.dw/config.yml` could not be read: must be a mapping.",
        ),
        (
            |f| f.words.as_mut().unwrap().ready_shown = false,
            "ready-not-shown",
            READY_NOT_SHOWN,
        ),
    ];
    for (change, key, text) in cases {
        let facts = with(change);
        assert_eq!(
            holds(auto(&facts)),
            [Hold {
                key: key.into(),
                text: text.into(),
            }]
        );
        let judged = |head| {
            judge(
                &facts,
                Mode::Auto,
                Some(&press(head, &[key])),
                Candidate::None,
            )
        };
        assert_eq!(judged(HEAD), Answer::In, "{key}");
        assert_eq!(keys(judged(OLD)), [key]);
    }
}

#[test]
fn words_keep_their_own_keys_where_github_does_not_show_when_the_issue_was_ready() {
    let facts = with(|facts| {
        facts.words = Some(WordsRead {
            words: vec![word("comment:5@one"), word("body:8@two")],
            ready_shown: false,
        });
    });
    assert_eq!(
        keys(auto(&facts)),
        ["comment:5@one", "body:8@two", "ready-not-shown"]
    );
    let pressed = press(HEAD, &["ready-not-shown"]);
    assert_eq!(
        keys(judge(&facts, Mode::Auto, Some(&pressed), Candidate::None)),
        ["comment:5@one", "body:8@two"]
    );
}

#[test]
fn no_press_lets_unread_words_through() {
    let facts = with(|facts| facts.words = None);
    let pressed = press(HEAD, &["press", "ready-not-shown", "unread:words"]);
    assert_eq!(
        judge(&facts, Mode::Auto, Some(&pressed), Candidate::None),
        Answer::Out {
            why: "what the instructors wrote could not be read".into()
        }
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
