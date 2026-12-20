#[cfg(test)]
mod tests {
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
        let ledger = crate::factory::ledger::testing::ledger(
            &store,
            MachineId::random(),
            1,
            ticking(T0, 1000),
        );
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
        Record::read(ledger, REPO, ISSUE, PR, kind).unwrap()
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
        Step::CouncilSaved {
            pr: PR,
            kind: CouncilKind::Review,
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

    mod verdict_parsing {
        use super::*;

        #[test]
        fn a_whole_block_at_the_very_end_is_the_verdict() {
            let message = block(&[
                "I read the patch.",
                "",
                "COUNCIL-READY: no",
                "WIN: medium",
                "RISK: high",
                "FINDING: new | src/a b.rs:12 | the retry is | never | bounded",
                "FINDING: new | - | no test pins it",
                "FINDING: new | C:/x/y.rs:3 | a path with colons",
                "",
                "",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!(
                got,
                Verdict {
                    ready: false,
                    win: Win::Medium,
                    risk: Risk::High,
                    findings: vec![
                        Finding {
                            id: FindingId::New,
                            site: Site::At {
                                path: "src/a b.rs".to_owned(),
                                line: 12,
                            },
                            text: "the retry is | never | bounded".to_owned(),
                        },
                        Finding {
                            id: FindingId::New,
                            site: Site::None,
                            text: "no test pins it".to_owned(),
                        },
                        Finding {
                            id: FindingId::New,
                            site: Site::At {
                                path: "C:/x/y.rs".to_owned(),
                                line: 3,
                            },
                            text: "a path with colons".to_owned(),
                        },
                    ],
                    still_open: None,
                }
            );
        }

        #[test]
        fn a_clean_yes_is_ready() {
            let message = block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low"]);
            assert_eq!(
                parse(&message, &no_earlier()),
                Ok(Verdict {
                    ready: true,
                    win: Win::High,
                    risk: Risk::Low,
                    findings: Vec::new(),
                    still_open: None,
                })
            );
        }

        #[test]
        fn values_match_without_case_after_spaces_are_trimmed() {
            let message = block(&[
                "COUNCIL-READY:   No ",
                "WIN: LOW",
                "RISK:  Medium",
                "FINDING:  NEW  |  a.rs:7  |  padded text  ",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!(
                (got.ready, got.win, got.risk),
                (false, Win::Low, Risk::Medium)
            );
            assert_eq!(
                got.findings,
                vec![Finding {
                    id: FindingId::New,
                    site: Site::At {
                        path: "a.rs".to_owned(),
                        line: 7,
                    },
                    text: "padded text".to_owned(),
                }]
            );
        }

        #[test]
        fn a_quoted_block_before_the_real_one_is_ignored() {
            let message = block(&[
                "Seat 2 said:",
                "> COUNCIL-READY: yes",
                "> WIN: high",
                "> RISK: low",
                "COUNCIL-READY: yes",
                "WIN: low",
                "RISK: high",
                "",
                "My own answer:",
                "",
                "COUNCIL-READY: no",
                "WIN: medium",
                "RISK: medium",
                "FINDING: new | - | the real one",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!((got.ready, got.win), (false, Win::Medium));
            assert_eq!(got.findings, vec![found("new", "the real one")]);
        }

        #[test]
        fn a_block_with_text_after_it_or_no_block_is_missing() {
            let ids = no_earlier();
            for message in [
                String::new(),
                "   \n\n".to_owned(),
                "Looks fine to me.".to_owned(),
                block(&[
                    "COUNCIL-READY: yes",
                    "WIN: high",
                    "RISK: low",
                    "Thanks for reading.",
                ]),
                block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low", ""]) + "\nbye",
                block(&["Intro", "WIN: high", "RISK: low"]),
                block(&["COUNCIL-READY: yes", "", "WIN: high", "RISK: low"]),
                block(&["COUNCIL-READY:yes", "WIN: high", "RISK: low"]),
                block(&["council-ready: yes", "WIN: high", "RISK: low"]),
                block(&[" COUNCIL-READY: yes", "WIN: high", "RISK: low"]),
            ] {
                assert_eq!(
                    parse(&message, &ids),
                    Err(NoVerdict::Missing),
                    "{message:?}"
                );
            }
        }

        #[test]
        fn a_second_ready_win_risk_or_still_open_line_is_malformed() {
            let ids = no_earlier();
            for (lines, word) in [
                (
                    vec![
                        "COUNCIL-READY: yes",
                        "COUNCIL-READY: yes",
                        "WIN: high",
                        "RISK: low",
                    ],
                    "COUNCIL-READY",
                ),
                (
                    vec!["COUNCIL-READY: yes", "WIN: high", "WIN: high", "RISK: low"],
                    "WIN",
                ),
                (
                    vec!["COUNCIL-READY: yes", "WIN: high", "RISK: low", "RISK: low"],
                    "RISK",
                ),
                (
                    vec![
                        "COUNCIL-READY: yes",
                        "WIN: high",
                        "RISK: low",
                        "STILL-OPEN: none",
                        "STILL-OPEN: none",
                    ],
                    "STILL-OPEN",
                ),
                (
                    vec![
                        "COUNCIL-READY: no",
                        "WIN: high",
                        "RISK: low",
                        "FINDING: new | - | t",
                        "COUNCIL-READY: yes",
                    ],
                    "COUNCIL-READY",
                ),
            ] {
                let reason = malformed(&block(&lines), &ids);
                assert!(reason.contains(word), "{lines:?} gave {reason:?}");
            }
        }

        #[test]
        fn lines_out_of_order_or_missing_are_malformed() {
            let ids = no_earlier();
            for lines in [
                vec!["COUNCIL-READY: yes", "RISK: low", "WIN: high"],
                vec!["COUNCIL-READY: yes", "RISK: low"],
                vec!["COUNCIL-READY: yes", "WIN: high"],
                vec!["COUNCIL-READY: yes"],
                vec![
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "FINDING: new | - | t",
                    "RISK: low",
                ],
                vec![
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "RISK: low",
                    "STILL-OPEN: none",
                    "FINDING: new | - | t",
                ],
            ] {
                malformed(&block(&lines), &ids);
            }
        }

        #[test]
        fn a_value_that_is_not_one_of_the_words_is_malformed() {
            let ids = no_earlier();
            for lines in [
                ["COUNCIL-READY: maybe", "WIN: high", "RISK: low"],
                ["COUNCIL-READY: yes", "WIN: huge", "RISK: low"],
                ["COUNCIL-READY: yes", "WIN: high", "RISK: none"],
                ["COUNCIL-READY: ", "WIN: high", "RISK: low"],
                ["COUNCIL-READY: yes no", "WIN: high", "RISK: low"],
            ] {
                malformed(&block(&lines), &ids);
            }
        }

        #[test]
        fn twenty_findings_parse_and_twenty_one_are_malformed() {
            let head = ["COUNCIL-READY: no", "WIN: high", "RISK: low"];
            let lines = |count: usize| -> String {
                let mut all: Vec<String> = head.iter().map(|line| (*line).to_owned()).collect();
                all.extend(
                    (0..count).map(|n| format!("FINDING: new | a.rs:{} | finding {n}", n + 1)),
                );
                all.join("\n")
            };
            assert_eq!(parse(&lines(20), &no_earlier()).unwrap().findings.len(), 20);
            let reason = malformed(&lines(21), &no_earlier());
            assert!(reason.contains("20"), "{reason:?}");
        }

        #[test]
        fn a_finding_line_not_in_its_three_field_form_is_malformed() {
            let ids = no_earlier();
            for finding in [
                "FINDING: new | a.rs:3",
                "FINDING: new | - |",
                "FINDING: new | - |   ",
                "FINDING: new|a.rs:3|t",
                "FINDING:  | a.rs:3 | t",
                "FINDING: next | a.rs:3 | t",
                "FINDING: f1 | a.rs:3 | t",
                "FINDING: new | a.rs | t",
                "FINDING: new | a.rs:0 | t",
                "FINDING: new | a.rs:-3 | t",
                "FINDING: new | a.rs:+3 | t",
                "FINDING: new | a.rs:x | t",
                "FINDING: new | a.rs:1.5 | t",
                "FINDING: new | a.rs: | t",
                "FINDING: new | :3 | t",
                "FINDING: new | a.rs:99999999999 | t",
                "FINDING: new |  | t",
            ] {
                let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", finding]);
                malformed(&message, &ids);
            }
        }

        #[test]
        fn a_finding_text_is_cut_at_five_hundred_chars() {
            let long = "é".repeat(700);
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                &format!("FINDING: new | - | {long}"),
            ]);
            let text = &parse(&message, &no_earlier()).unwrap().findings[0].text;
            assert_eq!(text.chars().count(), 500);
            assert_eq!(*text, "é".repeat(500));
        }

        #[test]
        fn one_known_id_on_two_lines_is_malformed_and_two_new_lines_are_two_findings() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &[]);
            let twice = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: c1 | - | a",
                "FINDING: C1 | - | b",
                "STILL-OPEN: none",
            ]);
            assert!(malformed(&twice, &ids).contains("c1"));
            let two_new = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: new | - | same",
                "FINDING: new | - | same",
                "STILL-OPEN: none",
            ]);
            assert_eq!(parse(&two_new, &ids).unwrap().findings.len(), 2);
        }

        #[test]
        fn an_unknown_closed_or_settled_id_is_malformed_and_an_open_or_given_one_parses() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5", "c6"]));
            for id in ["c9", "c3", "c4", "c0"] {
                let message = block(&[
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "RISK: low",
                    &format!("FINDING: {id} | - | t"),
                    "STILL-OPEN: none",
                ]);
                malformed(&message, &ids);
            }
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: c1 | - | open",
                "FINDING: C6 | a.rs:2 | given in turn one",
                "STILL-OPEN: none",
            ]);
            let got = parse(&message, &ids).unwrap();
            assert_eq!(
                got.findings
                    .iter()
                    .map(|f| f.id.clone())
                    .collect::<Vec<_>>(),
                vec![
                    FindingId::Known("c1".to_owned()),
                    FindingId::Known("c6".to_owned())
                ]
            );
        }

        #[test]
        fn a_settled_or_closed_id_given_in_turn_one_is_still_not_allowed() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c3", "c4", "c5"]));
            assert!(ids.allows("c1"));
            assert!(ids.allows("c5"));
            assert!(!ids.allows("c3"));
            assert!(!ids.allows("c4"));
            assert!(!ids.allows("c7"));
        }

        #[test]
        fn still_open_none_is_an_empty_list() {
            let (_dir, _ledger, record) = held();
            let message = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN:  NONE ",
            ]);
            let got = parse(&message, &Ids::new(&record, &[])).unwrap();
            assert_eq!(got.still_open, Some(Vec::new()));
            assert!(got.ready);
        }

        #[test]
        fn still_open_lists_open_ids_from_an_earlier_review() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5"]));
            assert_eq!(ids.earlier_open(), owned(&["c1", "c2"]));
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c2 ,C1",
            ]);
            assert_eq!(
                parse(&message, &ids).unwrap().still_open,
                Some(owned(&["c2", "c1"]))
            );
        }

        #[test]
        fn a_bad_still_open_list_is_malformed() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5"]));
            for still in [
                "STILL-OPEN: none, c1",
                "STILL-OPEN: c1, none",
                "STILL-OPEN: c1, c1",
                "STILL-OPEN: c1, C1",
                "STILL-OPEN: c3",
                "STILL-OPEN: c4",
                "STILL-OPEN: c5",
                "STILL-OPEN: c9",
                "STILL-OPEN: c1,,c2",
                "STILL-OPEN: ",
                "STILL-OPEN: first",
            ] {
                let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", still]);
                malformed(&message, &ids);
            }
        }

        #[test]
        fn no_still_open_line_is_malformed_only_when_earlier_findings_are_open() {
            let (_dir, _ledger, record) = held();
            let message = block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low"]);
            malformed(&message, &Ids::new(&record, &[]));
            assert!(parse(&message, &no_earlier()).unwrap().ready);
        }

        #[test]
        fn a_yes_with_a_finding_or_a_still_open_id_is_not_ready() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &[]);
            let with_finding = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "FINDING: new | - | t",
                "STILL-OPEN: none",
            ]);
            assert!(!parse(&with_finding, &ids).unwrap().ready);
            let with_still_open = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c2",
            ]);
            let got = parse(&with_still_open, &ids).unwrap();
            assert!(!got.ready);
            assert_eq!(got.still_open, Some(owned(&["c2"])));
        }

        #[test]
        fn a_no_that_names_no_finding_is_malformed() {
            let (_dir, _ledger, record) = held();
            let reason = "a no that names no finding".to_owned();
            let bare = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low"]);
            assert_eq!(
                parse(&bare, &no_earlier()),
                Err(NoVerdict::Malformed(reason.clone()))
            );
            let none = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: none",
            ]);
            assert_eq!(
                parse(&none, &Ids::new(&record, &[])),
                Err(NoVerdict::Malformed(reason))
            );
            let still = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c1",
            ]);
            assert!(!parse(&still, &Ids::new(&record, &[])).unwrap().ready);
        }

        #[test]
        fn a_reason_is_one_short_line_even_for_a_long_line() {
            let long = format!("FINDING: {} | - | t", "x".repeat(5000));
            let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", &long]);
            let reason = malformed(&message, &no_earlier());
            assert!(reason.chars().count() <= 200, "{reason:?}");
        }
    }

    mod ids_across_reviews_and_runs {
        use super::*;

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
                    passed_in_turn_one: false,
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
                    passed_in_turn_one: false,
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
                passed_in_turn_one,
                seats,
            }
        }

        fn saved_of(steps: &[Step]) -> &Step {
            steps.last().unwrap()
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
            let steps = complete(&record, &completed(2, false, seats));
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
            assert!(!Ids::new(&after, &[]).allows("c2"));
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
                    passed_in_turn_one: false,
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
        fn the_same_open_ids_as_the_last_sent_back_review_is_no_progress() {
            assert!(no_progress(&[
                review(&["c1", "c2"], true),
                review(&["c2", "c1"], false)
            ]));
            assert!(no_progress(&[
                review(&["c1"], true),
                review(&["c1", "c2"], false),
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
                Mark::FeedbackRound,
                review(&["c1"], true),
            ]));
            assert!(no_progress(&[
                review(&["c1"], true),
                Mark::FeedbackRound,
                review(&["c1"], true),
                review(&["c1"], true),
            ]));
        }

        #[test]
        fn a_review_with_no_open_ids_is_never_no_progress() {
            assert!(!no_progress(&[review(&[], true), review(&[], true)]));
        }
    }
}
