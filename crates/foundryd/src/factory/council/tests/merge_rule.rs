use std::path::Path;
use std::process::Command;

use super::super::*;
use tempfile::TempDir;

type Change = fn(&mut MergeFacts);

struct Entry<'a> {
    old_mode: &'a str,
    new_mode: &'a str,
    status: &'a str,
    paths: &'a [&'a str],
    count: &'a str,
}

fn entry<'a>(
    old_mode: &'a str,
    new_mode: &'a str,
    status: &'a str,
    paths: &'a [&'a str],
    count: &'a str,
) -> Entry<'a> {
    Entry {
        old_mode,
        new_mode,
        status,
        paths,
        count,
    }
}

fn stream(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        out.extend(
            format!(
                ":{} {} 1111111 2222222 {}\0",
                e.old_mode, e.new_mode, e.status
            )
            .bytes(),
        );
        for path in e.paths {
            out.extend(path.bytes());
            out.push(0);
        }
    }
    for e in entries {
        if e.paths.len() == 2 {
            out.extend(format!("{}\t\0{}\0{}\0", e.count, e.paths[0], e.paths[1]).bytes());
        } else {
            out.extend(format!("{}\t{}\0", e.count, e.paths[0]).bytes());
        }
    }
    out
}

fn modified(path: &str, additions: u64, deletions: u64) -> Vec<u8> {
    stream(&[entry(
        "100644",
        "100644",
        "M",
        &[path],
        &format!("{additions}\t{deletions}"),
    )])
}

fn seat(win: Win, risk: Risk) -> SeatVerdict {
    seat_on(CouncilLens::Correctness, win, risk)
}

fn seat_on(lens: CouncilLens, win: Win, risk: Risk) -> SeatVerdict {
    SeatVerdict { lens, win, risk }
}

fn one_per_lens(seats: Vec<SeatVerdict>) -> Vec<SeatVerdict> {
    seats
        .into_iter()
        .zip(CouncilLens::ALL)
        .map(|(seat, lens)| SeatVerdict { lens, ..seat })
        .collect()
}

fn check(name: &str, state: Option<CheckState>, bound: bool) -> RequiredCheck {
    RequiredCheck {
        name: name.to_owned(),
        state,
        bound,
        branch_gone: false,
    }
}

fn ruleset(name: &str, bypass: Option<&str>) -> Ruleset {
    Ruleset {
        name: name.to_owned(),
        current_user_can_bypass: bypass.map(str::to_owned),
    }
}

fn all_hold() -> MergeFacts {
    MergeFacts {
        clean_pass: Some(true),
        seats: Some(one_per_lens(vec![seat(Win::High, Risk::Low); 3])),
        every_seat_ran: true,
        ci_attempt: Some(true),
        built_on_vims: Some(false),
        checks: Some(vec![check("build", Some(CheckState::Green), true)]),
        settled_by_person_or_ruling: Some(false),
        diff_facts: Some(modified("src/lib.rs", 3, 1)),
        protected: vec!["src/auth".to_owned()],
        max_lines: 400,
        own: Some(true),
        open: Some(true),
        draft: Some(false),
        same_repo: Some(true),
        targets_default: Some(true),
        base_is_tip: Some(true),
        rules_require_checks_and_up_to_date: Some(true),
        rulesets: Some(vec![ruleset("main", Some("never"))]),
        mergeable: Some(Mergeable::Clean),
        unresolved_threads: Some(0),
        changes_requested: Some(0),
        factory_paused: Some(false),
        factory_switch_on: Some(true),
        coordinator_paused: Some(false),
        needs_person: Some(0),
        head_moved: false,
    }
}

fn sentence(words: &str) -> String {
    format!("{NOT_MERGED}{words}")
}

fn only_condition(facts: &MergeFacts, n: usize, expected: Condition) {
    for (i, got) in conditions(facts).iter().enumerate() {
        if i + 1 == n {
            assert_eq!(got, &expected, "condition {n}");
        } else {
            assert_eq!(got, &Condition::Holds, "condition {}", i + 1);
        }
    }
}

fn only_fails(facts: &MergeFacts, n: usize, words: &str) {
    only_condition(facts, n, Condition::Fails(sentence(words)));
    assert_eq!(
        decide(facts),
        Decision::Fails {
            condition: n,
            words: sentence(words)
        }
    );
}

fn facts_with(change: impl FnOnce(&mut MergeFacts)) -> MergeFacts {
    let mut facts = all_hold();
    change(&mut facts);
    facts
}

fn failing(n: usize, words: &str, change: impl FnOnce(&mut MergeFacts)) {
    only_fails(&facts_with(change), n, words);
}

#[test]
fn every_condition_holds_and_the_decision_is_merge() {
    let facts = all_hold();
    assert!(conditions(&facts).iter().all(|c| c == &Condition::Holds));
    assert_eq!(decide(&facts), Decision::Merge);
}

#[test]
fn condition_1_fails_when_the_pass_was_not_the_first_turn() {
    failing(
        1,
        "the council passed on its second turn, not its first.",
        |f| f.clean_pass = Some(false),
    );
}

#[test]
fn condition_2_names_the_worst_risk_before_the_win() {
    let cases: Vec<(Vec<SeatVerdict>, &str)> = vec![
        (
            vec![
                seat(Win::High, Risk::Low),
                seat(Win::Low, Risk::Medium),
                seat(Win::Medium, Risk::High),
            ],
            "a seat rated the risk high.",
        ),
        (
            vec![
                seat(Win::High, Risk::Low),
                seat(Win::Low, Risk::Medium),
                seat(Win::High, Risk::Low),
            ],
            "a seat rated the risk medium.",
        ),
        (
            vec![
                seat(Win::High, Risk::Low),
                seat(Win::Medium, Risk::Low),
                seat(Win::Low, Risk::Low),
            ],
            "a seat rated the win low.",
        ),
        (
            vec![
                seat(Win::High, Risk::Low),
                seat(Win::Medium, Risk::Low),
                seat(Win::High, Risk::Low),
            ],
            "a seat rated the win medium.",
        ),
    ];
    for (seats, words) in cases {
        failing(2, words, |f| f.seats = Some(one_per_lens(seats)));
    }
}

#[test]
fn condition_2_cannot_be_read_from_no_seat_at_all() {
    for seats in [None, Some(Vec::new())] {
        failing(2, "the seats' verdicts could not be read.", |f| {
            f.seats = seats;
        });
    }
}

mod council_list {
    use super::*;

    const FIVE: [CouncilLens; 5] = [
        CouncilLens::Correctness,
        CouncilLens::Correctness,
        CouncilLens::ShippingRisk,
        CouncilLens::Intent,
        CouncilLens::Intent,
    ];

    fn sure(lenses: &[CouncilLens]) -> Vec<SeatVerdict> {
        lenses
            .iter()
            .map(|lens| seat_on(*lens, Win::High, Risk::Low))
            .collect()
    }

    #[test]
    fn condition_2_holds_for_any_count_that_covers_the_three_lenses() {
        let mut facts = all_hold();
        facts.seats = Some(sure(&FIVE));

        assert_eq!(decide(&facts), Decision::Merge);
    }

    #[test]
    fn condition_2_reads_every_seat_and_not_the_first_of_each_lens() {
        let mut seats = sure(&FIVE);
        seats[4].risk = Risk::Medium;

        failing(2, "a seat rated the risk medium.", |f| {
            f.seats = Some(seats)
        });
    }

    #[test]
    fn condition_2_names_the_first_lens_no_seat_had() {
        use CouncilLens::{Correctness, Intent, ShippingRisk};
        for (lenses, words) in [
            (
                vec![ShippingRisk, Intent, Intent],
                "No council seat had the correctness lens.",
            ),
            (
                vec![Correctness, Correctness, Correctness, Intent],
                "No council seat had the shipping risk lens.",
            ),
            (
                vec![Correctness, ShippingRisk],
                "No council seat had the intent lens.",
            ),
            (vec![Intent], "No council seat had the correctness lens."),
        ] {
            failing(2, words, |f| f.seats = Some(sure(&lenses)));
            failing(2, words, |f| {
                f.seats = Some(sure(&lenses));
                f.every_seat_ran = false;
            });
        }
    }

    #[test]
    fn a_listed_seat_that_did_not_run_keeps_it_for_a_person() {
        failing(2, "a council seat did not run.", |f| {
            f.seats = Some(sure(&CouncilLens::ALL));
            f.every_seat_ran = false;
        });
    }
}

#[test]
fn condition_3_fails_for_each_way_the_run_is_not_a_ci_attempt() {
    failing(3, "the run was not gated in CI.", |f| {
        f.ci_attempt = Some(false)
    });
    failing(3, "the run was built on Vims.", |f| {
        f.built_on_vims = Some(true)
    });
    failing(3, "the run was not gated in CI.", |f| {
        f.ci_attempt = Some(false);
        f.built_on_vims = Some(true);
    });
    failing(3, "no required check is set for the default branch.", |f| {
        f.checks = Some(vec![])
    });
}

#[test]
fn condition_3_fails_on_a_check_that_is_unbound_late_or_red() {
    failing(
        3,
        "the required check build is not from a workflow run of this pull request.",
        |f| f.checks = Some(vec![check("build", Some(CheckState::Green), false)]),
    );
    failing(3, "the required check build did not finish in time.", |f| {
        f.checks = Some(vec![check(
            "build",
            Some(CheckState::Pending {
                within_checks_minutes: false,
            }),
            true,
        )])
    });
    only_condition(
        &facts_with(|f| f.checks = Some(vec![check("build", Some(CheckState::Red), true)])),
        3,
        Condition::Fails(sentence("the required check build failed.")),
    );
}

#[test]
fn condition_3_reports_the_first_failing_check_in_order() {
    failing(3, "the required check b did not finish in time.", |f| {
        f.checks = Some(vec![
            check("a", Some(CheckState::Green), true),
            check(
                "b",
                Some(CheckState::Pending {
                    within_checks_minutes: false,
                }),
                true,
            ),
            check("c", Some(CheckState::Green), false),
        ])
    });
}

#[test]
fn condition_4_fails_when_a_finding_was_settled() {
    failing(
        4,
        "a finding on this pull request was settled by a person or a ruling.",
        |f| f.settled_by_person_or_ruling = Some(true),
    );
}

#[test]
fn condition_5_fails_on_a_protected_path_or_a_link() {
    failing(
        5,
        "the change touches the protected path .github/w.yml.",
        |f| f.diff_facts = Some(modified(".github/w.yml", 1, 0)),
    );
    failing(
        5,
        "the change touches the protected path src/auth/x.rs.",
        |f| f.diff_facts = Some(modified("src/auth/x.rs", 1, 0)),
    );
    failing(
        5,
        "the change touches a symlink or submodule at link.",
        |f| f.diff_facts = Some(stream(&[entry("000000", "120000", "A", &["link"], "1\t0")])),
    );
    failing(
        5,
        "the change touches a symlink or submodule at sub.",
        |f| f.diff_facts = Some(stream(&[entry("000000", "160000", "A", &["sub"], "1\t0")])),
    );
}

#[test]
fn condition_6_fails_over_the_limit_or_on_a_binary_file() {
    failing(6, "the change is 401 lines, over the limit of 400.", |f| {
        f.diff_facts = Some(stream(&[
            entry("100644", "100644", "M", &["src/a.rs"], "150\t50"),
            entry("100644", "100644", "M", &["src/b.rs"], "100\t101"),
        ]))
    });
    failing(6, "the change includes the binary file bin.dat.", |f| {
        f.diff_facts = Some(stream(&[
            entry("100644", "100644", "M", &["src/a.rs"], "1\t1"),
            entry("000000", "100644", "A", &["bin.dat"], "-\t-"),
        ]))
    });
}

#[test]
fn condition_6_holds_at_exactly_the_limit_and_counts_a_binary_as_nothing() {
    let facts = facts_with(|f| {
        f.diff_facts = Some(stream(&[
            entry("100644", "100644", "M", &["src/a.rs"], "300\t50"),
            entry("100644", "100644", "M", &["src/b.rs"], "25\t25"),
        ]))
    });
    assert_eq!(decide(&facts), Decision::Merge);
    let over = facts_with(|f| {
        f.max_lines = 399;
        f.diff_facts = Some(modified("src/a.rs", 200, 200));
    });
    assert_eq!(
        conditions(&over)[5],
        Condition::Fails(sentence("the change is 400 lines, over the limit of 399."))
    );
    let lines_win = facts_with(|f| {
        f.max_lines = 10;
        f.diff_facts = Some(stream(&[
            entry("100644", "100644", "M", &["src/a.rs"], "20\t0"),
            entry("000000", "100644", "A", &["bin.dat"], "-\t-"),
        ]))
    });
    assert_eq!(
        conditions(&lines_win)[5],
        Condition::Fails(sentence("the change is 20 lines, over the limit of 10."))
    );
}

#[test]
fn condition_7_fails_for_each_way_the_pull_request_is_not_eligible() {
    failing(7, "the pull request is not the factory's own.", |f| {
        f.own = Some(false)
    });
    failing(7, "the pull request is closed.", |f| f.open = Some(false));
    failing(7, "the pull request is a draft.", |f| f.draft = Some(true));
    failing(7, "the pull request comes from another repository.", |f| {
        f.same_repo = Some(false)
    });
    failing(
        7,
        "the pull request does not target the default branch.",
        |f| f.targets_default = Some(false),
    );
}

#[test]
fn condition_8_fails_for_the_base_the_rules_and_each_ruleset() {
    failing(8, "the default branch moved after the review.", |f| {
        f.base_is_tip = Some(false)
    });
    failing(
        8,
        "the default branch has no ruleset requiring checks and up-to-date branches.",
        |f| f.rules_require_checks_and_up_to_date = Some(false),
    );
    failing(
        8,
        "the default branch has no ruleset requiring checks and up-to-date branches.",
        |f| f.rulesets = Some(vec![]),
    );
    for bypass in ["always", "pull_requests_only", "exempt", "Never", ""] {
        failing(
            8,
            "the ruleset main can be bypassed by the merging login.",
            |f| f.rulesets = Some(vec![ruleset("main", Some(bypass))]),
        );
    }
    failing(
        8,
        "the ruleset main does not say whether the merging login can bypass it.",
        |f| f.rulesets = Some(vec![ruleset("main", None)]),
    );
    failing(
        8,
        "the ruleset second can be bypassed by the merging login.",
        |f| {
            f.rulesets = Some(vec![
                ruleset("first", Some("never")),
                ruleset("second", Some("always")),
                ruleset("third", None),
            ])
        },
    );
}

#[test]
fn condition_9_fails_on_a_conflict_and_after_three_reads() {
    failing(9, "GitHub reports a merge conflict.", |f| {
        f.mergeable = Some(Mergeable::Conflicting)
    });
    for passes in [3, 4, 100] {
        failing(
            9,
            "GitHub did not say the pull request is mergeable after three reads.",
            |f| f.mergeable = Some(Mergeable::Unknown { passes }),
        );
    }
}

#[test]
fn condition_10_fails_on_a_thread_or_a_review_asking_for_changes() {
    failing(
        10,
        "the pull request has an unresolved review thread.",
        |f| f.unresolved_threads = Some(2),
    );
    failing(10, "a review requests changes.", |f| {
        f.changes_requested = Some(1)
    });
    failing(
        10,
        "the pull request has an unresolved review thread.",
        |f| {
            f.unresolved_threads = Some(1);
            f.changes_requested = Some(1);
        },
    );
}

mod criteria_that_need_a_person {
    use super::*;

    #[test]
    fn none_meets_condition_12_and_the_change_merges() {
        let facts = facts_with(|f| f.needs_person = Some(0));
        only_condition(&facts, 12, Condition::Holds);
        assert_eq!(decide(&facts), Decision::Merge);
    }

    #[test]
    fn one_or_more_fails_condition_12_and_says_how_many() {
        failing(12, "1 acceptance criterion needs a person.", |f| {
            f.needs_person = Some(1)
        });
        failing(12, "2 acceptance criteria need a person.", |f| {
            f.needs_person = Some(2)
        });
        failing(12, "11 acceptance criteria need a person.", |f| {
            f.needs_person = Some(11)
        });
    }

    #[test]
    fn a_count_that_cannot_be_read_fails_condition_12() {
        failing(
            12,
            "the criteria that need a person could not be read.",
            |f| f.needs_person = None,
        );
    }

    #[test]
    fn it_fails_over_a_condition_that_waits() {
        let facts = facts_with(|f| {
            f.factory_paused = Some(true);
            f.needs_person = Some(1);
        });
        assert_eq!(
            decide(&facts),
            Decision::Fails {
                condition: 12,
                words: sentence("1 acceptance criterion needs a person.")
            }
        );
    }
}

#[test]
fn missing_evidence_fails_its_condition_with_the_could_not_read_sentence() {
    let cases: Vec<(usize, &str, Change)> = vec![
        (1, "the council's pass", |f| f.clean_pass = None),
        (2, "the seats' verdicts", |f| f.seats = None),
        (3, "the run's gate", |f| f.ci_attempt = None),
        (3, "the run's machine", |f| f.built_on_vims = None),
        (3, "the required checks", |f| f.checks = None),
        (3, "the required check build", |f| {
            f.checks = Some(vec![check("build", None, true)])
        }),
        (4, "the pull request's findings", |f| {
            f.settled_by_person_or_ruling = None
        }),
        (7, "the pull request", |f| f.own = None),
        (7, "the pull request", |f| f.open = None),
        (7, "the pull request", |f| f.draft = None),
        (7, "the pull request", |f| f.same_repo = None),
        (7, "the pull request", |f| f.targets_default = None),
        (8, "the default branch's tip", |f| f.base_is_tip = None),
        (8, "the default branch's rules", |f| {
            f.rules_require_checks_and_up_to_date = None
        }),
        (8, "the rulesets", |f| f.rulesets = None),
        (9, "GitHub's mergeability", |f| f.mergeable = None),
        (10, "the pull request's review threads", |f| {
            f.unresolved_threads = None
        }),
        (10, "the pull request's reviews", |f| {
            f.changes_requested = None
        }),
        (11, "the factory pause", |f| f.factory_paused = None),
        (11, "the project's Factory switch", |f| {
            f.factory_switch_on = None
        }),
        (11, "the pause on this machine", |f| {
            f.coordinator_paused = None
        }),
        (12, "the criteria that need a person", |f| {
            f.needs_person = None
        }),
    ];
    for (n, what, change) in cases {
        failing(n, &format!("{what} could not be read."), change);
    }
}

#[test]
fn a_missing_or_unreadable_diff_fails_conditions_5_and_6() {
    let unreadable: Vec<Option<Vec<u8>>> = vec![
        None,
        Some(b":100644 100644 1 2 M\0src/a.rs\0".to_vec()),
        Some(vec![0xff, 0]),
    ];
    for diff in unreadable {
        let facts = facts_with(|f| f.diff_facts = diff);
        let got = conditions(&facts);
        let expected = Condition::Fails(sentence("the change's file list could not be read."));
        assert_eq!(got[4], expected);
        assert_eq!(got[5], expected);
        for (i, c) in got.iter().enumerate() {
            if i != 4 && i != 5 {
                assert_eq!(c, &Condition::Holds, "condition {}", i + 1);
            }
        }
        assert_eq!(
            decide(&facts),
            Decision::Fails {
                condition: 5,
                words: sentence("the change's file list could not be read.")
            }
        );
    }
}

#[test]
fn the_waits_are_a_pending_check_unknown_mergeability_and_each_pause() {
    let pending = facts_with(|f| {
        f.checks = Some(vec![
            check("lint", Some(CheckState::Green), true),
            check(
                "build",
                Some(CheckState::Pending {
                    within_checks_minutes: true,
                }),
                true,
            ),
        ])
    });
    only_condition(
        &pending,
        3,
        Condition::Waits("the required check build".into()),
    );
    assert_eq!(
        decide(&pending),
        Decision::Waits {
            wait: "the required check build".into()
        }
    );
    for passes in 0..=2 {
        let facts = facts_with(|f| f.mergeable = Some(Mergeable::Unknown { passes }));
        only_condition(
            &facts,
            9,
            Condition::Waits("GitHub's mergeability check".into()),
        );
        assert_eq!(
            decide(&facts),
            Decision::Waits {
                wait: "GitHub's mergeability check".into()
            }
        );
    }
    let pauses: Vec<(&str, Change)> = vec![
        ("the factory pause", |f| f.factory_paused = Some(true)),
        ("the project's Factory switch", |f| {
            f.factory_switch_on = Some(false)
        }),
        ("the pause on this machine", |f| {
            f.coordinator_paused = Some(true)
        }),
    ];
    for (wait, change) in pauses {
        let facts = facts_with(change);
        only_condition(&facts, 11, Condition::Waits(wait.into()));
        assert_eq!(decide(&facts), Decision::Waits { wait: wait.into() });
    }
}

#[test]
fn the_wait_sentence_is_built_from_the_wait_phrase() {
    assert_eq!(
        will_merge_once("the factory pause"),
        "The factory will merge this once the factory pause clears."
    );
}

#[test]
fn the_lowest_numbered_wait_is_the_one_named() {
    let facts = facts_with(|f| {
        f.factory_paused = Some(true);
        f.mergeable = Some(Mergeable::Unknown { passes: 1 });
    });
    assert_eq!(
        decide(&facts),
        Decision::Waits {
            wait: "GitHub's mergeability check".into()
        }
    );
}

#[test]
fn a_failure_inside_a_condition_beats_a_wait_in_the_same_condition() {
    failing(11, "the pause on this machine could not be read.", |f| {
        f.factory_paused = Some(true);
        f.coordinator_paused = None;
    });
    failing(
        3,
        "the required check b is not from a workflow run of this pull request.",
        |f| {
            f.checks = Some(vec![
                check(
                    "a",
                    Some(CheckState::Pending {
                        within_checks_minutes: true,
                    }),
                    true,
                ),
                check("b", Some(CheckState::Green), false),
            ])
        },
    );
    failing(3, "the required check b could not be read.", |f| {
        f.checks = Some(vec![
            check(
                "a",
                Some(CheckState::Pending {
                    within_checks_minutes: true,
                }),
                true,
            ),
            check("b", None, true),
        ])
    });
    failing(3, "the required check a did not finish in time.", |f| {
        f.checks = Some(vec![
            check(
                "a",
                Some(CheckState::Pending {
                    within_checks_minutes: false,
                }),
                true,
            ),
            check(
                "b",
                Some(CheckState::Pending {
                    within_checks_minutes: true,
                }),
                true,
            ),
        ])
    });
}

#[test]
fn a_failure_beats_a_wait_whatever_their_order() {
    let later_failure = facts_with(|f| {
        f.mergeable = Some(Mergeable::Unknown { passes: 0 });
        f.unresolved_threads = Some(1);
    });
    assert_eq!(
        decide(&later_failure),
        Decision::Fails {
            condition: 10,
            words: sentence("the pull request has an unresolved review thread.")
        }
    );
    let earlier_wait = facts_with(|f| {
        f.checks = Some(vec![check(
            "build",
            Some(CheckState::Pending {
                within_checks_minutes: true,
            }),
            true,
        )]);
        f.changes_requested = Some(1);
    });
    assert_eq!(
        decide(&earlier_wait),
        Decision::Fails {
            condition: 10,
            words: sentence("a review requests changes.")
        }
    );
    let paused_and_failing = facts_with(|f| {
        f.factory_paused = Some(true);
        f.clean_pass = Some(false);
    });
    assert!(matches!(
        decide(&paused_and_failing),
        Decision::Fails { condition: 1, .. }
    ));
}

#[test]
fn the_lowest_numbered_failure_is_the_one_named() {
    let facts = facts_with(|f| {
        f.changes_requested = Some(1);
        f.draft = Some(true);
        f.settled_by_person_or_ruling = Some(true);
    });
    assert_eq!(
        decide(&facts),
        Decision::Fails {
            condition: 4,
            words: sentence("a finding on this pull request was settled by a person or a ruling.")
        }
    );
}

#[test]
fn a_moved_head_is_gate_gone_over_any_failure() {
    assert_eq!(
        decide(&facts_with(|f| f.head_moved = true)),
        Decision::GateGone
    );
    let facts = facts_with(|f| {
        f.head_moved = true;
        f.clean_pass = Some(false);
        f.factory_paused = Some(true);
    });
    assert_eq!(decide(&facts), Decision::GateGone);
}

#[test]
fn a_red_check_is_gate_gone_over_a_failure_and_a_wait() {
    let facts = facts_with(|f| {
        f.checks = Some(vec![
            check("lint", Some(CheckState::Red), true),
            check("build", Some(CheckState::Green), true),
        ]);
        f.unresolved_threads = Some(3);
        f.factory_paused = Some(true);
    });
    assert_eq!(decide(&facts), Decision::GateGone);
    let unbound_red = facts_with(|f| {
        f.checks = Some(vec![check("lint", Some(CheckState::Red), false)]);
    });
    assert_eq!(decide(&unbound_red), Decision::GateGone);
}

#[test]
fn names_and_paths_in_the_words_ping_nobody() {
    let at = "@\u{200b}octo";
    failing(
        3,
        &format!("the required check {at} is not from a workflow run of this pull request."),
        |f| f.checks = Some(vec![check("@octo", Some(CheckState::Green), false)]),
    );
    failing(
        8,
        &format!("the ruleset {at} can be bypassed by the merging login."),
        |f| f.rulesets = Some(vec![ruleset("@octo", Some("always"))]),
    );
    failing(
        5,
        "the change touches the protected path .github/@\u{200b}x.",
        |f| f.diff_facts = Some(modified(".github/@x", 1, 0)),
    );
    failing(
        6,
        "the change includes the binary file src/@\u{200b}x.rs.",
        |f| {
            f.diff_facts = Some(stream(&[entry(
                "000000",
                "100644",
                "A",
                &["src/@x.rs"],
                "-\t-",
            )]))
        },
    );
    let waiting = facts_with(|f| {
        f.checks = Some(vec![check(
            "@octo",
            Some(CheckState::Pending {
                within_checks_minutes: true,
            }),
            true,
        )])
    });
    assert_eq!(
        decide(&waiting),
        Decision::Waits {
            wait: format!("the required check {at}")
        }
    );
}

#[test]
fn every_word_constant_is_pinned() {
    assert_eq!(NOT_MERGED, "Not merged by the factory: ");
    assert_eq!(
        INSTRUCTOR_WROTE,
        "an instructor has written on this pull request, or on its issue since it was first set to factory:ready."
    );
    assert_eq!(
        READY_NOT_SHOWN,
        "GitHub does not show when the issue was first set to factory:ready, so the factory cannot tell what an instructor wrote since."
    );
    assert_eq!(
        WILL_MERGE,
        "The factory will merge this once <wait> clears."
    );
    assert_eq!(COULD_NOT_READ, "<what> could not be read.");
    assert_eq!(
        PASS_SECOND_TURN,
        "the council passed on its second turn, not its first."
    );
    assert_eq!(RISK_MEDIUM, "a seat rated the risk medium.");
    assert_eq!(RISK_HIGH, "a seat rated the risk high.");
    assert_eq!(WIN_MEDIUM, "a seat rated the win medium.");
    assert_eq!(WIN_LOW, "a seat rated the win low.");
    assert_eq!(NOT_GATED_IN_CI, "the run was not gated in CI.");
    assert_eq!(BUILT_ON_VIMS, "the run was built on Vims.");
    assert_eq!(
        NO_REQUIRED_CHECK,
        "no required check is set for the default branch."
    );
    assert_eq!(
        CHECK_NOT_BOUND,
        "the required check <name> is not from a workflow run of this pull request."
    );
    assert_eq!(
        CHECK_TIMED_OUT,
        "the required check <name> did not finish in time."
    );
    assert_eq!(CHECK_FAILED, "the required check <name> failed.");
    assert_eq!(
        SETTLED,
        "a finding on this pull request was settled by a person or a ruling."
    );
    assert_eq!(
        PROTECTED_PATH,
        "the change touches the protected path <path>."
    );
    assert_eq!(
        LINK_PATH,
        "the change touches a symlink or submodule at <path>."
    );
    assert_eq!(
        TOO_MANY_LINES,
        "the change is <n> lines, over the limit of <max>."
    );
    assert_eq!(BINARY_FILE, "the change includes the binary file <path>.");
    assert_eq!(NOT_OWN, "the pull request is not the factory's own.");
    assert_eq!(CLOSED, "the pull request is closed.");
    assert_eq!(DRAFT, "the pull request is a draft.");
    assert_eq!(
        OTHER_REPOSITORY,
        "the pull request comes from another repository."
    );
    assert_eq!(
        NOT_DEFAULT_BRANCH,
        "the pull request does not target the default branch."
    );
    assert_eq!(BASE_MOVED, "the default branch moved after the review.");
    assert_eq!(
        NO_RULESET,
        "the default branch has no ruleset requiring checks and up-to-date branches."
    );
    assert_eq!(
        RULESET_BYPASSABLE,
        "the ruleset <name> can be bypassed by the merging login."
    );
    assert_eq!(
        RULESET_SILENT,
        "the ruleset <name> does not say whether the merging login can bypass it."
    );
    assert_eq!(CONFLICT, "GitHub reports a merge conflict.");
    assert_eq!(
        MERGEABLE_UNKNOWN,
        "GitHub did not say the pull request is mergeable after three reads."
    );
    assert_eq!(
        UNRESOLVED_THREAD,
        "the pull request has an unresolved review thread."
    );
    assert_eq!(CHANGES_REQUESTED, "a review requests changes.");
    assert_eq!(WAIT_MERGEABILITY, "GitHub's mergeability check");
    assert_eq!(WAIT_CHECK, "the required check <name>");
    assert_eq!(WAIT_FACTORY_PAUSE, "the factory pause");
    assert_eq!(WAIT_SWITCH, "the project's Factory switch");
    assert_eq!(WAIT_MACHINE_PAUSE, "the pause on this machine");
}

fn fact(old_mode: &str, new_mode: &str, old_path: &str, new_path: &str, status: char) -> FileFact {
    FileFact {
        old_path: old_path.to_owned(),
        new_path: new_path.to_owned(),
        old_mode: old_mode.to_owned(),
        new_mode: new_mode.to_owned(),
        status,
        additions: Some(1),
        deletions: Some(0),
    }
}

fn plain(path: &str) -> FileFact {
    fact("100644", "100644", path, path, 'M')
}

fn prefixes(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn protected_names_the_fixed_paths_at_any_depth_and_in_any_case() {
    for path in [
        ".GitHub/x",
        ".github/workflows/check.yml",
        "agents.md",
        "docs/AGENTS.md",
        "a/.dw/b",
        "a/b/.claude/settings.json",
        ".gitmodules",
        "sub/CLAUDE.md",
        "x/.review.md",
        "A/.REVIEW.MD",
    ] {
        assert_eq!(
            protected(&[plain(path)], &[]),
            Some(path.to_owned()),
            "{path}"
        );
    }
    for path in [
        "src/lib.rs",
        "github/x",
        "docs/agents.md.txt",
        "my.github/x",
        "claude.mdx",
    ] {
        assert_eq!(protected(&[plain(path)], &[]), None, "{path}");
    }
}

#[test]
fn protected_matches_a_prefix_on_whole_segments() {
    let auth = prefixes(&["src/auth"]);
    assert_eq!(protected(&[plain("src/author.rs")], &auth), None);
    assert_eq!(protected(&[plain("src/authx/y.rs")], &auth), None);
    assert_eq!(protected(&[plain("other/src/auth/x.rs")], &auth), None);
    assert_eq!(protected(&[plain("src")], &auth), None);
    assert_eq!(
        protected(&[plain("src/auth")], &auth),
        Some("src/auth".to_owned())
    );
    assert_eq!(
        protected(&[plain("src/auth/x.rs")], &auth),
        Some("src/auth/x.rs".to_owned())
    );
    assert_eq!(
        protected(&[plain("SRC/Auth/x.rs")], &auth),
        Some("SRC/Auth/x.rs".to_owned())
    );
    assert_eq!(
        protected(&[plain("src/auth/x.rs")], &prefixes(&["SRC/AUTH"])),
        Some("src/auth/x.rs".to_owned())
    );
    assert_eq!(
        protected(&[plain("\u{c4}/x")], &prefixes(&["\u{e4}"])),
        Some("\u{c4}/x".to_owned())
    );
}

#[test]
fn protected_checks_a_rename_under_both_paths() {
    let out_of = fact("100644", "100644", ".github/a.yml", "ci/a.yml", 'R');
    assert_eq!(protected(&[out_of], &[]), Some(".github/a.yml".to_owned()));
    let into = fact("100644", "100644", "docs/a.md", ".claude/a.md", 'R');
    assert_eq!(protected(&[into], &[]), Some(".claude/a.md".to_owned()));
    let clear = fact("100644", "100644", "a.rs", "b.rs", 'R');
    assert_eq!(protected(&[clear], &[]), None);
}

#[test]
fn protected_names_a_symlink_or_a_submodule_by_mode() {
    let added = fact("000000", "120000", "link", "link", 'A');
    assert_eq!(protected(&[added], &[]), Some("link".to_owned()));
    let sub = fact("000000", "160000", "vendor/lib", "vendor/lib", 'A');
    assert_eq!(protected(&[sub], &[]), Some("vendor/lib".to_owned()));
    let deleted = fact("120000", "000000", "old-link", "old-link", 'D');
    assert_eq!(protected(&[deleted], &[]), Some("old-link".to_owned()));
    let typed = fact("100644", "120000", "file", "file", 'T');
    assert_eq!(protected(&[typed], &[]), Some("file".to_owned()));
}

#[test]
fn protected_names_the_first_protected_file() {
    let files = [plain("src/a.rs"), plain("docs/AGENTS.md"), plain(".dw/x")];
    assert_eq!(protected(&files, &[]), Some("docs/AGENTS.md".to_owned()));
    assert_eq!(protected(&[plain("src/a.rs")], &[]), None);
    assert_eq!(protected(&[], &[]), None);
}

#[test]
fn diff_facts_reads_a_modification_a_rename_and_a_binary() {
    let raw = stream(&[
        entry("100644", "100644", "M", &["src/a.rs"], "3\t1"),
        entry("100644", "100644", "R079", &["old.rs", "new.rs"], "2\t5"),
        entry("000000", "100644", "A", &["bin.dat"], "-\t-"),
        entry("100644", "000000", "D", &["gone.txt"], "0\t4"),
        entry("100644", "120000", "T", &["t"], "1\t1"),
    ]);
    let files = diff_facts(&raw).unwrap();
    assert_eq!(
        files,
        vec![
            FileFact {
                old_path: "src/a.rs".into(),
                new_path: "src/a.rs".into(),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
                status: 'M',
                additions: Some(3),
                deletions: Some(1),
            },
            FileFact {
                old_path: "old.rs".into(),
                new_path: "new.rs".into(),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
                status: 'R',
                additions: Some(2),
                deletions: Some(5),
            },
            FileFact {
                old_path: "bin.dat".into(),
                new_path: "bin.dat".into(),
                old_mode: "000000".into(),
                new_mode: "100644".into(),
                status: 'A',
                additions: None,
                deletions: None,
            },
            FileFact {
                old_path: "gone.txt".into(),
                new_path: "gone.txt".into(),
                old_mode: "100644".into(),
                new_mode: "000000".into(),
                status: 'D',
                additions: Some(0),
                deletions: Some(4),
            },
            FileFact {
                old_path: "t".into(),
                new_path: "t".into(),
                old_mode: "100644".into(),
                new_mode: "120000".into(),
                status: 'T',
                additions: Some(1),
                deletions: Some(1),
            },
        ]
    );
}

#[test]
fn diff_facts_of_nothing_is_an_empty_list() {
    assert_eq!(diff_facts(b""), Ok(vec![]));
}

#[test]
fn diff_facts_is_unreadable_for_every_cut_of_a_valid_stream() {
    let raw = stream(&[
        entry("100644", "100644", "M", &["src/a.rs"], "3\t1"),
        entry("100644", "100644", "R100", &["old.rs", "new.rs"], "0\t0"),
    ]);
    assert!(diff_facts(&raw).is_ok());
    for cut in 1..raw.len() {
        assert_eq!(diff_facts(&raw[..cut]), Err(Unreadable), "cut at {cut}");
    }
    assert_eq!(diff_facts(&raw[..raw.len() - 1]), Err(Unreadable));
}

#[test]
fn diff_facts_is_unreadable_when_the_stream_does_not_end_in_nul() {
    let mut raw = stream(&[entry("100644", "100644", "M", &["src/a.rs"], "3\t1")]);
    assert!(diff_facts(&raw).is_ok());
    raw.pop();
    raw.push(b'x');
    assert_eq!(diff_facts(&raw), Err(Unreadable));
}

#[test]
fn diff_facts_is_unreadable_for_a_path_that_is_not_utf8() {
    let mut raw = b":100644 100644 1111111 2222222 M\0src/".to_vec();
    raw.extend([0xff, 0xfe]);
    raw.extend(b".rs\x001\t0\tsrc/");
    raw.extend([0xff, 0xfe]);
    raw.extend(b".rs\0");
    assert_eq!(diff_facts(&raw), Err(Unreadable));
}

#[test]
fn diff_facts_is_unreadable_for_a_copy_and_other_statuses() {
    for status in ["C100", "C", "U", "X", "B", "Q", "", "m"] {
        let raw = stream(&[entry("100644", "100644", status, &["a", "b"], "1\t0")]);
        assert_eq!(diff_facts(&raw), Err(Unreadable), "status {status:?}");
        let single = stream(&[entry("100644", "100644", status, &["a"], "1\t0")]);
        assert_eq!(diff_facts(&single), Err(Unreadable), "status {status:?}");
    }
}

#[test]
fn diff_facts_is_unreadable_for_a_malformed_header() {
    let numstat = b"1\t0\ta\0";
    let headers: [&[u8]; 8] = [
        b":100644 100644 1111111 2222222\0a\0",
        b":100644 100644 1111111 M\0a\0",
        b":10064 100644 1111111 2222222 M\0a\0",
        b":100648 100644 1111111 2222222 M\0a\0",
        b":100644 1006444 1111111 2222222 M\0a\0",
        b"100644 100644 1111111 2222222 M\0a\0",
        b":100644  100644 1111111 2222222 M\0a\0",
        b":100644 100644 1111111 2222222 M extra\0a\0",
    ];
    for header in headers {
        let mut raw = header.to_vec();
        raw.extend(numstat);
        assert_eq!(
            diff_facts(&raw),
            Err(Unreadable),
            "{}",
            String::from_utf8_lossy(header)
        );
    }
}

#[test]
fn diff_facts_is_unreadable_for_a_rename_without_two_paths() {
    let raw = b":100644 100644 1111111 2222222 R100\0old.rs\x001\t0\t\0old.rs\0new.rs\0";
    assert_eq!(diff_facts(raw), Err(Unreadable));
    let missing = b":100644 100644 1111111 2222222 M\0";
    assert_eq!(diff_facts(missing), Err(Unreadable));
}

#[test]
fn diff_facts_is_unreadable_for_a_malformed_numstat() {
    let head = b":100644 100644 1111111 2222222 M\0a\0";
    let tails: [&[u8]; 8] = [
        b"1\ta\0",
        b"x\t0\ta\0",
        b"-\t0\ta\0",
        b"1\t-\ta\0",
        b"1\t0\t\0a\0b\0",
        b"1 0 a\0",
        b"\t\ta\0",
        b"1\t0\t\0",
    ];
    for tail in tails {
        let mut raw = head.to_vec();
        raw.extend(tail);
        assert_eq!(
            diff_facts(&raw),
            Err(Unreadable),
            "{}",
            String::from_utf8_lossy(tail)
        );
    }
}

#[test]
fn diff_facts_is_unreadable_when_the_two_lists_disagree() {
    let head = b":100644 100644 1111111 2222222 M\0a\0";
    let mut no_raw = Vec::new();
    no_raw.extend(b"1\t0\ta\0");
    assert_eq!(diff_facts(&no_raw), Err(Unreadable));

    let mut no_numstat = head.to_vec();
    assert_eq!(diff_facts(&no_numstat), Err(Unreadable));

    no_numstat.extend(b"1\t0\ta\x001\t0\tb\0");
    assert_eq!(diff_facts(&no_numstat), Err(Unreadable));

    let mut other_path = head.to_vec();
    other_path.extend(b"1\t0\tb\0");
    assert_eq!(diff_facts(&other_path), Err(Unreadable));

    let mut other_new = b":100644 100644 1111111 2222222 R100\0a\0b\0".to_vec();
    other_new.extend(b"0\t0\t\0a\0c\0");
    assert_eq!(diff_facts(&other_new), Err(Unreadable));

    let mut other_old = b":100644 100644 1111111 2222222 R100\0a\0b\0".to_vec();
    other_old.extend(b"0\t0\t\0z\0b\0");
    assert_eq!(diff_facts(&other_old), Err(Unreadable));

    let mut order = b":100644 100644 1111111 2222222 M\0a\0".to_vec();
    order.extend(b"1\t0\ta\0");
    order.extend(b":100644 100644 1111111 2222222 M\0b\0");
    order.extend(b"1\t0\tb\0");
    assert_eq!(diff_facts(&order), Err(Unreadable));
}

fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn find<'a>(files: &'a [FileFact], new_path: &str) -> &'a FileFact {
    files
        .iter()
        .find(|file| file.new_path == new_path)
        .unwrap_or_else(|| panic!("no fact for {new_path}"))
}

#[cfg(unix)]
#[test]
fn a_real_git_diff_is_parsed_and_its_protected_path_named() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "a\nb\nc\n").unwrap();
    let old: String = (1..=10).map(|n| format!("line {n}\n")).collect();
    std::fs::write(root.join("old.rs"), &old).unwrap();
    std::fs::write(root.join("gone.txt"), "x\ny\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);

    std::fs::write(root.join("src/lib.rs"), "a\nB\nc\nd\n").unwrap();
    git(root, &["mv", "old.rs", "new.rs"]);
    std::fs::write(root.join("new.rs"), old.replace("line 5", "line five")).unwrap();
    git(root, &["rm", "-q", "gone.txt"]);
    std::fs::write(root.join("bin.dat"), [0u8, 1, 2, 0, 255]).unwrap();
    std::os::unix::fs::symlink("src/lib.rs", root.join("link")).unwrap();
    std::fs::create_dir(root.join(".GitHub")).unwrap();
    std::fs::write(root.join(".GitHub/w.yml"), "on: push\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "head"]);

    let raw = git(
        root,
        &["diff", "--raw", "--numstat", "-M", "-z", "HEAD~1...HEAD"],
    );
    let files = diff_facts(&raw).unwrap();
    assert_eq!(files.len(), 6);

    let lib = find(&files, "src/lib.rs");
    assert_eq!(
        (lib.status, lib.old_mode.as_str(), lib.new_mode.as_str()),
        ('M', "100644", "100644")
    );
    assert_eq!((lib.additions, lib.deletions), (Some(2), Some(1)));

    let moved = find(&files, "new.rs");
    assert_eq!(moved.status, 'R');
    assert_eq!(moved.old_path, "old.rs");
    assert_eq!((moved.additions, moved.deletions), (Some(1), Some(1)));

    let gone = find(&files, "gone.txt");
    assert_eq!(gone.status, 'D');
    assert_eq!(
        (gone.old_mode.as_str(), gone.new_mode.as_str()),
        ("100644", "000000")
    );
    assert_eq!((gone.additions, gone.deletions), (Some(0), Some(2)));

    let bin = find(&files, "bin.dat");
    assert_eq!(bin.status, 'A');
    assert_eq!((bin.additions, bin.deletions), (None, None));

    let link = find(&files, "link");
    assert_eq!(link.status, 'A');
    assert_eq!(link.new_mode, "120000");

    let workflow = find(&files, ".GitHub/w.yml");
    assert_eq!(workflow.status, 'A');

    assert_eq!(protected(&files, &[]), Some(".GitHub/w.yml".to_owned()));
    let without: Vec<FileFact> = files
        .iter()
        .filter(|file| file.new_path != ".GitHub/w.yml")
        .cloned()
        .collect();
    assert_eq!(protected(&without, &[]), Some("link".to_owned()));
    let plain_only: Vec<FileFact> = without
        .into_iter()
        .filter(|file| file.new_path != "link")
        .collect();
    assert_eq!(protected(&plain_only, &[]), None);
    assert_eq!(
        protected(&plain_only, &prefixes(&["SRC"])),
        Some("src/lib.rs".to_owned())
    );

    let facts = facts_with(|f| f.diff_facts = Some(raw.clone()));
    assert!(matches!(
        conditions(&facts)[4],
        Condition::Fails(ref words) if words.ends_with("the protected path .GitHub/w.yml.")
    ));
}
