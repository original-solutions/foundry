use std::collections::BTreeSet;

use foundry_proto::factory::RunId;
use foundry_proto::ids::MachineId;
use tempfile::TempDir;

use super::*;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Event, Outcome};
use crate::factory::ledger::steps::{CouncilKind, CouncilSettle, CouncilSite, Step};
use crate::factory::ledger::testing::{T0, open_store, test_cause, ticking};

const REPO: &str = "rawphp/softfac";
const ISSUE: u64 = 8;
const PR: u64 = 41;
const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
const NEXT: &str = "9e8d7c6b5a4f30718293a4b5c6d7e8f901234567";
const BASE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";

fn open_ledger() -> (TempDir, Ledger) {
    let (dir, store) = open_store();
    let ledger =
        crate::factory::ledger::testing::ledger(&store, MachineId::random(), 1, ticking(T0, 1000));
    (dir, ledger)
}

fn attempt(n: u32) -> RunId {
    RunId::new(REPO, ISSUE, n).unwrap()
}

fn write(ledger: &Ledger, run: &RunId, steps: &[Step]) {
    for step in steps {
        ledger
            .write(
                run,
                &Event::StepChanged {
                    step: step.to_string(),
                },
                &test_cause(),
            )
            .unwrap();
    }
}

fn finish(ledger: &Ledger, run: &RunId) {
    ledger
        .finish(run, Outcome::Stuck, None, None, &test_cause(), None)
        .unwrap();
}

fn read(ledger: &Ledger, kind: CouncilKind) -> Record {
    Record::read(ledger, REPO, ISSUE.into(), PR, kind).unwrap()
}

fn owned(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn raised(id: &str, text: &str) -> Step {
    raised_on(PR, CouncilKind::Review, id, text)
}

fn raised_on(pr: u64, kind: CouncilKind, id: &str, text: &str) -> Step {
    Step::CouncilFinding {
        pr,
        kind,
        id: id.to_owned(),
        head: HEAD.to_owned(),
        site: None,
        text: text.to_owned(),
    }
}

fn saved(review: u32, open: &[&str], closed: &[&str], settled: &[&str]) -> Step {
    saved_on(PR, CouncilKind::Review, review, open, closed, settled)
}

fn saved_on(
    pr: u64,
    kind: CouncilKind,
    review: u32,
    open: &[&str],
    closed: &[&str],
    settled: &[&str],
) -> Step {
    Step::CouncilSaved {
        pr,
        kind,
        review,
        head: HEAD.to_owned(),
        base: BASE.to_owned(),
        clean: false,
        open: owned(open),
        closed: owned(closed),
        settled: settled
            .iter()
            .map(|id| CouncilSettle {
                id: (*id).to_owned(),
                login: "octocat".to_owned(),
                reason: "out of scope".to_owned(),
            })
            .collect(),
    }
}

fn held() -> (TempDir, Ledger, Record) {
    let (dir, ledger) = open_ledger();
    write(
        &ledger,
        &attempt(1),
        &[
            raised("c1", "one"),
            raised("c2", "two"),
            raised("c3", "three"),
            raised("c4", "four"),
            saved(1, &["c1", "c2", "c3", "c4"], &[], &[]),
            saved(2, &["c1", "c2"], &["c3"], &["c4"]),
        ],
    );
    let record = read(&ledger, CouncilKind::Review);
    (dir, ledger, record)
}

fn no_earlier() -> Ids {
    Ids::new(&Record::new(PR, CouncilKind::Review), &[])
}

fn block(lines: &[&str]) -> String {
    lines.join("\n")
}

fn malformed(message: &str, ids: &Ids) -> String {
    match parse(message, ids) {
        Err(NoVerdict::Malformed(reason)) => {
            assert!(!reason.is_empty(), "{message:?}");
            assert!(!reason.contains('\n'), "{reason:?}");
            reason
        }
        other => panic!("{message:?} gave {other:?}"),
    }
}

fn found(id: &str, text: &str) -> Finding {
    Finding {
        id: match id {
            "new" => FindingId::New,
            known => FindingId::Known(known.to_owned()),
        },
        site: Site::None,
        text: text.to_owned(),
    }
}

fn verdict(findings: Vec<Finding>, still_open: Option<&[&str]>) -> Verdict {
    Verdict {
        ready: findings.is_empty() && still_open.is_none_or(<[&str]>::is_empty),
        win: Win::High,
        risk: Risk::Low,
        findings,
        still_open: still_open.map(owned),
    }
}

mod verdict_words {
    use super::*;

    #[test]
    fn each_win_risk_and_id_has_one_word_the_block_writes() {
        assert_eq!(
            [Win::High, Win::Medium, Win::Low].map(Win::as_str),
            ["high", "medium", "low"]
        );
        assert_eq!(
            [Risk::Low, Risk::Medium, Risk::High].map(Risk::as_str),
            ["low", "medium", "high"]
        );
        assert_eq!(FindingId::New.as_str(), "new");
        assert_eq!(FindingId::Known("c4".to_owned()).as_str(), "c4");
        let written = super::super::block(&Verdict {
            ready: false,
            win: Win::Medium,
            risk: Risk::High,
            findings: vec![Finding {
                id: FindingId::Known("c4".to_owned()),
                site: Site::None,
                text: "gap".to_owned(),
            }],
            still_open: None,
        });
        assert!(
            written.contains("WIN: medium\nRISK: high\nFINDING: c4 | - | gap"),
            "{written}"
        );
    }
}

mod verdict_parsing;

mod unreadable_sites {
    use super::*;

    fn no_with(finding: &str) -> String {
        block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", finding])
    }

    fn only(message: &str, ids: &Ids) -> Finding {
        let mut findings = parse(message, ids)
            .unwrap_or_else(|why| panic!("{message:?} gave {why:?}"))
            .findings;
        assert_eq!(findings.len(), 1, "{message:?}");
        findings.remove(0)
    }

    #[test]
    fn a_site_that_cannot_be_read_goes_into_the_text_and_leaves_no_site() {
        for site in [
            "docs/feature-map/settings-director.md",
            "docs/guide/settings.md:<line>",
            "crates/foundryd/src/api/factory.rs:-",
            "crates/foundryd/src/factory/messages.rs:~735",
            "a.rs:10-20",
            "a.rs:0",
            ":3",
            "a.rs:4294967296",
            "a.rs:99999999999",
            "a.rs",
            "a.rs:-3",
            "a.rs:+3",
            "a.rs:x",
            "a.rs:1.5",
            "a.rs:",
        ] {
            let message = no_with(&format!("FINDING: new | {site} | the step is stale"));
            assert_eq!(
                only(&message, &no_earlier()),
                found("new", &format!("{site}: the step is stale")),
            );
        }
    }

    #[test]
    fn an_unreadable_site_is_trimmed_before_it_goes_into_the_text() {
        let message = no_with("FINDING: new |   a.rs:~7   |   t  ");
        assert_eq!(only(&message, &no_earlier()), found("new", "a.rs:~7: t"));
    }

    #[test]
    fn an_empty_site_adds_nothing_to_the_text() {
        for finding in ["FINDING: new |  | t", "FINDING: new |     | t"] {
            assert_eq!(
                only(&no_with(finding), &no_earlier()),
                found("new", "t"),
                "{finding:?}"
            );
        }
    }

    #[test]
    fn a_site_that_can_be_read_leaves_the_text_as_it_was() {
        assert_eq!(
            only(&no_with("FINDING: new | - | t"), &no_earlier()),
            found("new", "t")
        );
        for (written, path, line) in [
            ("src/a b.rs:12", "src/a b.rs", 12),
            ("a.rs:4294967295", "a.rs", u32::MAX),
        ] {
            let message = no_with(&format!("FINDING: new | {written} | t"));
            assert_eq!(
                only(&message, &no_earlier()),
                Finding {
                    site: Site::At {
                        path: path.to_owned(),
                        line,
                    },
                    ..found("new", "t")
                }
            );
        }
    }

    #[test]
    fn the_site_and_the_text_together_are_cut_at_five_hundred_chars() {
        let message = no_with(&format!("FINDING: new | é.rs | {}", "é".repeat(700)));
        let text = only(&message, &no_earlier()).text;
        assert_eq!(text, format!("é.rs: {}", "é".repeat(494)));
        assert_eq!(text.chars().count(), TEXT_LIMIT);
    }

    #[test]
    fn an_empty_text_or_a_bad_id_beside_an_unreadable_site_is_malformed() {
        for (finding, why) in [
            ("FINDING: new | a.rs |  ", "empty text"),
            ("FINDING: new | a.rs:~7 | ", "empty text"),
            ("FINDING: new |  |  ", "empty text"),
            ("FINDING: new | a.rs", "three fields"),
            ("FINDING: next | a.rs | t", "id is not new"),
            ("FINDING: c9 | a.rs | t", "c9 is not an open id"),
        ] {
            let then_another = format!("{finding}\nFINDING: new | - | t");
            let reason = malformed(&no_with(&then_another), &no_earlier());
            assert!(reason.contains(why), "{finding:?} gave {reason:?}");
        }
    }

    #[test]
    fn a_yes_beside_a_finding_with_an_unreadable_site_is_not_ready() {
        let message = block(&[
            "COUNCIL-READY: yes",
            "WIN: high",
            "RISK: low",
            "FINDING: new | a.rs | t",
        ]);
        let got = parse(&message, &no_earlier()).unwrap();
        assert!(!got.ready);
        assert_eq!(got.findings, vec![found("new", "a.rs: t")]);
    }
}

mod ids_across_reviews_and_runs {
    use super::*;

    #[test]
    fn the_first_finding_step_for_an_id_keeps_its_text_head_time_and_settle() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[raised("c1", "one"), saved(1, &[], &[], &["c1"])],
        );
        finish(&ledger, &attempt(1));
        let first = read(&ledger, CouncilKind::Review)
            .get("c1")
            .unwrap()
            .clone();
        write(
            &ledger,
            &attempt(2),
            &[Step::CouncilFinding {
                pr: PR,
                kind: CouncilKind::Review,
                id: "c1".to_owned(),
                head: NEXT.to_owned(),
                site: Some(CouncilSite {
                    path: "src/lib.rs".to_owned(),
                    line: 3,
                }),
                text: "one, written again".to_owned(),
            }],
        );
        let after = read(&ledger, CouncilKind::Review);
        let held = after.get("c1").unwrap();
        assert_eq!(held, &first);
        assert_eq!(held.text, "one");
        assert_eq!(held.head, HEAD);
        assert_eq!(held.site, Site::None);
        assert_eq!(held.state, State::Settled);
        assert!(!Ids::new(&after, &owned(&["c1"])).allows("c1"));
    }

    #[test]
    fn an_empty_record_starts_at_one() {
        let (_dir, ledger) = open_ledger();
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.next_free(), 1);
        assert!(Ids::new(&record, &[]).earlier_open().is_empty());
    }

    #[test]
    fn new_findings_are_numbered_seat_by_seat_then_line_by_line() {
        let turn = vec![
            verdict(
                vec![found("new", "a"), found("c2", "known"), found("new", "b")],
                None,
            ),
            verdict(Vec::new(), None),
            verdict(vec![found("new", "c")], Some(&["c2"])),
        ];
        let (numbered, next) = number(&turn, 5);
        assert_eq!(next, 8);
        let ids: Vec<Vec<FindingId>> = numbered
            .iter()
            .map(|v| v.findings.iter().map(|f| f.id.clone()).collect())
            .collect();
        let known = |id: &str| FindingId::Known(id.to_owned());
        assert_eq!(
            ids,
            vec![
                vec![known("c5"), known("c2"), known("c6")],
                vec![],
                vec![known("c7")]
            ]
        );
        assert_eq!(numbered[0].findings[0].text, "a");
        assert_eq!(numbered[2].still_open, Some(owned(&["c2"])));
        let (again, after) = number(&[verdict(vec![found("new", "d")], None)], next);
        assert_eq!(again[0].findings[0].id, known("c8"));
        assert_eq!(after, 9);
        assert_eq!(number(&numbered, next), (numbered.clone(), next));
    }

    #[test]
    fn next_free_is_one_past_the_highest_id_ever_across_every_run() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                raised("c2", "two"),
                raised("c9", "nine"),
                saved(1, &["c1", "c2", "c9"], &[], &[]),
                saved(2, &["c1"], &["c9"], &["c2"]),
            ],
        );
        finish(&ledger, &attempt(1));
        write(
            &ledger,
            &attempt(2),
            &[raised("c10", "ten"), saved(3, &["c10"], &["c1"], &[])],
        );
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.next_free(), 11);
        let state = |id: &str| record.get(id).map(|held| held.state);
        assert_eq!(state("c1"), Some(State::Closed));
        assert_eq!(state("c2"), Some(State::Settled));
        assert_eq!(state("c9"), Some(State::Closed));
        assert_eq!(state("c10"), Some(State::Open));
        assert_eq!(state("c3"), None);
        assert_eq!(Ids::new(&record, &[]).earlier_open(), owned(&["c10"]));
    }

    #[test]
    fn a_new_run_after_a_finished_one_starts_from_the_pull_requests_record() {
        let (_dir, ledger) = open_ledger();
        let first = read(&ledger, CouncilKind::Review);
        let (turn, next) = number(
            &[verdict(
                vec![
                    found("new", "the retry is unbounded"),
                    found("new", "no test"),
                ],
                None,
            )],
            first.next_free(),
        );
        let steps = complete(
            &first,
            &Completed {
                review: 1,
                head: HEAD.to_owned(),
                base: BASE.to_owned(),
                given_closed: first.closed(),
                next_free: first.next_free(),
                passed_in_turn_one: false,
                turn_one: Vec::new(),
                seats: turn,
            },
        );
        assert_eq!(next, 3);
        write(&ledger, &attempt(1), &steps);
        finish(&ledger, &attempt(1));

        let second = read(&ledger, CouncilKind::Review);
        assert_eq!(second.next_free(), 3);
        let ids = Ids::new(&second, &[]);
        assert_eq!(ids.earlier_open(), owned(&["c1", "c2"]));
        let held = second.get("c1").unwrap();
        assert_eq!(held.text, "the retry is unbounded");
        assert_eq!(held.head, HEAD);
        assert_eq!(held.site, Site::None);
        assert_eq!(held.state, State::Open);
        let answer = block(&[
            "COUNCIL-READY: no",
            "WIN: high",
            "RISK: low",
            "FINDING: c2 | - | still no test",
            "FINDING: new | b.rs:4 | another",
            "STILL-OPEN: c2",
        ]);
        let (turn, _) = number(&[parse(&answer, &ids).unwrap()], second.next_free());
        let steps = complete(
            &second,
            &Completed {
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: second.closed(),
                next_free: second.next_free(),
                passed_in_turn_one: false,
                turn_one: Vec::new(),
                seats: turn,
            },
        );
        write(&ledger, &attempt(2), &steps);

        let third = read(&ledger, CouncilKind::Review);
        assert_eq!(third.next_free(), 4);
        assert_eq!(third.get("c1").unwrap().state, State::Closed);
        assert_eq!(third.get("c2").unwrap().text, "no test");
        assert_eq!(third.get("c2").unwrap().head, HEAD);
        assert_eq!(third.get("c3").unwrap().head, NEXT);
        assert_eq!(
            third.get("c3").unwrap().site,
            Site::At {
                path: "b.rs".to_owned(),
                line: 4,
            }
        );
        assert_eq!(Ids::new(&third, &[]).earlier_open(), owned(&["c2", "c3"]));
    }

    #[test]
    fn review_and_shadow_ids_and_other_pull_requests_are_counted_apart() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised_on(PR, CouncilKind::Shadow, "c7", "shadow"),
                raised_on(PR + 1, CouncilKind::Review, "c5", "other pull request"),
                raised_on(PR, CouncilKind::Review, "c2", "review"),
                saved(1, &["c2"], &[], &[]),
                saved_on(PR, CouncilKind::Shadow, 1, &[], &[], &["c2"]),
                saved_on(PR + 1, CouncilKind::Review, 1, &[], &["c2"], &[]),
            ],
        );
        let other_issue = RunId::new(REPO, ISSUE + 1, 1).unwrap();
        write(
            &ledger,
            &other_issue,
            &[raised_on(PR, CouncilKind::Review, "c40", "x")],
        );
        let review = read(&ledger, CouncilKind::Review);
        let shadow = read(&ledger, CouncilKind::Shadow);
        assert_eq!(review.next_free(), 3);
        assert_eq!(shadow.next_free(), 8);
        assert!(review.get("c7").is_none());
        assert!(shadow.get("c2").is_none());
        assert!(review.get("c5").is_none());
        assert_eq!(review.get("c2").unwrap().state, State::Open);
        assert_eq!(review.open(), owned(&["c2"]));
    }

    #[test]
    fn a_finding_step_no_saved_step_lists_is_pending_never_open_and_keeps_its_number() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[raised("c1", "one"), saved(1, &["c1"], &[], &[])],
        );
        finish(&ledger, &attempt(1));
        write(
            &ledger,
            &attempt(2),
            &[raised("c2", "half written"), raised("c3", "also half")],
        );
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.get("c2").unwrap().state, State::Pending);
        assert_eq!(record.get("c3").unwrap().state, State::Pending);
        assert_eq!(record.open(), owned(&["c1"]));
        assert_eq!(record.next_free(), 4);
        let ids = Ids::new(&record, &owned(&["c2"]));
        assert_eq!(ids.earlier_open(), owned(&["c1"]));
        assert!(!ids.allows("c2"));
        assert!(!ids.allows("c3"));
        let steps = complete(
            &record,
            &Completed {
                review: 2,
                head: HEAD.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free: record.next_free(),
                passed_in_turn_one: true,
                turn_one: Vec::new(),
                seats: vec![verdict(Vec::new(), Some(&[]))],
            },
        );
        assert_eq!(
            steps,
            vec![Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 2,
                head: HEAD.to_owned(),
                base: BASE.to_owned(),
                clean: true,
                open: Vec::new(),
                closed: owned(&["c1"]),
                settled: Vec::new(),
            }]
        );
        write(&ledger, &attempt(2), &[saved(2, &["c3"], &["c1"], &[])]);
        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.get("c2").unwrap().state, State::Pending);
        assert_eq!(after.get("c3").unwrap().state, State::Open);
        assert_eq!(after.open(), owned(&["c3"]));
    }

    #[test]
    fn raised_ms_is_the_ledger_time_of_the_finding_step() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[raised("c1", "one"), raised("c2", "two")],
        );
        let events = ledger.read(&attempt(1)).unwrap();
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.get("c1").unwrap().raised_ms, events[0].ms);
        assert_eq!(record.get("c2").unwrap().raised_ms, events[1].ms);
        assert!(events[0].ms < events[1].ms);
    }
}

mod closing {
    use super::*;

    fn completed(review: u32, passed_in_turn_one: bool, seats: Vec<Verdict>) -> Completed {
        Completed {
            review,
            head: NEXT.to_owned(),
            base: BASE.to_owned(),
            given_closed: Vec::new(),
            next_free: 1,
            passed_in_turn_one,
            turn_one: Vec::new(),
            seats,
        }
    }

    fn saved_of(steps: &[Step]) -> &Step {
        steps.last().unwrap()
    }

    #[test]
    fn a_settled_id_a_seat_still_names_is_never_open_again() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                saved(1, &["c1"], &[], &[]),
                saved(2, &[], &[], &["c1"]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let seats = vec![
            verdict(vec![found("c1", "one, raised again")], Some(&["c1"])),
            verdict(Vec::new(), Some(&[])),
        ];
        let steps = complete(&record, &completed(3, false, seats));
        assert_eq!(
            steps,
            vec![Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 3,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                clean: false,
                open: Vec::new(),
                closed: Vec::new(),
                settled: Vec::new(),
            }]
        );
    }

    #[test]
    fn ids_no_last_turn_names_are_closed_and_named_ones_stay_open() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                raised("c2", "two"),
                raised("c3", "three"),
                raised("c4", "four"),
                saved(1, &["c1", "c2", "c3", "c4"], &[], &[]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let seats = vec![
            verdict(vec![found("c3", "three again, reworded")], Some(&["c1"])),
            verdict(vec![found("c5", "a new one")], Some(&[])),
        ];
        let review = Completed {
            given_closed: record.closed(),
            ..completed(2, false, seats)
        };
        let steps = complete(&record, &review);
        assert_eq!(
            steps,
            vec![
                Step::CouncilFinding {
                    pr: PR,
                    kind: CouncilKind::Review,
                    id: "c5".to_owned(),
                    head: NEXT.to_owned(),
                    site: None,
                    text: "a new one".to_owned(),
                },
                Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 2,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    clean: false,
                    open: owned(&["c1", "c3", "c5"]),
                    closed: owned(&["c2", "c4"]),
                    settled: Vec::new(),
                },
            ]
        );
        write(&ledger, &attempt(1), &steps);
        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.get("c3").unwrap().text, "three");
        assert_eq!(after.get("c3").unwrap().head, HEAD);
        assert_eq!(after.get("c2").unwrap().state, State::Closed);
        assert_eq!(after.get("c5").unwrap().state, State::Open);
        assert!(Ids::new(&after, &[]).allows("c2"));
    }

    #[test]
    fn a_new_id_two_seats_repeat_is_raised_once_with_its_site() {
        let record = Record::new(PR, CouncilKind::Shadow);
        let mut first = found("c1", "first wording");
        first.site = Site::At {
            path: "src/x.rs".to_owned(),
            line: 9,
        };
        let seats = vec![
            verdict(vec![first], None),
            verdict(
                vec![found("c1", "second wording"), found("c2", "other")],
                None,
            ),
        ];
        let steps = complete(&record, &completed(1, false, seats));
        assert_eq!(steps.len(), 3);
        assert_eq!(
            steps[0],
            Step::CouncilFinding {
                pr: PR,
                kind: CouncilKind::Shadow,
                id: "c1".to_owned(),
                head: NEXT.to_owned(),
                site: Some(CouncilSite {
                    path: "src/x.rs".to_owned(),
                    line: 9,
                }),
                text: "first wording".to_owned(),
            }
        );
        assert!(matches!(&steps[1], Step::CouncilFinding { id, .. } if id == "c2"));
        assert!(matches!(
            saved_of(&steps),
            Step::CouncilSaved { kind: CouncilKind::Shadow, open, .. } if *open == owned(&["c1", "c2"])
        ));
    }

    #[test]
    fn a_clean_pass_in_turn_one_closes_every_open_id() {
        let (_dir, _ledger, record) = held();
        let seats = vec![
            verdict(Vec::new(), Some(&[])),
            verdict(Vec::new(), Some(&[])),
        ];
        let steps = complete(&record, &completed(3, true, seats.clone()));
        assert_eq!(
            steps,
            vec![Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 3,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                clean: true,
                open: Vec::new(),
                closed: owned(&["c1", "c2"]),
                settled: Vec::new(),
            }]
        );
        let late = complete(&record, &completed(3, false, seats));
        assert!(matches!(
            saved_of(&late),
            Step::CouncilSaved { clean: false, .. }
        ));
    }

    #[test]
    fn a_pass_with_open_findings_is_never_clean() {
        let record = Record::new(PR, CouncilKind::Review);
        let steps = complete(
            &record,
            &completed(1, true, vec![verdict(vec![found("c1", "t")], None)]),
        );
        assert!(matches!(
            saved_of(&steps),
            Step::CouncilSaved { clean: false, .. }
        ));
    }
}

mod one_finding_for_one_defect {
    use foundry_proto::settings::CouncilLens;

    use super::*;

    const RULES: [&str; 6] = [
        "- Give zero to 20 FINDING lines. Each text is at most 500 characters. A finding the body file lists as open keeps its id, unless a rule below leaves that id out; any other is `new`, unless turn 1 already gave it an id.\n",
        "- The STILL-OPEN line names each open finding of the body file that the diff still does not fix, unless a rule below leaves its id out, or `none`. Give it whenever the body file lists an open finding.\n",
        "- One defect is one finding. When several ids name the same defect, keep the lowest id that is open or was given in turn 1, and leave the others off both the FINDING lines and the STILL-OPEN line. An open id whose text is no longer wholly true of the diff is never the one to keep, even when it is the lowest.\n",
        "- A finding's text states the defect itself. It never names another finding's id, and never says only that you agree.\n",
        "- Before you keep an open finding from an earlier review, check it against the diff as it is now. When its text is still true, keep its id. When only part of the defect is left, or the text describes an earlier commit, leave the old id out and raise what is left as `new`, in current words. When turn 1 already gave what is left an id, use that id on a FINDING line instead of `new`.\n",
        "- Never raise a finding whose text is still true again as `new` only to reword it.\n",
    ];

    fn lacks(text: &str) -> Vec<&'static str> {
        RULES
            .into_iter()
            .filter(|rule| !text.contains(rule))
            .collect()
    }

    fn reviewed(record: &Record, last: &[String]) -> Vec<Step> {
        let ids = Ids::new(record, &[]);
        let turns: Vec<Verdict> = last
            .iter()
            .map(|message| parse(message, &ids).unwrap())
            .collect();
        let (seats, _) = number(&turns, record.next_free());
        complete(
            record,
            &Completed {
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free: record.next_free(),
                passed_in_turn_one: false,
                turn_one: Vec::new(),
                seats,
            },
        )
    }

    fn listed(record: &Record) -> String {
        let open: Vec<&Held> = record
            .open()
            .iter()
            .map(|id| record.get(id).unwrap())
            .collect();
        let text = record_text(
            &Posted {
                repo: REPO,
                review: 2,
                head: NEXT,
                base: BASE,
                seats: &[],
                started: &[],
                missing: &[],
                open: &open,
                passed: false,
            },
            &str::to_owned,
        );
        text[text.find("Open findings:").unwrap()..].to_owned()
    }

    #[test]
    fn every_agents_turn_one_brief_gives_the_four_rules() {
        let worktree = Path::new("/data/worktrees/two");
        for lens in CouncilLens::ALL {
            for (agent, text) in [
                ("claude", brief(lens, 3)),
                ("codex", codex_brief(lens, 3, worktree)),
                ("antigravity", antigravity_brief(lens, 3, worktree)),
                ("grok", grok_brief(lens, 3, worktree)),
            ] {
                assert_eq!(lacks(&text), Vec::<&str>::new(), "{agent} {lens:?}");
            }
        }
    }

    #[test]
    fn the_turn_two_message_gives_the_four_rules() {
        let blocks = vec!["COUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned(); 3];
        assert_eq!(lacks(&follow_up(&blocks)), Vec::<&str>::new());
    }

    #[test]
    fn a_seat_that_keeps_the_lowest_id_and_rewords_the_stale_one_leaves_two_open_findings() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "a failed save loses the row"),
                raised("c2", "the row is gone when the save fails"),
                raised("c3", "neither the save nor the read has a test"),
                saved(1, &["c1", "c2", "c3"], &[], &[]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let first = block(&[
            "COUNCIL-READY: no",
            "WIN: high",
            "RISK: low",
            "FINDING: c1 | - | a failed save loses the row",
            "FINDING: new | src/read.rs:7 | the read has no test",
            "STILL-OPEN: c1",
        ]);
        let other = block(&[
            "COUNCIL-READY: no",
            "WIN: high",
            "RISK: low",
            "STILL-OPEN: c1",
        ]);
        let steps = reviewed(&record, &[first, other.clone(), other]);
        write(&ledger, &attempt(1), &steps);

        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.open(), ["c1", "c4"]);
        assert_eq!(after.closed(), ["c2", "c3"]);
        assert_eq!(
            listed(&after),
            "Open findings:\n\n\
                 - c1 | - | a failed save loses the row\n\
                 - c4 | src/read.rs:7 | the read has no test\n\n\
                 Outcome: the council found open findings."
        );
    }

    #[test]
    fn what_is_left_of_a_stale_finding_keeps_the_id_turn_one_gave_it_and_the_stale_one_closes() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "neither the save nor the read has a test"),
                saved(1, &["c1"], &[], &[]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let says = |id: &str| {
            let found = format!("FINDING: {id} | src/read.rs:7 | the read has no test");
            block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                &found,
                "STILL-OPEN: none",
            ])
        };
        let first = parse(&says("new"), &Ids::new(&record, &[])).unwrap();
        let (turn_one, next_free) = number(&[first], record.next_free());
        let last = parse(&says("c2"), &Ids::new(&record, &owned(&["c2"]))).unwrap();
        let steps = complete(
            &record,
            &Completed {
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free,
                passed_in_turn_one: false,
                turn_one: turn_one[0].findings.clone(),
                seats: vec![last; 3],
            },
        );
        write(&ledger, &attempt(1), &steps);

        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.open(), ["c2"]);
        assert_eq!(after.closed(), ["c1"]);
        assert_eq!(
            listed(&after),
            "Open findings:\n\n\
                 - c2 | src/read.rs:7 | the read has no test\n\n\
                 Outcome: the council found open findings."
        );
    }

    #[test]
    fn a_text_that_names_another_id_still_parses_and_is_recorded_as_written() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                raised("c5", "five"),
                saved(1, &["c1", "c5"], &[], &[]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let last = block(&[
            "COUNCIL-READY: no",
            "WIN: high",
            "RISK: low",
            "FINDING: new | - | same as c5",
            "FINDING: new | - | c1 is right, and c99 too",
            "STILL-OPEN: none",
        ]);
        let steps = reviewed(&record, &[last]);
        write(&ledger, &attempt(1), &steps);

        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.open(), ["c6", "c7"]);
        assert_eq!(after.get("c6").unwrap().text, "same as c5");
        assert_eq!(after.get("c7").unwrap().text, "c1 is right, and c99 too");
    }
}

mod reopening;

mod settle_from_foundry {
    use foundry_proto::factory::{CouncilSettleRecord, FactoryBody, FactoryRecord};

    use super::*;
    use crate::factory::ledger::steps::PERSON_AT_FOUNDRY;
    use crate::store::Applied;

    fn asked(id: &str, reason: &str) -> CouncilSettleRecord {
        CouncilSettleRecord {
            run: attempt(1),
            repo: REPO.to_owned(),
            pr: PR,
            finding: id.to_owned(),
            reason: reason.to_owned(),
            ms: T0,
        }
    }

    fn by_a_person(id: &str, reason: &str) -> Settle {
        Settle {
            id: id.to_owned(),
            login: PERSON_AT_FOUNDRY.to_owned(),
            reason: reason.to_owned(),
        }
    }

    fn stuck_on(open: &[&str]) -> (TempDir, Ledger) {
        let (dir, ledger) = open_ledger();
        let mut steps: Vec<Step> = open.iter().map(|id| raised(id, "text")).collect();
        steps.push(saved(1, open, &[], &[]));
        write(&ledger, &attempt(1), &steps);
        finish(&ledger, &attempt(1));
        (dir, ledger)
    }

    fn next_saved(record: &Record, still_open: &[&str]) -> Step {
        complete(
            record,
            &Completed {
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free: record.next_free(),
                passed_in_turn_one: true,
                turn_one: Vec::new(),
                seats: vec![verdict(Vec::new(), Some(still_open))],
            },
        )
        .pop()
        .unwrap()
    }

    #[test]
    fn a_finding_of_a_stuck_run_settled_from_foundry_is_settled_in_the_record() {
        let (_dir, ledger) = stuck_on(&["c1", "c2"]);
        let written = ledger
            .settle_council(&[asked("c2", "out of scope")])
            .unwrap();
        assert_eq!(written, 1);
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.get("c1").unwrap().state, State::Open);
        assert_eq!(record.get("c2").unwrap().state, State::Settled);
        assert_eq!(record.open(), owned(&["c1"]));
        let states: Vec<(String, CouncilFindingState)> = record
            .standing()
            .into_iter()
            .map(|held| (held.id, held.state))
            .collect();
        assert_eq!(
            states,
            [
                ("c1".to_owned(), CouncilFindingState::Open),
                ("c2".to_owned(), CouncilFindingState::Settled),
            ]
        );
    }

    #[test]
    fn the_next_saved_step_holds_the_settle_and_no_seat_opens_the_finding_again() {
        let (_dir, ledger) = stuck_on(&["c1"]);
        ledger
            .settle_council(&[asked("c1", "out of scope")])
            .unwrap();
        let record = read(&ledger, CouncilKind::Review);
        let step = next_saved(&record, &["c1"]);
        let Step::CouncilSaved {
            open,
            closed,
            settled,
            ..
        } = &step
        else {
            panic!("{step:?}");
        };
        assert!(open.is_empty() && closed.is_empty(), "{step:?}");
        assert_eq!(settled, &[by_a_person("c1", "out of scope")]);
        write(&ledger, &attempt(2), std::slice::from_ref(&step));
        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.get("c1").unwrap().state, State::Settled);
        let Step::CouncilSaved { settled, .. } = next_saved(&after, &[]) else {
            panic!("no saved step");
        };
        assert!(settled.is_empty(), "{settled:?}");
    }

    #[test]
    fn a_finding_already_settled_from_foundry_gets_no_second_record() {
        let (_dir, ledger) = stuck_on(&["c1", "c2"]);
        ledger.settle_council(&[asked("c1", "first")]).unwrap();
        let again = [
            asked("c1", "second"),
            asked("c2", "other"),
            asked("c2", "twice"),
        ];
        assert_eq!(ledger.settle_council(&again).unwrap(), 1);
        let (_, settles) = ledger.council_history(REPO, ISSUE.into()).unwrap();
        let held: Vec<(&str, &str)> = settles
            .iter()
            .map(|settle| (settle.finding.as_str(), settle.reason.as_str()))
            .collect();
        assert_eq!(held, [("c1", "first"), ("c2", "other")]);
    }

    #[test]
    fn a_settle_of_another_pull_request_or_issue_or_of_a_shadow_review_settles_nothing() {
        let (_dir, ledger) = stuck_on(&["c1"]);
        write(
            &ledger,
            &attempt(2),
            &[
                raised_on(PR, CouncilKind::Shadow, "c1", "text"),
                saved_on(PR, CouncilKind::Shadow, 1, &["c1"], &[], &[]),
            ],
        );
        let other_pr = CouncilSettleRecord {
            pr: PR + 1,
            ..asked("c1", "no")
        };
        let other_issue = CouncilSettleRecord {
            run: RunId::new(REPO, ISSUE + 1, 1).unwrap(),
            ..asked("c1", "no")
        };
        assert_eq!(ledger.settle_council(&[other_pr, other_issue]).unwrap(), 2);
        assert_eq!(read(&ledger, CouncilKind::Review).open(), owned(&["c1"]));
        assert_eq!(ledger.settle_council(&[asked("c1", "yes")]).unwrap(), 1);
        assert!(read(&ledger, CouncilKind::Review).open().is_empty());
        assert_eq!(read(&ledger, CouncilKind::Shadow).open(), owned(&["c1"]));
    }

    #[test]
    fn a_request_whose_last_settle_cannot_be_stored_stores_none_of_them() {
        let (dir, ledger) = stuck_on(&["c1", "c2"]);
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON factory_records
                     WHEN NEW.kind = 'council_settle' AND NEW.id LIKE '%/c2/%'
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
        let both = [asked("c1", "fine"), asked("c2", "fine")];
        assert!(ledger.settle_council(&both).is_err());
        assert_eq!(ledger.council_history(REPO, ISSUE.into()).unwrap().1, []);
        assert_eq!(ledger.settle_council(&both[..1]).unwrap(), 1);
    }

    #[test]
    fn two_machines_settles_of_one_finding_settle_it_once_with_the_earlier_versions_reason() {
        let (_dir, ledger) = stuck_on(&["c1"]);
        let mut owners = [MachineId::random(), MachineId::random()];
        owners.sort();
        let [low, high] = owners;
        for (owner, version, reason) in [(low, 9, "later"), (high, 4, "earlier")] {
            let record = FactoryRecord {
                owner,
                version,
                body: FactoryBody::CouncilSettle(asked("c1", reason)),
            };
            assert_eq!(
                ledger.lock().apply_factory(&record, owner).unwrap(),
                Applied::Stored
            );
        }
        let record = read(&ledger, CouncilKind::Review);
        assert_eq!(record.get("c1").unwrap().state, State::Settled);
        let step = next_saved(&record, &["c1"]);
        let Step::CouncilSaved { settled, .. } = &step else {
            panic!("{step:?}");
        };
        assert_eq!(settled, &[by_a_person("c1", "earlier")]);
        assert_eq!(Step::parse(&step.to_string()), step);
    }

    #[test]
    fn a_reason_is_trimmed_and_cut_as_a_comments_is() {
        assert_eq!(settle_reason("  fine\n"), "fine");
        assert_eq!(settle_reason(" \n\t "), "");
        let long = "é".repeat(TEXT_LIMIT + 1);
        assert_eq!(settle_reason(&long), "é".repeat(TEXT_LIMIT));
    }
}

mod settling {
    use super::*;

    const INSTRUCTOR: &str = "octo-lead";

    fn instructors() -> Vec<String> {
        owned(&[INSTRUCTOR, "foundry-bot", "director-dan"])
    }

    fn never() -> Vec<String> {
        owned(&["Foundry-Bot", "foundry-app[bot]", "Director-Dan"])
    }

    fn comment(author: &str, typename: &str, at_ms: u64, body: &str) -> Comment {
        Comment {
            author: Some(author.to_owned()),
            typename: typename.to_owned(),
            at_ms,
            body: body.to_owned(),
        }
    }

    fn one_open() -> (TempDir, Ledger, Record, u64) {
        let (dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                raised("c2", "two"),
                saved(1, &["c1", "c2"], &[], &[]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        let raised_ms = record.get("c2").unwrap().raised_ms;
        (dir, ledger, record, raised_ms)
    }

    #[test]
    fn an_instructor_settles_an_id_raised_before_the_comment() {
        let (_dir, _ledger, record, at) = one_open();
        let comments = [comment(
            INSTRUCTOR,
            "User",
            at + 1,
            "Thanks.\r\nsettle c2: out of scope: a later issue  \r\nsettle c1:",
        )];
        assert_eq!(
            settles(&comments, &instructors(), &never(), &record),
            vec![Settle {
                id: "c2".to_owned(),
                login: INSTRUCTOR.to_owned(),
                reason: "out of scope: a later issue".to_owned(),
            }]
        );
    }

    #[test]
    fn an_id_no_completed_review_listed_cannot_be_settled() {
        let (_dir, ledger, _record, at) = one_open();
        write(&ledger, &attempt(1), &[raised("c3", "half written")]);
        let record = read(&ledger, CouncilKind::Review);
        let comments = [comment(
            INSTRUCTOR,
            "User",
            at + 10_000,
            "settle c3: never posted\nsettle c1: fine",
        )];
        assert_eq!(
            settles(&comments, &instructors(), &never(), &record),
            vec![Settle {
                id: "c1".to_owned(),
                login: INSTRUCTOR.to_owned(),
                reason: "fine".to_owned(),
            }]
        );
    }

    #[test]
    fn a_settle_from_before_the_id_existed_settles_nothing() {
        let (_dir, _ledger, record, at) = one_open();
        for at_ms in [at, at - 1, 0] {
            let comments = [comment(INSTRUCTOR, "User", at_ms, "settle c2: fine")];
            assert!(settles(&comments, &instructors(), &never(), &record).is_empty());
        }
        let unknown = [comment(
            INSTRUCTOR,
            "User",
            at + 10,
            "settle c3: never raised",
        )];
        assert!(settles(&unknown, &instructors(), &never(), &record).is_empty());
    }

    #[test]
    fn a_settle_by_anyone_else_settles_nothing() {
        let (_dir, _ledger, record, at) = one_open();
        for (author, typename) in [
            ("someone", "User"),
            ("foundry-bot", "User"),
            ("FOUNDRY-BOT", "User"),
            ("foundry-app[bot]", "Bot"),
            ("foundry-app", "Bot"),
            ("director-dan", "User"),
            ("octo-lead", "Bot"),
            ("octo-lead", "Mannequin"),
        ] {
            let comments = [comment(author, typename, at + 1, "settle c2: fine")];
            assert!(
                settles(&comments, &instructors(), &never(), &record).is_empty(),
                "{author} {typename}"
            );
        }
        let ghost = Comment {
            author: None,
            typename: "User".to_owned(),
            at_ms: at + 1,
            body: "settle c2: fine".to_owned(),
        };
        assert!(settles(&[ghost], &instructors(), &never(), &record).is_empty());
    }

    #[test]
    fn a_settle_with_no_reason_or_another_form_settles_nothing() {
        let (_dir, _ledger, record, at) = one_open();
        for body in [
            "settle c2:",
            "settle c2:    ",
            "settle c2 fine",
            "Settle c2: fine",
            "  settle c2: fine",
            "> settle c2: fine",
            "settle c02: fine",
        ] {
            let comments = [comment(INSTRUCTOR, "User", at + 1, body)];
            assert!(
                settles(&comments, &instructors(), &never(), &record).is_empty(),
                "{body:?}"
            );
        }
    }

    #[test]
    fn an_id_is_settled_once_and_its_reason_is_cut() {
        let (_dir, _ledger, record, at) = one_open();
        let long = "r".repeat(900);
        let comments = [
            comment(INSTRUCTOR, "User", at + 1, &format!("settle c1: {long}")),
            comment(
                "OCTO-LEAD",
                "User",
                at + 2,
                "settle c1: again\nsettle c2: two",
            ),
        ];
        let got = settles(&comments, &instructors(), &never(), &record);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "c1");
        assert_eq!(got[0].reason.chars().count(), 500);
        assert_eq!(
            got[1],
            Settle {
                id: "c2".to_owned(),
                login: "OCTO-LEAD".to_owned(),
                reason: "two".to_owned(),
            }
        );
    }

    #[test]
    fn a_settled_id_is_closed_never_allowed_again_and_recorded_with_the_next_review() {
        let (_dir, ledger, mut record, at) = one_open();
        let comments = [comment(INSTRUCTOR, "User", at + 1, "settle c2: fine as is")];
        let found_settles = settles(&comments, &instructors(), &never(), &record);
        record.settle(found_settles.clone());
        assert_eq!(record.get("c2").unwrap().state, State::Settled);
        let ids = Ids::new(&record, &owned(&["c2"]));
        assert!(!ids.allows("c2"));
        assert_eq!(ids.earlier_open(), owned(&["c1"]));
        assert!(settles(&comments, &instructors(), &never(), &record).is_empty());

        let steps = complete(
            &record,
            &Completed {
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free: record.next_free(),
                passed_in_turn_one: false,
                turn_one: Vec::new(),
                seats: vec![verdict(Vec::new(), Some(&["c1"]))],
            },
        );
        assert_eq!(
            steps,
            vec![Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 2,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                clean: false,
                open: owned(&["c1"]),
                closed: Vec::new(),
                settled: found_settles,
            }]
        );
        write(&ledger, &attempt(2), &steps);
        let after = read(&ledger, CouncilKind::Review);
        assert_eq!(after.get("c2").unwrap().state, State::Settled);
        assert!(!Ids::new(&after, &[]).allows("c2"));
        let reopen = saved(3, &["c2"], &[], &[]);
        write(&ledger, &attempt(2), &[reopen]);
        assert_eq!(
            read(&ledger, CouncilKind::Review).get("c2").unwrap().state,
            State::Settled
        );
    }

    #[test]
    fn an_id_from_a_run_that_finished_before_this_one_can_be_settled() {
        let (_dir, ledger, _record, at) = one_open();
        finish(&ledger, &attempt(1));
        write(&ledger, &attempt(2), &[raised("c3", "three")]);
        let record = read(&ledger, CouncilKind::Review);
        let comments = [comment(INSTRUCTOR, "User", at + 1, "settle c2: done")];
        assert_eq!(
            settles(&comments, &instructors(), &never(), &record)
                .into_iter()
                .map(|settle| settle.id)
                .collect::<Vec<_>>(),
            owned(&["c2"])
        );
    }
}

mod no_progress_marks {
    use super::*;

    fn review(open: &[&str], sent_back: bool) -> Mark {
        Mark::Review {
            open: open
                .iter()
                .map(|id| (*id).to_owned())
                .collect::<BTreeSet<_>>(),
            sent_back,
        }
    }

    #[test]
    fn the_same_open_ids_as_the_last_two_sent_back_reviews_is_no_progress() {
        assert!(no_progress(&[
            review(&["c1", "c2"], true),
            review(&["c2", "c1"], true),
            review(&["c1", "c2"], false)
        ]));
        assert!(no_progress(&[
            review(&["c1"], true),
            review(&["c1", "c2"], false),
            review(&["c1"], true),
            review(&["c3"], false),
            review(&["c1"], true),
        ]));
    }

    #[test]
    fn another_set_between_two_equal_ones_starts_the_count_again() {
        let returned = [
            review(&["c1"], true),
            review(&["c1"], true),
            review(&["c2"], true),
            review(&["c1"], false),
        ];
        assert!(!no_progress(&returned));
        assert!(!repeats(&returned));
        assert!(repeats(&returned[..2]));
        assert!(!repeats(&returned[..3]));
    }

    #[test]
    fn the_same_open_ids_as_only_the_last_sent_back_review_is_progress() {
        assert!(!no_progress(&[
            review(&["c1", "c2"], true),
            review(&["c2", "c1"], false)
        ]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c1"], false),
            review(&["c1"], true),
        ]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c1"], true),
            review(&["c2"], true),
            review(&["c2"], true),
        ]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c2"], true),
            review(&["c1"], true),
            review(&["c1"], true),
        ]));
    }

    #[test]
    fn other_open_ids_or_no_earlier_send_back_is_progress() {
        assert!(!no_progress(&[]));
        assert!(!no_progress(&[review(&["c1"], true)]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c1", "c2"], true)
        ]));
        assert!(!no_progress(&[
            review(&["c1"], false),
            review(&["c1"], true)
        ]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c2"], true),
            review(&["c1"], true)
        ]));
        assert!(!no_progress(&[review(&["c1"], true), Mark::FeedbackRound]));
    }

    #[test]
    fn a_feedback_round_between_starts_the_comparison_again() {
        assert!(!no_progress(&[
            review(&["c1"], true),
            review(&["c1"], true),
            Mark::FeedbackRound,
            review(&["c1"], true),
        ]));
        assert!(!no_progress(&[
            review(&["c1"], true),
            Mark::FeedbackRound,
            review(&["c1"], true),
            review(&["c1"], true),
        ]));
        assert!(no_progress(&[
            review(&["c1"], true),
            Mark::FeedbackRound,
            review(&["c1"], true),
            review(&["c1"], true),
            review(&["c1"], true),
        ]));
    }

    #[test]
    fn a_review_with_no_open_ids_is_never_no_progress() {
        assert!(!no_progress(&[review(&[], true), review(&[], true)]));
        assert!(!no_progress(&[
            review(&[], true),
            review(&[], true),
            review(&[], true)
        ]));
    }
}

mod merge_rule;

mod council_worker;

mod shadow_comment;

mod shadow_did_not_pass {
    use super::*;

    const SAID: &str = "Would merge with review: council and autonomy: merge:";
    const NOT_PASSED: &str = "the council did not pass this commit.";

    fn facts(clean_pass: bool, risk: Risk, max_lines: u64) -> MergeFacts {
        MergeFacts {
            clean_pass: Some(clean_pass),
            seats: Some(
                CouncilLens::ALL
                    .map(|lens| SeatVerdict {
                        lens,
                        win: Win::High,
                        risk,
                    })
                    .to_vec(),
            ),
            every_seat_ran: true,
            ci_attempt: Some(true),
            built_on_vims: Some(false),
            checks: Some(Vec::new()),
            settled_by_person_or_ruling: Some(false),
            diff_facts: Some(
                b":100644 100644 1111111 2222222 M\0src/lib.rs\x003\t1\tsrc/lib.rs\0".to_vec(),
            ),
            protected: Vec::new(),
            max_lines,
            own: Some(true),
            open: Some(true),
            draft: Some(true),
            same_repo: Some(true),
            targets_default: Some(true),
            base_is_tip: Some(true),
            rules_require_checks_and_up_to_date: Some(true),
            rulesets: Some(Vec::new()),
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

    fn passing_but_for(clean_pass: bool) -> MergeFacts {
        facts(clean_pass, Risk::Low, 400)
    }

    fn seats(ready: &[bool]) -> Vec<CouncilSeatEnd> {
        CouncilLens::ALL
            .into_iter()
            .zip(ready)
            .map(|(lens, ready)| CouncilSeatEnd {
                lens,
                model: "opus".to_owned(),
                effort: "high".to_owned(),
                ready: *ready,
                win: Some(Win::High),
                risk: Some(Risk::Low),
            })
            .collect()
    }

    fn finding() -> Held {
        Held {
            id: "c1".to_owned(),
            text: "it loses the row".to_owned(),
            site: Site::None,
            state: State::Open,
            head: HEAD.to_owned(),
            raised_ms: 0,
        }
    }

    fn would(facts: &MergeFacts, ready: &[bool], open: &[&Held]) -> String {
        shadow_text(facts, &seats(ready), &[], &[], open, &str::to_owned)
            .lines()
            .find_map(|line| line.strip_prefix(SAID))
            .expect("a would-merge line")
            .trim()
            .to_owned()
    }

    #[test]
    fn seats_that_said_no_are_not_called_a_second_turn_pass() {
        let facts = facts(false, Risk::Medium, 3);
        let said = would(&facts, &[false, false, false], &[&finding()]);
        assert!(!said.contains(PASS_SECOND_TURN), "{said}");
        assert_eq!(
            said,
            format!("no. {NOT_PASSED} {RISK_MEDIUM} the change is 4 lines, over the limit of 3.")
        );
    }

    #[test]
    fn an_open_finding_is_no_pass_though_every_seat_is_ready() {
        for clean_pass in [true, false] {
            assert_eq!(
                would(
                    &passing_but_for(clean_pass),
                    &[true, true, true],
                    &[&finding()]
                ),
                format!("no. {NOT_PASSED}")
            );
        }
    }

    #[test]
    fn one_seat_that_is_not_ready_is_no_pass_though_nothing_is_open() {
        for clean_pass in [true, false] {
            assert_eq!(
                would(&passing_but_for(clean_pass), &[true, false, true], &[]),
                format!("no. {NOT_PASSED}")
            );
        }
    }

    #[test]
    fn no_seats_is_no_pass() {
        assert_eq!(
            would(&passing_but_for(true), &[], &[]),
            format!("no. {NOT_PASSED}")
        );
    }

    #[test]
    fn a_pass_on_the_second_turn_still_says_so() {
        assert_eq!(
            would(&passing_but_for(false), &[true, true, true], &[]),
            format!("no. {PASS_SECOND_TURN}")
        );
    }

    #[test]
    fn a_clean_pass_still_says_yes() {
        assert_eq!(
            would(&passing_but_for(true), &[true, true, true], &[]),
            "yes."
        );
    }
}

mod council {
    use super::*;

    fn finding(id: &str, site: Site, text: &str) -> Held {
        Held {
            id: id.to_owned(),
            text: text.to_owned(),
            site,
            state: State::Open,
            head: HEAD.to_owned(),
            raised_ms: 0,
        }
    }

    fn posted(open: &[&Held], passed: bool) -> String {
        hidden(open, passed, &str::to_owned)
    }

    fn hidden(open: &[&Held], passed: bool, hide: &dyn Fn(&str) -> String) -> String {
        let seats = [CouncilSeatEnd {
            lens: CouncilLens::ALL[0],
            model: "opus".to_owned(),
            effort: "high".to_owned(),
            ready: passed,
            win: None,
            risk: Some(Risk::Low),
        }];
        record_text(
            &Posted {
                repo: REPO,
                review: 2,
                head: HEAD,
                base: BASE,
                seats: &seats,
                started: &[],
                missing: &[],
                open,
                passed,
            },
            hide,
        )
    }

    #[test]
    fn a_pass_names_the_commits_the_seat_and_no_finding() {
        assert_eq!(
            posted(&[], true),
            format!(
                "**Council review 2** of commit [{}](https://github.com/{REPO}/commit/{HEAD}), \
                     against base commit [{}](https://github.com/{REPO}/commit/{BASE}).\n\
                     \n- {} (model opus): COUNCIL-READY yes, WIN not given, RISK low\
                     \n\nNo open findings.\n\nOutcome: the council passed this commit.",
                short_sha(HEAD),
                short_sha(BASE),
                CouncilLens::ALL[0].as_str(),
            )
        );
    }

    #[test]
    fn an_open_finding_is_listed_with_its_place_and_its_words() {
        let placed = finding(
            "c1",
            Site::At {
                path: "src/a.rs".to_owned(),
                line: 9,
            },
            "it loses\nthe row",
        );
        let bare = finding("c2", Site::None, "no test");
        let text = posted(&[&placed, &bare], false);
        assert!(
            text.ends_with(
                "\n\nOpen findings:\n\n- c1 | src/a.rs:9 | it loses the row\
                     \n- c2 | - | no test\n\nOutcome: the council found open findings."
            ),
            "{text}"
        );
    }

    #[test]
    fn a_finding_can_neither_mention_a_person_nor_forge_the_marker() {
        let marker = marker(&attempt(1), 2, HEAD);
        let text = posted(
            &[&finding("c1", Site::None, &format!("@octocat {marker}"))],
            false,
        );
        assert!(!text.contains("@octocat"), "{text}");
        assert!(!text.contains(&marker), "{text}");
    }

    #[test]
    fn a_secret_across_the_cut_is_hidden_whole() {
        let secret = "s3cr3t-value-0123456789";
        let words = format!("{}{secret}", "x".repeat(TEXT_LIMIT - 6));
        let text = hidden(&[&finding("c1", Site::None, &words)], false, &|text| {
            text.replace(secret, "[hidden]")
        });
        assert!(!text.contains("s3cr3t"), "{text}");
    }

    #[test]
    fn a_long_list_keeps_every_id_and_cuts_the_text_to_the_limit() {
        let all: Vec<Held> = (1..=400)
            .map(|n| finding(&format!("c{n}"), Site::None, &"y".repeat(TEXT_LIMIT)))
            .collect();
        let text = posted(&all.iter().collect::<Vec<_>>(), false);
        let listed = text
            .lines()
            .filter(|line| line.contains(" | - | y"))
            .count();
        assert!(text.len() < RECORD_LIMIT + 200, "{}", text.len());
        assert_eq!(listed, 400);
        assert!(text.contains(&format!("\n\n{TEXT_IS_CUT}\n")), "{text}");
    }

    #[test]
    fn the_marker_names_the_run_the_review_and_the_head() {
        assert_eq!(
            marker(&attempt(3), 2, HEAD),
            format!("<!-- foundry-council 8-3 r2 {HEAD} -->")
        );
    }

    #[test]
    fn reviews_are_read_for_one_pull_request_and_the_review_kind_only() {
        let (_dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                saved(1, &["c1"], &[], &[]),
                saved_on(PR + 1, CouncilKind::Review, 1, &[], &[], &[]),
                saved(2, &[], &["c1"], &[]),
            ],
        );
        let read: Vec<(u32, Vec<String>)> = reviews(&ledger, REPO, ISSUE.into(), PR)
            .unwrap()
            .into_iter()
            .map(|review| (review.review, review.open))
            .collect();
        assert_eq!(read, [(1, owned(&["c1"])), (2, vec![])]);
    }

    #[test]
    fn the_marks_hold_each_review_and_whether_it_was_sent_back() {
        let (_dir, ledger) = open_ledger();
        let run = attempt(1);
        write(
            &ledger,
            &run,
            &[
                saved(1, &["c1"], &[], &[]),
                Step::GateFailing {
                    attempt: 1,
                    kind: "review".to_owned(),
                },
                saved(2, &["c1"], &[], &[]),
            ],
        );
        let events: Vec<RunEvent> = ledger.issue_events(REPO, ISSUE.into()).unwrap();
        let read = marks(&events);
        let open: BTreeSet<String> = ["c1".to_owned()].into();
        assert_eq!(
            read,
            [
                Mark::Review {
                    open: open.clone(),
                    sent_back: true
                },
                Mark::Review {
                    open,
                    sent_back: false
                },
            ]
        );
        assert!(!no_progress(&read));
        write(
            &ledger,
            &run,
            &[
                Step::GateFailing {
                    attempt: 2,
                    kind: "review".to_owned(),
                },
                saved(3, &["c1"], &[], &[]),
            ],
        );
        assert!(no_progress(&marks(
            &ledger.issue_events(REPO, ISSUE.into()).unwrap()
        )));
    }
}
