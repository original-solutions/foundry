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
        all.extend((0..count).map(|n| format!("FINDING: new | a.rs:{} | finding {n}", n + 1)));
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
fn an_unknown_or_settled_id_is_malformed_and_an_open_or_given_one_parses() {
    let (_dir, _ledger, record) = held();
    let ids = Ids::new(&record, &owned(&["c5", "c6"]));
    for id in ["c9", "c4", "c0"] {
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
fn a_settled_id_given_in_turn_one_is_still_not_allowed_and_a_closed_one_is() {
    let (_dir, _ledger, record) = held();
    let ids = Ids::new(&record, &owned(&["c3", "c4", "c5"]));
    assert!(ids.allows("c1"));
    assert!(ids.allows("c5"));
    assert!(ids.allows("c3"));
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
